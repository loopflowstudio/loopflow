import CryptoKit
import Foundation

public struct SessionLiveTail: Codable, Equatable, Sendable {
    public let sessionId: String
    public let lines: [String]?
    public let transcriptAnchor: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessionId = "session_id", lines, transcriptAnchor = "transcript_anchor"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        lines = try fields.decode([String]?.self, forKey: .lines)
        transcriptAnchor = try fields.decode(String?.self, forKey: .transcriptAnchor)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(lines, forKey: .lines)
        try fields.encode(transcriptAnchor, forKey: .transcriptAnchor)
    }
}

extension SessionTranscriptPage {
    /// The same bounded wire turn the Machine used to start its screen diff.
    /// Use the raw tail page so expanding or paging in Chat cannot change it.
    public var liveTailAnchor: String? {
        guard session.interactive, !session.isEnded, let turn = conversation?.readTurns.last,
              turn.state == .running else { return nil }
        return turn.liveTailAnchor
    }
}

extension TranscriptTurn {
    var liveTailAnchor: String? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let bytes = try? encoder.encode(self) else { return nil }
        return SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
    }
}
