import Foundation

/// `lf open --link --json`: a readable Work link resolved by Rust's shared owners.
public struct WorkLink: Codable, Equatable, Sendable {
    public enum Relation: String, Codable, Equatable, Sendable {
        case currentConversation = "current_conversation"
        case otherConversation = "other_conversation"
        case unknown
    }

    public enum Host: String, Codable, Equatable, Sendable {
        case auto, desktop, cmux, herdr, rex, terminal
    }

    public struct Target: Codable, Equatable, Sendable {
        public let kind: WorkWorkspaceKey.Kind
        public let repositoryPath: String
        public let repositoryId: String?
        public let task: String?
        public let taskId: String?
        public let wave: String?
        public let session: String?
        public let executionMachine: String?

        enum CodingKeys: String, CodingKey {
            case kind, task, wave, session
            case repositoryPath = "repo_path", repositoryId = "repo_id"
            case taskId = "task_id", executionMachine = "execution_machine"
        }
    }

    public struct Route: Codable, Equatable, Sendable {
        public let host: Host?
        public let reason: String

        enum CodingKeys: String, CodingKey { case host, reason }

        public init(host: Host?, reason: String) {
            self.host = host
            self.reason = reason
        }

        public init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            host = try values.decode(Host?.self, forKey: .host)
            reason = try values.decode(String.self, forKey: .reason)
        }

        public func encode(to encoder: Encoder) throws {
            var values = encoder.container(keyedBy: CodingKeys.self)
            try values.encode(host, forKey: .host)
            try values.encode(reason, forKey: .reason)
        }
    }

    public let label: String
    public let url: String
    public let markdown: String
    public let fallbackArgv: [String]
    public let target: Target
    public let conversation: Relation
    public let conversationReason: String?
    public let route: Route

    enum CodingKeys: String, CodingKey {
        case label, url, markdown, target, conversation, route
        case fallbackArgv = "fallback_argv", conversationReason = "conversation_reason"
    }
}
