import Foundation

public struct WorkProof: Codable, Equatable, Sendable {
    public let receipts: [ProofReceipt]
    public let availability: ProofAvailability
    public let truncated: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable { case receipts, availability, truncated }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        receipts = try fields.decode([ProofReceipt].self, forKey: .receipts)
        availability = try fields.decode(ProofAvailability.self, forKey: .availability)
        truncated = try fields.decode(Bool.self, forKey: .truncated)
    }
}

public struct ProofReceipt: Codable, Equatable, Sendable {
    public let command: String
    public let outcome: ProofOutcome
    public let durationMs: UInt64?
    public let at: ProviderTimestamp?
    public let sessionId: String
    public let staleAfterEdits: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case command, outcome, durationMs = "duration_ms", at
        case sessionId = "session_id", staleAfterEdits = "stale_after_edits"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        command = try fields.decode(String.self, forKey: .command)
        outcome = try fields.decode(ProofOutcome.self, forKey: .outcome)
        durationMs = try fields.decode(UInt64?.self, forKey: .durationMs)
        at = try fields.decode(ProviderTimestamp?.self, forKey: .at)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        staleAfterEdits = try fields.decode(Bool.self, forKey: .staleAfterEdits)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(command, forKey: .command)
        try fields.encode(outcome, forKey: .outcome)
        try fields.encode(durationMs, forKey: .durationMs)
        try fields.encode(at, forKey: .at)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(staleAfterEdits, forKey: .staleAfterEdits)
    }
}

public enum ProofOutcome: String, Codable, Sendable { case passed, failed, running, unknown }

public enum ProofAvailability: Codable, Equatable, Sendable {
    case available
    case unavailable(reason: String)

    private enum CodingKeys: String, CodingKey { case kind, reason }
    private enum Kind: String, Codable { case available, unavailable }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(Kind.self, forKey: .kind) {
        case .available:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
            self = .available
        case .unavailable:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .reason])
            self = .unavailable(reason: try fields.decode(String.self, forKey: .reason))
        }
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .available:
            try fields.encode(Kind.available, forKey: .kind)
        case .unavailable(let reason):
            try fields.encode(Kind.unavailable, forKey: .kind)
            try fields.encode(reason, forKey: .reason)
        }
    }
}
