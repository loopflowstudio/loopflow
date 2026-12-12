import AppKit
import Foundation
import Loopflow
import Observation
import OSLog

enum WorkTriageAction: String, CaseIterable {
    case unattend = "Unattend"
    case pause = "Pause"
    case complete = "Complete"
}

@MainActor @Observable
final class WorkStore {
    private let transport: any WorkTransport
    private let cache: DesktopSnapshotCache
    private let preferencesStore: DesktopPreferencesStore
    @ObservationIgnored private var preferencesSave: Task<Void, Never>?
    private let imageDirectory: URL
    private let attentionNotifications: AttentionNotificationService?
    @ObservationIgnored weak var window: NSWindow?
    @ObservationIgnored private var publishedWorkTree: Bool
    private let logger = Logger(subsystem: "studio.loopflow", category: "work")

    private var workList: WorkList?
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    private var pendingAttendance: [WorkId: AttendanceChange] = [:]
    private var projectionGeneration = 0
    private(set) var navigationGeneration = 0
    private(set) var searchRequest = 0
    private var observationGeneration = 0
    private var waitingSelection: WaitingItem?
    var selectedWaitingItem: WaitingItem.ID? { waitingSelection?.id }
    private var checkpointReplies: [WorkId: [CheckpointReply]] = [:]
    let switcher = MRUSwitcherController()
    @ObservationIgnored private var visitFocus: WorkVisit.Focus?
    @ObservationIgnored private var scrollOffsetY: Double
    @ObservationIgnored private var composers: [WorkPageSelection: WorkComposer] = [:]
    @ObservationIgnored private var runReads: [WorkTreeProjection.RunPosition: RunReading] = [:]
    @ObservationIgnored private(set) var runReadCounts = RunReadCounts()
    private var selectionAnchor: WorkId?
    private var selectedWorkIDs: Set<WorkId> = []
    private var undoBatches: [(action: WorkTriageAction, works: [WorkId])] = []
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

    private struct AttendanceChange {
        let requestID = UUID().uuidString
        let owners: Set<String>
        let attended: Bool
        var phase = Phase.sending

        enum Phase {
            case sending
            /// Shown until that Machine's live reading reaches these revisions.
            case answered(machine: String, revisions: Revisions)
            /// No answer to fence on: shown until an owner reports again.
            case unconfirmed
        }

        var isSending: Bool { if case .sending = phase { true } else { false } }
    }

    private(set) var projection: WorkTreeProjection
    private(set) var localMachineId: String?
    private(set) var workListError: String?
    private(set) var fleetError: String?
    var canvas: WorkCanvas { restoringVisit.canvas }
    var restoringVisit: WorkVisit { preferences.visits.current }
    var preferences: DesktopPreferences {
        didSet {
            guard preferences != oldValue else { return }
            let store = preferencesStore, previous = preferencesSave, latest = preferences, logger = logger
            preferencesSave = Task {
                await previous?.value
                do { try await store.save(latest) }
                catch { logger.error("Could not save Desktop preferences: \(error.localizedDescription)") }
            }
        }
    }

    /// Waits for queued preference writes; relaunch assertions read the file afterward.
    func flushPreferences() async { await preferencesSave?.value }

    convenience init(transport: any WorkTransport, directory: URL = DesktopPaths.homeDirectory,
                     localMachineId: String? = nil,
                     attentionNotifications: AttentionNotificationService? = nil) {
        self.init(transport: transport, directory: directory, snapshot: DesktopSnapshotCache.load(from: directory),
                  localMachineId: localMachineId, attentionNotifications: attentionNotifications)
    }

    init(transport: any WorkTransport, directory: URL, snapshot: DesktopSnapshotCache.Snapshot?,
         localMachineId: String? = nil,
         attentionNotifications: AttentionNotificationService? = nil) {
        self.transport = transport
        self.localMachineId = localMachineId
        self.attentionNotifications = attentionNotifications
        cache = DesktopSnapshotCache(directory: directory, snapshot: snapshot)
        preferencesStore = DesktopPreferencesStore(directory: directory)
        imageDirectory = directory.appending(path: "work-drops", directoryHint: .isDirectory)
        let savedPreferences = DesktopPreferencesStore.load(from: directory)
        preferences = savedPreferences
        visitFocus = savedPreferences.visits.current.focus
        scrollOffsetY = savedPreferences.visits.current.scrollOffsetY

        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        publishedWorkTree = snapshot?.work != nil
        fleet = cachedMachines
        projection = WorkTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines)
    }

    /// One app observation feeds the Work window and repository windows after init publishes the cache.
    func observe() async {
        async let identify: Void = identifyLocalMachine()
        var reader: Task<Void, Never>?
        let generations = Observations { self.observationGeneration }
        for await _ in generations {
            reader?.cancel()
            await reader?.value
            guard !Task.isCancelled else { break }
            reader = Task {
                async let workTree: Void = observeWorkTreeScope()
                async let fleet: Void = observeFleet()
                _ = await (workTree, fleet)
            }
        }
        reader?.cancel()
        await reader?.value
        await identify
    }

    func retryFleet() { observationGeneration += 1 }

    private func identifyLocalMachine() async {
        if let id = try? await transport.localMachine() { localMachineId = id }
    }

    var sidebarEntries: [WorkTreeProjection.SidebarEntry] {
        let active = canvas.selection.flatMap(projection.workID)
        var filter = preferences.sidebarFilter
        if machines.count <= 1 { filter.machine = nil }
        return projection.sidebarTree(attended: attendedWork, filter: filter, collapsed: preferences.collapsedWork, active: active)
    }

    var navigationTargets: [WorkPageSelection] {
        sidebarEntries.map { .work($0.id) }
    }

    func selectSidebarWork(_ id: WorkId, ordered: [WorkId], extending: Bool, toggling: Bool) {
        if triaging {
            if !extending && !toggling { show(.page(.work(id))) }
            return
        }
        if extending, let anchor = selectionAnchor ?? selectedAttendedWork,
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

    func canTriage(_ action: WorkTriageAction, selection: [WorkId]) -> Bool {
        !triaging && selection.contains { canApply(action, to: $0) }
    }

    private func canApply(_ action: WorkTriageAction, to id: WorkId) -> Bool {
        if action == .unattend { return isAttended(id) && canSetAttended(id) }
        guard let work = projection.work(id), work.ended == nil, !work.isRepository,
              projection.ancestors(of: id).contains(where: \.isRepository) else { return false }
        if action == .pause && currentRun(of: id) == nil { return false }
        if let owner = work.owner?.machineId { return isLive(owner) }
        let reports = projection.states[id] ?? []
        return reports.isEmpty ? localMachineId.map(isLive) == true : reports.contains { $0.cachedAt == nil }
    }

    /// The Run a live Machine reports as the Work's current one.
    private func currentRun(of id: WorkId) -> RunId? {
        (projection.states[id] ?? []).lazy
            .filter { $0.cachedAt == nil }
            .compactMap(\.value.primaryRun)
            .first { $0.state != .ended }?.id
    }

    func triage(_ action: WorkTriageAction) async {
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
                case .unattend:
                    guard let write = changeAttendance(id, to: false, failureAction: "Unattend"), await write.value else { continue }
                case .pause:
                    guard let run = currentRun(of: id) else { continue }
                    try await transport.pauseWork(id, run: run)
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
            if batch.action == .unattend {
                guard !isAttended(id) else { continue }
                guard canSetAttended(id), let write = changeAttendance(id, to: true, reveal: false, failureAction: "Undo Unattend") else {
                    reportTriageFailure("Undo Unattend", work: id, detail: "Work is unavailable for this action.")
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

    func show(_ canvas: WorkCanvas, focus: WorkVisit.Focus? = nil) {
        navigationGeneration += 1
        guard canvas != self.canvas || focus != nil else { return }
        waitingSelection = nil
        var log = capturedVisits
        log.record(WorkVisit(canvas: canvas, focus: focus))
        restore(log)
    }

    func search() {
        show(.allWork)
        searchRequest += 1
    }

    func noteFocus(_ focus: WorkVisit.Focus, on canvas: WorkCanvas) {
        if canvas == self.canvas { visitFocus = focus }
    }

    func noteScroll(_ offset: Double, on canvas: WorkCanvas) {
        if canvas == self.canvas { scrollOffsetY = offset }
    }

    func saveViewport() { preferences.visits = capturedVisits }

    func canStep(_ direction: WorkHistoryDirection) -> Bool {
        direction == .back ? preferences.visits.canGoBack : preferences.visits.canGoForward
    }

    func step(_ direction: WorkHistoryDirection) {
        var log = capturedVisits
        guard log.step(direction) else { return }
        navigationGeneration += 1
        waitingSelection = nil
        restore(log)
    }

    var recent: [WorkPageSelection] { preferences.visits.recent }

    func openRecentPicker() {
        switcher.open(.picker, recent: recent, current: canvas.selection)
    }

    func jumpToNextWaiting() {
        let waiting = projection.waiting
        guard !waiting.isEmpty else { return }
        let current = waiting.firstIndex { $0.id == selectedWaitingItem }
        openWaiting(waiting[current.map { ($0 + 1) % waiting.count } ?? 0])
    }

    func openCheckpoint(_ stop: WaitingStop) { openWaiting(.stop(stop)) }

    func focusCheckpoint(_ stop: WaitingStop) {
        show(.page(.work(stop.work)), focus: .checkpoint)
        waitingSelection = .stop(stop)
    }

    func openWaiting(_ item: WaitingItem) {
        guard projection.waitingItems(for: item.work).contains(where: { $0.id == item.id }) else { return }
        switch item {
        case .stop(let stop): focusCheckpoint(stop)
        case .landing:
            show(.page(.work(item.work)), focus: .page)
            waitingSelection = item
        }
    }

    func answeringCheckpoint(for work: WorkId) -> WorkTreeProjection.Report<Checkpoint>? {
        if case .stop(let id) = selectedWaitingItem, canvas.selection == .work(work) {
            return projection.answeringCheckpoint(for: work, selected: id)
        }
        return projection.answeringCheckpoint(for: work)
    }

    func checkpointTarget(for work: WorkId) -> WaitingStop? {
        let replies = checkpointReplies[work] ?? []
        let waiting = answeringCheckpoint(for: work).map {
            WaitingStop(machine: $0.machine, work: work, checkpoint: $0.value)
        }
        if case .stop(let selected) = waitingSelection, selected.work == work, canvas.selection == .work(work) {
            return waiting ?? selected
        }
        return replies.last { $0.heldValue != nil || $0.needsReadback || isSending($0) }?.target
            ?? waiting ?? replies.last { $0.receipt != nil }?.target
    }

    func checkpointReply(for stop: WaitingStop) -> CheckpointReply? {
        checkpointReplies[stop.work]?.first { $0.target.matches(stop) }
    }

    func answerCheckpoint(_ value: String, at stop: WaitingStop) async {
        let reply: CheckpointReply
        if let existing = checkpointReply(for: stop) {
            reply = existing
        } else {
            reply = CheckpointReply(target: stop)
            checkpointReplies[stop.work, default: []].removeAll { candidate in
                candidate.heldValue == nil && !candidate.needsReadback && !isSending(candidate)
            }
            checkpointReplies[stop.work, default: []].append(reply)
        }
        await reply.submit(value, connected: isLive(stop.machine), notices: notices, reply: submitCheckpoint)
    }

    func readCheckpoint(_ reply: CheckpointReply) async {
        await reply.checkStatus(notices: notices, read: transport.checkpointOutcome)
    }

    private func isSending(_ reply: CheckpointReply) -> Bool {
        if case .sending = reply.receipt { return true }
        return false
    }

    private func submitCheckpoint(_ value: String, at stop: WaitingStop, requestID: String) async throws -> CheckpointReplyResult {
        let request = CheckpointReplyRequest(runStepId: stop.id.runStepId, generation: stop.id.generation, value: value)
        return try await reply(request, work: stop.work, machine: stop.machine, requestID: requestID)
    }

    private var capturedVisits: WorkVisitLog {
        var log = preferences.visits
        log.updateCurrent(focus: visitFocus, scrollOffsetY: scrollOffsetY)
        return log
    }

    private func restore(_ log: WorkVisitLog) {
        visitFocus = log.current.focus
        scrollOffsetY = log.current.scrollOffsetY
        preferences.visits = log
    }

    func composer(for selection: WorkPageSelection) -> WorkComposer {
        if let composer = composers[selection] { return composer }
        let composer = WorkComposer()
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
        let work = try await target.workID(using: query)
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

    func stageDrop(_ drop: WorkDrop, onto id: WorkId) async throws {
        let selection = WorkPageSelection.work(id)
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
                    logger.error("Could not sync Work draft: \(String(describing: type(of: error)))")
                }
            }
        } else {
            write = nil
        }
        let target = WorkSteerTarget(.work(workId: id), title: projection.work(id)?.title ?? title, machine: nil)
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

    var selectedAttendedWork: WorkId? {
        guard case .page(.work(let id)) = canvas, isAttended(id) else { return nil }
        return id
    }

    func isAttended(_ id: WorkId) -> Bool {
        pendingAttendance[id]?.attended ?? (projection.attendedOwners[id] != nil)
    }

    func attendedAncestor(of id: WorkId) -> Work? {
        projection.ancestors(of: id).first { isAttended($0.id) }
    }

    func unattendHelp(_ id: WorkId) -> String {
        attendedAncestor(of: id).map { "Unattend · \($0.title) answers its checkpoints" } ?? "Unattend"
    }

    var attendedWork: Set<WorkId> {
        pendingAttendance.reduce(into: Set(projection.attendedOwners.keys)) { attended, entry in
            if entry.value.attended { attended.insert(entry.key) }
            else { attended.remove(entry.key) }
        }
    }

    func canSetAttended(_ work: WorkId) -> Bool {
        if pendingAttendance[work]?.isSending == true { return false }
        let owners = attendedOwners(for: work)
        if !owners.isEmpty {
            return owners.allSatisfy(isLive)
        }
        let reports = projection.states[work] ?? []
        if reports.isEmpty { return machines.values.contains { $0.stateReach.isLive } }
        return reports.contains { $0.cachedAt == nil }
    }

    private func attendedOwners(for work: WorkId) -> Set<String> {
        if let owner = projection.work(work)?.owner?.machineId { return [owner] }
        return projection.attendedOwners[work] ?? pendingAttendance[work]?.owners ?? []
    }

    @discardableResult func attend(_ id: WorkId) -> Task<Bool, Never>? {
        changeAttendance(id, to: true)
    }

    @discardableResult func unattend(_ id: WorkId) -> Task<Bool, Never>? {
        changeAttendance(id, to: false)
    }

    private func changeAttendance(
        _ id: WorkId, to attended: Bool, reveal: Bool = true, failureAction: String? = nil
    ) -> Task<Bool, Never>? {
        if pendingAttendance[id]?.isSending == true { return nil }
        guard isAttended(id) != attended else {
            if attended && reveal { show(.page(.work(id))) }
            return nil
        }
        let previousVisits = capturedVisits
        let previousChange = pendingAttendance[id]
        let change = AttendanceChange(owners: attendedOwners(for: id), attended: attended)
        pendingAttendance[id] = change
        if attended {
            if reveal { show(.page(.work(id))) }
        } else if canvas == .page(.work(id)) {
            if let parent = attendedAncestor(of: id) { show(.page(.work(parent.id))) }
            else { show(.allWork) }
        }
        let navigation = navigationGeneration
        return Task {
            do {
                let receipt = try await transport.attendWork(id, attended: attended, requestID: change.requestID)
                finishAttendance(id, requestID: change.requestID, phase: .answered(
                    machine: receipt.attendance.machineId, revisions: receipt.revisions))
                return receipt.attendance.execution.attended == attended
            } catch {
                guard pendingAttendance[id]?.requestID == change.requestID else { return false }
                if (error as? ServerError)?.mayHaveHappened == true {
                    if change.owners.isEmpty { pendingAttendance[id] = nil }
                    else { finishAttendance(id, requestID: change.requestID, phase: .unconfirmed) }
                } else {
                    pendingAttendance[id] = previousChange
                    // Its reading may have arrived while this change was in the way.
                    releaseAnswered(id, in: projection)
                    if navigationGeneration == navigation && canvas != previousVisits.current.canvas {
                        navigationGeneration += 1
                        restore(previousVisits)
                    }
                }
                if let failureAction {
                    reportTriageFailure(failureAction, work: id, detail: error.localizedDescription)
                } else {
                    notices.post(Notice("\(attended ? "Attend" : "Unattend") · \(error.localizedDescription)"))
                }
                return false
            }
        }
    }

    private func finishAttendance(_ id: WorkId, requestID: String, phase: AttendanceChange.Phase) {
        guard pendingAttendance[id]?.requestID == requestID else { return }
        pendingAttendance[id]?.phase = phase
        releaseAnswered(id, in: projection)
    }

    /// Drop an answered change once its Machine's live reading covers it. A
    /// queued reading from before the write stays behind the fence.
    private func releaseAnswered(_ id: WorkId, in reading: WorkTreeProjection) {
        guard case .answered(let machine, let revisions) = pendingAttendance[id]?.phase,
              let report = reading.machines[machine], report.stateReach.isLive,
              report.state?.readAt.covers(revisions) == true else { return }
        pendingAttendance[id] = nil
    }

    func runReading(at position: WorkTreeProjection.RunPosition) -> RunReading? {
        if let reading = runReads[position] { return reading }
        guard projection.liveRunPositions.contains(position) else { return nil }
        let reading = RunReading()
        runReads[position] = reading
        return reading
    }

    func readRun(at position: WorkTreeProjection.RunPosition) async {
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

    func canBind(_ selection: WorkPageSelection) -> Bool {
        switch selection {
        case .work: return false
        case .session(let machine, _):
            return projection.session(selection) != nil && projection.workID(for: selection) == nil && isLive(machine)
        case .workspace(let machine, _):
            guard let workspace = projection.workspace(selection) else { return false }
            return workspace.value.workId == nil && isLive(machine)
        }
    }

    func bind(_ selection: WorkPageSelection, to work: WorkId) async throws {
        guard canBind(selection), projection.work(work) != nil else {
            throw WorkBindingUnavailable()
        }
        switch selection {
        case .work: throw WorkBindingUnavailable()
        case .session(let machine, let id):
            try await transport.bindSession(id, on: machine, to: work)
        case .workspace(let machine, let id):
            try await transport.bindWorkspace(id, on: machine, to: work)
        }
        if canvas == .page(selection) { show(.page(.work(work))) }
    }

    func canOperateWorkspace(_ selection: WorkPageSelection) -> Bool {
        guard case .workspace(let machine, _) = selection,
              let report = projection.workspace(selection) else { return false }
        return isLive(machine) && report.value.endedAt == nil
    }

    func workspaceDestinations(from selection: WorkPageSelection) -> [String] {
        guard case .workspace(let source, _) = selection else { return [] }
        return machines.keys.filter { $0 != source && isLive($0) }.sorted { (machineName($0), $0) < (machineName($1), $1) }
    }

    func perform(_ action: WorkspaceAction, on selection: WorkPageSelection) async throws -> Workspace {
        guard case .workspace(let source, let id) = selection,
              canOperateWorkspace(selection) else { throw WorkspaceUnavailable() }
        if case .move(let destination) = action {
            guard workspaceDestinations(from: selection).contains(destination) else { throw WorkMachineUnavailable() }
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

    func observeSession(_ address: WorkTreeProjection.SessionAddress) async -> AsyncThrowingStream<Session, any Error> {
        await transport.observeSession(address.id, on: address.machine)
    }

    func attachment(for address: WorkTreeProjection.SessionAddress) async throws -> WorkTerminalAttachment? {
        guard projection.hasWakeableSession(address) else { throw WorkMachineUnavailable() }
        do {
            return try await transport.attachment(for: address.id, on: address.machine)
        } catch where ServerLink.lostLink(error) || (error as? ServerError)?.code == .unavailable {
            try await Task.sleep(for: .milliseconds(250))
            guard projection.hasWakeableSession(address) else { throw WorkMachineUnavailable() }
            return try await transport.attachment(for: address.id, on: address.machine)
        }
    }

    func openViewer(_ viewer: WorkTerminalViewer, for address: WorkTreeProjection.SessionAddress) async throws {
        guard projection.hasWakeableSession(address) else { throw WorkMachineUnavailable() }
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

    private func reconcileAttendance(with next: WorkTreeProjection) {
        for (work, change) in pendingAttendance {
            switch change.phase {
            case .sending: continue
            case .answered: releaseAnswered(work, in: next)
            case .unconfirmed:
                let reported = change.owners.contains { id in
                    guard let machine = next.machines[id], machine.stateReach.isLive else { return false }
                    return !isLive(id) || machine.state?.observedAt != machines[id]?.state?.observedAt
                }
                if reported { pendingAttendance[work] = nil }
            }
        }
    }

    private func rebuildProjection() async {
        projectionGeneration += 1
        let generation = projectionGeneration
        let works = workList?.works ?? []
        let machines = fleet
        let previous = projection
        let next = await Task.detached(priority: .userInitiated) {
            WorkTreeProjection(works: works, machines: machines, carrying: previous)
        }.value
        guard generation == projectionGeneration else { return }
        reconcileAttendance(with: next)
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
        for reply in checkpointReplies.values.joined() where reply.heldValue != nil && isLive(reply.target.machine) {
            Task {
                guard isLive(reply.target.machine) else { return }
                await reply.sendHeldAnswer(notices: notices, reply: submitCheckpoint)
            }
        }
    }

    private func persist(_ write: () async throws -> Void) async {
        do { try await write() }
        catch { logger.error("Could not save Desktop snapshot: \(error.localizedDescription)") }
    }
}

extension WorkLink.Target {
    func workID(using query: RegistryQuery) async throws -> WorkId {
        switch kind {
        case .task:
            if let taskId { return WorkId(taskId) }
        case .repository:
            if let repositoryId { return WorkId(repositoryId) }
        case .wave:
            if let wave { return try await query.workDetail(selector: wave, directory: repositoryPath).work.id }
        }
        throw RegistryQueryError("The link does not name a Work Page.")
    }
}

private struct WorkBindingUnavailable: LocalizedError {
    var errorDescription: String? { "Binding requires a live Machine and an unbound Session or Workspace." }
}

private struct WorkMachineUnavailable: LocalizedError {
    var errorDescription: String? { "The target Machine is not live." }
}


private struct WorkspaceUnavailable: LocalizedError {
    var errorDescription: String? { "Workspace actions require a live checkout." }
}
