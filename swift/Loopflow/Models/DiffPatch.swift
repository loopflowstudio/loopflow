import Foundation

/// A Task's whole comparison read as one review: every file, its hunks, and the
/// changes a reader steps through. Parsed from the patch `lf task diff` returns.
public struct ReviewDiff: Equatable, Sendable {
    public var files: [ReviewFile]

    public init(files: [ReviewFile]) { self.files = files }

    /// Every change and moved block in the patch, in reading order, across files.
    public var stops: [ReviewStop] {
        files.flatMap { file in file.stops.map { ReviewStop(id: $0, path: file.path) } }
    }

    public func file(_ path: String) -> ReviewFile? { files.first { $0.path == path } }

    /// The index of the file a row belongs to: its header (`file:` and its
    /// path) or one of its blocks (its path, `#`, the block).
    public func fileIndex(holding id: String) -> Int? {
        files.firstIndex { id == "file:\($0.path)" || id.hasPrefix($0.path + "#") }
    }

    // MARK: Parsing

    public static func parse(_ patch: String) -> ReviewDiff {
        var files: [ReviewFile] = []
        var current: FileBuilder?
        var old = 0, new = 0
        for raw in patch.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(raw.hasSuffix("\r") ? raw.dropLast() : raw)
            if line.hasPrefix("diff --git ") {
                if let current { files.append(current.build()) }
                current = FileBuilder(header: line)
                continue
            }
            guard var file = current else { continue }
            defer { current = file }
            if !file.inHunk {
                if line.hasPrefix("new file mode") { file.status = .added }
                else if line.hasPrefix("deleted file mode") { file.status = .deleted }
                else if line.hasPrefix("rename from ") { file.oldPath = String(line.dropFirst("rename from ".count)); file.status = .renamed }
                else if line.hasPrefix("rename to ") { file.path = String(line.dropFirst("rename to ".count)) }
                else if line.hasPrefix("Binary files ") || line.hasPrefix("GIT binary patch") { file.binary = true }
                else if line.hasPrefix("+++ "), line != "+++ /dev/null" { file.path = Self.strip(line.dropFirst(4)) }
                else if line.hasPrefix("--- "), line != "--- /dev/null", file.oldPath == nil {
                    let path = Self.strip(line.dropFirst(4))
                    if path != file.path { file.oldPath = path }
                }
            }
            if line.hasPrefix("@@") {
                file.inHunk = true
                let span = Self.hunkSpan(line)
                old = span.old; new = span.new
                file.lines.append(.hunk(line))
                continue
            }
            guard file.inHunk else { continue }
            if line.hasPrefix("+") {
                file.lines.append(.line(ReviewLine(kind: .added, text: String(line.dropFirst()), old: nil, new: new)))
                new += 1
            } else if line.hasPrefix("-") {
                file.lines.append(.line(ReviewLine(kind: .removed, text: String(line.dropFirst()), old: old, new: nil)))
                old += 1
            } else if line.hasPrefix(" ") {
                file.lines.append(.line(ReviewLine(kind: .context, text: String(line.dropFirst()), old: old, new: new)))
                old += 1; new += 1
            }
            // `\ No newline at end of file` and the final empty split carry no line.
        }
        if let current { files.append(current.build()) }
        return ReviewDiff(files: files)
    }

    /// Drops the `a/` or `b/` prefix and the tab Git writes after a name with a space.
    private static func strip(_ path: Substring) -> String {
        let path = String(path.hasSuffix("\t") ? path.dropLast() : path)
        if path.hasPrefix("a/") || path.hasPrefix("b/") { return String(path.dropFirst(2)) }
        return path
    }

    /// Where a hunk starts on each side and how many lines it holds there:
    /// `@@ -12,7 +12,9 @@` → (12, 7, 12, 9).
    public static func hunkSpan(_ header: String) -> (old: Int, oldCount: Int, new: Int, newCount: Int) {
        let parts = header.split(separator: " ")
        func side(_ prefix: Character) -> (Int, Int) {
            guard let part = parts.dropFirst().first(where: { $0.first == prefix }) else { return (0, 0) }
            let numbers = part.dropFirst().split(separator: ",")
            return (Int(numbers.first ?? "") ?? 0, numbers.count > 1 ? Int(numbers[1]) ?? 1 : 1)
        }
        let (old, oldCount) = side("-"), (new, newCount) = side("+")
        return (old, oldCount, new, newCount)
    }

    private struct FileBuilder {
        enum Item { case hunk(String), line(ReviewLine) }
        var path: String
        var oldPath: String?
        var status = ReviewFile.Status.modified
        var binary = false
        var inHunk = false
        var lines: [Item] = []

        init(header: String) {
            // `diff --git a/x b/x`; `+++`/`rename to` refine it.
            let paths = header.dropFirst("diff --git ".count)
            if let split = paths.range(of: " b/") {
                path = String(paths[split.upperBound...])
            } else {
                path = String(paths)
            }
        }

        func build() -> ReviewFile {
            var blocks: [ReviewBlock] = []
            var removed: [ReviewLine] = [], added: [ReviewLine] = []
            func flush() {
                guard let first = removed.first ?? added.first else { return }
                blocks.append(.change(ReviewChange(id: first.id(in: path), removed: removed, added: added)))
                removed = []; added = []
            }
            for item in lines {
                switch item {
                case .hunk(let header):
                    flush()
                    blocks.append(.hunk(header))
                case .line(let line):
                    switch line.kind {
                    case .removed:
                        if !added.isEmpty { flush() }
                        removed.append(line)
                    case .added: added.append(line)
                    case .context:
                        flush()
                        blocks.append(.context(line))
                    }
                }
            }
            flush()
            return ReviewFile(path: path, oldPath: oldPath, status: binary ? .binary : status,
                              blocks: ReviewMove.detect(in: blocks, path: path))
        }
    }
}

public struct ReviewStop: Equatable, Sendable {
    public let id: String
    public let path: String

    public init(id: String, path: String) {
        self.id = id
        self.path = path
    }

    /// A rendered file reads as one change, landing on its top.
    public static func rendered(_ path: String) -> ReviewStop { ReviewStop(id: "\(path)#rendered", path: path) }
}

public extension [ReviewStop] {
    /// The stop `offset` away from `current`; from nothing, the first or last.
    func stop(after current: String?, offset: Int) -> ReviewStop? {
        guard !isEmpty else { return nil }
        guard let current, let index = firstIndex(where: { $0.id == current }) else {
            return offset >= 0 ? first : last
        }
        let next = index + offset
        return indices.contains(next) ? self[next] : nil
    }
}

public struct ReviewFile: Equatable, Sendable, Identifiable {
    public enum Status: String, Sendable { case modified, added, deleted, renamed, binary }

    public let path: String
    public let oldPath: String?
    public let status: Status
    public let blocks: [ReviewBlock]
    public let additions: Int
    public let deletions: Int
    /// The file's lines as this patch reads them; a file marked viewed stays
    /// viewed until this changes. Equal only within one run of the app.
    public let fingerprint: Int
    /// The rows the stream draws for it at most: one per line and hunk.
    public let rows: Int
    public var id: String { path }

    public init(path: String, oldPath: String?, status: Status, blocks: [ReviewBlock]) {
        self.path = path
        self.oldPath = oldPath
        self.status = status
        self.blocks = blocks
        var additions = 0, deletions = 0, rows = 1
        var hasher = Hasher()
        hasher.combine(status)
        for block in blocks { if case .hunk = block { rows += 1 } }
        for line in Self.lines(blocks) {
            if line.kind == .added { additions += 1 } else if line.kind == .removed { deletions += 1 }
            rows += 1
            hasher.combine(line.kind)
            hasher.combine(line.text)
        }
        self.additions = additions
        self.deletions = deletions
        self.rows = rows
        fingerprint = hasher.finalize()
    }

    /// An insertion marks its new lines. A pure deletion marks the surviving line above it.
    public var gutterMarks: [Int: ReviewLine.Kind] {
        var result: [Int: ReviewLine.Kind] = [:]
        var preceding = 0
        for block in blocks {
            switch block {
            case .hunk(let header):
                let span = ReviewDiff.hunkSpan(header)
                preceding = span.new - (span.newCount == 0 ? 0 : 1)
            case .context(let line):
                if let number = line.new { preceding = number }
            case .change(let change):
                if change.added.isEmpty { result[max(1, preceding)] = .removed }
                for number in change.added.compactMap(\.new) {
                    result[number] = .added
                    preceding = number
                }
            case .moved(let move):
                if move.end == .source { result[max(1, preceding)] = .removed }
                for number in move.lines.compactMap(\.new) {
                    result[number] = .added
                    preceding = number
                }
            }
        }
        return result
    }

    /// The rendered block containing a working-file line.
    public func row(containing number: Int) -> String? {
        for block in blocks {
            switch block {
            case .context(let line) where line.new == number: return block.id(in: path)
            case .change(let change):
                if let offset = change.added.firstIndex(where: { $0.new == number }) {
                    return status == .added ? change.rowID(offset) : change.id
                }
            case .moved(let move) where move.lines.contains(where: { $0.new == number }): return move.id
            default: continue
            }
        }
        return nil
    }

    /// The id of the file's first row under its header.
    public var topID: String { blocks.first?.id(in: path) ?? "\(path)#empty" }

    /// The ids of the file's changes and moved blocks, in reading order.
    public var stops: [String] { blocks.filter(\.isStop).map { $0.id(in: path) } }

    /// Every line the patch shows for this file, context included.
    public var lines: [ReviewLine] { Self.lines(blocks) }

    private static func lines(_ blocks: [ReviewBlock]) -> [ReviewLine] {
        blocks.flatMap { block -> [ReviewLine] in
            switch block {
            case .context(let line): [line]
            case .change(let change): change.removed + change.added
            case .moved(let move): move.lines
            case .hunk: []
            }
        }
    }

    /// The declaration the row `id` sits in: the nearest line above it that
    /// opens a function, type or heading, else the one git names for its hunk.
    public func enclosing(_ id: String) -> String? {
        let markdown = ["md", "markdown"].contains((path as NSString).pathExtension.lowercased())
        var found: String?
        for block in blocks {
            if case .hunk(let header) = block {
                let named = ReviewGap(header, after: 0).declaration
                if !named.isEmpty { found = named }
            }
            // Every line of a change is a row. A new file's rows are its lines
            // in order; another change's top row reads the declaration above it.
            if status == .added, case .change(let change) = block {
                for (offset, line) in change.added.enumerated() {
                    if change.rowID(offset) == id { return found }
                    if let declaration = line.declaration(markdown: markdown) { found = declaration }
                }
                continue
            }
            if case .change(let change) = block, change.hasRow(id) { return found }
            if block.id(in: path) == id { return found }
            let lines: [ReviewLine] = switch block {
            case .context(let line): [line]
            case .change(let change): change.added
            case .moved(let move): move.end == .destination ? move.lines : []
            case .hunk: []
            }
            for line in lines {
                if let declaration = line.declaration(markdown: markdown) { found = declaration }
            }
        }
        return nil
    }

    /// What each hunk header skips, by block index: the unchanged lines between
    /// the last line shown above it and its first, and the declaration git names.
    public var gaps: [Int: ReviewGap] {
        var gaps: [Int: ReviewGap] = [:]
        var lastNew = 0
        for (index, block) in blocks.enumerated() {
            switch block {
            case .hunk(let header): gaps[index] = ReviewGap(header, after: lastNew)
            case .context(let line): lastNew = max(lastNew, line.new ?? 0)
            case .change(let change): lastNew = max(lastNew, change.added.last?.new ?? 0)
            case .moved(let move): lastNew = max(lastNew, move.lines.compactMap(\.new).max() ?? 0)
            }
        }
        return gaps
    }

    /// The file with skipped lines shown: each hunk header that has lines here
    /// gives way to them, so the hunks on either side read as one run.
    public func opening(_ opened: [String: [ReviewLine]]) -> ReviewFile {
        guard !opened.isEmpty else { return self }
        return ReviewFile(path: path, oldPath: oldPath, status: status, blocks: blocks.flatMap { block -> [ReviewBlock] in
            if case .hunk(let header) = block, let lines = opened[header] { return lines.map { .context($0) } }
            return [block]
        })
    }
}

/// The unchanged lines a hunk header stands for.
public struct ReviewGap: Equatable, Sendable {
    /// The skipped lines' numbers after the change; empty when nothing is skipped.
    public let new: Range<Int>
    /// The first skipped line's number before the change.
    public let old: Int
    /// The declaration git names for the hunk, when it names one.
    public let declaration: String

    /// `@@ -86,5 +90,5 @@ final class Store {` after new line 40 skips new lines 41–89.
    public init(_ header: String, after lastNew: Int) {
        let span = ReviewDiff.hunkSpan(header)
        // A side with no lines names the line before it.
        let start = max(span.newCount == 0 ? span.new + 1 : span.new, lastNew + 1)
        new = (lastNew + 1)..<start
        old = (span.oldCount == 0 ? span.old + 1 : span.old) - new.count
        let parts = header.split(separator: " ", maxSplits: 4, omittingEmptySubsequences: true)
        declaration = parts.count == 5 ? String(parts[4]) : ""
    }

    /// "49 unchanged lines · final class Store {".
    public var label: String {
        var pieces: [String] = []
        if !new.isEmpty { pieces.append(new.count == 1 ? "1 unchanged line" : "\(new.count) unchanged lines") }
        if !declaration.isEmpty { pieces.append(declaration) }
        return pieces.joined(separator: " · ")
    }

    /// The skipped lines, read from the file as it stands; nil when the file is
    /// too short to hold them, so it is no longer the file the hunk describes.
    public func lines(in content: String) -> [ReviewLine]? {
        let text = content.split(separator: "\n", omittingEmptySubsequences: false)
        guard !new.isEmpty, new.upperBound - 1 <= text.count else { return nil }
        return new.map { number in
            let line = text[number - 1]
            return ReviewLine(kind: .context, text: String(line.hasSuffix("\r") ? line.dropLast() : line),
                              old: old + number - new.lowerBound, new: number)
        }
    }
}

public enum ReviewBlock: Equatable, Sendable {
    case hunk(String)
    case context(ReviewLine)
    case change(ReviewChange)
    case moved(ReviewMove)

    /// The block's row in a stream; a change's and a move's are their stops.
    public func id(in path: String) -> String {
        switch self {
        case .hunk(let header): "\(path)#\(header)"
        case .context(let line): "\(path)#c\(line.old ?? 0)-\(line.new ?? 0)"
        case .change(let change): change.id
        case .moved(let move): move.id
        }
    }

    public var isStop: Bool {
        switch self {
        case .change, .moved: true
        case .hunk, .context: false
        }
    }
}

public struct ReviewLine: Equatable, Sendable {
    public enum Kind: Sendable { case context, added, removed }
    public let kind: Kind
    public let text: String
    public let old: Int?
    public let new: Int?

    public init(kind: Kind, text: String, old: Int?, new: Int?) {
        self.kind = kind
        self.text = text
        self.old = old
        self.new = new
    }

    /// Past this many UTF-16 units a line is cut until you ask for the rest.
    public static let readable = 1_000

    /// The line within its file: its old number when removed, else its new one.
    /// A change takes its first line's.
    public func id(in path: String) -> String {
        "\(path)#" + (kind == .removed ? "o\(old ?? 0)" : "n\(new ?? 0)")
    }

    /// The line itself when it opens a function or type, or in Markdown a
    /// heading: `pub(crate) async fn read(` or `## Remaining`.
    public func declaration(markdown: Bool) -> String? {
        let trimmed = text.trimmingCharacters(in: .whitespaces)
        if markdown { return trimmed.hasPrefix("#") && trimmed.drop { $0 == "#" }.first == " " ? trimmed : nil }
        var words = trimmed.split(separator: " ", maxSplits: 8).map { $0.split(separator: "(").first.map(String.init) ?? "" }
        while let first = words.first, Self.modifiers.contains(first) || first.hasPrefix("@") { words.removeFirst() }
        guard let first = words.first, Self.openers.contains(first), words.count > 1 else { return nil }
        return trimmed
    }

    private static let modifiers: Set<String> = [
        "pub", "public", "private", "fileprivate", "internal", "open", "static", "final", "override", "async",
        "unsafe", "const", "export", "default", "abstract", "nonisolated", "mutating", "extern", "inline", "protected",
    ]
    private static let openers: Set<String> = [
        "func", "fn", "def", "class", "struct", "enum", "protocol", "extension", "actor", "impl", "trait", "mod",
        "interface", "function", "init", "macro_rules!",
    ]

    /// The start of a line past `readable`, and how many UTF-16 units follow.
    public var cut: (shown: String, more: Int)? {
        let units = text.utf16
        guard units.count > Self.readable else { return nil }
        let end = text.rangeOfComposedCharacterSequence(at: units.index(units.startIndex, offsetBy: Self.readable)).lowerBound
        let shown = String(text[..<end])
        return (shown, units.count - shown.utf16.count)
    }
}

/// One run of removed lines followed by the lines that replaced them.
public struct ReviewChange: Equatable, Sendable {
    public let id: String
    public let removed: [ReviewLine]
    public let added: [ReviewLine]
    /// Removed and added lines side by side; a modified line pairs with its
    /// replacement and carries word-level emphasis, a pure addition or removal
    /// stands alone. Found once, where the patch is parsed, since the stream
    /// lists every change's rows each time it is drawn.
    public let pairs: [ReviewPair]

    public init(id: String, removed: [ReviewLine], added: [ReviewLine]) {
        self.id = id
        self.removed = removed
        self.added = added
        pairs = ReviewPair.align(removed, added)
    }

    /// Each of a change's lines is a row of its own; the first carries the change's id.
    public func rowID(_ offset: Int) -> String { offset == 0 ? id : "\(id)+\(offset)" }

    /// Whether `id` names one of this change's rows.
    public func hasRow(_ id: String) -> Bool { id == self.id || id.hasPrefix(self.id + "+") }
}

public struct ReviewPair: Equatable, Sendable {
    public let removed: ReviewLine?
    public let added: ReviewLine?
    /// Word-level segments for each side when the two lines are one edit.
    public let removedSegments: [ReviewSegment]?
    public let addedSegments: [ReviewSegment]?

    public init(removed: ReviewLine?, added: ReviewLine?, removedSegments: [ReviewSegment]?, addedSegments: [ReviewSegment]?) {
        self.removed = removed
        self.added = added
        self.removedSegments = removedSegments
        self.addedSegments = addedSegments
    }

    public static func align(_ removed: [ReviewLine], _ added: [ReviewLine]) -> [ReviewPair] {
        (0..<max(removed.count, added.count)).map { index in
            let old = removed.indices.contains(index) ? removed[index] : nil
            let new = added.indices.contains(index) ? added[index] : nil
            guard let old, let new, let (left, right) = ReviewSegment.edit(old.text, new.text) else {
                return ReviewPair(removed: old, added: new, removedSegments: nil, addedSegments: nil)
            }
            return ReviewPair(removed: old, added: new, removedSegments: left, addedSegments: right)
        }
    }
}

/// A run of text and whether it is the part that changed.
public struct ReviewSegment: Equatable, Sendable {
    public let text: String
    public let changed: Bool

    /// Word-level edits between two lines, or nil when they are not one edit:
    /// lines that share less than half their tokens read better as a removal
    /// and an addition.
    public static func edit(_ old: String, _ new: String) -> ([ReviewSegment], [ReviewSegment])? {
        guard let words = ReviewWords.edit(old, new) else { return nil }
        func side(_ dropped: ReviewWords.Kind) -> [ReviewSegment] {
            var segments: [ReviewSegment] = []
            for word in words where word.kind != dropped {
                let changed = word.kind != .same
                if let last = segments.last, last.changed == changed {
                    segments[segments.count - 1] = ReviewSegment(text: last.text + word.text, changed: changed)
                } else {
                    segments.append(ReviewSegment(text: word.text, changed: changed))
                }
            }
            return segments
        }
        return (side(.added), side(.removed))
    }

    /// Words, whitespace runs and single punctuation marks.
    public static func tokens(_ line: String) -> [String] {
        var tokens: [String] = []
        var word = ""
        var space = ""
        for character in line {
            if character.isLetter || character.isNumber || character == "_" {
                if !space.isEmpty { tokens.append(space); space = "" }
                word.append(character)
            } else if character.isWhitespace {
                if !word.isEmpty { tokens.append(word); word = "" }
                space.append(character)
            } else {
                if !word.isEmpty { tokens.append(word); word = "" }
                if !space.isEmpty { tokens.append(space); space = "" }
                tokens.append(String(character))
            }
        }
        if !word.isEmpty { tokens.append(word) }
        if !space.isEmpty { tokens.append(space) }
        return tokens
    }
}

/// One edit read in order: the words both sides share, the words removed
/// and the words added in their place, as a redline shows them.
public struct ReviewWords: Equatable, Sendable {
    public enum Kind: Equatable, Sendable { case same, removed, added }
    public let text: String
    public let kind: Kind

    /// Nil when the two texts are not one edit: they share less than half
    /// their tokens, or are too long to compare word by word.
    public static func edit(_ old: String, _ new: String) -> [ReviewWords]? {
        let a = ReviewSegment.tokens(old), b = ReviewSegment.tokens(new)
        // Bound the quadratic table; very long lines keep line-level color.
        guard a.count * b.count <= 160_000, let table = LongestCommon.table(a, b) else { return nil }
        var words: [ReviewWords] = []
        // Between shared words, what was removed reads before what replaced it.
        var removed = "", added = ""
        func flush() {
            if !removed.isEmpty { words.append(ReviewWords(text: removed, kind: .removed)) }
            if !added.isEmpty { words.append(ReviewWords(text: added, kind: .added)) }
            removed = ""; added = ""
        }
        var i = 0, j = 0, shared = 0
        while i < a.count || j < b.count {
            if i < a.count, j < b.count, a[i] == b[j] {
                if !a[i].allSatisfy(\.isWhitespace) { shared += 1 }
                flush()
                if let last = words.last, last.kind == .same {
                    words[words.count - 1] = ReviewWords(text: last.text + a[i], kind: .same)
                } else {
                    words.append(ReviewWords(text: a[i], kind: .same))
                }
                i += 1; j += 1
            } else if j < b.count, i == a.count || table[i][j + 1] >= table[i + 1][j] {
                added += b[j]; j += 1
            } else {
                removed += a[i]; i += 1
            }
        }
        flush()
        let meaningful = { (tokens: [String]) in tokens.filter { !$0.allSatisfy(\.isWhitespace) }.count }
        guard shared > 0, shared * 2 >= max(meaningful(a), meaningful(b)) else { return nil }
        return words
    }
}

/// Lines removed in one place and added in another place of the same file.
/// The destination reads as one collapsed row; expanding it pairs the old and
/// new lines with their word-level edits. The source points at the destination.
public struct ReviewMove: Equatable, Sendable {
    public enum End: Sendable { case source, destination }

    public let id: String
    public let end: End
    /// The other end's id: the source jumps to its destination.
    public let counterpart: String
    /// The block's own lines: removed at the source, added at the destination.
    public let lines: [ReviewLine]
    /// The old lines, in order, for the destination's comparison.
    public let original: [ReviewLine]
    /// First old line number and first new line number.
    public let from: Int
    public let to: Int
    /// Lines whose content changed beyond indentation.
    public let changedLines: Int

    public var pairs: [ReviewPair] { ReviewPair.align(original, lines) }

    /// Shorter runs match too easily: a closing brace or blank line is not a move.
    public static let minimumLines = 3

    /// Pair a pure removal with a pure addition elsewhere in the file when most
    /// of their trimmed lines agree in order.
    public static func detect(in blocks: [ReviewBlock], path: String) -> [ReviewBlock] {
        var blocks = blocks
        let changes: [(Int, ReviewChange)] = blocks.enumerated().compactMap { index, block in
            if case .change(let change) = block { return (index, change) }
            return nil
        }
        let removals = changes.filter { $0.1.added.isEmpty && significant($0.1.removed) >= minimumLines }
        var additions = changes.filter { $0.1.removed.isEmpty && significant($0.1.added) >= minimumLines }
        for (sourceIndex, source) in removals {
            let old = source.removed
            guard let match = additions.enumerated().max(by: { overlap(old, $0.element.1.added) < overlap(old, $1.element.1.added) }),
                  Double(overlap(old, match.element.1.added)) >= 0.6 * Double(max(old.count, match.element.1.added.count))
            else { continue }
            additions.remove(at: match.offset)
            let (destinationIndex, destination) = match.element
            let new = destination.added
            let changed = ReviewPair.align(old, new).filter {
                $0.removed?.text.trimmingCharacters(in: .whitespaces) != $0.added?.text.trimmingCharacters(in: .whitespaces)
            }.count
            let from = old.first?.old ?? 0, to = new.first?.new ?? 0
            blocks[sourceIndex] = .moved(ReviewMove(id: source.id, end: .source, counterpart: destination.id,
                                                    lines: old, original: old, from: from, to: to, changedLines: changed))
            blocks[destinationIndex] = .moved(ReviewMove(id: destination.id, end: .destination, counterpart: source.id,
                                                         lines: new, original: old, from: from, to: to, changedLines: changed))
        }
        return blocks
    }

    private static func significant(_ lines: [ReviewLine]) -> Int {
        lines.filter { !$0.text.trimmingCharacters(in: .whitespaces).isEmpty }.count
    }

    /// Trimmed lines the two runs share in order.
    private static func overlap(_ a: [ReviewLine], _ b: [ReviewLine]) -> Int {
        guard a.count * b.count <= 250_000 else { return 0 }
        let x = a.map { $0.text.trimmingCharacters(in: .whitespaces) }
        let y = b.map { $0.text.trimmingCharacters(in: .whitespaces) }
        return LongestCommon.table(x, y)?[0][0] ?? 0
    }
}

/// Longest common subsequence lengths: `table[i][j]` covers `a[i...]` and `b[j...]`.
public enum LongestCommon {
    public static func table<T: Equatable>(_ a: [T], _ b: [T]) -> [[Int]]? {
        guard !a.isEmpty, !b.isEmpty else { return nil }
        var table = Array(repeating: Array(repeating: 0, count: b.count + 1), count: a.count + 1)
        for i in stride(from: a.count - 1, through: 0, by: -1) {
            for j in stride(from: b.count - 1, through: 0, by: -1) {
                table[i][j] = a[i] == b[j] ? table[i + 1][j + 1] + 1 : max(table[i + 1][j], table[i][j + 1])
            }
        }
        return table
    }
}
