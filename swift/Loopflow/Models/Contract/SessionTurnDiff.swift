import Foundation

public struct SessionTurnDiff: Codable, Hashable, Sendable {
    public let beforeOID: String?
    public let afterOID: String?
    public let recordedAt: UnixSeconds
    public let files: UInt64
    public let added: UInt64
    public let removed: UInt64
    public let missedReason: String?
    public let turn: TranscriptItemKey?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case beforeOID = "before_oid", afterOID = "after_oid", recordedAt = "recorded_at"
        case files, added, removed, missedReason = "missed_reason", turn
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        beforeOID = try fields.decode(String?.self, forKey: .beforeOID)
        afterOID = try fields.decode(String?.self, forKey: .afterOID)
        recordedAt = try fields.decode(UnixSeconds.self, forKey: .recordedAt)
        files = try fields.decode(UInt64.self, forKey: .files)
        added = try fields.decode(UInt64.self, forKey: .added)
        removed = try fields.decode(UInt64.self, forKey: .removed)
        missedReason = try fields.decode(String?.self, forKey: .missedReason)
        turn = try fields.decode(TranscriptItemKey?.self, forKey: .turn)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(beforeOID, forKey: .beforeOID)
        try fields.encode(afterOID, forKey: .afterOID)
        try fields.encode(recordedAt, forKey: .recordedAt)
        try fields.encode(files, forKey: .files)
        try fields.encode(added, forKey: .added)
        try fields.encode(removed, forKey: .removed)
        try fields.encode(missedReason, forKey: .missedReason)
        try fields.encode(turn, forKey: .turn)
    }
}

public struct SessionTurnPatch: Codable, Hashable, Sendable {
    public let patch: String
    public let binary: Bool
    public let truncated: Bool

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case patch, binary, truncated
    }

    public init(patch: String, binary: Bool, truncated: Bool) {
        self.patch = patch
        self.binary = binary
        self.truncated = truncated
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        patch = try fields.decode(String.self, forKey: .patch)
        binary = try fields.decode(Bool.self, forKey: .binary)
        truncated = try fields.decode(Bool.self, forKey: .truncated)
    }
}

public struct SessionTurnFile: Codable, Hashable, Sendable {
    public let path: String
    public let oldPath: String?
    public let lines: ChangedLines?

    private enum CodingKeys: String, CodingKey, CaseIterable {
        case path, oldPath = "old_path", lines
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.contractFields(CodingKeys.self)
        path = try fields.decode(String.self, forKey: .path)
        oldPath = try fields.decode(String?.self, forKey: .oldPath)
        lines = try fields.decode(ChangedLines?.self, forKey: .lines)
    }

    public func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        try fields.encode(path, forKey: .path)
        try fields.encode(oldPath, forKey: .oldPath)
        try fields.encode(lines, forKey: .lines)
    }
}
