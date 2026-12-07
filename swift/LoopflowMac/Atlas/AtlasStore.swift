import Foundation
import Loopflow
import Observation
import OSLog

enum AtlasCanvas: Equatable {
    case allWork, ready, page(AtlasSelection)
}

@MainActor @Observable
final class AtlasStore {
    private let transport: any AtlasTransport
    private let cache: AtlasSnapshotCache
    private let preferencesStore: DesktopPreferencesStore
    private let logger = Logger(subsystem: "studio.loopflow", category: "atlas")

    private var workList: WorkList?
    private(set) var machines: [String: AtlasMachine] = [:]
    @ObservationIgnored private var fleet: [String: AtlasMachine] = [:]
    private var stateRoster: Set<String>?
    private var confirmedOpen: [WorkId: Set<String>] = [:]
    private var pendingOpen: [WorkId: OpenChange] = [:]
    private var projectionGeneration = 0
    private(set) var navigationGeneration = 0
    @ObservationIgnored private var composers: [AtlasSelection: AtlasComposer] = [:]
    let notices = NoticeCenter()

    private struct OpenChange {
        let requestID = UUID().uuidString
        let owners: Set<String>
        var open: Bool
        var phase = Phase.sending

        enum Phase {
            case sending, observed, answered
        }
    }

    private(set) var projection: AtlasTreeProjection
    private(set) var workListError: String?
    private var stateError: String?
    private var readyError: String?
    var fleetError: String? { stateError ?? readyError }
    private(set) var canvas: AtlasCanvas
    var preferences: DesktopPreferences {
        didSet {
            guard preferences != oldValue else { return }
            do { try preferencesStore.save(preferences) }
            catch { logger.error("Could not save Atlas preferences: \(error.localizedDescription)") }
        }
    }

    init(transport: any AtlasTransport, directory: URL = WorkCache.homeDirectory) {
        self.transport = transport
        cache = AtlasSnapshotCache(directory: directory)
        preferencesStore = DesktopPreferencesStore(directory: directory)
        let savedPreferences = preferencesStore.load()
        preferences = savedPreferences
        canvas = savedPreferences.selection.map(AtlasCanvas.page) ?? .allWork

        let snapshot = cache.load()
        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        machines = cachedMachines
        fleet = cachedMachines
        confirmedOpen = Self.openReports(cachedMachines)
        projection = AtlasTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines)
    }

    /// The view owns this task. Cache publication has already happened in init.
    func observe() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.observeWorkList() }
            group.addTask { await self.observeFleet() }
            await group.waitForAll()
        }
    }

    func detail(for work: WorkId) async throws -> WorkDetail {
        try await transport.workDetail(work)
    }

    func routing(for work: WorkId) async throws -> [ConfigExplain] {
        try await transport.routing(for: work)
    }

    func usage(for work: WorkId) async throws -> UsageReport? {
        try await transport.usage(for: work)
    }

    func setAgent(_ agent: String?, for key: String, in work: WorkId) async throws -> ConfigExplain {
        try await transport.setAgent(agent, for: key, in: work)
    }

    func show(_ canvas: AtlasCanvas) {
        navigationGeneration += 1
        self.canvas = canvas
        if case .page(let selection) = canvas { preferences.selection = selection }
    }

    func composer(for selection: AtlasSelection) -> AtlasComposer {
        if let composer = composers[selection] { return composer }
        let composer = AtlasComposer()
        composers[selection] = composer
        return composer
    }

    var selectedOpenWork: WorkId? {
        guard case .page(.work(let id)) = canvas, openWork.contains(id) else { return nil }
        return id
    }

    var openWork: Set<WorkId> {
        pendingOpen.reduce(into: Set(confirmedOpen.keys)) { open, entry in
            if entry.value.open { open.insert(entry.key) }
            else { open.remove(entry.key) }
        }
    }

    func canSetOpen(_ work: WorkId) -> Bool {
        let change = pendingOpen[work]
        if change?.phase == .sending || change?.phase == .observed { return false }
        if let owners = confirmedOpen[work] ?? change?.owners, !owners.isEmpty {
            return owners.allSatisfy(isLive)
        }
        let reports = projection.states[work] ?? []
        if reports.isEmpty { return machines.values.contains { $0.stateReach.isLive } }
        return reports.contains { $0.cachedAt == nil }
    }

    @discardableResult func open(_ id: WorkId) -> Task<Void, Never>? {
        changeOpen(id, to: true)
    }

    @discardableResult func close(_ id: WorkId) -> Task<Void, Never>? {
        changeOpen(id, to: false)
    }

    private func changeOpen(_ id: WorkId, to open: Bool) -> Task<Void, Never>? {
        if let change = pendingOpen[id], change.phase != .answered { return nil }
        guard openWork.contains(id) != open else {
            if open { show(.page(.work(id))) }
            return nil
        }
        let previousCanvas = canvas
        let previousSelection = preferences.selection
        let previousChange = pendingOpen[id]
        let parent = projection.openAncestor(of: id, in: openWork)
        let change = OpenChange(owners: confirmedOpen[id] ?? previousChange?.owners ?? [], open: open)
        pendingOpen[id] = change
        if open {
            show(.page(.work(id)))
        } else if canvas == .page(.work(id)) {
            if let parent { show(.page(.work(parent.id))) }
            else {
                preferences.selection = nil
                show(.allWork)
            }
        }
        let navigation = navigationGeneration
        return Task {
            do {
                let openedAt = try await transport.setWorkOpen(id, open: open, requestID: change.requestID)
                finishOpen(id, requestID: change.requestID, open: openedAt != nil)
            } catch {
                guard let pending = pendingOpen[id], pending.requestID == change.requestID else { return }
                if (error as? ServerError)?.mayHaveHappened == true {
                    if pending.owners.isEmpty { pendingOpen[id] = nil }
                    else { finishOpen(id, requestID: change.requestID, open: open) }
                } else {
                    pendingOpen[id] = pending.phase == .observed ? nil : previousChange
                    if navigationGeneration == navigation && canvas != previousCanvas {
                        show(previousCanvas)
                        preferences.selection = previousSelection
                    }
                }
                let action = open ? "Open" : "Close"
                notices.post(Notice("\(action) · \(error.localizedDescription)"))
            }
        }
    }

    private func finishOpen(_ id: WorkId, requestID: String, open: Bool) {
        guard var change = pendingOpen[id], change.requestID == requestID else { return }
        if change.phase == .observed {
            pendingOpen[id] = nil
        } else {
            change.open = open
            change.phase = .answered
            pendingOpen[id] = change
        }
    }

    var readyCount: Int {
        projection.readyCount(open: openWork)
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await transport.run(id, on: machine)
    }

    func canBind(_ selection: AtlasSelection) -> Bool {
        switch selection {
        case .work: return false
        case .session(let machine, _):
            return projection.session(selection) != nil && isLive(machine)
        case .workspace(let machine, _):
            guard let workspace = projection.workspace(selection) else { return false }
            return workspace.value.workId == nil && isLive(machine)
        }
    }

    func bind(_ selection: AtlasSelection, to work: WorkId) async throws {
        guard canBind(selection), projection.work(work) != nil else {
            throw AtlasBindingUnavailable()
        }
        switch selection {
        case .work: throw AtlasBindingUnavailable()
        case .session(let machine, let id):
            _ = try await transport.bindSession(id, on: machine, to: work)
        case .workspace(let machine, let id):
            _ = try await transport.bindWorkspace(id, on: machine, to: work)
        }
        if canvas == .page(selection) { show(.page(.work(work))) }
    }

    func canOperateWorkspace(_ selection: AtlasSelection) -> Bool {
        guard case .workspace(let machine, _) = selection,
              let report = projection.workspace(selection) else { return false }
        return isLive(machine) && report.value.endedAt == nil
    }

    func workspaceDestinations(from selection: AtlasSelection) -> [String] {
        guard case .workspace(let source, _) = selection else { return [] }
        return machines.keys.filter { $0 != source && isLive($0) }.sorted { (machineName($0), $0) < (machineName($1), $1) }
    }

    func perform(_ action: AtlasWorkspaceAction, on selection: AtlasSelection) async throws -> Workspace {
        guard case .workspace(let source, let id) = selection,
              canOperateWorkspace(selection) else { throw AtlasWorkspaceUnavailable() }
        if case .move(let destination) = action {
            guard workspaceDestinations(from: selection).contains(destination) else { throw AtlasMachineUnavailable() }
        }
        let workspace = try await transport.perform(action, workspace: id, on: source)
        if case .move(let destination) = action, canvas == .page(selection) {
            show(.page(.workspace(machineId: destination, id: workspace.id)))
        }
        return workspace
    }

    func isLive(_ id: String) -> Bool {
        machines[id]?.stateReach.isLive == true
    }

    func reply(_ request: CheckpointReplyRequest, work: WorkId, requestID: String = UUID().uuidString) async throws -> CheckpointReplyResult {
        // Send the exact previewed generation, even if another answer is
        // already visible. The holder decides the CAS and names the winner.
        return try await transport.reply(request, work: work, requestID: requestID)
    }

    func machineName(_ id: String) -> String {
        machines[id]?.machine.map(atlasMachineName) ?? id
    }

    func machineFreshness(_ id: String) -> String {
        guard let machine = machines[id] else { return "awaiting report" }
        return machine.stateReach.freshness(observedAt: machine.state?.observedAt)
    }

    func canSteer(_ target: SteerTarget, on machine: String?) -> Bool {
        switch target {
        case .work(let work): return !projection.steerReach(for: work).sessions.isEmpty
        case .session(let id):
            guard let machine else { return false }
            return projection.hasLiveSession(.init(machine: machine, id: id))
        }
    }

    func previewSteer(_ target: SteerTarget) async throws -> SteerReaders? {
        try await transport.previewSteer(target)
    }

    func steerTask(_ target: SteerTarget, on machine: String?) -> WorkId? {
        switch target {
        case .work(let work): return work
        case .session(let id):
            guard let machine else { return nil }
            return projection.work(for: .init(machine: machine, id: id))
        }
    }

    func sendSteer(_ body: String, to target: SteerTarget, task: WorkId?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        let route: WorkId?
        if case .session = target { route = task }
        else { route = nil }
        return try await transport.sendSteer(body, to: target, task: route, delivery: delivery, requestID: requestID)
    }

    func observeSteer(_ id: String, task: String?) async -> AsyncThrowingStream<Steer, any Error> {
        await transport.observeSteer(id, task: task)
    }

    func retractSteer(_ id: String) async throws -> SteerRetraction {
        try await transport.retractSteer(id, requestID: UUID().uuidString)
    }

    func observeSession(_ address: AtlasTreeProjection.SessionAddress) async -> AsyncThrowingStream<Session, any Error> {
        await transport.observeSession(address.id, on: address.machine)
    }

    func attachment(for address: AtlasTreeProjection.SessionAddress) async throws -> AtlasTerminalAttachment? {
        guard projection.hasLiveSession(address) else { throw AtlasMachineUnavailable() }
        return try await transport.attachment(for: address.id, on: address.machine)
    }

    func openViewer(_ viewer: AtlasTerminalViewer, for address: AtlasTreeProjection.SessionAddress) async throws {
        guard projection.hasLiveSession(address) else { throw AtlasMachineUnavailable() }
        try await transport.openViewer(viewer, argv: ["lf", "session", "resume", address.id], on: address.machine)
    }

    private func observeWorkList() async {
        do {
            for try await reading in await transport.observeWorkList() {
                try Task.checkCancellation()
                workListError = reading.failure
                if let list = reading.current, list != workList {
                    workList = list
                    await rebuildProjection()
                    await persist { try await self.cache.saveWork(list) }
                }
            }
        } catch {
            if !Task.isCancelled { workListError = error.localizedDescription }
        }
    }

    private func observeFleet() async {
        for await update in await transport.observeFleet() {
            guard !Task.isCancelled else { break }
            var latest = fleet
            switch update {
            case .state(let reading):
                stateError = reading.failure
                if let rows = reading.current {
                    let roster = apply(rows, to: &latest, body: \.state, reach: \.stateReach, reference: \.machine)
                    stateRoster = roster
                    latest = latest.filter { roster.contains($0.key) }
                } else {
                    markCached(&latest, reach: \.stateReach)
                }
            case .ready(let reading):
                readyError = reading.failure
                if let rows = reading.current {
                    let seen = apply(rows, to: &latest, body: \.ready, reach: \.readyReach, reference: \.machine)
                    for id in latest.keys where !seen.contains(id) {
                        let at = latest[id]?.ready?.observedAt
                        latest[id]?.readyReach = .cached(at: at)
                    }
                    if let stateRoster { latest = latest.filter { stateRoster.contains($0.key) } }
                } else {
                    markCached(&latest, reach: \.readyReach)
                }
            }
            guard latest != fleet else { continue }
            fleet = latest
            await rebuildProjection()
            await persist { try await self.cache.saveMachines(latest) }
        }
        var cached = fleet
        markCached(&cached, reach: \.stateReach)
        markCached(&cached, reach: \.readyReach)
        fleet = cached
        await rebuildProjection()
    }

    private func apply<Value>(_ rows: [Remote<Value>], to machines: inout [String: AtlasMachine],
                              body: WritableKeyPath<AtlasMachine, Value?>,
                              reach: WritableKeyPath<AtlasMachine, AtlasMachine.Reach>,
                              reference: KeyPath<Value, MachineRef>) -> Set<String> {
        var roster: Set<String> = []
        for row in rows {
            let machine = AtlasMachine.reference(in: row, body: reference)
            guard let id = machine.id else { continue }
            roster.insert(id)
            machines[id, default: AtlasMachine()].apply(row, to: body, reach: reach, reference: machine)
        }
        return roster
    }

    private func markCached(_ machines: inout [String: AtlasMachine],
                            reach: WritableKeyPath<AtlasMachine, AtlasMachine.Reach>) {
        for id in machines.keys where machines[id]?[keyPath: reach] == .live {
            machines[id]?[keyPath: reach] = .cached(at: nil)
        }
    }

    private static func openReports(_ machines: [String: AtlasMachine]) -> [WorkId: Set<String>] {
        var open: [WorkId: Set<String>] = [:]
        for (id, machine) in machines {
            for row in machine.state?.works ?? [] where row.open {
                open[row.workId, default: []].insert(id)
            }
        }
        return open
    }

    private func reconcileOpen(with latest: [String: AtlasMachine]) {
        let open = Self.openReports(latest)
        defer { confirmedOpen = open }
        guard !pendingOpen.isEmpty else { return }
        // A fleet frame can repeat held peer bodies. Before an answer only a
        // transition of this Work is evidence. Once answered, a new live
        // report from its known owner replaces the answer regardless of value.
        let fresh = Set(latest.compactMap { id, machine in
            machine.stateReach.isLive && (!isLive(id) || machine.state != machines[id]?.state) ? id : nil
        })
        for (work, change) in pendingOpen {
            let before = confirmedOpen[work] ?? []
            let after = open[work] ?? []
            let transitioned = !fresh.intersection(before.symmetricDifference(after)).isEmpty
            // A first Open can learn its owner when a held open report turns
            // live, even though the set of Machines reporting open is unchanged.
            let ownerReported = !fresh.isDisjoint(with: change.owners.isEmpty ? after : change.owners)
            switch change.phase {
            case .sending where transitioned || (change.owners.isEmpty && ownerReported):
                pendingOpen[work]?.phase = .observed
            case .answered where transitioned || ownerReported:
                pendingOpen[work] = nil
            default: break
            }
        }
    }

    private func rebuildProjection() async {
        projectionGeneration += 1
        let generation = projectionGeneration
        let works = workList?.works ?? []
        let machines = fleet
        let next = await Task.detached(priority: .userInitiated) {
            AtlasTreeProjection(works: works, machines: machines)
        }.value
        guard generation == projectionGeneration else { return }
        reconcileOpen(with: machines)
        self.machines = machines
        projection = next
    }

    private func persist(_ write: () async throws -> Void) async {
        do { try await write() }
        catch { logger.error("Could not save Atlas snapshot: \(error.localizedDescription)") }
    }
}

extension WorkLink.Target {
    func atlasWorkID(using query: RegistryQuery) async throws -> WorkId {
        switch kind {
        case .task:
            if let taskId { return WorkId(taskId) }
        case .repository:
            if let repositoryId { return WorkId(repositoryId) }
        case .wave:
            if let wave { return try await query.workDetail(directory: repositoryPath, work: wave).work.id }
        }
        throw RegistryQueryError("The link does not name a Work Page.")
    }
}

private struct AtlasBindingUnavailable: LocalizedError {
    var errorDescription: String? { "Binding requires a live Machine and an unbound Session or Workspace." }
}

private struct AtlasMachineUnavailable: LocalizedError {
    var errorDescription: String? { "The target Machine is not live." }
}


private struct AtlasWorkspaceUnavailable: LocalizedError {
    var errorDescription: String? { "Workspace actions require a live checkout." }
}
