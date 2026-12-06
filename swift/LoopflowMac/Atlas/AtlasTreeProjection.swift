import Loopflow

enum AtlasFilter {
    case all, ready, running
}

struct AtlasTreeProjection {
    /// A payload remains attributable to the reporting Machine even when its
    /// Work appears on another Machine too. nil cachedAt means a live report.
    struct Report<Value> {
        let machine: MachineRef
        let cachedAt: Int64?
        let value: Value

        func map<Other>(_ transform: (Value) -> Other) -> Report<Other> {
            Report<Other>(machine: machine, cachedAt: cachedAt, value: transform(value))
        }
    }

    struct Row: Identifiable {
        let work: Work
        let children: [Row]
        var id: WorkId { work.id }
    }

    struct ReadyLine: Identifiable {
        enum ID: Hashable {
            case quota(String)
            case item(machine: String, key: String)
        }

        let id: ID
        var reports: [Report<ReadyItem>]
    }

    struct ActivityCounts {
        var running = 0
        var workspaces = 0
        var sessions = 0
    }

    struct SteerReach {
        let sessions: [Report<SessionStatus>]
        let unconfirmedMachines: [MachineRef]
    }

    private let machines: [String: MachineRef]
    private let machineStates: [String: Remote<MachineState>]
    private let works: [WorkId: Work]
    private let rootIds: [WorkId]
    private let childIds: [WorkId: [WorkId]]
    private(set) var states: [WorkId: [Report<WorkState>]] = [:]
    private(set) var ready: [WorkId: [Report<ReadyItem>]] = [:]
    private(set) var worklessReady: [ReadyLine] = []
    private(set) var unboundWorkspaces: [Report<Workspace>] = []
    private(set) var unboundSessions: [Report<SessionStatus>] = []

    init(works: [Work], machines: [String: MachineRef],
         states machineStates: [String: Remote<MachineState>],
         ready readyLists: [String: Remote<ReadyList>]) {
        self.machines = machines
        self.machineStates = machineStates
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
            if let state = Self.report(machineStates[id], machine: machines[id]) {
                for work in state.value.works {
                    states[work.workId, default: []].append(state.map { _ in work })
                }
                unboundWorkspaces += state.value.unboundWorkspaces.map { workspace in state.map { _ in workspace } }
                unboundSessions += state.value.unboundSessions.map { session in state.map { _ in session } }
            }
            guard let list = Self.report(readyLists[id], machine: machines[id]) else { continue }
            for item in list.value.items {
                let report = list.map { _ in item }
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

    /// Nearest first. A Repo is the node that declares the selected remote,
    /// irrespective of its depth or what kind of work it contains.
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

    func repository(for id: WorkId) -> Work? {
        if let work = works[id], work.remoteUrl != nil { return work }
        return ancestors(of: id).first { $0.remoteUrl != nil }
    }

    func rows(_ filter: AtlasFilter) -> [Row] {
        let matches: [WorkId]
        switch filter {
        case .all: matches = []
        case .ready: matches = Array(ready.keys)
        case .running:
            matches = states.compactMap { id, reports in
                reports.contains { $0.value.primaryRun?.state == .running } ? id : nil
            }
        }
        var visible: Set<WorkId> = []
        for id in matches {
            var next: WorkId? = id
            while let work = next, visible.insert(work).inserted {
                next = works[work]?.parentId
            }
        }
        func row(_ id: WorkId) -> Row? {
            guard filter == .all || visible.contains(id), let work = works[id] else { return nil }
            return Row(work: work, children: (childIds[id] ?? []).compactMap(row))
        }
        return rootIds.compactMap(row)
    }

    func rollup(for id: WorkId) -> [Report<ActivityCounts>] {
        var counts: [String: Report<ActivityCounts>] = [:]
        for work in subtree(id) {
            for state in states[work] ?? [] {
                guard let machine = state.machine.id else { continue }
                var value = counts[machine]?.value ?? ActivityCounts()
                value.running += state.value.primaryRun?.state == .running ? 1 : 0
                value.workspaces += state.value.workspaces.count
                value.sessions += state.value.sessions.count
                counts[machine] = state.map { _ in value }
            }
        }
        return counts.keys.sorted().compactMap { counts[$0] }
    }

    func steerReach(for id: WorkId) -> SteerReach {
        var sessions: [Report<SessionStatus>] = []
        for work in subtree(id) {
            for report in states[work] ?? [] where report.cachedAt == nil {
                for session in report.value.sessions where session.state == .active || session.state == .detached {
                    sessions.append(report.map { _ in session })
                }
            }
        }
        let unconfirmed = machines.keys.sorted().compactMap { id -> MachineRef? in
            if case .live = machineStates[id] { return nil }
            return machines[id]
        }
        return SteerReach(sessions: sessions, unconfirmedMachines: unconfirmed)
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

    private static func report<Value: Codable>(
        _ reading: Remote<Value>?, machine: MachineRef?
    ) -> Report<Value>? {
        guard let machine else { return nil }
        switch reading {
        case .live(let value): return Report(machine: machine, cachedAt: nil, value: value)
        case .cached(let at, let value): return Report(machine: machine, cachedAt: at, value: value)
        case .unreachable, nil: return nil
        }
    }
}
