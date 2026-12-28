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
    let transport: any WorkTransport
    private let cache: DesktopSnapshotCache
    let preferences: DesktopPreferencesStore
    let imageDirectory: URL
    private let transcripts: SessionTranscriptRegistry
    private let attentionNotifications: AttentionNotificationService?
    private(set) var publishedWorkTree: Bool
    private let logger = Logger(subsystem: "studio.loopflow", category: "work")

    private(set) var repositoryUsage = Reading<RepositoryUsageSeries>.loading
    private(set) var usageByRepository: [WorkId: RepositoryUsage] = [:]
    @ObservationIgnored private var usageRequest: Task<Void, Never>?
    @ObservationIgnored private var nextUsageRefresh: ContinuousClock.Instant?

    private var workList: WorkList?
    private var projectionRevisions: Revisions
    private var confirmedEnded: [WorkId: (ended: Bool, at: Revisions?)] = [:]
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    @ObservationIgnored private var setAside: SetAside?
    private var pendingAttendance: [WorkId: AttendanceChange] = [:]
    private var projectionGeneration = 0
    private(set) var observationGeneration = 0
    private var checkpointReplies: [WorkId: [CheckpointReply]] = [:]
    @ObservationIgnored var openRepositoriesWindow: (() -> Void)?
    @ObservationIgnored private var runReads: [WorkTreeProjection.RunPosition: RunReading] = [:]

    // A request belongs to a live Run position, not to a scrolling row. Each
    // row observes only its Run, even when several reads finish together.
    @MainActor @Observable
    final class RunReading {
        fileprivate(set) var value: Run?
        fileprivate(set) var failure: String?
        @ObservationIgnored fileprivate var request: Task<Void, Never>?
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

    private struct WindowReference {
        weak var window: WorkWindow?
        // Keep routed selection and focus alive until the scene takes ownership.
        var opening: WorkWindow?
    }

    private var windows: [WorkWindowID: WindowReference] = [:]
    @ObservationIgnored private(set) var openScene: ((WorkWindowID) -> Void)?
    @ObservationIgnored private(set) var quitting = false

    var openWindows: [WorkWindow] { preferences.windows.compactMap { windows[$0.id]?.window } }
    var defaultWindowID: WorkWindowID { preferences.windows.first?.id ?? WorkWindowID() }

    func window(for id: WorkWindowID? = nil, deck: WorkSessionDeckStore? = nil) -> WorkWindow {
        let id = id ?? defaultWindowID
        if let existing = windows[id]?.window { return existing }
        let state = preferences.windows.first { $0.id == id } ?? WorkWindowState(id: id)
        return register(state, deck: deck)
    }

    private func register(_ state: WorkWindowState, deck: WorkSessionDeckStore? = nil) -> WorkWindow {
        var state = state
        state.seedExpansion(in: projection)
        let window = WorkWindow(store: self, state: state, deck: deck ?? WorkSessionDeckStore(transcripts: transcripts))
        windows[state.id] = WindowReference(window: window)
        save(window)
        return window
    }

    func sceneAppeared(_ id: WorkWindowID, open: @escaping (WorkWindowID) -> Void) -> WorkWindow {
        let current = window(for: id)
        windows[id]?.opening = nil
        guard openScene == nil else { return current }
        openScene = open
        let saved = preferences.windows.map(\.id)
        if saved.count > 1 {
            // Present back to front, ending with the already-open first scene.
            for other in saved.reversed() where other != id { present(window(for: other)) }
            open(id)
        }
        return current
    }

    func becameKey(_ window: WorkWindow) {
        let id = window.state.id
        guard !quitting, windows[id]?.window === window,
              let index = preferences.windows.firstIndex(where: { $0.id == id }), index != 0 else { return }
        var ordered = preferences.windows
        ordered.insert(ordered.remove(at: index), at: 0)
        preferences.windows = ordered
    }

    func close(_ window: WorkWindow) {
        let id = window.state.id
        guard !quitting, windows[id]?.window === window else { return }
        window.saveViewport()
        windows[id] = nil
        window.nsWindow = nil
        if preferences.windows.count > 1 { preferences.windows.removeAll { $0.id == id } }
    }

    func beginQuit() {
        for window in openWindows { window.saveViewport() }
        quitting = true
    }

    func save(_ window: WorkWindow) {
        let state = window.state
        guard !quitting, windows[state.id]?.window === window else { return }
        if let index = preferences.windows.firstIndex(where: { $0.id == state.id }) {
            if preferences.windows[index] != state { preferences.windows[index] = state }
        } else {
            preferences.windows.append(state)
        }
    }

    func newWindow(scope: WorkId?, selecting place: ViewAddress.Place = .portfolio) {
        let new = register(WorkWindowState(canvas: place, scope: scope))
        if let work = projection.workID(for: place) { new.reveal(work) }
        present(new)
    }

    func present(_ window: WorkWindow) {
        if let native = window.nsWindow {
            if native.isMiniaturized { native.deminiaturize(nil) }
            native.makeKeyAndOrderFront(nil)
            NSApp.activate()
        } else if let openScene {
            windows[window.state.id]?.opening = window
            openScene(window.state.id)
        }
    }

    @discardableResult
    func route(_ address: ViewAddress, from origin: WorkWindow? = nil, focus: PaneFocus? = nil) -> WorkWindow {
        let target: WorkWindow
        let scope: WorkId?
        if address.place == .portfolio {
            target = origin ?? openWindows.first ?? window()
            scope = target.scope
        } else {
            (target, scope) = destination(in: projection.scopePath(for: address.place), from: origin)
        }
        target.visit(address, in: scope, focus: focus)
        if target !== origin { present(target) }
        return target
    }

    private func destination(in path: [WorkId], from origin: WorkWindow?) -> (WorkWindow, WorkId?) {
        if let origin, origin.scope.map(path.contains) ?? true { return (origin, origin.scope) }

        // Search nearest scope first, breaking ties in key order.
        let candidates = openWindows
        for id in path {
            if let match = candidates.first(where: { $0.scope == id }) { return (match, id) }
        }
        if let all = candidates.first(where: { $0.scope == nil }) { return (all, nil) }

        let target = origin ?? window()
        let common = target.scope.flatMap { scope in
            projection.scopePath(for: .work(scope)).first(where: path.contains)
        }
        return (target, common)
    }

    func showAllRecords(from origin: WorkWindow? = nil, search: String = "", filter: WorkStatusFilter = .all) {
        let (target, _) = destination(in: [], from: origin)
        target.portfolioFilter = filter
        target.portfolioSearch = search
        target.state.portfolioRecords = .allRecords
        target.visit(.init(place: .portfolio), in: nil)
        if target !== origin { present(target) }
    }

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
        preferences = DesktopPreferencesStore(directory: directory)
        transcripts = directory == DesktopPaths.homeDirectory ? .shared : SessionTranscriptRegistry(directory: directory)
        imageDirectory = directory.appending(path: "work-drops", directoryHint: .isDirectory)

        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        projectionRevisions = snapshot?.work?.revisions ?? Revisions([:])
        publishedWorkTree = snapshot?.work != nil
        fleet = cachedMachines
        setAside = snapshot?.setAside
        projection = WorkTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines,
                                        setAside: snapshot?.setAside)
    }

    // Each unscoped sidebar owns its sleep. All windows share one deadline and
    // one read, which can finish even if the requesting sidebar goes away.
    func observeRepositoryUsage() async {
        while !Task.isCancelled {
            if let nextUsageRefresh, nextUsageRefresh > .now {
                try? await Task.sleep(until: nextUsageRefresh, clock: .continuous)
            } else {
                await refreshRepositoryUsage()
            }
        }
    }

    func refreshRepositoryUsage() async {
        if let usageRequest { return await usageRequest.value }
        let request = Task { [transport] in
            let now = UnixSeconds(rawValue: Int64(Date().timeIntervalSince1970))
            repositoryUsage = await repositoryUsage.refreshed { try await transport.repositoryUsage(asOf: now) }
            usageByRepository = Dictionary(uniqueKeysWithValues: (repositoryUsage.current?.repositories ?? []).map {
                ($0.repositoryId, $0)
            })
            nextUsageRefresh = .now + .seconds(600)
            usageRequest = nil
        }
        usageRequest = request
        await request.value
    }

    /// One app observation feeds all windows after init publishes the cache.
    func observe() async {
        async let identify: Void = identifyLocalMachine()
        var reader: Task<Void, Never>?
        let generations = Observations { self.observationGeneration }
        for await _ in generations {
            reader?.cancel()
            await reader?.value
            guard !Task.isCancelled else { break }
            reader = Task {
                async let workTree: Void = observeWorkTree()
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

    func confirm(_ id: WorkId, ended: Bool, at revisions: Revisions?) {
        confirmedEnded[id] = (ended, revisions)
    }

    func ended(_ id: WorkId) -> Bool? {
        let listed = projection.work(id).map { $0.ended != nil }
        guard let write = confirmedEnded[id] else { return listed }
        if let at = write.at, !projectionRevisions.covers(at) { return write.ended }
        // The open-only tree omits completed Work and open children of ended parents.
        // When absent, only a confirmed Complete can tell Review the Work ended.
        return listed ?? (write.ended ? true : nil)
    }

    func canApply(_ action: WorkTriageAction, to id: WorkId) -> Bool {
        if action == .unattend { return isAttended(id) && canSetAttended(id) }
        guard let work = projection.work(id), work.ended == nil, !work.isRepository,
              projection.ancestors(of: id).contains(where: \.isRepository) else { return false }
        if action == .pause && currentRun(of: id) == nil { return false }
        if let owner = work.owner?.machineId { return isLive(owner) }
        let reports = projection.states[id] ?? []
        return reports.isEmpty ? localMachineId.map(isLive) == true : reports.contains { $0.cachedAt == nil }
    }

    /// The Run a live Machine reports as the Work's current one.
    func currentRun(of id: WorkId) -> RunId? {
        (projection.states[id] ?? []).lazy
            .filter { $0.cachedAt == nil }
            .compactMap(\.value.primaryRun)
            .first { $0.state != .ended }?.id
    }

    func reportTriageFailure(_ action: String, work: WorkId, detail: String, notices: NoticeCenter) {
        notices.post(Notice("\(action) \(projection.title(for: .work(work))) · \(detail)"))
    }

    func detail(for work: WorkId) async throws -> WorkDetail {
        try await transport.workDetail(work)
    }

    func checkpointTarget(for work: WorkId) -> WaitingStop? {
        let replies = checkpointReplies[work] ?? []
        return replies.last(where: \.isPending)?.target
            ?? projection.answeringCheckpoint(for: work) ?? replies.last { $0.state != .ready }?.target
    }

    func checkpointReply(for stop: WaitingStop) -> CheckpointReply? {
        checkpointReplies[stop.work]?.first { $0.target.id == stop.id }
    }

    func answerCheckpoint(_ value: String, at stop: WaitingStop, notices: NoticeCenter) async {
        let reply: CheckpointReply
        if let existing = checkpointReply(for: stop) {
            reply = existing
        } else {
            reply = CheckpointReply(target: stop)
            checkpointReplies[stop.work, default: []].removeAll { candidate in
                !candidate.isPending
            }
            checkpointReplies[stop.work, default: []].append(reply)
        }
        await reply.submit(value, connected: isLive(stop.machine), notices: notices, reply: transport.reply)
    }

    func readCheckpoint(_ reply: CheckpointReply, notices: NoticeCenter) async {
        await reply.checkStatus(notices: notices, read: transport.checkpointOutcome)
        // Desktop returns the dock to the live choices after a waiting read.
        if reply.canSubmit { checkpointReplies[reply.target.work]?.removeAll { $0 === reply } }
    }

    func resolveLink(_ url: URL, using query: RegistryQuery) async throws -> ViewAddress {
        let target = try await query.workLink(url).target
        let explicitSession = URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .queryItems?.contains { $0.name == "session" } == true
        if target.path == nil, explicitSession, let session = target.session {
            let matches = projection.retainedSessions.filter { address in
                address.id == session && (target.executionMachine == nil || address.machine == target.executionMachine)
            }
            if matches.count == 1, let address = matches.first {
                return ViewAddress(place: .session(machineId: address.machine, id: address.id))
            }
        }
        let work = try await target.workID(using: query)
        guard let path = target.path else { return ViewAddress(place: .work(work)) }
        let place = ViewAddress.Place.work(work)
        var checkouts = projection.checkouts(for: place).compactMap { address in
            projection.workspace(address.place).map { (machine: address.machine, workspace: $0.value) }
        }.filter { target.executionMachine == nil || $0.machine == target.executionMachine }
        if checkouts.isEmpty {
            // A URL can open the app before the fleet subscription has published its first reading.
            let reports = MachineReport.merge(try await query.machineStates(), holding: [:])
            checkouts = reports.flatMap { machine, report -> [(machine: String, workspace: Workspace)] in
                guard target.executionMachine == nil || target.executionMachine == machine else { return [] }
                let execution = report.state?.works.first { $0.workId == work }
                return (execution?.workspaces ?? []).filter { $0.endedAt == nil }.map { (machine, $0) }
            }
        }
        guard checkouts.count == 1, let checkout = checkouts.first else {
            throw RegistryQueryError("This file link needs one active Workspace on its Machine.")
        }
        return try fileAddress(in: place, machine: checkout.machine, checkout: checkout.workspace,
                               path: path, line: target.line.map(Int.init))
    }

    func activeCheckout(machine: String, workspace: WorkspaceId?) -> Workspace? {
        guard let workspace, let report = projection.workspace(.workspace(machineId: machine, id: workspace)),
              report.value.endedAt == nil else { return nil }
        return report.value
    }

    func fileAddress(in place: ViewAddress.Place, machine: String, checkout: Workspace?,
                     path: String, line: Int?) throws -> ViewAddress {
        guard let checkout else {
            throw RegistryQueryError("This file needs an active Workspace on \(machineName(machine)).")
        }
        guard let relative = checkoutRelativePath(path, in: checkout.path), line.map({ $0 > 0 }) ?? true else {
            throw RegistryQueryError("This link does not name a file inside the Workspace.")
        }
        return ViewAddress(place: place, target: .file(machineId: machine, workspace: checkout.id,
            path: relative, line: line, revision: nil))
    }

    func isAttended(_ id: WorkId) -> Bool {
        pendingAttendance[id]?.attended ?? (projection.attendedOwners[id] != nil)
    }

    func attendanceHelp(_ id: WorkId) -> String {
        // work.attend runs on the owning Machine. Only conversations there can answer.
        let owners = attendedOwners(for: id)
        let machine = owners.isEmpty ? localMachineId : owners.count == 1 ? owners.first : nil
        let place = machine.map { $0 == localMachineId ? "this Mac" : machineName($0) } ?? "the owning Machine"
        if !isAttended(id) {
            return "Attend · Its checkpoints come to you on \(place). Its conversation can answer for unattended Work beneath it."
        }
        guard let machine else {
            return "Unattend · An open conversation for attended Work above can answer on the owning Machine. Otherwise checkpoints come to you."
        }
        if let parent = projection.ancestors(of: id).first(where: { work in
            isAttended(work.id) && projection.states[work.id]?.contains {
                $0.machine == machine && $0.value.attended && $0.value.primarySessionId != nil
            } == true
        }) {
            return "Unattend · \(parent.displayName)’s conversation can answer its checkpoints while open on \(place). Otherwise they come to you."
        }
        return "Unattend · Checkpoints still come to you. This conversation stops waking automatically."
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

    @discardableResult
    func setAttended(_ attended: Bool, for id: WorkId, notices: NoticeCenter, failureAction: String? = nil) -> Task<Bool, Never>? {
        guard pendingAttendance[id]?.isSending != true, isAttended(id) != attended else { return nil }
        let previousChange = pendingAttendance[id]
        let change = AttendanceChange(owners: attendedOwners(for: id), attended: attended)
        pendingAttendance[id] = change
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
                }
                if let failureAction {
                    reportTriageFailure(failureAction, work: id, detail: error.localizedDescription, notices: notices)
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
        guard isLive(position.machine), projection.reportedRunPositions.contains(position) else { return nil }
        let reading = RunReading()
        runReads[position] = reading
        return reading
    }

    func readRun(at position: WorkTreeProjection.RunPosition) async {
        guard !Task.isCancelled, isLive(position.machine),
              let reading = runReading(at: position), reading.value == nil else { return }
        if let request = reading.request {
            await request.value
            return
        }

        let request = Task { [weak reading, transport] in
            do {
                let run = try await transport.run(position.status.id, on: position.machine)
                guard !Task.isCancelled else { return }
                if run.status == position.status {
                    reading?.value = run
                    reading?.failure = nil
                } else { reading?.failure = "Workflow changed. Waiting for a new report." }
            } catch {
                if !Task.isCancelled { reading?.failure = error.localizedDescription }
            }
            reading?.request = nil
        }
        reading.request = request
        await request.value
    }

    func canBind(_ selection: ViewAddress.Place) -> Bool {
        guard case .session(let machine, _) = selection, machine == localMachineId else { return false }
        return projection.session(selection) != nil && projection.workID(for: selection) == nil && isLive(machine)
    }

    func canOperateWorkspace(_ selection: ViewAddress.Place) -> Bool {
        guard case .workspace(let machine, _) = selection,
              let report = projection.workspace(selection) else { return false }
        return machine == localMachineId && isLive(machine) && report.value.endedAt == nil
    }

    func workspaceDestinations(from selection: ViewAddress.Place) -> [String] {
        guard case .workspace(let source, _) = selection, source == localMachineId,
              projection.workspace(selection)?.value.workId != nil else { return [] }
        return machines.keys.filter { $0 != source && isLive($0) }.sorted { (machineName($0), $0) < (machineName($1), $1) }
    }

    func isLive(_ id: String) -> Bool {
        machines[id]?.stateReach.isLive == true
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

    private func observeWorkTree() async {
        var previous: Bool?
        var reader: Task<Void, Never>?
        let changes = Observations { self.openWindows.contains { $0.state.sidebarFilter.run == .done } }
        for await includeEnded in changes where includeEnded != previous {
            reader?.cancel()
            await reader?.value
            guard !Task.isCancelled else { break }
            previous = includeEnded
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
                if let state = reading.current {
                    let latest = MachineReport.merge(state.machines, holding: fleet)
                    guard latest != fleet || state.setAside != setAside else { continue }
                    fleet = latest
                    setAside = state.setAside
                    await rebuildProjection()
                    await persist { try await self.cache.saveMachines(latest, setAside: state.setAside) }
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
                    // Binding MachineReport across the state read crashes Swift 6.2.3's -O CopyPropagation pass.
                    guard next.machines[id]?.stateReach.isLive == true else { return false }
                    return !isLive(id) || next.machines[id]?.state?.observedAt != machines[id]?.state?.observedAt
                }
                if reported { pendingAttendance[work] = nil }
            }
        }
    }

    private func rebuildProjection() async {
        projectionGeneration += 1
        let generation = projectionGeneration
        let works = workList?.works ?? []
        let revisions = workList?.revisions ?? Revisions([:])
        let machines = fleet, setAside = self.setAside
        let previous = projection
        let next = await Task.detached(priority: .userInitiated) {
            WorkTreeProjection(works: works, machines: machines, setAside: setAside, carrying: previous)
        }.value
        guard generation == projectionGeneration else { return }
        reconcileAttendance(with: next)
        for position in runReads.keys where !next.reportedRunPositions.contains(position) {
            runReads.removeValue(forKey: position)?.request?.cancel()
        }
        if publishedWorkTree, let attentionNotifications {
            let focused: WorkId? = if NSApp?.isActive == true, let key = openWindows.first(where: { $0.nsWindow?.isKeyWindow == true }) {
                key.canvas.selection.flatMap(next.workID)
            } else { nil }
            attentionNotifications.publish(from: projection, to: next, focused: focused)
        }
        publishedWorkTree = workList != nil
        projection = next
        projectionRevisions = revisions
        for window in openWindows {
            if window.state.expandedWork == nil { window.state.seedExpansion(in: next) }
            if let id = next.workID(for: window.canvas), previous.work(id) == nil { window.reveal(id) }
        }
        for reply in checkpointReplies.values.joined() {
            guard case .held = reply.state, isLive(reply.target.machine) else { continue }
            Task {
                guard isLive(reply.target.machine) else { return }
                await reply.sendHeldAnswer(reply: transport.reply)
            }
        }
    }

    private func persist(_ write: () async throws -> Void) async {
        do { try await write() }
        catch { logger.error("Could not save Desktop snapshot: \(error.localizedDescription)") }
    }
}

struct WorkMachineUnavailable: LocalizedError {
    var errorDescription: String? { "The target Machine is not live." }
}
