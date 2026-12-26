import Foundation
import Loopflow

public enum WorkingGroup: String, CaseIterable, Sendable {
    case active, shipping

    public var title: String { rawValue.capitalized }
}

/// One Task on the phone: its planning row from `work.ls` joined to what each
/// Machine's `machines.state` says runs it.
public struct MobileTaskRow: Equatable, Identifiable, Sendable {
    public struct Placement: Equatable, Sendable {
        public let machine: String
        public var execution: WorkExecution
        var cachedAt: UnixSeconds?

        public init(machine: String, execution: WorkExecution, cachedAt: UnixSeconds? = nil) {
            self.machine = machine
            self.execution = execution
            self.cachedAt = cachedAt
        }
    }

    public let id: WorkId
    public let identifier: String?
    public let title: String
    /// The Machine that owns the Work; nil when it is unassigned.
    public let owner: String?
    /// The Work above this one, nearest first.
    public let lineage: [WorkId]
    public let openChildren: Int
    public var placements: [Placement]
    /// Why the owner Machine could not be read; its execution is unknown, not idle.
    public let unread: String?
    public var ended: Bool
    public var owned: Bool
    public var auto: Bool
    public var attended: Bool

    public init(id: WorkId, identifier: String? = nil, title: String, owner: String? = nil, lineage: [WorkId] = [],
                openChildren: Int = 0, placements: [Placement] = [], unread: String? = nil, ended: Bool = false,
                owned: Bool? = nil) {
        self.id = id
        self.identifier = identifier
        self.title = title
        self.owner = owner
        self.lineage = lineage
        self.openChildren = openChildren
        self.placements = placements
        if placements.allSatisfy({ $0.cachedAt != nil }), let date = placements.compactMap(\.cachedAt).max(by: { $0.rawValue < $1.rawValue }) {
            self.unread = MachineReport.asOf(date)
        } else {
            self.unread = unread
        }
        self.ended = ended
        self.owned = owned ?? (owner != nil)
        auto = placements.contains { $0.execution.auto }
        attended = placements.contains { $0.execution.attended }
    }

    /// The owner's reading first, so its Session and Workspace are the ones shown.
    private var ordered: [Placement] {
        placements.sorted { ($0.machine == owner ? 0 : 1) < ($1.machine == owner ? 0 : 1) }
    }

    /// The Session to open: the Work's saved primary, else one running now, else
    /// the first the Work has.
    public var primarySession: String? {
        if let saved = ordered.compactMap(\.execution.primarySessionId).first { return saved }
        let sessions = ordered.flatMap(\.execution.sessions)
        return (sessions.first { $0.state == .active || $0.state == .detached } ?? sessions.first)?.id
    }

    public var location: WorkspaceIdentity? {
        workspace.map { WorkspaceIdentity(machineId: $0.machine, worktree: $0.workspace.path) }
    }

    /// The open Workspace, the owner's first.
    public var workspace: (machine: String, workspace: Workspace)? {
        for placement in ordered {
            if let workspace = placement.execution.workspaces.first(where: { $0.endedAt == nil }) {
                return (placement.machine, workspace)
            }
        }
        return nil
    }

    /// The primary Run and the Machine carrying it, the owner's first.
    public var primaryRun: (machine: String, status: RunStatus)? {
        for placement in ordered where placement.cachedAt == nil {
            if let status = placement.execution.primaryRun { return (placement.machine, status) }
        }
        return nil
    }

    /// The Run to pause, while one is running and not already held.
    public var runningRun: (machine: String, status: RunStatus)? {
        guard !ended, let run = primaryRun, run.status.state == .running,
              placements.first(where: { $0.machine == run.machine })?.execution.status != .stopped
        else { return nil }
        return run
    }

    /// The most pressing of the Machines' answers.
    private var execution: WorkExecution? {
        ordered.lazy.filter { $0.cachedAt == nil }.map(\.execution).max { $0.statusPriority < $1.statusPriority }
    }

    public var state: WorkExecutionStatus? { execution?.status }

    public func belongs(to filter: WorkStatusFilter) -> Bool {
        if ended { return filter == .done }
        switch filter {
        case .all: return true
        case .done: return false
        case .waiting: return state == .waiting
        case .working: return state == .working
        case .stopped: return state == .stopped
        case .idle: return state == .idle
        }
    }

    public var status: TaskRowStatus? {
        if let unread { return .unavailable([unread]) }
        guard !ended, let execution else { return nil }
        return .execution(execution.status, failed: execution.failed, sentence: execution.sentence)
    }

    /// The Machine's sentence while something is happening or asked.
    public var context: String? {
        guard !ended, let execution, execution.status != .idle,
              execution.status != .stopped || execution.failed else { return nil }
        return execution.sentence
    }
}

/// One repository's Tasks, in `work.ls` order.
public struct RepositoryTasks: Equatable, Sendable {
    /// The repository Work's ID.
    public let repository: String
    public let name: String
    public let tasks: [MobileTaskRow]

    public init(repository: String, name: String, tasks: [MobileTaskRow]) {
        self.repository = repository
        self.name = name
        self.tasks = tasks
    }
}

/// Work that groups Tasks inside a repository.
public struct MobileWave: Equatable, Identifiable, Sendable {
    public let id: String
    public let name: String
    public let repository: String
}

/// Tasks and Waves in visible repositories, with the Machines that run them.
public struct MobileTaskTree: Equatable, Sendable {
    public let repositories: [RepositoryTasks]
    public let waves: [MobileWave]
    public let machineLabels: [String: String]

    /// A Task is Work with a tracker issue, or with nothing under it. A tracker
    /// project, or untracked Work with children, is a Wave.
    init(works: [Work], fleet: FleetState) {
        let hidden: Set<WorkId> = switch fleet.setAside {
        case .known(let repositories): Set(repositories)
        case .unknown: []
        }
        let byID = Dictionary(works.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var children: [WorkId: [Work]] = [:]
        for work in works {
            if let parent = work.parentId { children[parent, default: []].append(work) }
        }
        var placements: [WorkId: [MobileTaskRow.Placement]] = [:]
        var unread: [String: String] = [:]
        var labels: [String: String] = [:]
        for machine in fleet.machines {
            labels[machine.machine] = machine.label
            let state: MachineState
            let cachedAt: UnixSeconds?
            switch machine.reading {
            case .live(let value):
                state = value
                cachedAt = nil
            case .cached(let at, let value):
                state = value
                cachedAt = at
            case .unreachable(_, let reason):
                unread[machine.machine] = reason
                continue
            }
            for execution in state.works {
                placements[execution.workId, default: []].append(.init(machine: machine.machine, execution: execution, cachedAt: cachedAt))
            }
        }

        var order: [WorkId] = []
        var tasks: [WorkId: [MobileTaskRow]] = [:]
        var waves: [MobileWave] = []
        for work in works where !work.isRepository {
            var lineage: [WorkId] = []
            var repository: WorkId?
            var next = work.parentId
            while let id = next, !lineage.contains(id), let parent = byID[id] {
                lineage.append(id)
                if parent.isRepository { repository = id; break }
                next = parent.parentId
            }
            guard let repository, !hidden.contains(repository) else { continue }
            let below = children[work.id] ?? []
            let tracked = work.tracker.map { $0.kind != "project" }
            if tracked == false || (tracked == nil && !below.isEmpty) {
                if work.ended == nil {
                    waves.append(MobileWave(id: work.id.rawValue, name: work.shortName ?? work.title,
                                            repository: repository.rawValue))
                }
                continue
            }
            let owner = work.owner?.machineId
            if tasks[repository] == nil { order.append(repository) }
            tasks[repository, default: []].append(MobileTaskRow(
                id: work.id, identifier: work.tracker?.identifier, title: work.title, owner: owner, lineage: lineage,
                openChildren: below.count { $0.ended == nil }, placements: placements[work.id] ?? [],
                unread: placements[work.id] == nil ? owner.flatMap { unread[$0] } : nil,
                ended: work.ended != nil, owned: work.owner != nil))
        }
        repositories = order.map { id in
            let work = byID[id]
            return RepositoryTasks(repository: id.rawValue, name: work?.shortName ?? work?.title ?? "Repository",
                                   tasks: tasks[id] ?? [])
        }
        self.waves = waves.sorted { $0.name < $1.name }
        machineLabels = labels
    }
}

extension PendingChanges {
    /// `rows` with the changes the reading at `readAt` does not show yet.
    public func apply(to rows: [MobileTaskRow], readAt: Revisions?) -> [MobileTaskRow] {
        var rows = rows
        for change in uncovered(at: readAt) {
            for index in rows.indices {
                let work = rows[index].id
                switch change.write {
                case .workComplete(work, _), .workAbandon(work): rows[index].ended = true
                case .workReopen(work): rows[index].ended = false
                case .workClaim(work): rows[index].owned = true
                case .workUnassign(work):
                    let row = rows[index]
                    rows[index] = MobileTaskRow(id: work, identifier: row.identifier, title: row.title,
                                                lineage: row.lineage, openChildren: row.openChildren, ended: row.ended)
                case .workAuto(work, let on, _, _): rows[index].auto = on
                case .workAttend(work, let on, _): rows[index].attended = on
                case .runPause(work, _, false, _):
                    for placement in rows[index].placements.indices {
                        rows[index].placements[placement].execution.status = .stopped
                        rows[index].placements[placement].execution.failed = false
                    }
                default: break
                }
            }
        }
        return rows
    }
}
