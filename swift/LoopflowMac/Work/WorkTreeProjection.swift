import Foundation
import Loopflow

enum WorkStatusFilter: String, CaseIterable, Codable, Sendable {
    case all, waiting, working, stopped, idle, done

    var title: String { rawValue.capitalized }

    init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        let spelling = try value.decode(String.self)
        switch spelling {
        case "any": self = .all
        case "running": self = .working
        default:
            guard let filter = Self(rawValue: spelling) else {
                throw DecodingError.dataCorruptedError(in: value, debugDescription: "Unknown Work status filter")
            }
            self = filter
        }
    }
}

enum WaitingItem: Identifiable, Sendable {
    case stop(WaitingStop)
    case landing(work: WorkId, machine: String, workspace: WorkspaceId, sentence: String)

    enum ID: Hashable, Sendable {
        case stop(WaitingStop.ID)
        case landing(machine: String, workspace: WorkspaceId)
    }

    var id: ID {
        switch self {
        case .stop(let stop): .stop(stop.id)
        case .landing(_, let machine, let workspace, _): .landing(machine: machine, workspace: workspace)
        }
    }

    var work: WorkId {
        switch self {
        case .stop(let stop): stop.work
        case .landing(let work, _, _, _): work
        }
    }

    var machine: String {
        switch self {
        case .stop(let stop): stop.machine
        case .landing(_, let machine, _, _): machine
        }
    }

    var sentence: String {
        switch self {
        case .stop(let stop): stop.checkpoint.question
        case .landing(_, _, _, let sentence): sentence
        }
    }
}

struct WorkSidebarFilter: Codable, Equatable, Sendable {
    var run = WorkStatusFilter.all
    var machine: String?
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
        let execution: Report<WorkExecution>?
        let machine: String?
        var id: WorkId { work.id }
    }

    private struct SidebarBranch {
        var execution: Report<WorkExecution>?
        var containsActive = false

        mutating func include(_ child: Self) {
            if let candidate = child.execution,
               execution.map({ $0.value.statusPriority < candidate.value.statusPriority }) ?? true {
                execution = candidate
            }
            containsActive = containsActive || child.containsActive
        }
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private struct EntryKey: Hashable {
        let filter: WorkStatusFilter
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
    private(set) var waiting: [WaitingItem] = []
    private var waitingRanges: [WorkId: Range<Int>] = [:]
    /// Live, unended Work that is running and asks nothing of the person, in tree order.
    private(set) var workingOrder: [WorkId] = []
    private(set) var providerLimits: [Report<ProviderLimit>] = []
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
        }
        var seen: Set<WaitingItem.ID> = []
        for entry in entries(.all) where entry.work.ended == nil {
            let start = waiting.count
            for report in states[entry.id] ?? [] where report.cachedAt == nil && report.value.status == .waiting {
                for checkpoint in report.value.checkpoints where checkpoint.answer == nil && checkpoint.addressee == .person {
                    let item = WaitingItem.stop(WaitingStop(machine: report.machine, work: entry.id, checkpoint: checkpoint))
                    if seen.insert(item.id).inserted { waiting.append(item) }
                }
                for workspace in report.value.workspaces where workspace.endedAt == nil {
                    guard let landing = workspace.landing, landing.state == .blocked else { continue }
                    let item = WaitingItem.landing(work: entry.id, machine: report.machine, workspace: workspace.id,
                                                  sentence: landing.sentence)
                    if seen.insert(item.id).inserted { waiting.append(item) }
                }
            }
            if start < waiting.count { waitingRanges[entry.id] = start..<waiting.count }
            if status(for: entry.id)?.status == .working { workingOrder.append(entry.id) }
        }
    }

    func waitingItems(for work: WorkId) -> ArraySlice<WaitingItem> {
        waitingRanges[work].map { waiting[$0] } ?? []
    }

    func status(for id: WorkId) -> WorkExecution? {
        execution(for: id, machine: nil)?.value
    }

    private func execution(for id: WorkId, machine: String?) -> Report<WorkExecution>? {
        guard let work = works[id], work.ended == nil else { return nil }
        return states[id]?.lazy.filter { $0.cachedAt == nil && (machine == nil || $0.machine == machine) }
            .max { $0.value.statusPriority < $1.value.statusPriority }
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

    func entries(_ filter: WorkStatusFilter, search: String = "") -> [Entry] {
        memo.entries(EntryKey(filter: filter, search: search)) {
            computeEntries(filter, search: search)
        }
    }

    /// Entry-list walks since this projection was built; tests read it.
    var entryWalks: Int { memo.walks }

    private func computeEntries(_ filter: WorkStatusFilter, search: String) -> [Entry] {
        let matches: [WorkId] = switch filter {
        case .all: []
        case .waiting: Array(waitingRanges.keys)
        case .working: workingOrder
        case .stopped: states.keys.filter { status(for: $0)?.status == .stopped }
        case .idle: states.keys.filter { status(for: $0)?.status == .idle }
        case .done: works.values.filter { $0.ended != nil }.map(\.id)
        }
        let matching = Set(matches)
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
            if result.count == index + 1 {
                let matchesSearch = matches || id.rawValue.localizedStandardContains(search)
                if !matchesSearch || (filter != .all && !matching.contains(id)) {
                    result.removeLast()
                }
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
            let state = execution(for: id, machine: filter.machine)
            let machineMatches = filter.machine == nil || !reports.isEmpty
                || work.owner?.machineId.map(machinesMatch) == true
            let matches: Bool
            switch filter.run {
            case .done:
                matches = machineMatches && work.ended != nil
            case .waiting:
                matches = waitingItems(for: id).contains { machinesMatch($0.machine) }
            case .working:
                matches = state?.value.status == .working
            case .stopped:
                matches = state?.value.status == .stopped
            case .all:
                matches = machineMatches && work.ended == nil && attended.contains(id)
            case .idle:
                matches = attended.contains(id) && state?.value.status == .idle
            }
            let direct = SidebarBranch(execution: matches ? state : nil, containsActive: id == active)
            let isCollapsed = collapsed.contains(id)
            let index = result.count
            // Reserve the row before its descendants. A branch without any
            // match removes its own slot after its children remove theirs.
            if !hidden {
                result.append(SidebarEntry(work: work, depth: depth, hasChildren: false, collapsed: false,
                                           hidesActive: false, execution: nil, machine: nil))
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
                    ?? direct.execution?.machine
                result[index] = SidebarEntry(work: work, depth: depth, hasChildren: hasChildren, collapsed: isCollapsed,
                    hidesActive: isCollapsed && descendants.containsActive, execution: visible.execution,
                    machine: matches ? machine : nil)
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
        let sessions = sessionAddresses(for: selection, includingCached: true) { _ in true }
        guard case .work(let id) = selection else { return sessions }
        let primary = (states[id] ?? []).filter { $0.cachedAt == nil }.compactMap { report in
            report.value.primarySessionId.map { SessionAddress(machine: report.machine, id: $0) }
        }.first(where: sessions.contains) ?? sessions.first { sessionStatuses[$0]?.cachedAt == nil }
        guard let primary else { return sessions }
        return [primary] + sessions.filter { $0 != primary }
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

    func answeringCheckpoint(for work: WorkId, selected: WaitingStop.ID? = nil) -> Report<Checkpoint>? {
        for item in waitingItems(for: work) {
            guard case .stop(let stop) = item, selected == nil || stop.id == selected else { continue }
            return Report(machine: stop.machine, label: machines[stop.machine]?.label ?? stop.machine,
                          cachedAt: nil, value: stop.checkpoint)
        }

        // The existing answering surface can hold a reply while a Machine is
        // offline. Cached evidence stays out of the live Waiting index.
        guard let entry = works[work], entry.ended == nil else { return nil }
        for report in states[work] ?? [] where report.cachedAt != nil && report.value.status == .waiting {
            for checkpoint in report.value.checkpoints where checkpoint.answer == nil && checkpoint.addressee == .person {
                let stop = WaitingStop(machine: report.machine, work: work, checkpoint: checkpoint)
                if selected == nil || stop.id == selected { return report.withValue(checkpoint) }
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
