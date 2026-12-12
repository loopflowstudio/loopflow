import Foundation

/// The files in a unified Git patch, in display order.
public struct ReviewDiff: Equatable, Sendable {
    public var files: [ReviewFile]

    public init(files: [ReviewFile]) { self.files = files }

    public func file(_ path: String) -> ReviewFile? { files.first { $0.path == path } }

    // MARK: Parsing

    public static func parse(_ patch: String) -> ReviewDiff {
        var files: [ReviewFile] = []
        var current: FileBuilder?
        for raw in patch.split(separator: "\n", omittingEmptySubsequences: false) {
            let line = String(raw.hasSuffix("\r") ? raw.dropLast() : raw)
            if line.hasPrefix("diff --git ") {
                if let current { files.append(current.build()) }
                current = FileBuilder(header: line)
            } else {
                current?.append(line)
            }
        }
        if let current { files.append(current.build()) }
        return ReviewDiff(files: files)
    }

    /// Drops the `a/` or `b/` prefix and the tab Git writes after a name with a space.
    private static func strip(_ path: Substring) -> String {
        let path = gitPath(path.hasSuffix("\t") ? path.dropLast() : path)
        if path.hasPrefix("a/") || path.hasPrefix("b/") { return String(path.dropFirst(2)) }
        return path
    }

    /// Git quotes paths with control characters or octal-escaped UTF-8 bytes.
    private static func gitPath(_ path: Substring) -> String {
        guard path.first == "\"", path.last == "\"" else { return String(path) }
        let bytes = Array(path.dropFirst().dropLast().utf8)
        var decoded: [UInt8] = []
        var i = 0
        while i < bytes.count {
            let byte = bytes[i]
            i += 1
            if byte != 92 { decoded.append(byte); continue }
            guard i < bytes.count else { return String(path) }
            let escaped = bytes[i]
            i += 1
            switch escaped {
            case 48...51:
                guard i + 1 < bytes.count, (48...55).contains(bytes[i]), (48...55).contains(bytes[i + 1])
                else { return String(path) }
                decoded.append((escaped - 48) * 64 + (bytes[i] - 48) * 8 + (bytes[i + 1] - 48))
                i += 2
            case 97: decoded.append(7)
            case 98: decoded.append(8)
            case 116: decoded.append(9)
            case 110: decoded.append(10)
            case 118: decoded.append(11)
            case 102: decoded.append(12)
            case 114: decoded.append(13)
            case 34, 92: decoded.append(escaped)
            default: return String(path)
            }
        }
        return String(decoding: decoded, as: UTF8.self)
    }

    private final class FileBuilder {
        var path: String
        var oldPath: String?
        var status = ReviewFile.Status.modified
        var binary = false
        var rows: [ReviewRow] = []
        var removed: [ReviewLine] = []
        var added: [ReviewLine] = []
        var old = 0
        var new = 0

        init(header: String) {
            // `diff --git a/x b/x`; `+++`/`rename to` refine it.
            let paths = header.dropFirst("diff --git ".count)
            if let split = paths.range(of: " b/") {
                path = String(paths[split.upperBound...])
            } else {
                path = String(paths)
            }
        }

        func append(_ line: String) {
            if line.hasPrefix("@@") {
                flushChange()
                let parts = line.split(separator: " ")
                func start(_ sign: Character) -> Int {
                    guard let part = parts.dropFirst().first(where: { $0.first == sign }) else { return 0 }
                    return Int(part.dropFirst().prefix(while: { $0 != "," })) ?? 0
                }
                old = start("-")
                new = start("+")
                rows.append(.hunk(line))
            } else if rows.isEmpty {
                readHeader(line)
            } else {
                switch line.first {
                case "-":
                    if !added.isEmpty { flushChange() }
                    removed.append(ReviewLine(kind: .removed, text: String(line.dropFirst()), old: old, new: nil))
                    old += 1
                case "+":
                    added.append(ReviewLine(kind: .added, text: String(line.dropFirst()), old: nil, new: new))
                    new += 1
                case " ":
                    flushChange()
                    rows.append(.line(ReviewLine(kind: .context, text: String(line.dropFirst()), old: old, new: new)))
                    old += 1
                    new += 1
                default: break
                }
            }
        }

        private func readHeader(_ line: String) {
            if line.hasPrefix("new file mode") { status = .added }
            else if line.hasPrefix("deleted file mode") { status = .deleted }
            else if line.hasPrefix("rename from ") {
                oldPath = gitPath(line.dropFirst("rename from ".count))
                status = .renamed
            } else if line.hasPrefix("rename to ") {
                path = gitPath(line.dropFirst("rename to ".count))
            } else if line.hasPrefix("Binary files ") || line.hasPrefix("GIT binary patch") {
                binary = true
            } else if line.hasPrefix("--- "), line != "--- /dev/null", oldPath == nil {
                oldPath = strip(line.dropFirst(4))
            } else if line.hasPrefix("+++ ") {
                path = line == "+++ /dev/null" ? oldPath ?? path : strip(line.dropFirst(4))
            }
        }

        private func flushChange() {
            for index in 0..<min(removed.count, added.count) {
                if let (before, after) = ReviewSegment.edit(removed[index].text, added[index].text) {
                    removed[index].segments = before
                    added[index].segments = after
                }
            }
            rows.append(contentsOf: removed.map(ReviewRow.line))
            rows.append(contentsOf: added.map(ReviewRow.line))
            removed.removeAll(keepingCapacity: true)
            added.removeAll(keepingCapacity: true)
        }

        func build() -> ReviewFile {
            flushChange()
            return ReviewFile(path: path, oldPath: oldPath == path ? nil : oldPath,
                              status: binary ? .binary : status, rows: rows)
        }
    }
}

public struct ReviewFile: Equatable, Sendable, Identifiable {
    public enum Status: String, Sendable { case modified, added, deleted, renamed, binary }

    public let path: String
    public let oldPath: String?
    public let status: Status
    public let rows: [ReviewRow]
    public var id: String { path }

    public var lines: [ReviewLine] {
        rows.compactMap { if case .line(let line) = $0 { line } else { nil } }
    }
}

public enum ReviewRow: Equatable, Sendable, Identifiable {
    case hunk(String)
    case line(ReviewLine)

    public var id: String {
        switch self {
        case .hunk(let header): header
        case .line(let line): line.kind == .removed ? "o\(line.old ?? 0)" : "n\(line.new ?? 0)"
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

    var displayPrefix: String? {
        let limit = 1_000
        guard text.utf16.count > limit else { return nil }
        let cutoff = text.utf16.index(text.utf16.startIndex, offsetBy: limit)
        let end = text.rangeOfComposedCharacterSequence(at: cutoff).lowerBound
        return String(text[..<end])
    }
}

/// A run of text and whether it is the part that changed.
struct ReviewSegment: Equatable, Sendable {
    var text: String
    let changed: Bool

    /// Word-level edits between two lines, or nil when they are not one edit:
    /// lines that share less than half their tokens read better as a removal
    /// and an addition.
    static func edit(_ old: String, _ new: String) -> ([ReviewSegment], [ReviewSegment])? {
        let a = tokens(old), b = tokens(new)
        // Bound the quadratic table. Long lines still get line-level color.
        guard !a.isEmpty, !b.isEmpty, a.count * b.count <= 160_000 else { return nil }
        let lengths = commonLengths(a, b)
        var before: [ReviewSegment] = [], after: [ReviewSegment] = []
        var i = 0, j = 0, shared = 0

        func append(_ token: String, changed: Bool, to segments: inout [ReviewSegment]) {
            if segments.last?.changed == changed {
                segments[segments.count - 1].text += token
            } else {
                segments.append(ReviewSegment(text: token, changed: changed))
            }
        }

        while i < a.count || j < b.count {
            if i < a.count, j < b.count, a[i] == b[j] {
                if !a[i].allSatisfy(\.isWhitespace) { shared += 1 }
                append(a[i], changed: false, to: &before)
                append(b[j], changed: false, to: &after)
                i += 1
                j += 1
            } else if j < b.count, i == a.count || lengths[i][j + 1] >= lengths[i + 1][j] {
                append(b[j], changed: true, to: &after)
                j += 1
            } else {
                append(a[i], changed: true, to: &before)
                i += 1
            }
        }
        let meaningful = { (tokens: [String]) in tokens.filter { !$0.allSatisfy(\.isWhitespace) }.count }
        guard shared > 0, shared * 2 >= max(meaningful(a), meaningful(b)) else { return nil }
        return (before, after)
    }

    /// Words, whitespace runs and single punctuation marks.
    private static func tokens(_ line: String) -> [String] {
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

    /// Longest common subsequence lengths for each pair of suffixes.
    private static func commonLengths(_ a: [String], _ b: [String]) -> [[Int]] {
        var table = Array(repeating: Array(repeating: 0, count: b.count + 1), count: a.count + 1)
        for i in stride(from: a.count - 1, through: 0, by: -1) {
            for j in stride(from: b.count - 1, through: 0, by: -1) {
                table[i][j] = a[i] == b[j] ? table[i + 1][j + 1] + 1 : max(table[i + 1][j], table[i][j + 1])
            }
        }
        return table
    }
}
