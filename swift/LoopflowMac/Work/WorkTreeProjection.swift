import Foundation
import Loopflow

enum WorkFilter: Hashable {
    case all, ready, active, notStarted
}

enum WorkAttention: Hashable, Sendable {
    case reply(sentence: String)
    case stopped(sentence: String)

    var sentence: String {
        switch self {
        case .reply(let sentence), .stopped(let sentence): sentence
        }
    }

    // Jump to the lowest rank first. A collapsed row shows the highest rank.
    var rank: Int {
        switch self {
        case .reply: 0
        case .stopped: 1
        }
    }
}

struct WorkSidebarFilter: Codable, Equatable, Sendable {
    enum Run: String, CaseIterable, Codable, Sendable {
        case any, running, waiting, stopped, idle, done

        var title: String { rawValue.capitalized }

        func matches(_ state: RunState?) -> Bool {
            switch self {
            case .any: true
            case .running: state == .running
            case .waiting: state == .waiting
            case .stopped: state == .failed || state == .interrupted
            case .idle: state == nil || state == .ended
            case .done: false // Done comes from planning, not a Run.
            }
        }
    }

    var run = Run.any
    var machine: String?
}

struct WorkCheckout: Hashable, Sendable {
    let machine: String
    let workspace: WorkspaceId
    let work: WorkId
}

struct WorkTreeProjection: Sendable {
    /// A payload remains attributable to the reporting Machine even when its
    /// Work appears on another Machine too. nil cachedAt means a live report.
    struct Report<Value: Sendable>: Sendable {
        let machine: String
        let label: String
        let cachedAt: UnixSeconds?
        let value: Value

        func withValue<Other: Sendable>(_ value: Other) -> Report<Other> {
            Report<Other>(machine: machine, label: label, cachedAt: cachedAt, value: value)
        }
    }

    struct SessionAddress: Codable, Hashable, Sendable {
        let machine: String
        let id: String
    }

    struct RunPosition: Hashable, Sendable {
        let machine: String
        let status: RunStatus
    }

    struct Entry: Identifiable {
        let work: Work
        let depth: Int
        var id: WorkId { work.id }
    }

    struct SidebarEntry: Identifiable {
        let work: Work
        let depth: Int
        let hasChildren: Bool
        let collapsed: Bool
        let hidesActive: Bool
        let attention: Report<WorkAttention>?
        let running: Report<WorkExecution>?
        let machine: String?
        var id: WorkId { work.id }
    }

    private struct SidebarBranch {
        var attention: Report<WorkAttention>? = nil
        var running: Report<WorkExecution>? = nil
        var containsActive = false

        mutating func include(_ child: Self) {
            if let candidate = child.attention, attention.map({ $0.value.rank < candidate.value.rank }) ?? true {
                attention = candidate
            }
            running = running ?? child.running
            containsActive = containsActive || child.containsActive
        }
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private struct EntryKey: Hashable {
        let filter: WorkFilter
        let attended: Set<WorkId>
        let search: String
    }

    private struct SidebarKey: Equatable {
        let attended: Set<WorkId>
        let filter: WorkSidebarFilter
        let collapsed: Set<WorkId>
        let active: WorkId?
    }

    private final class EntryMemo: @unchecked Sendable {
        private let lock = NSLock()
        private var lists: [EntryKey: [Entry]] = [:]
        private var sidebar: (key: SidebarKey, entries: [SidebarEntry])?
        private var walkCount = 0

        var walks: Int { lock.withLock { walkCount } }

        init(carrying lists: [EntryKey: [Entry]] = [:]) { self.lists = lists }

        /// Lists that read only the Work tree, so a Machine frame leaves them valid.
        var machineIndependent: [EntryKey: [Entry]] {
            lock.withLock { lists.filter { $0.key.filter == .all } }
        }

        func entries(_ key: EntryKey, compute: () -> [Entry]) -> [Entry] {
            lock.withLock {
                if let list = lists[key] { return list }
                let list = compute()
                walkCount += 1
                lists[key] = list
                return list
            }
        }

        func sidebarEntries(_ key: SidebarKey, compute: () -> [SidebarEntry]) -> [SidebarEntry] {
            lock.withLock {
                if let sidebar, sidebar.key == key { return sidebar.entries }
                let entries = compute()
                walkCount += 1
                sidebar = (key, entries)
                return entries
            }
        }
    }

    private let memo: EntryMemo
    private let sourceWorks: [Work]
    let machines: [String: MachineReport]
    private var sessionStatuses: [SessionAddress: Report<SessionStatus>] = [:]
    var retainedSessions: Set<SessionAddress> { Set(sessionStatuses.keys) }
    private var sessionWork: [SessionAddress: WorkId] = [:]
    private let works: [WorkId: Work]
    private let rootIds: [WorkId]
    private let childIds: [WorkId: [WorkId]]
    private(set) var states: [WorkId: [Report<WorkExecution>]] = [:]
    private(set) var liveRunPositions: Set<RunPosition> = []
    private(set) var attendedOwners: [WorkId: Set<String>] = [:]
    private(set) var ready: [WorkId: [Report<WorkExecution>]] = [:]
    private(set) var attentionOrder: [WorkId] = []
    private(set) var attention: [WorkId: [Report<WorkAttention>]] = [:]
    /// Live, unended Work that is running and asks nothing of the person, in tree order.
    private(set) var movingOrder: [WorkId] = []
    private(set) var providerLimits: [Report<ProviderLimit>] = []
    private(set) var diskNotices: [Report<DiskNotice>] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []
    private var workspaces: [String: [WorkspaceId: Report<Workspace>]] = [:]

    /// Carry only Work-tree lists when the source Works have not changed.
    init(works: [Work], machines: [String: MachineReport],
         carrying previous: WorkTreeProjection? = nil) {
        self.machines = machines
        self.sourceWorks = works
        if let previous, previous.sourceWorks == works {
            memo = EntryMemo(carrying: previous.memo.machineIndependent)
        } else {
            memo = EntryMemo()
        }
        self.works = Dictionary(works.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var roots: [WorkId] = []
        var children: [WorkId: [WorkId]] = [:]
        for work in works {
            if let parent = work.parentId, self.works[parent] != nil {
                children[parent, default: []].append(work.id)
            } else {
                roots.append(work.id)
            }
        }
        rootIds = roots
        childIds = children

        for id in machines.keys.sorted() {
            guard let machine = machines[id], let body = machine.state else { continue }
            let state = Report(machine: id, label: machine.label, cachedAt: machine.stateReach.cachedAt(observedAt: body.observedAt),
                               value: body)
            for session in body.unboundSessions {
                let address = SessionAddress(machine: id, id: session.id)
                sessionStatuses[address] = state.withValue(session)
            }
            for work in state.value.works {
                let report = state.withValue(work)
                states[work.workId, default: []].append(report)
                if report.cachedAt == nil, let status = work.primaryRun {
                    liveRunPositions.insert(RunPosition(machine: id, status: status))
                }
                if work.attended { attendedOwners[work.workId, default: []].insert(id) }
                let countsForAttention = report.cachedAt == nil && self.works[work.workId].map { $0.ended == nil } == true
                if work.status == .ready {
                    ready[work.workId, default: []].append(report)
                    if countsForAttention {
                        attention[work.workId, default: []].append(report.withValue(.reply(sentence: work.sentence)))
                    }
                }
                if countsForAttention && work.status != .held {
                    if work.primaryRun?.state == .failed || work.primaryRun?.state == .interrupted {
                        attention[work.workId, default: []].append(report.withValue(.stopped(sentence: work.sentence)))
                    }
                    for incident in work.workspaces.filter({ $0.endedAt == nil }).compactMap(\.ciIncident) {
                        let checks = incident.failingChecks.joined(separator: ", ")
                        let sentence = checks.isEmpty ? "CI checks failed." : "Failing checks · \(checks)"
                        attention[work.workId, default: []].append(report.withValue(.stopped(sentence: sentence)))
                    }
                }
                for session in work.sessions {
                    let address = SessionAddress(machine: id, id: session.id)
                    sessionStatuses[address] = state.withValue(session)
                    sessionWork[address] = work.workId
                }
                for workspace in work.workspaces {
                    workspaces[id, default: [:]][workspace.id] = state.withValue(workspace)
                }
            }
            for workspace in state.value.unboundWorkspaces {
                let report = state.withValue(workspace)
                unboundWorkspaces.append(report)
                workspaces[id, default: [:]][workspace.id] = report
            }
            unboundSessions += state.value.unboundSessions.map(state.withValue)
            providerLimits += body.providerLimits.map(state.withValue)
            if let disk = body.disk { diskNotices.append(state.withValue(disk)) }
        }
        // Stable sort preserves tree order for Work with the same best signal.
        attentionOrder = entries(.all).compactMap { entry in
            attention[entry.id]?.map(\.value.rank).min().map { (entry.id, $0) }
        }.sorted { $0.1 < $1.1 }.map(\.0)
        movingOrder = entries(.all).map(\.id).filter { id in
            attention[id] == nil && self.works[id]?.ended == nil
                && (states[id] ?? []).contains { $0.cachedAt == nil && ($0.value.status == .running || $0.value.primaryRun?.state == .running) }
        }
    }

    func work(_ id: WorkId) -> Work? { works[id] }

    func children(of id: WorkId) -> [Work] {
        (childIds[id] ?? []).compactMap { works[$0] }
    }

    func workspace(_ selection: WorkPageSelection) -> Report<Workspace>? {
        guard case .workspace(let machine, let id) = selection else { return nil }
        return workspaces[machine]?[id]
    }

    func session(_ selection: WorkPageSelection) -> Report<SessionStatus>? {
        guard case .session(let machine, let id) = selection else { return nil }
        return sessionStatuses[SessionAddress(machine: machine, id: id)]
            ?? unboundSessions.first { $0.machine == machine && $0.value.id == id }
    }

    func workID(for selection: WorkPageSelection) -> WorkId? {
        switch selection {
        case .work(let id): id
        case .workspace: workspace(selection)?.value.workId
        case .session(let machine, let id): sessionWork[SessionAddress(machine: machine, id: id)]
        }
    }

    func checkout(for selection: WorkPageSelection) -> WorkCheckout? {
        guard let work = workID(for: selection) else { return nil }
        if case .workspace = selection {
            guard let report = workspace(selection), report.cachedAt == nil, report.value.endedAt == nil else {
                return nil
            }
            return WorkCheckout(machine: report.machine, workspace: report.value.id, work: work)
        }

        let candidates = (states[work] ?? []).compactMap { report -> WorkCheckout? in
            guard report.cachedAt == nil,
                  let workspace = report.value.workspaces.first(where: { $0.endedAt == nil && $0.workId == work }) else {
                return nil
            }
            return WorkCheckout(machine: report.machine, workspace: workspace.id, work: work)
        }
        let owner = works[work]?.owner?.machineId
        return candidates.first { $0.machine == owner } ?? candidates.first
    }

    func title(for selection: WorkPageSelection) -> String {
        switch selection {
        case .work(let id): work(id).map { $0.shortName ?? $0.title } ?? id.rawValue
        case .workspace(_, let id): workspace(selection)?.value.branch ?? id.rawValue
        case .session(_, let id): session(selection)?.value.title ?? id
        }
    }

    /// Nearest parent first.
    func ancestors(of id: WorkId) -> [Work] {
        var seen: Set<WorkId> = [id]
        var chain: [Work] = []
        var next = works[id]?.parentId
        while let parent = next, seen.insert(parent).inserted, let work = works[parent] {
            chain.append(work)
            next = work.parentId
        }
        return chain
    }

    func reporting(to id: WorkId, attended: Set<WorkId>) -> [Work] {
        // Do not cross into another attended Work's reporting scope.
        var pending = Array((childIds[id] ?? []).reversed())
        var result: [Work] = []
        while let child = pending.popLast(), let work = works[child] {
            guard !attended.contains(child) else { continue }
            result.append(work)
            pending.append(contentsOf: (childIds[child] ?? []).reversed())
        }
        return result
    }

    /// One walk per filter and search in this projection, with the attended set
    /// also part of the query for the Active filter.
    func entries(_ filter: WorkFilter, attended: Set<WorkId> = [], search: String = "") -> [Entry] {
        memo.entries(EntryKey(filter: filter, attended: filter == .active ? attended : [], search: search)) {
            computeEntries(filter, attended: attended, search: search)
        }
    }

    /// Entry-list walks since this projection was built; tests read it.
    var entryWalks: Int { memo.walks }

    private func computeEntries(_ filter: WorkFilter, attended: Set<WorkId>, search: String) -> [Entry] {
        let matches: [WorkId]
        switch filter {
        case .notStarted: return []
        case .all: matches = []
        case .ready: matches = Array(ready.keys)
        case .active:
            matches = Array(attended) + states.compactMap { id, reports in
                reports.contains { report in
                    report.cachedAt == nil && (
                        report.value.primaryRun?.state == .running ||
                        report.value.primaryRun?.state == .waiting ||
                        report.value.sessions.contains(where: Self.isAttachable)
                    )
                } ? id : nil
            }
        }
        var visible: Set<WorkId> = []
        for id in matches {
            var next: WorkId? = id
            while let work = next, visible.insert(work).inserted {
                next = works[work]?.parentId
            }
        }
        var result: [Entry] = []
        func collect(_ id: WorkId, at depth: Int, ancestorMatches: Bool) {
            guard filter == .all || visible.contains(id), let work = works[id] else { return }
            let matches = ancestorMatches || work.title.localizedStandardContains(search)
                || work.shortName?.localizedStandardContains(search) == true
            let index = result.count
            result.append(Entry(work: work, depth: depth))
            for child in childIds[id] ?? [] { collect(child, at: depth + 1, ancestorMatches: matches) }
            if result.count == index + 1, !matches, !id.rawValue.localizedStandardContains(search) {
                result.removeLast()
            }
        }
        for root in rootIds { collect(root, at: 0, ancestorMatches: search.isEmpty) }
        return result
    }

    func sidebarTree(
        attended: Set<WorkId>, filter: WorkSidebarFilter, collapsed: Set<WorkId>, active: WorkId?
    ) -> [SidebarEntry] {
        memo.sidebarEntries(SidebarKey(attended: attended, filter: filter, collapsed: collapsed, active: active)) {
            computeSidebarTree(attended: attended, filter: filter, collapsed: collapsed, active: active)
        }
    }

    private func computeSidebarTree(
        attended: Set<WorkId>, filter: WorkSidebarFilter, collapsed: Set<WorkId>, active: WorkId?
    ) -> [SidebarEntry] {
        var result: [SidebarEntry] = []
        let machinesMatch: (String) -> Bool = { filter.machine == nil || $0 == filter.machine }

        func collect(_ id: WorkId, depth: Int, hidden: Bool) -> SidebarBranch? {
            guard let work = works[id] else { return nil }
            let reports = (states[id] ?? []).filter { machinesMatch($0.machine) }
            let signals = (attention[id] ?? []).filter { machinesMatch($0.machine) }
            let runReports = reports.filter { $0.cachedAt == nil && filter.run.matches($0.value.primaryRun?.state) }
            let machineMatches = filter.machine == nil || !reports.isEmpty
                || work.owner?.machineId.map(machinesMatch) == true
            let runMachines = Set(runReports.map(\.machine))
            let matchingSignals = (filter.run == .any || filter.run == .waiting)
                ? signals
                : signals.filter { runMachines.contains($0.machine) }
            let matches: Bool
            switch filter.run {
            case .done:
                matches = machineMatches && work.ended != nil
            case .waiting:
                matches = machineMatches && work.ended == nil && !signals.isEmpty
            case .running:
                // A Run that also waits on you is Waiting, as in `movingOrder`.
                matches = machineMatches && work.ended == nil && signals.isEmpty && !runReports.isEmpty
            case .stopped:
                matches = machineMatches && work.ended == nil && !runReports.isEmpty
            case .any:
                matches = machineMatches && work.ended == nil && attended.contains(id)
            case .idle:
                matches = machineMatches && work.ended == nil && attended.contains(id) && !runReports.isEmpty
            }
            let direct = SidebarBranch(
                attention: matches ? matchingSignals.max { $0.value.rank < $1.value.rank } : nil,
                running: matches ? runReports.first { $0.value.primaryRun?.state == .running } : nil,
                containsActive: id == active
            )
            let isCollapsed = collapsed.contains(id)
            let index = result.count
            // Reserve the row before its descendants. A branch without any
            // match removes its own slot after its children remove theirs.
            if !hidden {
                result.append(SidebarEntry(work: work, depth: depth, hasChildren: false, collapsed: false,
                                           hidesActive: false, attention: nil, running: nil, machine: nil))
            }
            var hasChildren = false
            var descendants = SidebarBranch()
            for child in childIds[id] ?? [] {
                if let branch = collect(child, depth: depth + 1, hidden: hidden || isCollapsed) {
                    hasChildren = true
                    descendants.include(branch)
                }
            }
            guard matches || hasChildren else {
                if !hidden { result.removeLast() }
                return nil
            }
            var branch = direct
            branch.include(descendants)
            let visible = isCollapsed ? branch : direct
            if !hidden {
                let machine = work.owner?.machineId.flatMap { machinesMatch($0) ? $0 : nil }
                    ?? attendedOwners[id]?.sorted().first(where: machinesMatch)
                    ?? direct.attention?.machine
                    ?? direct.running?.machine
                result[index] = SidebarEntry(work: work, depth: depth, hasChildren: hasChildren, collapsed: isCollapsed,
                    hidesActive: isCollapsed && descendants.containsActive, attention: visible.attention,
                    running: visible.running, machine: matches ? machine : nil)
            }
            return branch
        }
        for root in rootIds { _ = collect(root, depth: 0, hidden: false) }
        return result
    }

    func steerReach(for id: WorkId) -> SteerReach {
        let sessions = subtree(id).flatMap(workSessions).filter(Self.liveSession)
        let unconfirmed = machines.keys.sorted().compactMap { id -> MachineRef? in
            guard let machine = machines[id], !machine.stateReach.isLive else { return nil }
            return MachineRef(id: id, label: machine.label)
        }
        return SteerReach(sessions: sessions, unconfirmedMachines: unconfirmed)
    }

    func liveSessions(for selection: WorkPageSelection) -> [SessionAddress] {
        sessionAddresses(for: selection, includingCached: false, where: Self.liveSession)
    }

    func chatSessions(for selection: WorkPageSelection) -> [SessionAddress] {
        sessionAddresses(for: selection, includingCached: true) { _ in true }
    }

    func sessionStatus(at address: SessionAddress) -> Report<SessionStatus>? {
        sessionStatuses[address]
    }

    private func sessionAddresses(for selection: WorkPageSelection, includingCached: Bool,
                                  where includes: (Report<SessionStatus>) -> Bool) -> [SessionAddress] {
        let reports: [Report<SessionStatus>]
        switch selection {
        case .work(let id):
            reports = workSessions(id)
        case .workspace(let machine, _):
            guard let workspace = workspace(selection), includingCached || workspace.cachedAt == nil else { return [] }
            let candidates = workspace.value.workId.map(workSessions) ?? unboundSessions
            reports = candidates.filter { $0.machine == machine }
        case .session:
            reports = session(selection).map { [$0] } ?? []
        }
        var seen: Set<SessionAddress> = []
        return reports.filter(includes).compactMap { report in
            let address = SessionAddress(machine: report.machine, id: report.value.id)
            return seen.insert(address).inserted ? address : nil
        }
    }

    func liveSession(at address: SessionAddress) -> SessionStatus? {
        guard let report = sessionStatuses[address], Self.liveSession(report) else { return nil }
        return report.value
    }

    func hasLiveSession(_ address: SessionAddress) -> Bool {
        liveSession(at: address) != nil
    }

    func hasWakeableSession(_ address: SessionAddress) -> Bool {
        guard let report = sessionStatuses[address] else { return false }
        return report.cachedAt == nil && Self.isWakeable(report.value)
    }

    /// The Machine a selection lives on: its own, or the first Machine reporting the Work.
    func machine(for selection: WorkPageSelection) -> String? {
        switch selection {
        case .workspace(let machine, _), .session(let machine, _): machine
        case .work(let id): states[id]?.first?.machine
        }
    }

    func work(for address: SessionAddress) -> WorkId? {
        sessionWork[address]
    }

    func checkpoint(for work: WorkId) -> Report<Checkpoint>? {
        let reports = states[work] ?? []
        // Prefer a live current step over a cached one. Within the same
        // freshness, Machine order is stable and the composer names its choice.
        for cached in [false, true] {
            for report in reports where (report.cachedAt != nil) == cached {
                guard let step = report.value.primaryRun?.currentStepId,
                      let checkpoint = report.value.checkpoints.first(where: {
                          $0.runStepId == step && $0.answer == nil
                      }) else { continue }
                return report.withValue(checkpoint)
            }
        }
        return nil
    }

    private func workSessions(_ id: WorkId) -> [Report<SessionStatus>] {
        (states[id] ?? []).flatMap { report in
            report.value.sessions.map(report.withValue)
        }
    }

    private static func liveSession(_ report: Report<SessionStatus>) -> Bool {
        report.cachedAt == nil && isAttachable(report.value)
    }

    /// The server lists a `.closed` Session only when idle shutdown parked it
    /// and its Work still wants it; opening it wakes its process.
    static func isWakeable(_ session: SessionStatus) -> Bool {
        isAttachable(session) || session.state == .closed
    }

    static func isAttachable(_ session: SessionStatus) -> Bool {
        session.state == .active || session.state == .detached
    }

    private func subtree(_ root: WorkId) -> [WorkId] {
        var pending = [root]
        var seen: Set<WorkId> = []
        var result: [WorkId] = []
        while let id = pending.popLast() {
            guard seen.insert(id).inserted else { continue }
            result.append(id)
            pending.append(contentsOf: (childIds[id] ?? []).reversed())
        }
        return result
    }
}
