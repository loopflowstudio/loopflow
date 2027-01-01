import AppKit
import Foundation
import Loopflow
import Observation
import OSLog

enum WorkTriageAction: Equatable {
    case unattend
    case pause
    case end(WorkEnding)

    static let complete = Self.end(.complete)
    static let abandon = Self.end(.abandon)

    var verb: String {
        switch self {
        case .unattend: "unattended"
        case .pause: "paused"
        case .end(.complete): "completed"
        case .end(.abandon): "abandoned"
        }
    }
}

@MainActor @Observable
final class WorkStore {
    let transport: any WorkTransport
    private let cache: DesktopSnapshotCache
    let preferences: DesktopPreferencesStore
    let imageDirectory: URL
    let transcripts: SessionTranscriptRegistry
    private let attentionNotifications: AttentionNotificationService?
    private let logger = Logger(subsystem: "studio.loopflow", category: "work")

    private(set) var repositoryUsage = Reading<RepositoryUsageSeries>.loading
    private(set) var usageByRepository: [WorkId: RepositoryUsage] = [:]
    @ObservationIgnored private var usageRequest: Task<Void, Never>?
    @ObservationIgnored private var nextUsageRefresh: ContinuousClock.Instant?

    private var workList: WorkList?
    private var projectionRevisions: Revisions?
    var publishedWorkTree: Bool { projectionRevisions != nil }
    private var pendingEnded = RevisionFencedWrites<WorkId, Bool>()
    private var completedWork: Set<WorkId> = []
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    @ObservationIgnored private var setAside: SetAside?
    private var pendingAttendance = RevisionFencedWrites<Holding, Bool>()
    private var projectionGeneration = 0
    private(set) var observationGeneration = 0
    let refusals = LaunchRefusals()
    private var checkpointReplies: [WorkId: [CheckpointReply]] = [:]
    @ObservationIgnored var openRepositoriesWindow: (() -> Void)?
    @ObservationIgnored private var runReads: [WorkTreeProjection.RunPosition: RunReading] = [:]

    // A request belongs to a live Run position, not to a scrolling row. Each
    // row observes only its Run, even when several reads finish together.
    @MainActor @Observable
    final class RunReading {
        fileprivate(set) var value: Run?
        fileprivate(set) var failure: FailureText?
        @ObservationIgnored fileprivate var request: Task<Void, Never>?
    }

    private struct Holding: Hashable {
        let work: WorkId
        let machine: String

        func apply(_ attended: Bool, to holders: inout Set<String>) {
            if attended { holders.insert(machine) }
            else { holders.remove(machine) }
        }
    }

    private(set) var projection: WorkTreeProjection
    private(set) var localMachineId: String?
    private(set) var workListError: FailureText?
    private(set) var fleetError: FailureText?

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
        projectionRevisions = snapshot?.work?.revisions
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
        pendingEnded.hold(id, ended, at: revisions)
        releaseEnded(at: projectionRevisions)
        if ended { completedWork.insert(id) }
        else { completedWork.remove(id) }
    }

    func ended(_ id: WorkId) -> Bool? {
        if let write = pendingEnded[id] { return write.value }
        if let work = projection.work(id) { return work.ended != nil }
        // The open-only list also omits open children of ended parents.
        return completedWork.contains(id) ? true : nil
    }

    private func releaseEnded(at revisions: Revisions?) {
        guard let revisions else { return }
        let remaining = pendingEnded.releasing { _, entry in
            guard case .answered(let answer) = entry.phase else { return false }
            return revisions.covers(answer)
        }
        if let remaining { pendingEnded = remaining }
    }

    /// An offline route names one blocking Machine when it can.
    enum WriteRoute: Equatable { case live, offline(String?) }

    func triageRoute(for id: WorkId) -> WriteRoute? {
        guard let work = projection.work(id), ended(id) == false, !work.isRepository,
              projection.ancestors(of: id).contains(where: \.isRepository) else { return nil }
        if let owner = work.owner?.machineId { return route(through: [owner]) }
        let reports = projection.states[id] ?? []
        guard let first = reports.first else {
            if let localMachineId, isLive(localMachineId) { return .live }
            return .offline(localMachineId)
        }
        if reports.contains(where: { $0.cachedAt == nil }) { return .live }
        return .offline(reports.allSatisfy { $0.machine == first.machine } ? first.machine : nil)
    }

    private func route(through machines: Set<String>) -> WriteRoute {
        guard !machines.isEmpty else { return .offline(nil) }
        let offline = machines.lazy.filter { !self.isLive($0) }.min()
        return offline.map(WriteRoute.offline) ?? .live
    }

    func offlineReason(_ machine: String?, for id: WorkId) -> String {
        if let machine {
            if machine == localMachineId { return "This Mac is offline." }
            if let name = machines[machine]?.name { return "\(name) is offline." }
            if machine == projection.work(id)?.owner?.machineId { return "The owning Machine is offline." }
            if projection.execution(for: id) != nil { return "Another Machine is offline." }
        }
        return "No live Machine reports this Work."
    }

    func canApply(_ action: WorkTriageAction, to id: WorkId) -> Bool {
        if action == .unattend { return isAttended(id) && canSetAttended(id) }
        if action == .pause && currentRun(of: id) == nil { return false }
        return triageRoute(for: id) == .live
    }

    /// The Run a live Machine reports as the Work's current one.
    func currentRun(of id: WorkId) -> RunId? {
        (projection.states[id] ?? []).lazy
            .filter { $0.cachedAt == nil }
            .compactMap(\.value.primaryRun)
            .first { $0.state != .ended }?.id
    }

    func triageFailure(_ verb: String, for work: WorkId, error: any Error) -> Notice {
        .write(projection.title(for: .work(work)), verb, unconfirmed: error.leavesWriteUnconfirmed, failure: FailureText(error))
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
        await reply.submit(value, connected: isLive(stop.machine), notices: notices, inline: refusals, reply: transport.reply)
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
                return ViewAddress(place: address.place)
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

    func holders(of work: WorkId) -> Set<String> {
        var holders = projection.attendedOwners[work] ?? []
        for (holding, entry) in pendingAttendance.entries where holding.work == work {
            holding.apply(entry.value, to: &holders)
        }
        return holders
    }

    func isAttended(_ id: WorkId) -> Bool { !holders(of: id).isEmpty }

    // Only the server knows where unowned Work runs. This Mac carries the
    // request and holds the optimistic Attend until the receipt names a Machine.
    private func attendanceGate(_ attend: Bool, for id: WorkId) -> Set<String> {
        guard attend else { return holders(of: id) }
        guard let machine = projection.work(id)?.owner?.machineId ?? localMachineId else { return [] }
        return [machine]
    }

    func attendanceHelp(_ id: WorkId) -> String {
        let attend = !isAttended(id)
        let gate = attendanceGate(attend, for: id)
        if case .offline(let machine) = route(through: gate) {
            let verb = attend ? "Attend" : "Unattend"
            return "\(verb) · \(offlineReason(machine, for: id))"
        }
        // Only conversations on the Machine handling attendance can answer.
        let machine = gate.count == 1 ? gate.first : nil
        let place = machine.map(machineLocation) ?? "the owning Machine"
        if attend {
            return "Attend · Its checkpoints come to you on \(place). Its conversation can answer for unattended Work beneath it."
        }
        guard let machine else {
            return "Unattend · An open conversation for attended Work above can answer on the owning Machine. Otherwise checkpoints come to you."
        }
        if let parent = projection.ancestors(of: id).first(where: { work in
            holders(of: work.id).contains(machine) && projection.states[work.id]?.contains {
                $0.machine == machine && $0.value.primarySessionId != nil
            } == true
        }) {
            return "Unattend · \(parent.displayName)’s conversation can answer its checkpoints while open on \(place). Otherwise they come to you."
        }
        return "Unattend · Checkpoints still come to you. This conversation stops waking automatically."
    }

    var attendedWork: Set<WorkId> {
        var attended = Set(projection.attendedOwners.keys)
        var changes: [WorkId: Set<String>] = [:]
        for (holding, entry) in pendingAttendance.entries {
            let id = holding.work
            holding.apply(entry.value, to: &changes[id, default: projection.attendedOwners[id] ?? []])
        }
        for (id, holders) in changes {
            if holders.isEmpty { attended.remove(id) }
            else { attended.insert(id) }
        }
        return attended
    }

    func canSetAttended(_ work: WorkId) -> Bool {
        !isSendingAttendance(for: work) && route(through: attendanceGate(!isAttended(work), for: work)) == .live
    }

    private func isSendingAttendance(for work: WorkId) -> Bool {
        pendingAttendance.entries.contains { $0.key.work == work && $0.value.isSending }
    }

    /// Undo pins the Machines a previous Unattend cleared. Return only the
    /// Machines that confirmed so a partial write is still undoable.
    @discardableResult
    func setAttended(_ attended: Bool, for id: WorkId, on machines: Set<String>? = nil,
                     notices: NoticeCenter) -> Task<Set<String>, Never>? {
        guard !isSendingAttendance(for: id), machines != nil || isAttended(id) != attended else { return nil }
        let targets = machines ?? attendanceGate(attended, for: id)
        guard route(through: targets) == .live else { return nil }

        let writes = targets.map { machine in
            let holding = Holding(work: id, machine: machine)
            let requestID = UUID().uuidString
            let previous = pendingAttendance.begin(holding, attended, requestID: requestID)
            return (holding: holding, requestID: requestID, previous: previous)
        }
        return Task {
            await withTaskGroup(of: (Int, Result<AttendReceipt, any Error>).self) { group in
                for (index, write) in writes.enumerated() {
                    let machine = attended && machines == nil ? nil : write.holding.machine
                    group.addTask { [transport, requestID = write.requestID] in
                        do {
                            let receipt = try await transport.attendWork(id, attended: attended, on: machine,
                                                                         requestID: requestID)
                            return (index, .success(receipt))
                        } catch {
                            return (index, .failure(error))
                        }
                    }
                }

                var confirmed = Set<String>()
                var failures: [String: any Error] = [:]
                for await (index, result) in group {
                    let (holding, requestID, previous) = writes[index]
                    guard pendingAttendance[holding]?.phase == .sending(requestID) else { continue }
                    switch result {
                    case .success(let receipt):
                        let actual = Holding(work: id, machine: receipt.attendance.machineId)
                        if actual != holding {
                            pendingAttendance.restore(previous, for: holding, requestID: requestID)
                        }
                        let value = receipt.attendance.execution.attended
                        pendingAttendance.hold(actual, value, at: receipt.revisions)
                        if value == attended { confirmed.insert(actual.machine) }
                    case .failure(let error):
                        failures[holding.machine] = error
                        if error.leavesWriteUnconfirmed {
                            pendingAttendance.markUnconfirmed(holding, requestID: requestID)
                        } else {
                            pendingAttendance.restore(previous, for: holding, requestID: requestID)
                        }
                    }
                    // A newer reading may already have arrived while the write was in flight.
                    releaseAttendance(in: projection)
                }
                if let failure = failures.min(by: { $0.key < $1.key }) {
                    notices.post(triageFailure(attended ? "attended" : "unattended", for: id, error: failure.value))
                }
                return confirmed
            }
        }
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
                } else { reading?.failure = .sentence("Workflow changed. Waiting for a new report.") }
            } catch {
                if !Task.isCancelled { reading?.failure = FailureText(error) }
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
        projection.machineName(id)
    }

    func machineLocation(_ id: String) -> String {
        id == localMachineId ? "this Mac" : machineName(id)
    }

    func machineFreshness(_ id: String) -> String {
        machineUnavailability(id)?.line ?? "live"
    }

    func machineUnavailability(_ id: String) -> FailureText? {
        guard let machine = machines[id] else { return .sentence("awaiting report") }
        return machine.unavailability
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
        guard projection.wakeableSession(at: address) != nil else { throw WorkMachineUnavailable() }
        do {
            return try await transport.attachment(for: address.id, on: address.machine)
        } catch where ServerLink.lostLink(error) || (error as? ServerError)?.code == .unavailable {
            try await Task.sleep(for: .milliseconds(250))
            guard projection.wakeableSession(at: address) != nil else { throw WorkMachineUnavailable() }
            return try await transport.attachment(for: address.id, on: address.machine)
        }
    }

    func openViewer(_ viewer: WorkTerminalViewer, for address: WorkTreeProjection.SessionAddress) async throws {
        guard projection.wakeableSession(at: address) != nil else { throw WorkMachineUnavailable() }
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
            if !Task.isCancelled { workListError = FailureText(error) }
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
            if !Task.isCancelled { fleetError = FailureText(error) }
        }
        await markFleetCached()
    }

    private func markFleetCached() async {
        guard fleet.values.contains(where: { $0.stateReach.isLive }) else { return }
        fleet = fleet.mapValues(\.cached)
        await rebuildProjection()
    }

    private func releaseAttendance(in reading: WorkTreeProjection) {
        let remaining = pendingAttendance.releasing { holding, entry in
            let id = holding.machine
            // Binding MachineReport across the state read crashes Swift 6.2.3's -O CopyPropagation pass.
            guard reading.machines[id]?.stateReach.isLive == true else { return false }
            switch entry.phase {
            case .sending: return false
            case .answered(let revisions):
                return reading.machines[id]?.state?.readAt.covers(revisions) == true
            case .unconfirmed:
                return !isLive(id) || reading.machines[id]?.state?.observedAt != machines[id]?.state?.observedAt
            }
        }
        if let remaining { pendingAttendance = remaining }
    }

    private func rebuildProjection() async {
        projectionGeneration += 1
        let generation = projectionGeneration
        let list = workList
        let machines = fleet, setAside = self.setAside
        let previous = projection
        let next = await Task.detached(priority: .userInitiated) {
            WorkTreeProjection(works: list?.works ?? [], machines: machines, setAside: setAside, carrying: previous)
        }.value
        guard generation == projectionGeneration else { return }
        releaseAttendance(in: next)
        releaseEnded(at: list?.revisions)
        for position in runReads.keys where !next.reportedRunPositions.contains(position) {
            runReads.removeValue(forKey: position)?.request?.cancel()
        }
        if publishedWorkTree, let attentionNotifications {
            let focused: WorkId? = if NSApp?.isActive == true, let key = openWindows.first(where: { $0.nsWindow?.isKeyWindow == true }) {
                key.canvas.selection.flatMap(next.workID)
            } else { nil }
            attentionNotifications.publish(from: projection, to: next, focused: focused)
        }
        projection = next
        projectionRevisions = list?.revisions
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
