import Foundation
import Loopflow

enum AtlasFilter: Hashable {
    case all, ready, running, active, notStarted
}

struct AtlasTreeProjection: Sendable {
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

    struct SessionAddress: Hashable, Sendable {
        let machine: String
        let id: String
    }

    struct Entry: Identifiable {
        let work: Work
        let depth: Int
        var id: WorkId { work.id }
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private struct EntryKey: Hashable {
        let filter: AtlasFilter?
        let open: Set<WorkId>
        let search: String
    }

    private final class EntryMemo: @unchecked Sendable {
        private let lock = NSLock()
        private var lists: [EntryKey: [Entry]] = [:]
        private(set) var walks = 0

        init(carrying lists: [EntryKey: [Entry]] = [:]) { self.lists = lists }

        /// Lists that read only the Work tree, so a Machine frame leaves them valid.
        var machineIndependent: [EntryKey: [Entry]] {
            lock.lock(); defer { lock.unlock() }
            return lists.filter { $0.key.filter == nil || $0.key.filter == .all }
        }

        func entries(_ key: EntryKey, compute: () -> [Entry]) -> [Entry] {
            lock.lock(); defer { lock.unlock() }
            if let list = lists[key] { return list }
            let list = compute()
            walks += 1
            lists[key] = list
            return list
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
    private(set) var openOwners: [WorkId: Set<String>] = [:]
    private(set) var ready: [WorkId: [Report<WorkExecution>]] = [:]
    private(set) var providerLimits: [Report<ProviderLimit>] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []
    private var workspaces: [String: [WorkspaceId: Report<Workspace>]] = [:]

    /// `carrying` names the previous projection; when it was built from the same
    /// Works, its Work-tree-only entry lists are reused instead of re-walked.
    init(works: [Work], machines: [String: MachineReport], carrying previous: AtlasTreeProjection? = nil) {
        self.machines = machines
        self.sourceWorks = works
        memo = EntryMemo(carrying: previous?.sourceWorks == works ? previous!.memo.machineIndependent : [:])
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
            for session in body.unboundSessions where Self.isAttachable(session) {
                let address = SessionAddress(machine: id, id: session.id)
                sessionStatuses[address] = state.withValue(session)
            }
            for work in state.value.works {
                let report = state.withValue(work)
                states[work.workId, default: []].append(report)
                if work.watching { openOwners[work.workId, default: []].insert(id) }
                if work.status == .ready { ready[work.workId, default: []].append(report) }
                for session in work.sessions where Self.isAttachable(session) {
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
    }

    func work(_ id: WorkId) -> Work? { works[id] }

    func children(of id: WorkId) -> [Work] {
        (childIds[id] ?? []).compactMap { works[$0] }
    }

    func workspace(_ selection: AtlasSelection) -> Report<Workspace>? {
        guard case .workspace(let machine, let id) = selection else { return nil }
        return workspaces[machine]?[id]
    }

    func session(_ selection: AtlasSelection) -> Report<SessionStatus>? {
        guard case .session(let machine, let id) = selection else { return nil }
        return unboundSessions.first { $0.machine == machine && $0.value.id == id }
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

    func reporting(to id: WorkId, open: Set<WorkId>) -> [Work] {
        // Do not cross into another open Work's reporting scope.
        var pending = Array((childIds[id] ?? []).reversed())
        var result: [Work] = []
        while let child = pending.popLast(), let work = works[child] {
            guard !open.contains(child) else { continue }
            result.append(work)
            pending.append(contentsOf: (childIds[child] ?? []).reversed())
        }
        return result
    }

    func reportedCheckpoints(for id: WorkId) -> [Report<Checkpoint>] {
        (states[id] ?? []).flatMap { report in
            report.value.checkpoints.filter { $0.answer == nil }.map(report.withValue)
        }
    }

    /// One walk per (filter, open, search) per projection; views read the
    /// same list on every body evaluation until the projection is replaced.
    func entries(_ filter: AtlasFilter, open: Set<WorkId> = [], search: String = "") -> [Entry] {
        memo.entries(EntryKey(filter: filter, open: open, search: search)) {
            computeEntries(filter, open: open, search: search)
        }
    }

    /// Entry-list walks since this projection was built; tests read it.
    var entryWalks: Int { memo.walks }

    private func computeEntries(_ filter: AtlasFilter, open: Set<WorkId>, search: String) -> [Entry] {
        let matches: [WorkId]
        switch filter {
        case .notStarted: return []
        case .all: matches = []
        case .ready: matches = Array(ready.keys)
        case .running:
            matches = states.compactMap { id, reports in
                reports.contains { $0.value.status == .running } ? id : nil
            }
        case .active:
            matches = Array(open) + states.compactMap { id, reports in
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

    func openEntries(_ open: Set<WorkId>) -> [Entry] {
        guard !open.isEmpty else { return [] }
        return memo.entries(EntryKey(filter: nil, open: open, search: "")) { computeOpenEntries(open) }
    }

    private func computeOpenEntries(_ open: Set<WorkId>) -> [Entry] {
        var result: [Entry] = []
        // Only open Work gets a row. Closed ancestors don't add indentation.
        func collect(_ id: WorkId, at depth: Int) {
            guard let work = works[id] else { return }
            let isOpen = open.contains(id)
            if isOpen { result.append(Entry(work: work, depth: depth)) }
            for child in childIds[id] ?? [] { collect(child, at: depth + (isOpen ? 1 : 0)) }
        }
        for root in rootIds { collect(root, at: 0) }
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

    func liveSessions(for selection: AtlasSelection) -> [SessionAddress] {
        let reports: [Report<SessionStatus>]
        switch selection {
        case .work(let id):
            reports = workSessions(id)
        case .workspace(let machine, _):
            guard let workspace = workspace(selection), workspace.cachedAt == nil else { return [] }
            let candidates = workspace.value.workId.map(workSessions) ?? unboundSessions
            reports = candidates.filter { $0.machine == machine }
        case .session:
            reports = session(selection).map { [$0] } ?? []
        }
        var seen: Set<SessionAddress> = []
        return reports.filter(Self.liveSession).compactMap { report in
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
