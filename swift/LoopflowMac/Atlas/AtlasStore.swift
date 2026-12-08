import Foundation
import Loopflow
import Observation
import OSLog

@MainActor @Observable
final class AtlasStore {
    private let transport: any AtlasTransport
    private let cache: AtlasSnapshotCache
    private let preferencesStore: DesktopPreferencesStore
    private let logger = Logger(subsystem: "studio.loopflow", category: "atlas")

    private var workList: WorkList?
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    private var pendingOpen: [WorkId: OpenChange] = [:]
    private var projectionGeneration = 0
    private(set) var navigationGeneration = 0
    private(set) var searchRequest = 0
    let switcher = MRUSwitcherController()
    @ObservationIgnored private var visitFocus: AtlasVisit.Focus?
    @ObservationIgnored private var scrollOffsetY: Double
    @ObservationIgnored private var programStatuses: [AtlasTreeProjection.SessionAddress: ProgramStatusState] = [:]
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
    private(set) var localMachineId: String?
    private(set) var workListError: String?
    private(set) var fleetError: String?
    var canvas: AtlasCanvas { restoringVisit.canvas }
    var restoringVisit: AtlasVisit { preferences.visits.current }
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
        visitFocus = savedPreferences.visits.current.focus
        scrollOffsetY = savedPreferences.visits.current.scrollOffsetY

        let snapshot = cache.load()
        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        fleet = cachedMachines
        projection = AtlasTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines)
    }

    /// The view owns this task. Cache publication has already happened in init.
    func observe() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.observeWorkTreeScope() }
            group.addTask { await self.observeFleet() }
            group.addTask { await self.identifyLocalMachine() }
            await group.waitForAll()
        }
    }

    private func identifyLocalMachine() async {
        localMachineId = try? await transport.localMachine()
    }

    var sidebarEntries: [AtlasTreeProjection.SidebarEntry] {
        let active: WorkId? = switch canvas {
        case .page(.work(let id)): id
        case .page(let selection): projection.workID(for: selection)
        default: nil
        }
        var filter = preferences.sidebarFilter
        if machines.count <= 1 { filter.machine = nil }
        return projection.sidebarTree(open: openWork, filter: filter, collapsed: preferences.collapsedWork, active: active)
    }

    var navigationTargets: [AtlasSelection] {
        sidebarEntries.map { .work($0.id) }
    }

    func toggleSidebarBranch(_ id: WorkId) {
        if preferences.collapsedWork.contains(id) {
            preferences.collapsedWork.remove(id)
        } else {
            preferences.collapsedWork.insert(id)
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

    func show(_ canvas: AtlasCanvas, focus: AtlasVisit.Focus? = nil) {
        navigationGeneration += 1
        guard canvas != self.canvas || focus != nil else { return }
        var log = capturedVisits
        log.record(AtlasVisit(canvas: canvas, focus: focus))
        restore(log)
    }

    func search() {
        show(.allWork)
        searchRequest += 1
    }

    func noteFocus(_ focus: AtlasVisit.Focus, on canvas: AtlasCanvas) {
        if canvas == self.canvas { visitFocus = focus }
    }

    func noteScroll(_ offset: Double, on canvas: AtlasCanvas) {
        if canvas == self.canvas { scrollOffsetY = offset }
    }

    func saveViewport() { preferences.visits = capturedVisits }

    func canStep(_ direction: AtlasHistoryDirection) -> Bool {
        direction == .back ? preferences.visits.canGoBack : preferences.visits.canGoForward
    }

    func step(_ direction: AtlasHistoryDirection) {
        var log = capturedVisits
        guard log.step(direction) else { return }
        navigationGeneration += 1
        restore(log)
    }

    var recent: [AtlasSelection] { preferences.visits.recent }

    func openRecentPicker() {
        switcher.open(.picker, recent: recent, current: canvas.selection)
    }

    func jumpToAttention() {
        let order = projection.attentionOrder
        guard let first = order.first else { return }
        let current = canvas.selection.flatMap(projection.workID)
        let next = current.flatMap { order.firstIndex(of: $0) }.map { order[($0 + 1) % order.count] } ?? first
        guard let signal = projection.attention[next]?.min(by: { $0.value < $1.value }) else { return }
        let focus: AtlasVisit.Focus = switch signal.value {
        case .reply: projection.checkpoint(for: next).map { $0.cachedAt == nil } == true ? .composer : .page
        case .prompt(let session), .stopped(_, .some(let session)): .terminal(session)
        case .stopped: .page
        }
        show(.page(.work(next)), focus: focus)
    }

    func observeProgramStatuses(_ statuses: [AtlasTreeProjection.SessionAddress: ProgramStatusState]) async {
        guard statuses != programStatuses else { return }
        programStatuses = statuses
        await rebuildProjection()
    }

    private var capturedVisits: AtlasVisitLog {
        var log = preferences.visits
        log.updateCurrent(focus: visitFocus, scrollOffsetY: scrollOffsetY)
        return log
    }

    private func restore(_ log: AtlasVisitLog) {
        visitFocus = log.current.focus
        scrollOffsetY = log.current.scrollOffsetY
        preferences.visits = log
    }

    func composer(for selection: AtlasSelection) -> AtlasComposer {
        if let composer = composers[selection] { return composer }
        let composer = AtlasComposer()
        composers[selection] = composer
        return composer
    }

    var selectedOpenWork: WorkId? {
        guard case .page(.work(let id)) = canvas, isOpen(id) else { return nil }
        return id
    }

    func isOpen(_ id: WorkId) -> Bool {
        pendingOpen[id]?.open ?? (projection.openOwners[id] != nil)
    }

    func openAncestor(of id: WorkId) -> Work? {
        projection.ancestors(of: id).first { isOpen($0.id) }
    }

    var openWork: Set<WorkId> {
        pendingOpen.reduce(into: Set(projection.openOwners.keys)) { open, entry in
            if entry.value.open { open.insert(entry.key) }
            else { open.remove(entry.key) }
        }
    }

    func canSetOpen(_ work: WorkId) -> Bool {
        if let change = pendingOpen[work], change.phase != .answered { return false }
        let owners = openOwners(for: work)
        if !owners.isEmpty {
            return owners.allSatisfy(isLive)
        }
        let reports = projection.states[work] ?? []
        if reports.isEmpty { return machines.values.contains { $0.stateReach.isLive } }
        return reports.contains { $0.cachedAt == nil }
    }

    private func openOwners(for work: WorkId) -> Set<String> {
        if let owner = projection.work(work)?.owner?.machineId { return [owner] }
        return projection.openOwners[work] ?? pendingOpen[work]?.owners ?? []
    }

    @discardableResult func open(_ id: WorkId) -> Task<Void, Never>? {
        changeOpen(id, to: true)
    }

    @discardableResult func close(_ id: WorkId) -> Task<Void, Never>? {
        changeOpen(id, to: false)
    }

    private func changeOpen(_ id: WorkId, to open: Bool) -> Task<Void, Never>? {
        if let change = pendingOpen[id], change.phase != .answered { return nil }
        guard isOpen(id) != open else {
            if open { show(.page(.work(id))) }
            return nil
        }
        let previousVisits = capturedVisits
        let previousChange = pendingOpen[id]
        let change = OpenChange(owners: openOwners(for: id), open: open)
        pendingOpen[id] = change
        if open {
            show(.page(.work(id)))
        } else if canvas == .page(.work(id)) {
            if let parent = openAncestor(of: id) { show(.page(.work(parent.id))) }
            else { show(.allWork) }
        }
        let navigation = navigationGeneration
        return Task {
            do {
                let execution = try await transport.setWorkOpen(id, open: open, requestID: change.requestID)
                finishOpen(id, requestID: change.requestID, open: execution.watching)
            } catch {
                guard let pending = pendingOpen[id], pending.requestID == change.requestID else { return }
                if (error as? ServerError)?.mayHaveHappened == true {
                    if pending.owners.isEmpty { pendingOpen[id] = nil }
                    else { finishOpen(id, requestID: change.requestID, open: open) }
                } else {
                    pendingOpen[id] = pending.phase == .observed ? nil : previousChange
                    if navigationGeneration == navigation && canvas != previousVisits.current.canvas {
                        navigationGeneration += 1
                        restore(previousVisits)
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
        projection.ready.count
    }

    func run(_ id: RunId, on machine: String) async throws -> Run {
        try await transport.run(id, on: machine)
    }

    func canBind(_ selection: AtlasSelection) -> Bool {
        switch selection {
        case .work: return false
        case .session(let machine, _):
            return projection.session(selection) != nil && projection.workID(for: selection) == nil && isLive(machine)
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
            try await transport.bindSession(id, on: machine, to: work)
        case .workspace(let machine, let id):
            try await transport.bindWorkspace(id, on: machine, to: work)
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
        machines[id]?.label ?? id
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

    func previewSteer(_ target: SteerTarget, on machine: String?) async throws -> SteerReaders? {
        try await transport.previewSteer(target, on: machine)
    }

    func sendSteer(_ body: String, to target: SteerTarget, on machine: String?,
                   delivery: SteerDeliveryMode, requestID: String) async throws -> SteerReceipt {
        let task: WorkId?
        if case .session(let id) = target, let machine {
            task = projection.work(for: .init(machine: machine, id: id))
        } else {
            task = nil
        }
        return try await transport.sendSteer(body, to: target, task: task, on: machine, delivery: delivery, requestID: requestID)
    }

    func observeSteer(_ id: String, on machine: String?) async -> AsyncThrowingStream<Steer, any Error> {
        await transport.observeSteer(id, on: machine)
    }

    func retractSteer(_ id: String, on machine: String?) async throws -> SteerRetraction {
        try await transport.retractSteer(id, on: machine, requestID: UUID().uuidString)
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
        try await transport.openViewer(viewer, session: address.id, on: address.machine)
    }

    private func observeWorkTreeScope() async {
        var scope: Bool?
        var reader: Task<Void, Never>?
        let scopes = Observations { self.preferences.sidebarFilter.run == .done }
        for await includeEnded in scopes where includeEnded != scope {
            reader?.cancel()
            await reader?.value
            guard !Task.isCancelled else { break }
            scope = includeEnded
            reader = Task { await observeWorkList(includeEnded: includeEnded) }
        }
        reader?.cancel()
        await reader?.value
    }

    private func observeWorkList(includeEnded: Bool) async {
        do {
            for try await reading in await transport.observeWorkTree(includeEnded: includeEnded) {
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
        do {
            for try await reading in await transport.observeFleet() {
                try Task.checkCancellation()
                fleetError = reading.failure
                if let rows = reading.current {
                    let latest = MachineReport.merge(rows, holding: fleet)
                    guard latest != fleet else { continue }
                    fleet = latest
                    await rebuildProjection()
                    await persist { try await self.cache.saveMachines(latest) }
                } else {
                    await markFleetCached()
                }
            }
        } catch {
            if !Task.isCancelled { fleetError = error.localizedDescription }
        }
        await markFleetCached()
    }

    private func markFleetCached() async {
        let live = fleet.keys.filter { fleet[$0]?.stateReach == .live }
        guard !live.isEmpty else { return }
        for id in live { fleet[id]?.stateReach = .cached(at: nil) }
        await rebuildProjection()
    }

    private func reconcileOpen(with next: AtlasTreeProjection) {
        guard !pendingOpen.isEmpty else { return }
        // A fleet frame can repeat held peer bodies. Before an answer only a
        // transition of this Work is evidence. Once answered, a new live
        // report from its known owner replaces the answer regardless of value.
        let fresh = Set(next.machines.compactMap { id, machine in
            machine.stateReach.isLive && (!isLive(id) || machine.state != machines[id]?.state) ? id : nil
        })
        for (work, change) in pendingOpen {
            let before = projection.openOwners[work] ?? []
            let after = next.openOwners[work] ?? []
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
        let programs = programStatuses
        let next = await Task.detached(priority: .userInitiated) {
            AtlasTreeProjection(works: works, machines: machines, programStatuses: programs)
        }.value
        guard generation == projectionGeneration else { return }
        reconcileOpen(with: next)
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
