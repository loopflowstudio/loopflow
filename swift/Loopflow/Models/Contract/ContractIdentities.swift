/// Provider-issued opaque conversation identity; encoded as the provider's string.
public struct AgentSessionId: RawRepresentable, Codable, Sendable, Hashable {
    public let rawValue: String

    public init(rawValue: String) { self.rawValue = rawValue }
}

/// Nominal wire identity; format validation lives at the server boundary so short-literal test fixtures stay valid.
public struct WorkId: Codable, Hashable, Sendable {
    public let rawValue: String

    public init(_ value: String) {
        if let prefix = ["repo_", "task_", "proj_"].first(where: { value.lowercased().hasPrefix($0) }) {
            rawValue = StructuredIdentity.prefixed(value, prefix)
        } else {
            rawValue = StructuredIdentity.uuid(value)
        }
    }

    public var isRepository: Bool { rawValue.hasPrefix("repo_") }

    public init(from decoder: any Decoder) throws {
        self.init(try decoder.singleValueContainer().decode(String.self))
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(rawValue)
    }
}

// Match Rust's case-only domains. Paths and native provider identities never use this.
public enum StructuredIdentity {
    private static let hyphenated = "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}"
    private static var uuidPattern: String { "^(?:[0-9a-f]{32}|\(hyphenated)|\\{\(hyphenated)\\}|urn:uuid:\(hyphenated))$" }

    public static func uuid(_ value: String) -> String {
        let lower = value.lowercased()
        return lower.range(of: uuidPattern, options: .regularExpression) == nil ? value : lower
    }

    public static func prefixed(_ value: String, _ prefix: String) -> String {
        let lower = value.lowercased()
        guard lower.hasPrefix(prefix),
              String(lower.dropFirst(prefix.count)).range(of: uuidPattern, options: .regularExpression) != nil else { return value }
        return lower
    }

    public static func session(_ value: String) -> String {
        let lower = value.lowercased()
        return lower.range(of: "^(?:session_)?[0-9a-f]{32}$", options: .regularExpression) == nil ? value : lower
    }
}

/// A Machine for display. A missing id is an unknown Machine.
public struct MachineRef: Codable, Sendable, Hashable {
    public let id: String?
    public let label: String?

    public init(id: String?, label: String?) {
        self.id = id
        self.label = label
    }
}

// Like Rust's wire IDs, normalize structured UUIDs without rewriting opaque IDs.

public struct WorkspaceId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "ws_") }
}

public struct PullRequestId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "pr_") }
}

public struct LandingId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "landing_") }
}

public struct RunId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "run_") }
}

public struct RunStepId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "step_") }
}

public struct StopId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "stop_") }
}

public struct SteerOriginId: RawRepresentable, Codable, Hashable, Sendable {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = StructuredIdentity.prefixed(rawValue, "origin_") }
}
