import Foundation

/// The install that reads and drafts, independent of its server connection.
public struct ContinuitySeat: Codable, Equatable, Sendable {
    public let id: String
    public let device: String

    private enum CodingKeys: String, CodingKey, CaseIterable { case id, device }

    public init(id: String, device: String) {
        self.id = id
        self.device = device
    }

    @MainActor public static func installation(device: String) -> Self {
        let key = "session-continuity-seat-\(device)"
        let defaults = UserDefaults.standard
        let id = defaults.string(forKey: key) ?? UUID().uuidString
        defaults.set(id, forKey: key)
        return Self(id: id, device: device)
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        device = try fields.decode(String.self, forKey: .device)
    }
}

/// Broadcast metadata, never the text of the draft.
public struct SessionDraft: Codable, Equatable, Sendable {
    public let id: String
    public let holder: ContinuitySeat
    public let charCount: UInt32
    /// Unix milliseconds.
    public let updatedAt: UnixMillis
    public let revision: String

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case id, holder, charCount = "char_count", updatedAt = "updated_at", revision
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        holder = try fields.decode(ContinuitySeat.self, forKey: .holder)
        charCount = try fields.decode(UInt32.self, forKey: .charCount)
        updatedAt = try fields.decode(UnixMillis.self, forKey: .updatedAt)
        revision = try fields.decode(String.self, forKey: .revision)
    }
}

public struct SessionReadingHandoff: Codable, Equatable, Sendable {
    public let from: ContinuitySeat
    public let lastReadKey: TranscriptItemKey
    /// Unix milliseconds.
    public let handedOffAt: UnixMillis

    public var recordedAt: Date { handedOffAt.date }

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case from, lastReadKey = "last_read_key", handedOffAt = "handed_off_at"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        from = try fields.decode(ContinuitySeat.self, forKey: .from)
        lastReadKey = try fields.decode(TranscriptItemKey.self, forKey: .lastReadKey)
        handedOffAt = try fields.decode(UnixMillis.self, forKey: .handedOffAt)
    }
}

public struct SessionContinuity: Codable, Equatable, Sendable {
    public let sessionId: String
    public let machineId: String?
    public let draft: SessionDraft?
    public let handoff: SessionReadingHandoff?
    public let claimedDraftRevision: String?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case sessionId = "session_id", machineId = "machine_id", draft, handoff, claimedDraftRevision = "claimed_draft_revision"
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        sessionId = try fields.decode(String.self, forKey: .sessionId)
        machineId = try fields.decode(String?.self, forKey: .machineId)
        draft = try fields.decode(SessionDraft?.self, forKey: .draft)
        handoff = try fields.decode(SessionReadingHandoff?.self, forKey: .handoff)
        claimedDraftRevision = try fields.decode(String?.self, forKey: .claimedDraftRevision)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(sessionId, forKey: .sessionId)
        try fields.encode(machineId, forKey: .machineId)
        try fields.encode(draft, forKey: .draft)
        try fields.encode(handoff, forKey: .handoff)
        try fields.encode(claimedDraftRevision, forKey: .claimedDraftRevision)
    }
}

public struct SessionDraftClaim: Codable, Equatable, Sendable {
    public let text: String
    public let continuity: SessionContinuity

    private enum CodingKeys: String, CodingKey, CaseIterable { case text, continuity }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        text = try fields.decode(String.self, forKey: .text)
        continuity = try fields.decode(SessionContinuity.self, forKey: .continuity)
    }
}
