import Foundation

struct ChatDraft: Equatable, Sendable {
    var text = ""
    var attachments: [ChatAttachment] = []

    var isEmpty: Bool { text.isEmpty && attachments.isEmpty }
    var hasContent: Bool {
        !attachments.isEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var wire: String {
        guard !attachments.isEmpty else { return text }
        var sections = attachments.map(\.wire)
        if !text.isEmpty { sections.append(text) }
        return sections.joined(separator: "\n\n")
    }

    mutating func prepend(_ earlier: ChatDraft) {
        text = Self.join(earlier.text, text)
        attachments.insert(contentsOf: earlier.attachments, at: 0)
    }

    static func join(_ earlier: String, _ later: String) -> String {
        if earlier.isEmpty { return later }
        if later.isEmpty { return earlier }
        return earlier + "\n\n" + later
    }

    mutating func attachPaste(_ text: String) -> Bool {
        guard text.utf8.count > 32_768 else { return false }
        attachments.append(.paste(text))
        return true
    }
}

public enum ChatAttachment: Equatable, Sendable {
    case shell(command: String, output: String, exitCode: Int32, truncated: Bool)
    case quote(text: String, source: ChatItemKey)
    case paste(String)
    case image(name: String, path: String, byteCount: Int)

    var wire: String {
        switch self {
        case let .shell(command, output, code, truncated):
            return Self.fenced("$ " + command + "\n" + output
                + (output.isEmpty || output.hasSuffix("\n") ? "" : "\n")
                + (truncated ? "[Output truncated]\n" : "") + "[Exit code: \(code)]")
        case let .quote(text, _):
            let normalized = text.replacingOccurrences(of: "\r\n", with: "\n")
                .replacingOccurrences(of: "\r", with: "\n")
            return normalized.components(separatedBy: "\n").map { "> " + $0 }.joined(separator: "\n")
        case .paste(let text):
            return Self.fenced(text)
        case .image(_, let path, _):
            return path
        }
    }

    private static func fenced(_ text: String) -> String {
        var longest = 2
        var run = 0
        for byte in text.utf8 {
            run = byte == 96 ? run + 1 : 0
            longest = max(longest, run)
        }
        let fence = String(repeating: "`", count: longest + 1)
        return fence + "\n" + text + (text.hasSuffix("\n") ? "" : "\n") + fence
    }
}

/// The trigger describes an unfinished edit, not a stored reference.
public struct ChatCompletionTrigger: Equatable, Sendable {
    public enum Kind: Character, Sendable {
        case file = "@", work = "#", skill = "$"
    }

    public let kind: Kind
    public let query: String
    let range: NSRange

    init?(in text: String, caret: Int) {
        guard let cursor = Range(NSRange(location: caret, length: 0), in: text)?.lowerBound else { return nil }
        let start = text[..<cursor].lastIndex(where: Self.isBoundary)
            .map { text.index(after: $0) } ?? text.startIndex
        let prefix = text[start..<cursor]
        guard let first = prefix.first, let kind = Kind(rawValue: first) else { return nil }
        let end = text[cursor...].firstIndex(where: Self.isBoundary) ?? text.endIndex
        self.kind = kind
        query = String(prefix.dropFirst())
        range = NSRange(start..<end, in: text)
    }

    private static func isBoundary(_ character: Character) -> Bool {
        character.isWhitespace || "()[]{}".contains(character)
    }
}

public struct ChatCompletions: Equatable, Sendable {
    public static let limit = 8
    let candidates: [ChatCompletionCandidate]
    let note: String?

    public init(_ candidates: some Sequence<ChatCompletionCandidate>, note: String? = nil) {
        self.candidates = Array(candidates.prefix(Self.limit))
        self.note = note ?? (self.candidates.isEmpty ? "No matches" : nil)
    }
}

public struct ChatCompletionCandidate: Equatable, Sendable {
    public let token: String
    public let detail: String?

    public init(token: String, detail: String? = nil) {
        self.token = token
        self.detail = detail
    }
}
