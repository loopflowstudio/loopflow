import Foundation

/// The child Work a turn fork filed and the `loopflow://` address that opens it. Mirrors Rust `TurnFork`.
public struct TurnFork: Codable, Sendable, Hashable {
    public let work: String
    public let identifier: String
    public let url: String
}
