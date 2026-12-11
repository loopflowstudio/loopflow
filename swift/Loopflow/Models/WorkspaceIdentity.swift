import Foundation

public struct WorkspaceIdentity: Codable, Hashable, Sendable {
    enum CodingKeys: String, CodingKey {
        case machineId = "machine_id"
        case worktree
    }
    public let machineId: String
    public let worktree: String

    public init(machineId: String, worktree: String) {
        self.machineId = StructuredIdentity.prefixed(machineId, "home_")
        self.worktree = worktree
    }
}

/// Presentation identity. Execution locations belong to pane contents.
public struct WorkWorkspaceKey: Codable, Hashable, Sendable {
    public enum Kind: String, Codable, Sendable { case repository, wave, task }
    /// Durable repository plan ID; filesystem locators belong to opening/execution state.
    public let repository: String
    public let kind: Kind
    public let id: String

    public init(repository: String, kind: Kind, id: String) {
        self.repository = StructuredIdentity.prefixed(repository, "repo_")
        self.kind = kind
        self.id = switch kind {
        case .repository: StructuredIdentity.prefixed(id, "repo_")
        case .wave: StructuredIdentity.uuid(id)
        case .task: WorkId(id).rawValue
        }
    }

    public var reference: WorkReference? {
        switch kind {
        case .repository: nil
        case .wave: .wave(id: id)
        case .task: .task(id: id)
        }
    }
    /// The `lf desktop` selector naming this Work.
    public var selector: String { kind == .repository ? "repository" : kind.rawValue + ":" + id }
}

extension WorkspaceIdentity {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(machineId: try values.decode(String.self, forKey: .machineId),
                  worktree: try values.decode(String.self, forKey: .worktree))
    }
}

extension WorkWorkspaceKey {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(repository: try values.decode(String.self, forKey: .repository),
                  kind: try values.decode(Kind.self, forKey: .kind),
                  id: try values.decode(String.self, forKey: .id))
    }
}
