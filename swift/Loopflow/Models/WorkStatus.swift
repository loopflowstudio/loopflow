import Foundation

public enum WorkStatus: Codable, Sendable, Hashable {
    case ready
    case done
    case abandoned

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let value = try container.decode(String.self)
        switch value {
        case "ready": self = .ready
        case "done": self = .done
        case "abandoned": self = .abandoned
        default:
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "unknown Work status \(value)"
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        switch self {
        case .ready:
            var container = encoder.singleValueContainer()
            try container.encode("ready")
        case .done:
            var container = encoder.singleValueContainer()
            try container.encode("done")
        case .abandoned:
            var container = encoder.singleValueContainer()
            try container.encode("abandoned")
        }
    }

    public var label: String {
        switch self {
        case .ready: "ready"
        case .done: "done"
        case .abandoned: "abandoned"
        }
    }
}

/// A Task's state, derived in Rust from its checkout, stage and a running
/// Graph. The auto setting and a Session's available/busy are separate axes.
public enum TaskState: String, Codable, Sendable, Hashable {
    /// No checkout yet.
    case unstarted
    /// A checkout, no Graph running, not at a stage.
    case idle
    /// At an interactive stage, in its Task Session.
    case active
    /// A Graph runs for it.
    case moving
    case done
    case abandoned

    public var label: String { rawValue.replacingOccurrences(of: "_", with: " ") }
    public var isTerminal: Bool { self == .done || self == .abandoned }
    public var isWorking: Bool { self == .idle || self == .active || self == .moving }
}

public struct WorkReference: Codable, Sendable, Hashable {
    public enum Kind: String, Codable, Sendable, Hashable {
        case repository
        case wave
        case project
        case task
    }

    public let kind: Kind
    public let id: String

    public init(kind: Kind, id: String) {
        self.kind = kind
        self.id = switch kind {
        case .repository: StructuredIdentity.prefixed(id, "repo_")
        case .wave: StructuredIdentity.uuid(id)
        case .project: StructuredIdentity.prefixed(id, "proj_")
        case .task: WorkId(id).rawValue
        }
    }

    public static func wave(id: String) -> WorkReference {
        WorkReference(kind: .wave, id: id)
    }

    public static func project(id: String) -> WorkReference {
        WorkReference(kind: .project, id: id)
    }

    public static func task(id: String) -> WorkReference {
        WorkReference(kind: .task, id: id)
    }
}

extension WorkReference {
    public init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        self.init(kind: try values.decode(Kind.self, forKey: .kind), id: try values.decode(String.self, forKey: .id))
    }
}
