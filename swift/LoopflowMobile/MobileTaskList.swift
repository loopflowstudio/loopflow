import Foundation
import Loopflow

/// One Work on the phone: its planning row from `work.ls` joined to what each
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
    public let shortName: String?
    public let isRepository: Bool
    public let repository: WorkId?
    public var displayName: String { shortName ?? identifier ?? title }
    public let openChildren: Int
    public var placements: [Placement]
    /// Why the owner Machine could not be read; its execution is unknown, not idle.
    public let unread: String?
    public var ended: Bool
    public var owned: Bool
    public var auto: Bool
    public var attended: Bool

    public init(id: WorkId, identifier: String? = nil, title: String, owner: String? = nil,
                shortName: String? = nil, isRepository: Bool = false, repository: WorkId? = nil,
                openChildren: Int = 0, placements: [Placement] = [], unread: String? = nil, ended: Bool = false,
                owned: Bool? = nil) {
        self.id = id
        self.identifier = identifier
        self.title = title
        self.owner = owner
        self.shortName = shortName?.isEmpty == true ? nil : shortName
        self.isRepository = isRepository
        self.repository = isRepository ? id : repository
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
    fileprivate var execution: WorkExecution? {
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
        if let unread { return .unavailable(unread) }
        guard !ended, let execution else { return nil }
        return .execution(execution.status, failed: execution.failed, sentence: execution.sentence)
    }

    /// The Machine's sentence while something is happening or asked.
    public var context: String? {
        guard !ended, let execution, execution.status.isAgent else { return nil }
        return execution.sentence
    }
}

/// Visible repository subtrees. Preorder makes each scope a contiguous slice,
/// even when work.ls lists a child before its parent.
public struct MobileWorkTree: Equatable, Sendable {
    public struct Rollup: Equatable, Sendable {
        public fileprivate(set) var open = 0
        public fileprivate(set) var strongest: WorkExecution?
        fileprivate let index: Int
        fileprivate var count = 0

        fileprivate var descendants: Range<Int> { (index + 1)..<(index + 1 + count) }

        fileprivate mutating func include(_ child: Rollup, ended: Bool) {
            open += child.open + (ended ? 0 : 1)
            count += child.count + 1
            if let execution = child.strongest, execution.statusPriority > (strongest?.statusPriority ?? -1) {
                strongest = execution
            }
        }
    }

    public let scopes: WorkScopes
    public let rows: [WorkId: MobileTaskRow]
    public let repositories: [WorkId]
    public let machineLabels: [String: String]
    private let order: [WorkId]
    private let active: [WorkId]
    private let rollups: [WorkId: Rollup]

    init(works: [Work], fleet: FleetState, restored: Bool = false) {
        let scopes = WorkScopes(works: works)
        self.scopes = scopes
        let hidden: Set<WorkId> = switch fleet.setAside {
        case .known(let repositories): Set(repositories)
        case .unknown: []
        }
        let repositories = scopes.topLevel.filter { id in
            guard let work = scopes.works[id], work.isRepository else { return false }
            return work.ended == nil && !hidden.contains(id)
        }
        self.repositories = repositories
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
                cachedAt = restored ? value.observedAt : nil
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

        machineLabels = labels

        var rows: [WorkId: MobileTaskRow] = [:]
        var order: [WorkId] = []
        var rollups: [WorkId: Rollup] = [:]
        var active: [WorkId] = []
        var stack = repositories.reversed().map { ($0, $0) }
        while let (id, repository) = stack.popLast() {
            guard rows[id] == nil, let work = scopes.works[id] else { continue }
            let children = scopes.children[id] ?? []
            let owner = work.owner?.machineId
            let row = MobileTaskRow(
                id: id, identifier: work.tracker?.identifier, title: work.title, owner: owner,
                shortName: work.shortName, isRepository: work.isRepository, repository: repository,
                openChildren: children.count { scopes.works[$0]?.ended == nil }, placements: placements[id] ?? [],
                unread: placements[id] == nil ? owner.flatMap { unread[$0] } : nil,
                ended: work.ended != nil, owned: work.owner != nil)
            rows[id] = row
            let execution = row.execution
            if execution?.status.isAgent == true { active.append(id) }
            rollups[id] = Rollup(strongest: row.ended ? nil : execution, index: order.count)
            order.append(id)
            for child in children.reversed() { stack.append((child, repository)) }
        }
        self.rows = rows
        self.order = order
        self.active = active

        for id in order.reversed() {
            guard var branch = rollups[id] else { continue }
            for child in scopes.children[id] ?? [] {
                if let subtree = rollups[child], let childRow = rows[child] {
                    branch.include(subtree, ended: childRow.ended)
                }
            }
            rollups[id] = branch
        }
        self.rollups = rollups
    }

    public func rows(in scope: WorkId?) -> [MobileTaskRow] {
        let ids = scope.map { scopes.children[$0] ?? [] } ?? repositories
        return ids.compactMap { rows[$0] }
    }

    public func descendants(of scope: WorkId?) -> [MobileTaskRow] {
        guard let scope else { return order.compactMap { rows[$0] } }
        guard let branch = rollups[scope] else { return [] }
        return order[branch.descendants].compactMap { rows[$0] }
    }

    public func agents(under scope: WorkId?, applying changes: ([MobileTaskRow]) -> [MobileTaskRow] = { $0 }) -> [MobileTaskRow] {
        let range = scope.map { rollups[$0]?.descendants ?? 0..<0 } ?? order.indices
        let candidates = active.compactMap { id -> MobileTaskRow? in
            guard let branch = rollups[id], range.contains(branch.index) else { return nil }
            return rows[id]
        }
        // A pending pause changes priority. Completion or unassign can remove a tile.
        return changes(candidates).compactMap { row -> (MobileTaskRow, Int)? in
            guard !row.ended, let execution = row.execution, execution.status.isAgent else { return nil }
            return (row, execution.statusPriority)
        }.sorted { $0.1 > $1.1 }.map(\.0)
    }

    /// Only a row in the unfiltered tree steps into its children.
    public func parent(_ id: WorkId, filter: WorkStatusFilter, search: String) -> Rollup? {
        guard filter == .all, search.isEmpty, scopes.canScope(id) else { return nil }
        return rollups[id]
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
                                                shortName: row.shortName, isRepository: row.isRepository,
                                                repository: row.repository, openChildren: row.openChildren, ended: row.ended)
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
