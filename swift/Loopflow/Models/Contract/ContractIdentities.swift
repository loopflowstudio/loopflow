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
