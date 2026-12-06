import Foundation

/// The saved Task thread, including pending deliveries and refresh failures.
/// Optional fields must be present as `null`.
public struct TaskComments: Decodable, Sendable, Hashable {
    public let identifier: String
    public let comments: [TaskComment]
    public let conflicts: [String: String]
    public let pendingSync: [String]
    public let refreshError: String?

    enum CodingKeys: String, CodingKey {
        case identifier, comments, conflicts
        case pendingSync = "pending_sync"
        case refreshError = "refresh_error"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        identifier = try container.decode(String.self, forKey: .identifier)
        comments = try container.decode([TaskComment].self, forKey: .comments)
        conflicts = try container.decode([String: String].self, forKey: .conflicts)
        pendingSync = try container.decode([String].self, forKey: .pendingSync)
        refreshError = try container.decode(String?.self, forKey: .refreshError)
    }
}

public struct TaskComment: Decodable, Sendable, Hashable, Identifiable {
    public let id: String
    public let body: String
    public let author: TaskCommentAuthor
    public let createdAt: String?

    enum CodingKeys: String, CodingKey {
        case id, body, author
        case createdAt = "created_at"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        id = try container.decode(String.self, forKey: .id)
        body = try container.decode(String.self, forKey: .body)
        author = try container.decode(TaskCommentAuthor.self, forKey: .author)
        createdAt = try container.decode(String?.self, forKey: .createdAt)
    }
}

/// A person has a provider user; an integration has none. An agent's
/// direction is its Session's, written for its requester.
public enum TaskCommentAuthor: Codable, Sendable, Hashable {
    case person(name: String?)
    case integration
    case session(id: String, requester: String?)

    private enum CodingKeys: String, CodingKey {
        case kind, name, requester
        case sessionId = "session_id"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        switch try container.decode(String.self, forKey: .kind) {
        case "person": self = .person(name: try container.decode(String?.self, forKey: .name))
        case "integration": self = .integration
        case "session":
            self = .session(
                id: try container.decode(String.self, forKey: .sessionId),
                requester: try container.decode(String?.self, forKey: .requester)
            )
        case let kind:
            throw DecodingError.dataCorruptedError(
                forKey: .kind, in: container, debugDescription: "unknown comment author '\(kind)'"
            )
        }
    }

    static func decodeContract(from decoder: Decoder) throws -> Self {
        let author = try Self(from: decoder)
        switch author {
        case .person:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .name])
        case .integration:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind])
        case .session:
            try decoder.rejectUnknownContractFields(except: [CodingKeys.kind, .sessionId, .requester])
        }
        return author
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .person(let name):
            try container.encode("person", forKey: .kind)
            try container.encode(name, forKey: .name)
        case .integration:
            try container.encode("integration", forKey: .kind)
        case .session(let id, let requester):
            try container.encode("session", forKey: .kind)
            try container.encode(id, forKey: .sessionId)
            try container.encode(requester, forKey: .requester)
        }
    }
}
