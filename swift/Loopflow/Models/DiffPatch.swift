import Foundation

/// Files and hunks parsed from the patch returned by `lf work diff`.
public struct ReviewDiff: Equatable, Sendable {
    public var files: [ReviewFile]

    public init(files: [ReviewFile]) { self.files = files }

    public static func parse(_ patch: String) -> ReviewDiff {
        var files: [ReviewFile] = []
        var current: FileBuilder?
        var old = 0, new = 0
        // Git delimits rows with LF. Swift treats CRLF as one character.
        for raw in patch.split(whereSeparator: { $0 == "\n" || $0 == "\r\n" }) {
            let line = String(raw)
            if line.hasPrefix("diff --git ") {
                if let current { files.append(current.build()) }
                current = FileBuilder(header: line)
                continue
            }
            guard let file = current else { continue }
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

    private final class FileBuilder {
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
                guard !removed.isEmpty || !added.isEmpty else { return }
                blocks.append(.change(ReviewChange(removed: removed, added: added)))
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
            return ReviewFile(path: path, oldPath: oldPath, status: binary ? .binary : status, blocks: blocks)
        }
    }
}

public struct ReviewFile: Equatable, Sendable, Identifiable {
    public enum Status: String, Sendable { case modified, added, deleted, renamed, binary }

    public let path: String
    public let oldPath: String?
    public let status: Status
    public let blocks: [ReviewBlock]
    public var id: String { path }

    public init(path: String, oldPath: String?, status: Status, blocks: [ReviewBlock]) {
        self.path = path
        self.oldPath = oldPath
        self.status = status
        self.blocks = blocks
    }

    /// Every line the patch shows for this file, context included.
    public var lines: [ReviewLine] { blocks.flatMap(\.lines) }
}

public enum ReviewBlock: Equatable, Sendable {
    case hunk(String)
    case context(ReviewLine)
    case change(ReviewChange)

    var lines: [ReviewLine] {
        switch self {
        case .context(let line): [line]
        case .change(let change): change.removed + change.added
        case .hunk: []
        }
    }
}

public struct ReviewLine: Equatable, Sendable {
    public enum Kind: Sendable { case context, added, removed }
    public let kind: Kind
    public let text: String
    public let old: Int?
    public let new: Int?
    fileprivate(set) var segments: [ReviewSegment]?

    public init(kind: Kind, text: String, old: Int?, new: Int?) {
        self.kind = kind
        self.text = text
        self.old = old
        self.new = new
    }
}

/// One run of removed lines followed by the lines that replaced them.
public struct ReviewChange: Equatable, Sendable {
    public let removed: [ReviewLine]
    public let added: [ReviewLine]

    public init(removed: [ReviewLine], added: [ReviewLine]) {
        var removed = removed
        var added = added
        // Compare only paired lines, once at parse time. The patch still reads removals first.
        for index in 0..<min(removed.count, added.count) {
            if let (old, new) = ReviewSegment.edit(removed[index].text, added[index].text) {
                removed[index].segments = old
                added[index].segments = new
            }
        }
        self.removed = removed
        self.added = added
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
