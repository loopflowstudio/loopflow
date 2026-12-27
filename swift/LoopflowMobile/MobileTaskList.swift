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
    public private(set) var owner: String?
    public let shortName: String?
    public let repository: WorkId?
    public var isRepository: Bool { repository == id }
    public var displayName: String { shortName ?? title }
    public let openChildren: Int
    /// Owner first for Session, Workspace and Run selection, then fleet order.
    public internal(set) var placements: [Placement]
    /// Why the owner Machine could not be read; its execution is unknown, not idle.
    public private(set) var unread: String?
    public var ended: Bool
    public var owned: Bool
    public var auto: Bool
    public var attended: Bool

    public init(id: WorkId, identifier: String? = nil, title: String, owner: String? = nil,
                shortName: String? = nil, repository: WorkId? = nil,
                openChildren: Int = 0, placements: [Placement] = [], unread: String? = nil, ended: Bool = false,
                owned: Bool? = nil) {
        self.id = id
        self.identifier = identifier
        self.title = title
        self.owner = owner
        self.shortName = shortName?.isEmpty == true ? nil : shortName
        self.repository = repository
        self.openChildren = openChildren
        self.placements = placements.sorted { $0.machine == owner && $1.machine != owner }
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

    fileprivate mutating func unassign() {
        owner = nil
        owned = false
        placements = []
        unread = nil
        auto = false
        attended = false
    }

    /// The Session to open: the Work's saved primary, else one running now, else
    /// the first the Work has.
    public var primarySession: String? {
        let executions = placements.lazy.map(\.execution)
        if let saved = executions.compactMap(\.primarySessionId).first { return saved }
        let sessions = executions.flatMap(\.sessions)
        return (sessions.first { $0.state == .active || $0.state == .detached } ?? sessions.first)?.id
    }

    public var location: WorkspaceIdentity? {
        workspace.map { WorkspaceIdentity(machineId: $0.machine, worktree: $0.workspace.path) }
    }

    /// The open Workspace, the owner's first.
    public var workspace: (machine: String, workspace: Workspace)? {
        for placement in placements {
            if let workspace = placement.execution.workspaces.first(where: { $0.endedAt == nil }) {
                return (placement.machine, workspace)
            }
        }
        return nil
    }

    /// The primary Run and the Machine carrying it, the owner's first.
    public var primaryRun: (machine: String, status: RunStatus)? {
        for placement in placements where placement.cachedAt == nil {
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
        placements.lazy.filter { $0.cachedAt == nil }.map(\.execution).max { $0.statusPriority < $1.statusPriority }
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
        public fileprivate(set) var open: Int
        public fileprivate(set) var strongest: WorkExecution?
        fileprivate let index: Int
        fileprivate var count = 0

        fileprivate var descendants: Range<Int> { (index + 1)..<(index + 1 + count) }

        fileprivate mutating func include(_ child: Rollup) {
            open += child.open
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
    public let liveMachines: Set<String>
    private let order: [WorkId]
    private let activeIndices: [Int]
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
        var live: Set<String> = []
        for machine in fleet.machines {
            labels[machine.machine] = machine.label
            let state: MachineState
            let cachedAt: UnixSeconds?
            switch machine.reading {
            case .live(let value):
                state = value
                if !restored { live.insert(machine.machine) }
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
        liveMachines = live

        var rows: [WorkId: MobileTaskRow] = [:]
        var order: [WorkId] = []
        var rollups: [WorkId: Rollup] = [:]
        var activeIndices: [Int] = []
        var stack = repositories.reversed().map { ($0, $0) }
        while let (id, repository) = stack.popLast() {
            guard rows[id] == nil, let work = scopes.works[id] else { continue }
            let children = scopes.children[id] ?? []
            let owner = work.owner?.machineId
            let row = MobileTaskRow(
                id: id, identifier: work.tracker?.identifier, title: work.title, owner: owner,
                shortName: work.shortName, repository: repository,
                openChildren: scopes.openChildCount(id), placements: placements[id] ?? [],
                unread: placements[id] == nil ? owner.flatMap { unread[$0] } : nil,
                ended: work.ended != nil, owned: work.owner != nil)
            rows[id] = row
            let execution = row.execution
            if execution?.status.isAgent == true { activeIndices.append(order.count) }
            rollups[id] = Rollup(open: row.openChildren, strongest: row.ended ? nil : execution, index: order.count)
            order.append(id)
            for child in children.reversed() { stack.append((child, repository)) }
        }
        self.rows = rows
        self.order = order
        self.activeIndices = activeIndices

        for id in order.reversed() {
            guard var branch = rollups[id] else { continue }
            for child in scopes.children[id] ?? [] {
                if let subtree = rollups[child] { branch.include(subtree) }
            }
            rollups[id] = branch
        }
        self.rollups = rollups
    }

    public func rows(in scope: WorkId?) -> [MobileTaskRow] {
        let ids = scope.map { scopes.children[$0] ?? [] } ?? repositories
        return ids.compactMap { rows[$0] }
    }

    private func descendantRange(of scope: WorkId?) -> Range<Int> {
        guard let scope else { return order.indices }
        return rollups[scope]?.descendants ?? 0..<0
    }

    public func descendants(of scope: WorkId?) -> [MobileTaskRow] {
        order[descendantRange(of: scope)].compactMap { rows[$0] }
    }

    public func reviewCheckpoints(in root: WorkId) -> [ReviewPageItem] {
        guard let branch = rollups[root] else { return [] }
        var pointers: [ReviewPageItem] = []
        for id in order[branch.index..<branch.descendants.upperBound] {
            guard let row = rows[id] else { continue }
            for report in row.placements where report.cachedAt == nil && !report.execution.checkpoints.isEmpty {
                pointers += report.execution.reviewCheckpoints(machine: report.machine, title: row.title)
            }
        }
        return pointers
    }

    public func agents(under scope: WorkId?, applying changes: ([MobileTaskRow]) -> [MobileTaskRow] = { $0 }) -> [MobileTaskRow] {
        let range = descendantRange(of: scope)
        let candidates = activeIndices.compactMap { range.contains($0) ? rows[order[$0]] : nil }
        // A pending pause changes priority. Completion or unassign can remove a tile.
        return changes(candidates).compactMap { row -> (MobileTaskRow, Int)? in
            guard !row.ended, let execution = row.execution, execution.status.isAgent else { return nil }
            return (row, execution.statusPriority)
        }.sorted { $0.1 > $1.1 }.map(\.0)
    }

    public func parentRollup(_ id: WorkId) -> Rollup? {
        scopes.canScope(id) ? rollups[id] : nil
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
                case .workUnassign(work): rows[index].unassign()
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
