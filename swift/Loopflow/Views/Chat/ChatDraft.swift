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

    /// Pass raw pastes and small edits back to the native text editor for insertion.
    mutating func attachPaste(_ text: String, raw: Bool) -> Bool {
        guard !raw, text.utf8.count > 32_768 else { return false }
        attachments.append(.paste(text))
        return true
    }

    mutating func accept(_ candidate: ChatCompletionCandidate, for trigger: ChatCompletionTrigger) -> NSRange? {
        guard ChatCompletionTrigger(in: text, caret: trigger.caret) == trigger,
              let range = Range(trigger.range, in: text) else { return nil }
        let suffix = range.upperBound == text.endIndex ? " " : ""
        let replacement = candidate.token + suffix
        text.replaceSubrange(range, with: replacement)
        return NSRange(location: trigger.range.location + replacement.utf16.count, length: 0)
    }
}

public enum ChatAttachment: Equatable, Sendable {
    case shell(command: String, output: String, exitCode: Int32, truncated: Bool)
    case quote(text: String, source: ChatItemKey)
    case paste(String)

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
    let caret: Int
    let range: NSRange

    init?(in text: String, caret: Int) {
        guard let cursor = Range(NSRange(location: caret, length: 0), in: text)?.lowerBound else { return nil }
        let start = text[..<cursor].lastIndex(where: Self.isBoundary)
            .map { text.index(after: $0) } ?? text.startIndex
        let prefix = text[start..<cursor]
        guard let first = prefix.first, let kind = Kind(rawValue: first) else { return nil }
        let end = text[cursor...].firstIndex(where: Self.isBoundary) ?? text.endIndex
        self.kind = kind
        self.caret = caret
        query = String(prefix.dropFirst())
        range = NSRange(start..<end, in: text)
    }

    private static func isBoundary(_ character: Character) -> Bool {
        character.isWhitespace || "()[]{}".contains(character)
    }
}

public struct ChatCompletions: Equatable, Sendable {
    let candidates: [ChatCompletionCandidate]
    let note: String?

    public init(_ candidates: [ChatCompletionCandidate], note: String? = nil) {
        self.candidates = candidates
        self.note = note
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
