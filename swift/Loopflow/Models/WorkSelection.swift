import Foundation

public enum WorkSelectionState: String, CaseIterable, Codable, Sendable, Hashable {
    case open, available, busy, blocked, error, unstarted, idle, active, moving, backlog, working, done
    /// An open Task whose auto setting is on.
    case auto
    /// An open Active Task parked at a Graph breakpoint.
    case breakpoint
}
