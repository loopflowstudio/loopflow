import AppKit
import Foundation
import Loopflow
import Observation
import OSLog

enum AtlasTriageAction: String, CaseIterable {
    case close = "Close"
    case pause = "Pause"
    case complete = "Complete"
}

@MainActor @Observable
final class AtlasStore {
    private let transport: any AtlasTransport
    private let cache: AtlasSnapshotCache
    private let preferencesStore: DesktopPreferencesStore
    @ObservationIgnored private var preferencesSave: Task<Void, Never>?
    private let imageDirectory: URL
    private let attentionNotifications: AttentionNotificationService?
    @ObservationIgnored weak var window: NSWindow?
    /// True once the window's title bar was folded into the Desk bar.
    var windowTitleBarMerged = false
    @ObservationIgnored private var publishedWorkTree: Bool
    private let logger = Logger(subsystem: "studio.loopflow", category: "atlas")

    private var workList: WorkList?
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    private var pendingOpen: [WorkId: OpenChange] = [:]
    private var projectionGeneration = 0
    private(set) var navigationGeneration = 0
    @ObservationIgnored private var promptNavigation: Int?
    var isPromptJump: Bool { promptNavigation == navigationGeneration }
    private(set) var searchRequest = 0
    let switcher = MRUSwitcherController()
    @ObservationIgnored private var visitFocus: AtlasVisit.Focus?
    @ObservationIgnored private var scrollOffsetY: Double
    @ObservationIgnored private var programStatuses: [AtlasTreeProjection.SessionAddress: ProgramStatusState] = [:]
    @ObservationIgnored private var composers: [AtlasSelection: AtlasComposer] = [:]
    @ObservationIgnored private var runReads: [AtlasTreeProjection.RunPosition: RunReading] = [:]
    @ObservationIgnored private(set) var runReadCounts = RunReadCounts()
    private var selectionAnchor: WorkId?
    private var selectedWorkIDs: Set<WorkId> = []
    private var undoBatches: [(action: AtlasTriageAction, works: [WorkId])] = []
    private(set) var triaging = false
    let notices = NoticeCenter()

    // A request belongs to a live Run position, not to a scrolling row. Each
    // row observes only its Run, even when several reads finish together.
    @MainActor @Observable
    final class RunReading {
        fileprivate(set) var value: Run?
        @ObservationIgnored fileprivate var request: Task<Void, Never>?
    }

    struct RunReadCounts {
        var requests = 0
        var cacheHits = 0
        var inFlightJoins = 0
    }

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
            let store = preferencesStore, previous = preferencesSave, latest = preferences, logger = logger
            preferencesSave = Task {
                await previous?.value
                do { try await store.save(latest) }
                catch { logger.error("Could not save Atlas preferences: \(error.localizedDescription)") }
            }
        }
    }

    /// Waits for queued preference writes; relaunch assertions read the file afterward.
    func flushPreferences() async { await preferencesSave?.value }

    convenience init(transport: any AtlasTransport, directory: URL = WorkCache.homeDirectory,
                     localMachineId: String? = nil,
                     attentionNotifications: AttentionNotificationService? = nil) {
        self.init(transport: transport, directory: directory, snapshot: AtlasSnapshotCache.load(from: directory),
                  localMachineId: localMachineId, attentionNotifications: attentionNotifications)
    }

    init(transport: any AtlasTransport, directory: URL, snapshot: AtlasSnapshotCache.Snapshot?,
         localMachineId: String? = nil,
         attentionNotifications: AttentionNotificationService? = nil) {
        self.transport = transport
        self.localMachineId = localMachineId
        self.attentionNotifications = attentionNotifications
        cache = AtlasSnapshotCache(directory: directory, snapshot: snapshot)
        preferencesStore = DesktopPreferencesStore(directory: directory)
        imageDirectory = directory.appending(path: "atlas-drops", directoryHint: .isDirectory)
        let savedPreferences = DesktopPreferencesStore.load(from: directory)
        preferences = savedPreferences
        visitFocus = savedPreferences.visits.current.focus
        scrollOffsetY = savedPreferences.visits.current.scrollOffsetY

        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        publishedWorkTree = snapshot?.work != nil
        fleet = cachedMachines
        projection = AtlasTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines)
    }

    /// One app observation feeds Atlas and repository windows after init publishes the cache.
    func observe() async {
        await withTaskGroup(of: Void.self) { group in
            group.addTask { await self.observeWorkTreeScope() }
            group.addTask { await self.observeFleet() }
            group.addTask { await self.identifyLocalMachine() }
            await group.waitForAll()
        }
    }

    private func identifyLocalMachine() async {
        if let id = try? await transport.localMachine() { localMachineId = id }
    }

    var sidebarEntries: [AtlasTreeProjection.SidebarEntry] {
        let active = canvas.selection.flatMap(projection.workID)
        var filter = preferences.sidebarFilter
        if machines.count <= 1 { filter.machine = nil }
        return projection.sidebarTree(open: openWork, filter: filter, collapsed: preferences.collapsedWork, active: active)
    }

    var navigationTargets: [AtlasSelection] {
        sidebarEntries.map { .work($0.id) }
    }

    func selectSidebarWork(_ id: WorkId, ordered: [WorkId], extending: Bool, toggling: Bool) {
        if triaging {
            if !extending && !toggling { show(.page(.work(id))) }
            return
        }
        if extending, let anchor = selectionAnchor ?? selectedOpenWork,
           let first = ordered.firstIndex(of: anchor), let last = ordered.firstIndex(of: id) {
            selectionAnchor = anchor
            selectedWorkIDs = Set(ordered[min(first, last)...max(first, last)])
        } else if extending || toggling {
            selectionAnchor = id
            if !toggling || selectedWorkIDs.remove(id) == nil { selectedWorkIDs.insert(id) }
        } else {
            clearSidebarSelection()
            selectionAnchor = id
            show(.page(.work(id)))
        }
    }

    func clearSidebarSelection() {
        selectedWorkIDs.removeAll()
        selectionAnchor = nil
    }

    func isSelectedForTriage(_ id: WorkId) -> Bool { selectedWorkIDs.contains(id) }

    var sidebarSelection: [WorkId] {
        sidebarEntries.map(\.id).filter(selectedWorkIDs.contains)
    }

    func canTriage(_ action: AtlasTriageAction, selection: [WorkId]) -> Bool {
        !triaging && selection.contains { canApply(action, to: $0) }
    }

    private func canApply(_ action: AtlasTriageAction, to id: WorkId) -> Bool {
        if action == .close { return isOpen(id) && canSetOpen(id) }
        guard let work = projection.work(id), work.ended == nil, !work.isRepository,
              projection.ancestors(of: id).contains(where: \.isRepository) else { return false }
        if let owner = work.owner?.machineId { return isLive(owner) }
        let reports = projection.states[id] ?? []
        return reports.isEmpty ? localMachineId.map(isLive) == true : reports.contains { $0.cachedAt == nil }
    }

    func triage(_ action: AtlasTriageAction) async {
        let works = sidebarSelection
        guard canTriage(action, selection: works) else { return }
        triaging = true
        defer { triaging = false }
        var undoable: [WorkId] = []
        // The sidebar is in preorder. Resolve selected children before their parent.
        for id in works.reversed() {
            guard canApply(action, to: id) else {
                reportTriageFailure(action.rawValue, work: id, detail: "Work is unavailable for this action.")
                continue
            }
            do {
                switch action {
                case .close:
                    guard let write = changeOpen(id, to: false, failureAction: "Close"), await write.value else { continue }
                case .pause: try await transport.pauseWork(id)
                case .complete: try await transport.completeWork(id)
                }
                selectedWorkIDs.remove(id)
                if action != .pause { undoable.append(id) }
            } catch {
                reportTriageFailure(action.rawValue, work: id, detail: error.localizedDescription)
            }
        }
        if !undoable.isEmpty {
            undoBatches.append((action, undoable))
            if undoBatches.count > 20 { undoBatches.removeFirst() }
        }
    }

    var canUndoTriage: Bool { !triaging && !undoBatches.isEmpty }

    func undoTriage() async {
        guard canUndoTriage, let batch = undoBatches.popLast() else { return }
        triaging = true
        defer { triaging = false }
        var remaining: [WorkId] = []
        for id in batch.works.reversed() {
            if batch.action == .close {
                guard !isOpen(id) else { continue }
                guard canSetOpen(id), let write = changeOpen(id, to: true, reveal: false, failureAction: "Undo Close") else {
                    reportTriageFailure("Undo Close", work: id, detail: "Work is unavailable for this action.")
                    remaining.append(id)
                    continue
                }
                if !(await write.value) { remaining.append(id) }
            } else {
                do { try await transport.reopenWork(id) }
                catch {
                    reportTriageFailure("Undo Complete", work: id, detail: error.localizedDescription)
                    remaining.append(id)
                }
            }
        }
        if !remaining.isEmpty { undoBatches.append((batch.action, Array(remaining.reversed()))) }
    }

    private func reportTriageFailure(_ action: String, work: WorkId, detail: String) {
        notices.post(Notice("\(action) \(projection.title(for: .work(work))) · \(detail)"))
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

    func proof(for work: WorkId) async throws -> WorkProof {
        try await transport.workProof(work)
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
        guard let signal = projection.attention[next]?.min(by: { $0.value.rank < $1.value.rank }) else { return }
        let focus: AtlasVisit.Focus = switch signal.value {
        case .reply: projection.checkpoint(for: next).map { $0.cachedAt == nil } == true ? .composer : .page
        case .prompt(let session), .stopped(_, .some(let session)): .terminal(session)
        case .stopped: .page
        }
        show(.page(.work(next)), focus: focus)
        if case .prompt = signal.value { promptNavigation = navigationGeneration }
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

    func openChatLink(_ url: URL, using query: RegistryQuery) async throws {
        let link = try await query.workLink(url)
        let target = link.target
        let explicitSession = URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.contains { $0.name == "session" } == true
        if target.path == nil, explicitSession, let session = target.session {
            let matches = projection.retainedSessions.filter { address in
                address.id == session && (target.executionMachine == nil || address.machine == target.executionMachine)
            }
            if matches.count == 1, let address = matches.first {
                show(.page(.session(machineId: address.machine, id: address.id)))
                return
            }
        }
        let work = try await target.atlasWorkID(using: query)
        if let path = target.path {
            guard let localMachineId, target.executionMachine == nil || target.executionMachine == localMachineId else {
                throw RegistryQueryError("This link names a file on another Machine.")
            }
            let directory: String
            if target.kind == .repository {
                directory = target.repositoryPath
            } else {
                let checkouts = (projection.states[work] ?? []).filter { $0.machine == localMachineId }
                    .flatMap(\.value.workspaces).filter { $0.endedAt == nil }
                guard checkouts.count == 1, let checkout = checkouts.first else {
                    throw RegistryQueryError("This link needs a local checkout for the Work.")
                }
                directory = checkout.path
            }
            let root = URL(fileURLWithPath: directory, isDirectory: true).resolvingSymlinksInPath()
            let file = root.appending(path: path).resolvingSymlinksInPath()
            guard file.pathComponents.starts(with: root.pathComponents), file != root else {
                throw RegistryQueryError("This link does not name a file inside the checkout.")
            }
            try Self.revealChatFile(file.path, relativeTo: nil)
        } else {
            show(.page(.work(work)))
        }
    }

    static func revealChatFile(_ path: String, relativeTo directory: String?) throws {
        let fullPath = (path as NSString).expandingTildeInPath
        let file: URL
        if fullPath.hasPrefix("/") {
            file = URL(fileURLWithPath: fullPath)
        } else if let directory {
            file = URL(fileURLWithPath: directory, isDirectory: true).appending(path: fullPath)
        } else {
            throw RegistryQueryError("This file reference needs the Session’s local checkout.")
        }
        guard FileManager.default.fileExists(atPath: file.path) else {
            throw RegistryQueryError("File unavailable: \(path)")
        }
        NSWorkspace.shared.activateFileViewerSelecting([file])
    }

    func stageDrop(_ drop: AtlasDrop, onto id: WorkId) async throws {
        let selection = AtlasSelection.work(id)
        let title = projection.title(for: selection)
        let text = try await drop.draftText(imageDirectory: imageDirectory)
        let composer = composer(for: selection)
        let visibleChat = composer.chatDropSession
        let session = composer.pendingDrop?.session ?? visibleChat ?? projection.liveSessions(for: selection).first
        let write: (@MainActor (String) async -> Void)?
        if let address = session, address != visibleChat {
            write = { [transport, logger] text in
                do {
                    try await transport.stageSessionDraft(session: address.id, work: id, machine: address.machine,
                                                          seat: .installation(device: "Mac"), text: text)
                } catch {
                    logger.error("Could not sync Atlas draft: \(String(describing: type(of: error)))")
                }
            }
        } else {
            write = nil
        }
        let target = AtlasInputTarget.steer(.work(workId: id), title: projection.work(id)?.title ?? title, machine: nil)
        do {
            try composer.stage(text, to: target, session: session, write: write)
        } catch {
            if case .image = drop, let saved = URL(string: text) { try? FileManager.default.removeItem(at: saved) }
            throw error
        }
        notices.post(Notice("Staged in \(title) draft", action: .init("Open") { [weak self] in
            self?.show(.page(selection), focus: .composer)
        }))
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

    @discardableResult func open(_ id: WorkId) -> Task<Bool, Never>? {
        changeOpen(id, to: true)
    }

    @discardableResult func close(_ id: WorkId) -> Task<Bool, Never>? {
        changeOpen(id, to: false)
    }

    private func changeOpen(
        _ id: WorkId, to open: Bool, reveal: Bool = true, failureAction: String? = nil
    ) -> Task<Bool, Never>? {
        if let change = pendingOpen[id], change.phase != .answered { return nil }
        guard isOpen(id) != open else {
            if open && reveal { show(.page(.work(id))) }
            return nil
        }
        let previousVisits = capturedVisits
        let previousChange = pendingOpen[id]
        let change = OpenChange(owners: openOwners(for: id), open: open)
        pendingOpen[id] = change
        if open {
            if reveal { show(.page(.work(id))) }
        } else if canvas == .page(.work(id)) {
            if let parent = openAncestor(of: id) { show(.page(.work(parent.id))) }
            else { show(.allWork) }
        }
        let navigation = navigationGeneration
        return Task {
            do {
                let execution = try await transport.setWorkOpen(id, open: open, requestID: change.requestID)
                finishOpen(id, requestID: change.requestID, open: execution.attended)
                return execution.attended == open
            } catch {
                guard let pending = pendingOpen[id], pending.requestID == change.requestID else { return false }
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
                if let failureAction {
                    reportTriageFailure(failureAction, work: id, detail: error.localizedDescription)
                } else {
                    notices.post(Notice("\(open ? "Open" : "Close") · \(error.localizedDescription)"))
                }
                return false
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

    func runReading(at position: AtlasTreeProjection.RunPosition) -> RunReading? {
        if let reading = runReads[position] { return reading }
        guard projection.liveRunPositions.contains(position) else { return nil }
        let reading = RunReading()
        runReads[position] = reading
        return reading
    }

    func readRun(at position: AtlasTreeProjection.RunPosition) async {
        guard !Task.isCancelled, let reading = runReading(at: position) else { return }
        if reading.value != nil {
            runReadCounts.cacheHits += 1
            return
        }
        if let request = reading.request {
            runReadCounts.inFlightJoins += 1
            await request.value
            return
        }

        let request = Task { [weak self, weak reading, transport] in
            self?.runReadCounts.requests += 1
            let run = try? await transport.run(position.status.id, on: position.machine)
            guard !Task.isCancelled else { return }
            if let run, run.status == position.status { reading?.value = run }
            reading?.request = nil
        }
        reading.request = request
        await request.value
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

    func reply(_ request: CheckpointReplyRequest, work: WorkId, machine: String, requestID: String = UUID().uuidString) async throws -> CheckpointReplyResult {
        // Send the exact previewed generation, even if another answer is
        // already visible. The holder decides the CAS and names the winner.
        return try await transport.reply(request, work: work, machine: machine, requestID: requestID)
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
        guard projection.hasWakeableSession(address) else { throw AtlasMachineUnavailable() }
        do {
            return try await transport.attachment(for: address.id, on: address.machine)
        } catch where ServerLink.lostLink(error) || (error as? ServerError)?.code == .unavailable {
            try await Task.sleep(for: .milliseconds(250))
            guard projection.hasWakeableSession(address) else { throw AtlasMachineUnavailable() }
            return try await transport.attachment(for: address.id, on: address.machine)
        }
    }

    func openViewer(_ viewer: AtlasTerminalViewer, for address: AtlasTreeProjection.SessionAddress) async throws {
        guard projection.hasWakeableSession(address) else { throw AtlasMachineUnavailable() }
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
        // A queued fleet frame can still carry the state before this write.
        // Watch for the requested transition, or a fresh owner observation
        // after the answer. A same-time change to other Work is neither.
        let fresh = Set(next.machines.compactMap { id, machine in
            machine.stateReach.isLive && (!isLive(id) || machine.state != machines[id]?.state) ? id : nil
        })
        for (work, change) in pendingOpen {
            let before = projection.openOwners[work] ?? []
            let after = next.openOwners[work] ?? []
            let transitioned = !fresh.intersection(before.symmetricDifference(after)).isEmpty
            // A first Open can learn its owner when a held open report turns
            // live, even though the set of Machines reporting open is unchanged.
            let reportingOwners = fresh.intersection(change.owners.isEmpty ? after : change.owners)
            let confirmed = change.open == !after.isEmpty &&
                (transitioned || (change.owners.isEmpty && !reportingOwners.isEmpty))
            let ownerRefreshed = reportingOwners.contains { id in
                !isLive(id) || next.machines[id]?.state?.observedAt != machines[id]?.state?.observedAt
            }
            switch change.phase {
            case .sending where confirmed:
                pendingOpen[work]?.phase = .observed
            case .answered where confirmed || ownerRefreshed:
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
        let previous = projection
        let programs = programStatuses
        let next = await Task.detached(priority: .userInitiated) {
            AtlasTreeProjection(works: works, machines: machines, programStatuses: programs, carrying: previous)
        }.value
        guard generation == projectionGeneration else { return }
        reconcileOpen(with: next)
        for position in runReads.keys where !next.liveRunPositions.contains(position) {
            runReads.removeValue(forKey: position)?.request?.cancel()
        }
        if publishedWorkTree, let attentionNotifications {
            let focused: WorkId? = if NSApp?.isActive == true, window?.isKeyWindow == true {
                canvas.selection.flatMap(next.workID)
            } else { nil }
            attentionNotifications.publish(from: projection, to: next, focused: focused)
        }
        publishedWorkTree = workList != nil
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
