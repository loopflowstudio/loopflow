import Foundation
import Loopflow

/// Work opened from a list row, a deep link or a creation receipt.
/// Seeds the panels until the live tree has a row for this Work.
public struct MobileWork: Hashable, Sendable {
    public let id: WorkId
    public let identifier: String?
    public let title: String
    public internal(set) var primarySession: String?
    public let workspace: WorkspaceIdentity?

    public init(_ row: MobileWorkRow) {
        id = row.id
        identifier = row.identifier
        title = row.title
        primarySession = row.primarySession
        workspace = row.location
    }

    init(_ detail: WorkDetail, primarySession: String?) {
        id = detail.work.id
        identifier = detail.work.tracker?.identifier
        title = detail.work.title
        self.primarySession = primarySession
        workspace = nil
    }

    init(_ created: TaskCreated) {
        id = created.receipt.task.id
        identifier = created.receipt.task.identifier
        title = created.receipt.task.title
        primarySession = created.session?.id ?? created.receipt.sessionId
        workspace = nil
    }
}

/// One Work on the phone: its planning row from `work.ls` joined to what each
/// Machine's `machines.state` says runs it.
public struct MobileWorkRow: Equatable, Identifiable, Sendable {
    public struct Placement: Equatable, Sendable {
        public let machine: String
        public let execution: WorkExecution
        var cachedAt: UnixSeconds?

        public init(machine: String, execution: WorkExecution, cachedAt: UnixSeconds? = nil) {
            self.machine = machine
            self.execution = execution
            self.cachedAt = cachedAt
        }

        public func turnCheckout(for status: SessionStatus, listed: WorkspaceAddress?) -> WorkspaceAddress? {
            if let workspace = status.workspaceId {
                return WorkspaceAddress(workspace: workspace, machine: machine)
            }
            if let listed, listed.machine == machine { return listed }
            let choices = execution.workspaces.filter { $0.endedAt == nil }
            guard choices.count == 1 else { return nil }
            return WorkspaceAddress(workspace: choices[0].id, machine: machine)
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
    private var pausing = false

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
        self.ended = ended
        self.owned = owned ?? (owner != nil)
        auto = placements.contains { $0.execution.auto }
        attended = placements.contains { $0.execution.attended }
        self.unread = cachedTime ?? unread
    }

    fileprivate var livePlacements: some Collection<Placement> {
        placements.lazy.filter { $0.cachedAt == nil }
    }

    private var cachedTime: String? {
        guard livePlacements.isEmpty else { return nil }
        return placements.compactMap(\.cachedAt).max { $0.rawValue < $1.rawValue }.map(MachineReport.asOf)
    }

    fileprivate func cached(on machines: [String: MachineReport]) -> Self {
        guard !livePlacements.isEmpty else { return self }
        var row = self
        for (index, placement) in placements.enumerated() {
            if let date = machines[placement.machine]?.cachedAt {
                row.placements[index].cachedAt = date
            }
        }
        row.unread = row.cachedTime
        return row
    }

    fileprivate mutating func unassign() {
        owner = nil
        owned = false
        placements = []
        unread = nil
        auto = false
        attended = false
        pausing = false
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

    public var checkout: WorkspaceAddress? {
        workspace.map { WorkspaceAddress(workspace: $0.workspace.id, machine: $0.machine) }
    }

    /// A Session can run in an unbound Workspace on a different Machine from its Work.
    public func turnCheckout(for session: String, listed: WorkspaceAddress?) -> WorkspaceAddress? {
        for placement in placements {
            guard let status = placement.execution.sessions.first(where: { $0.id == session }) else { continue }
            return placement.turnCheckout(for: status, listed: listed)
        }
        return listed ?? checkout
    }

    /// The last-read primary Run, owner first. Keep the open Workflow across link loss.
    public var primaryRun: (machine: String, status: RunStatus)? {
        for placement in placements {
            if let status = placement.execution.primaryRun { return (placement.machine, status) }
        }
        return nil
    }

    /// The Run to pause, while one is running and not already held.
    public var runningRun: (machine: String, status: RunStatus)? {
        guard !ended, let placement = livePlacements.first(where: { $0.execution.primaryRun != nil }),
              let run = placement.execution.primaryRun, run.state == .running,
              placement.execution.status != .stopped else { return nil }
        return (placement.machine, run)
    }

    /// The most pressing of the Machines' answers.
    private var strongestPlacement: Placement? {
        livePlacements.max { $0.execution.statusPriority < $1.execution.statusPriority }
    }

    fileprivate var execution: WorkExecution? { strongestPlacement?.execution }

    fileprivate mutating func markPausing(run: RunId, machine: String?) {
        guard let placement = strongestPlacement, placement.execution.status == .working,
              placement.execution.primaryRun?.id == run,
              machine == nil || placement.machine == machine else { return }
        pausing = true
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

    var visibleExecution: WorkExecution? {
        ended || unread != nil ? nil : execution
    }

    public var status: WorkListRowStatus? {
        if let unread { return .unavailable(unread) }
        guard let visibleExecution else { return nil }
        return pausing ? .pending("Pausing…") : WorkListRowStatus(visibleExecution)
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
    public typealias Rollup = WorkScopes.Rollup<WorkExecution>

    public let scopes: WorkScopes
    public private(set) var rows: [WorkId: MobileWorkRow]
    public let repositories: [WorkId]
    public private(set) var machines: [String: MachineReport]
    private var summary: WorkScopes.Summary<WorkExecution>

    init(works: [Work], fleet: FleetState) {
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
        var placements: [WorkId: [MobileWorkRow.Placement]] = [:]
        machines = MachineReport.merge(fleet.machines, holding: [:])
        for reading in fleet.machines {
            guard let report = machines[reading.machine], let state = report.state else { continue }
            let cachedAt = report.cachedAt
            for execution in state.works {
                placements[execution.workId, default: []].append(.init(machine: reading.machine, execution: execution, cachedAt: cachedAt))
            }
        }

        var rows: [WorkId: MobileWorkRow] = [:]
        for repository in repositories {
            for node in scopes.subtree(of: repository) {
                let id = node.id
                guard let work = scopes.works[id] else { continue }
                let owner = work.owner?.machineId
                var unread: String?
                if placements[id] == nil, let owner, case .unreachable(_, let reason) = machines[owner]?.stateReach {
                    unread = reason
                }
                rows[id] = MobileWorkRow(
                    id: id, identifier: work.tracker?.identifier, title: work.title, owner: owner,
                    shortName: work.shortName, repository: repository,
                    openChildren: scopes.openChildCount(id), placements: placements[id] ?? [],
                    unread: unread, ended: work.ended != nil, owned: work.owner != nil)
            }
        }
        self.rows = rows
        summary = scopes.summarize(under: repositories) { id in
            rows[id]?.execution.map { .live($0) }
        }
    }

    /// Keep the last-read Work and Run identities, including placement order.
    public var cached: Self {
        guard machines.values.contains(where: \.stateReach.isLive) else { return self }
        var tree = self
        tree.machines = machines.mapValues(\.cached)
        tree.rows = rows.mapValues { $0.cached(on: tree.machines) }
        tree.summary = scopes.summarize(under: repositories) { _ in nil }
        return tree
    }

    /// Set-aside repositories still have checkouts to explain or reconnect.
    public func destinations(on machine: String) -> MobileDestinations? {
        guard let report = machines[machine], let state = report.state else { return nil }
        let repositories = state.repositories.compactMap { registration -> MobileRepository? in
            guard let work = scopes.works[registration.repositoryId], work.isRepository, work.ended == nil else { return nil }
            return MobileRepository(name: work.displayName, registration: registration)
        }
        return MobileDestinations(name: report.name, repositories: repositories, live: report.stateReach.isLive)
    }

    public func rows(in scope: WorkId?) -> [MobileWorkRow] {
        let ids = scope.map { scopes.children[$0] ?? [] } ?? repositories
        return ids.compactMap { rows[$0] }
    }

    public func descendants(of scope: WorkId?) -> [MobileWorkRow] {
        if let scope {
            guard rows[scope] != nil else { return [] }
            return scopes.descendants(of: scope).compactMap { rows[$0.id] }
        }
        return repositories.flatMap { repository in
            scopes.subtree(of: repository).compactMap { rows[$0.id] }
        }
    }

    public func reviewOwner(of address: WorkspaceAddress, in root: WorkId) -> WorkId? {
        for node in scopes.subtree(of: root) {
            guard let row = rows[node.id] else { continue }
            for placement in row.livePlacements where placement.machine == address.machine {
                if placement.execution.workspaces.contains(where: { $0.id == address.workspace && $0.endedAt == nil }) {
                    return row.id
                }
            }
        }
        return nil
    }

    public func reviewCheckpoints(in root: WorkId) -> ReviewCheckpoints {
        var pointers = ReviewCheckpoints()
        guard rows[root] != nil else { return pointers }
        for node in scopes.subtree(of: root) {
            guard let row = rows[node.id] else { continue }
            for placement in row.livePlacements {
                pointers.add(from: placement.execution, machine: placement.machine, title: row.title)
            }
        }
        return pointers
    }

    public func agents(under scope: WorkId?) -> [MobileWorkRow] {
        summary.agents(under: scope)
            .sorted { $0.statusPriority > $1.statusPriority }
            .compactMap { rows[$0.workId] }
    }

    public func parentRollup(_ id: WorkId) -> Rollup? {
        guard scopes.canScope(id), let row = rows[id] else { return nil }
        return summary.rollups[id] ?? Rollup(including: row.execution)
    }
}

extension PendingChanges {
    /// `rows` with the changes the reading at `readAt` does not show yet.
    public func apply(to rows: [MobileWorkRow], readAt: Revisions?) -> [MobileWorkRow] {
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
                case .runPause(work, let run, false, let machine):
                    rows[index].markPausing(run: run, machine: machine)
                default: break
                }
            }
        }
        return rows
    }
}
