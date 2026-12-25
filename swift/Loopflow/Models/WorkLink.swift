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
        public let path: String?
        public let line: UInt32?

        enum CodingKeys: String, CodingKey {
            case kind, task, wave, session, path, line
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

extension WorkLink.Target {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        kind = try values.decode(WorkWorkspaceKey.Kind.self, forKey: .kind)
        repositoryPath = try values.decode(String.self, forKey: .repositoryPath)
        repositoryId = try values.decodeIfPresent(String.self, forKey: .repositoryId)
        task = try values.decodeIfPresent(String.self, forKey: .task)
        taskId = try values.decodeIfPresent(String.self, forKey: .taskId)
        wave = try values.decodeIfPresent(String.self, forKey: .wave)
        session = try values.decodeIfPresent(String.self, forKey: .session)
        executionMachine = try values.decodeIfPresent(String.self, forKey: .executionMachine)
        path = try values.decode(String?.self, forKey: .path)
        line = try values.decode(UInt32?.self, forKey: .line)
    }

    public func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        try values.encode(kind, forKey: .kind)
        try values.encode(repositoryPath, forKey: .repositoryPath)
        try values.encodeIfPresent(repositoryId, forKey: .repositoryId)
        try values.encodeIfPresent(task, forKey: .task)
        try values.encodeIfPresent(taskId, forKey: .taskId)
        try values.encodeIfPresent(wave, forKey: .wave)
        try values.encodeIfPresent(session, forKey: .session)
        try values.encodeIfPresent(executionMachine, forKey: .executionMachine)
        try values.encode(path, forKey: .path)
        try values.encode(line, forKey: .line)
    }
}
