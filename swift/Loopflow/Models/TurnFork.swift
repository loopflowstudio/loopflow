import Foundation

/// The child Work a turn fork filed and where its checkout now holds the turn. Mirrors Rust `TurnFork`.
public struct TurnFork: Codable, Sendable, Hashable {
    public let work: String
    public let identifier: String
    public let worktree: String
}
