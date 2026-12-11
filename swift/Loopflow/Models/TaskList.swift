import Foundation

/// The Task lists iPhone filters by.
public enum TaskList: String, CaseIterable, Identifiable, Sendable {
    case started, available, busy, backlog, done

    public var id: String { rawValue }

    public var state: WorkSelectionState {
        switch self {
        case .started: .working
        case .available: .available
        case .busy: .busy
        case .backlog: .backlog
        case .done: .done
        }
    }
}
