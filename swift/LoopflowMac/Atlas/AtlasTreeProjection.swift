import Loopflow

enum AtlasFilter {
    case all, ready, running, active, notStarted
}

struct AtlasTreeProjection: Sendable {
    /// A payload remains attributable to the reporting Machine even when its
    /// Work appears on another Machine too. nil cachedAt means a live report.
    struct Report<Value: Sendable>: Sendable {
        let machine: MachineRef
        let cachedAt: Int64?
        let value: Value

        func withValue<Other: Sendable>(_ value: Other) -> Report<Other> {
            Report<Other>(machine: machine, cachedAt: cachedAt, value: value)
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

    struct ReadyLine: Identifiable, Sendable {
        enum ID: Hashable, Sendable {
            case quota(String)
            case item(machine: String, key: String)
        }

        let id: ID
        var reports: [Report<ReadyItem>]
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private let machines: [String: AtlasMachine]
    private var sessionStatuses: [SessionAddress: Report<SessionStatus>] = [:]
    var retainedSessions: Set<SessionAddress> { Set(sessionStatuses.keys) }
    private var sessionWork: [SessionAddress: WorkId] = [:]
    private let works: [WorkId: Work]
    private let rootIds: [WorkId]
    private let childIds: [WorkId: [WorkId]]
    private(set) var states: [WorkId: [Report<WorkState>]] = [:]
    private(set) var ready: [WorkId: [Report<ReadyItem>]] = [:]
    private(set) var worklessReady: [ReadyLine] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []
    private var workspaces: [String: [WorkspaceId: Report<Workspace>]] = [:]

    init(works: [Work], machines: [String: AtlasMachine]) {
        self.machines = machines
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

        var quotaLines: [String: Int] = [:]
        for id in machines.keys.sorted() {
            guard let machine = machines[id], let reference = machine.machine else { continue }
            if let body = machine.state {
                let state = Report(machine: reference, cachedAt: machine.stateReach.cachedAt(observedAt: body.observedAt),
                                   value: body)
                for session in body.unboundSessions where Self.isAttachable(session) {
                    let address = SessionAddress(machine: id, id: session.id)
                    sessionStatuses[address] = state.withValue(session)
                }
                for work in state.value.works {
                    states[work.workId, default: []].append(state.withValue(work))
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
            }
            guard let body = machine.ready else { continue }
            let list = Report(machine: reference, cachedAt: machine.readyReach.cachedAt(observedAt: body.observedAt),
                              value: body)
            for item in body.items {
                let report = list.withValue(item)
                switch item.kind {
                case .checkpoint, .landingBlocked:
                    if let work = item.workId, self.works[work] != nil {
                        ready[work, default: []].append(report)
                    } else {
                        worklessReady.append(ReadyLine(id: .item(machine: id, key: item.key), reports: [report]))
                    }
                case .quotaLimit:
                    if let line = quotaLines[item.key] {
                        worklessReady[line].reports.append(report)
                    } else {
                        quotaLines[item.key] = worklessReady.count
                        worklessReady.append(ReadyLine(id: .quota(item.key), reports: [report]))
                    }
                }
            }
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
        return unboundSessions.first { $0.machine.id == machine && $0.value.id == id }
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

    func openAncestor(of id: WorkId, in open: Set<WorkId>) -> Work? {
        ancestors(of: id).first { open.contains($0.id) }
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

    func readyReports(for id: WorkId, open: Set<WorkId>) -> [Report<ReadyItem>] {
        let reports = ready[id] ?? []
        guard open.contains(id) else { return reports }
        return reports.filter { $0.value.checkpoint == nil }
    }

    func reportedCheckpoints(for id: WorkId) -> [Report<Checkpoint>] {
        (ready[id] ?? []).compactMap { report in
            report.value.checkpoint.map(report.withValue)
        }
    }

    func readyCount(open: Set<WorkId>) -> Int {
        worklessReady.count + ready.keys.reduce(0) { $0 + readyReports(for: $1, open: open).count }
    }

    func entries(_ filter: AtlasFilter, open: Set<WorkId> = [], search: String = "") -> [Entry] {
        let matches: [WorkId]
        switch filter {
        case .notStarted: return []
        case .all: matches = []
        case .ready: matches = ready.keys.filter { !readyReports(for: $0, open: open).isEmpty }
        case .running:
            matches = states.compactMap { id, reports in
                reports.contains { $0.value.primaryRun?.state == .running } ? id : nil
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
            return machine.machine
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
            reports = candidates.filter { $0.machine.id == machine }
        case .session:
            reports = session(selection).map { [$0] } ?? []
        }
        var seen: Set<SessionAddress> = []
        return reports.filter(Self.liveSession).compactMap { report in
            guard let machine = report.machine.id else { return nil }
            let address = SessionAddress(machine: machine, id: report.value.id)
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
                          $0.runStepId == step && $0.answeredAt == nil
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

private extension ReadyItem {
    var checkpoint: Checkpoint? {
        guard case .checkpoint(let checkpoint) = kind else { return nil }
        return checkpoint
    }
}
