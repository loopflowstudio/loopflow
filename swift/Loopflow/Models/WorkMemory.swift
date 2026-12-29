import Foundation

/// One note. Its text is its body; the first line reads as its heading.
public struct WorkMemoryEntry: Decodable, Equatable, Identifiable, Sendable {
    public let id: String
    public let owner: WorkId
    /// The owner’s Work address.
    public let ownerName: String
    public let body: String
    public let source: String
    public let createdAt: Int64
    public let updatedAt: Int64
    public let retiredAt: Int64?

    private enum CodingKeys: String, CodingKey {
        case id, owner, body, source
        case ownerName = "owner_name"
        case createdAt = "created_at", updatedAt = "updated_at", retiredAt = "retired_at"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        id = try fields.decode(String.self, forKey: .id)
        owner = try fields.decode(WorkId.self, forKey: .owner)
        ownerName = try fields.decode(String.self, forKey: .ownerName)
        body = try fields.decode(String.self, forKey: .body)
        source = try fields.decode(String.self, forKey: .source)
        createdAt = try fields.decode(Int64.self, forKey: .createdAt)
        updatedAt = try fields.decode(Int64.self, forKey: .updatedAt)
        retiredAt = try fields.decode(Int64?.self, forKey: .retiredAt)
    }
}

public struct WorkMemoryReading: Decodable, Equatable, Sendable {
    /// The selected Work, or nil when listing across the repository.
    public let selected: WorkId?
    public let entries: [WorkMemoryEntry]
    public let hub: HubCarrier?
    public let planError: String?

    private enum CodingKeys: String, CodingKey {
        case selected, entries, hub
        case planError = "plan_error"
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        selected = try fields.decode(WorkId?.self, forKey: .selected)
        entries = try fields.decode([WorkMemoryEntry].self, forKey: .entries)
        hub = try fields.decode(HubCarrier?.self, forKey: .hub)
        planError = try fields.decode(String?.self, forKey: .planError)
    }

    /// Whether the note belongs to the selected Work rather than an ancestor.
    public func isLocal(_ entry: WorkMemoryEntry) -> Bool { entry.owner == selected }
}
