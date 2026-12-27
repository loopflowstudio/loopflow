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
    private let preferencesStore: DesktopPreferencesStore
    @ObservationIgnored private var preferencesSave: Task<Void, Never>?
    private let imageDirectory: URL
    private let attentionNotifications: AttentionNotificationService?
    @ObservationIgnored weak var window: NSWindow?
    private(set) var publishedWorkTree: Bool
    private let logger = Logger(subsystem: "studio.loopflow", category: "work")

    private var workList: WorkList?
    var machines: [String: MachineReport] { projection.machines }
    @ObservationIgnored private var fleet: [String: MachineReport] = [:]
    @ObservationIgnored private var setAside: SetAside?
    private var pendingAttendance: [WorkId: AttendanceChange] = [:]
    private var projectionGeneration = 0
    private(set) var navigationGeneration = 0
    private(set) var observationGeneration = 0
    private var waitingSelection: WaitingItem?
    var selectedWaitingItem: WaitingItem.ID? { waitingSelection?.id }
    private var checkpointReplies: [WorkId: [CheckpointReply]] = [:]
    @ObservationIgnored var openRepositoriesWindow: (() -> Void)?
    let switcher = WorkPaletteController()
    var shellDock: WorkShellDockStore?
    @ObservationIgnored var narrowCanvas = false
    private(set) var visitFocus: PaneFocus?
    @ObservationIgnored var portfolioCursor: ViewAddress.Place?
    @ObservationIgnored private var scrollOffsetY: Double
    @ObservationIgnored private var companions: [ViewAddress.Place: WorkCompanionStore] = [:]
    @ObservationIgnored private var composers: [ViewAddress.Place: WorkComposer] = [:]
    @ObservationIgnored private var runReads: [WorkTreeProjection.RunPosition: RunReading] = [:]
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
    var canvas: ViewAddress.Place { restoringVisit.canvas }
    var scope: WorkId? { projection.resolvedScope(restoringVisit.scope, at: canvas) }
    var restoringVisit: WorkVisit { preferences.visits.current }
    var preferences: DesktopPreferences {
        didSet {
            guard preferences != oldValue else { return }
            let store = preferencesStore, previous = preferencesSave, latest = preferences, logger = logger
            previous?.cancel()
            preferencesSave = Task {
                await previous?.value
                guard !Task.isCancelled else { return }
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
        let focus = savedPreferences.visits.current.focus
        visitFocus = focus == .shell ? .companion : focus
        scrollOffsetY = savedPreferences.visits.current.scrollOffsetY
        portfolioCursor = savedPreferences.visits.current.portfolioCursor

        let cachedMachines = snapshot?.machines ?? [:]
        workList = snapshot?.work
        publishedWorkTree = snapshot?.work != nil
        fleet = cachedMachines
        setAside = snapshot?.setAside
        projection = WorkTreeProjection(works: snapshot?.work?.works ?? [], machines: cachedMachines,
                                        setAside: snapshot?.setAside)
        preferences.seedExpansion(in: projection)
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

    var portfolioSearch = "" { didSet { portfolioFocus = nil } }
    var portfolioFilter = WorkStatusFilter.all { didSet { portfolioFocus = nil } }
    var portfolioFocus: WorkId?

    var portfolioQuery: PortfolioQuery {
        PortfolioQuery(root: scope, records: preferences.portfolioRecords, filter: portfolioFilter, attended: attendedWork,
                       search: portfolioSearch.trimmingCharacters(in: .whitespacesAndNewlines),
                       expanded: preferences.expandedWork ?? [], focusBranch: portfolioFocus)
    }

    func drillDown(_ branch: WorkId, _ status: WorkStatusFilter) {
        portfolioSearch = ""
        portfolioFilter = status
        portfolioFocus = branch
    }

    func showAllRecords(search: String = "", filter: WorkStatusFilter = .all) {
        portfolioFilter = filter
        portfolioSearch = search
        preferences.portfolioRecords = .allRecords
        navigate(to: .init(place: .portfolio), in: nil)
    }

    var sidebarQuery: PortfolioQuery {
        let filter = preferences.sidebarFilter
        return PortfolioQuery(root: scope, filter: filter.run, attendedOnly: filter.attendedOnly, attended: attendedWork,
                              machine: machines.count > 1 ? filter.machine : nil, expanded: preferences.expandedWork ?? [])
    }

    var sidebarEntries: [WorkTreeProjection.PortfolioRow] {
        projection.portfolioRows(sidebarQuery, active: projection.workID(for: canvas))
    }

    var navigationTargets: [ViewAddress.Place] {
        sidebarEntries.map { .work($0.id) }
    }

    func selectSidebarWork(_ id: WorkId, ordered: [WorkId], extending: Bool, toggling: Bool) {
        if triaging {
            if !extending && !toggling { navigate(to: .init(place: .work(id))) }
            return
        }
        if extending, let anchor = selectionAnchor ?? projection.workID(for: canvas),
           let first = ordered.firstIndex(of: anchor), let last = ordered.firstIndex(of: id) {
            selectionAnchor = anchor
            selectedWorkIDs = Set(ordered[min(first, last)...max(first, last)])
        } else if extending || toggling {
            selectionAnchor = id
            if !toggling || selectedWorkIDs.remove(id) == nil { selectedWorkIDs.insert(id) }
        } else {
            clearSidebarSelection()
            navigate(to: .init(place: .work(id)))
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
                    guard let write = setAttended(false, for: id, failureAction: "Unattend"), await write.value else { continue }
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
                guard canSetAttended(id), let write = setAttended(true, for: id, failureAction: "Undo Unattend") else {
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

    func moveHorizontally(in rows: [WorkTreeProjection.PortfolioRow], from index: Int, right: Bool) -> Int? {
        let row = rows[index]
        if let expanded = row.expanded, expanded != right {
            toggleBranch(row.id)
            return index
        }
        if right {
            let next = index + 1
            return rows.indices.contains(next) && rows[next].depth > row.depth ? next : nil
        }
        return rows[..<index].lastIndex { $0.depth < row.depth }
    }

    func toggleBranch(_ id: WorkId) {
        var expanded = preferences.expandedWork ?? []
        if !expanded.insert(id).inserted { expanded.remove(id) }
        preferences.expandedWork = expanded
    }

    func reveal(_ id: WorkId) {
        let path = projection.branchPath(to: id)
        guard !path.isEmpty else { return }
        let expanded = preferences.expandedWork ?? []
        if !expanded.isSuperset(of: path) { preferences.expandedWork = expanded.union(path) }
    }

    func detail(for work: WorkId) async throws -> WorkDetail {
        try await transport.workDetail(work)
    }

    func proof(for work: WorkId) async throws -> WorkProof {
        try await transport.workProof(work)
    }

    func companion(for place: ViewAddress.Place) -> WorkCompanionStore {
        if let existing = companions[place] { return existing }
        let companion = WorkCompanionStore()
        if place == canvas, let target = restoringVisit.target { companion.select(target) }
        companions[place] = companion
        return companion
    }

    func showCompanion(_ mode: CompanionMode) {
        guard let place = canvas.selection else { return }
        navigate(to: .init(place: place, target: companion(for: place).destination(mode)))
    }

    func setScope(_ id: WorkId?) {
        let place = projection.scope(id, contains: canvas) ? canvas : .portfolio
        navigate(to: .init(place: place), in: id)
    }

    func navigate(to address: ViewAddress, focus: PaneFocus? = nil) {
        var root = scope
        while let id = root, !projection.scope(id, contains: address.place) {
            root = projection.scopeParent(of: id)
        }
        navigate(to: address, in: root, focus: focus)
    }

    private func navigate(to address: ViewAddress, in scope: WorkId?, focus: PaneFocus? = nil) {
        let canvas = address.place
        let focus: PaneFocus? = address.target == nil ? focus : .companion
        guard canvas != self.canvas || scope != restoringVisit.scope || focus != nil else { return }
        var log = capturedVisits
        let target = address.target ?? companions[canvas]?.target
        var visit = WorkVisit(canvas: canvas, scope: scope, target: target, focus: focus)
        if canvas == self.canvas, scope != restoringVisit.scope, canvas != .portfolio {
            visit.target = target ?? restoringVisit.target
            visit.focus = focus ?? visitFocus
            visit.scrollOffsetY = scrollOffsetY
        }
        log.record(visit)
        restore(log)
    }

    func noteFocus(_ focus: PaneFocus, on canvas: ViewAddress.Place) {
        if canvas == self.canvas { visitFocus = focus }
    }

    func noteScroll(_ offset: Double, on canvas: ViewAddress.Place) {
        if canvas == self.canvas { scrollOffsetY = offset }
    }

    func saveViewport() { preferences.visits = capturedVisits }

    func canStep(_ direction: WorkHistoryDirection) -> Bool {
        direction == .back ? preferences.visits.canGoBack : preferences.visits.canGoForward
    }

    func step(_ direction: WorkHistoryDirection) {
        var log = capturedVisits
        guard log.step(direction) else { return }
        restore(log)
    }

    func revisit(_ place: ViewAddress.Place) {
        var log = capturedVisits
        log.revisit(place)
        restore(log)
    }

    var recent: [ViewAddress.Place] { preferences.visits.recent }

    func jumpToNextWaiting() {
        let waiting = projection.waiting
        guard !waiting.isEmpty else { return }
        let current = waiting.firstIndex { $0.id == selectedWaitingItem }
        openWaiting(waiting[current.map { ($0 + 1) % waiting.count } ?? 0])
    }

    func focusCheckpoint(_ stop: WaitingStop) {
        navigate(to: .init(place: .work(stop.work)), focus: .checkpoint)
        waitingSelection = .stop(stop)
    }

    func openWaiting(_ item: WaitingItem) {
        guard projection.waitingItems(for: item.work).contains(where: { $0.id == item.id }) else { return }
        switch item {
        case .stop(let stop): focusCheckpoint(stop)
        case .landing:
            navigate(to: .init(place: .work(item.work)), focus: .companion)
            waitingSelection = item
        }
    }

    func checkpointTarget(for work: WorkId) -> WaitingStop? {
        if case .stop(let selected) = waitingSelection, selected.work == work, canvas.selection == .work(work) {
            return projection.answeringCheckpoint(for: work, selected: selected.id) ?? selected
        }
        let replies = checkpointReplies[work] ?? []
        return replies.last(where: \.isPending)?.target
            ?? projection.answeringCheckpoint(for: work) ?? replies.last { $0.state != .ready }?.target
    }

    func checkpointReply(for stop: WaitingStop) -> CheckpointReply? {
        checkpointReplies[stop.work]?.first { $0.target.id == stop.id }
    }

    func answerCheckpoint(_ value: String, at stop: WaitingStop) async {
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

    func readCheckpoint(_ reply: CheckpointReply) async {
        await reply.checkStatus(notices: notices, read: transport.checkpointOutcome)
        // Desktop returns the dock to the live choices after a waiting read.
        if reply.canSubmit { checkpointReplies[reply.target.work]?.removeAll { $0 === reply } }
    }

    private var capturedVisits: WorkVisitLog {
        var log = preferences.visits
        log.updateCurrent(focus: visitFocus, scrollOffsetY: scrollOffsetY, portfolioCursor: portfolioCursor)
        return log
    }

    private func restore(_ log: WorkVisitLog) {
        navigationGeneration += 1
        waitingSelection = nil
        if restoringVisit.scope != log.current.scope {
            portfolioFocus = nil
            clearSidebarSelection()
        }
        if let place = log.current.canvas.selection {
            if let id = projection.workID(for: place) { reveal(id) }
            companion(for: place).select(log.current.target ?? .brief)
        }
        if canvas != log.current.canvas { shellDock = nil }
        visitFocus = log.current.focus == .shell && shellDock?.isDocked != true ? .companion : log.current.focus
        scrollOffsetY = log.current.scrollOffsetY
        portfolioCursor = log.current.portfolioCursor
        preferences.visits = log
    }

    func composer(for selection: ViewAddress.Place) -> WorkComposer {
        if let composer = composers[selection] { return composer }
        let composer = WorkComposer()
        composers[selection] = composer
        return composer
    }

    func openDeepLink(_ url: URL, using query: RegistryQuery) {
        Task {
            do { try await openChatLink(url, using: query) }
            catch is CancellationError {}
            catch { notices.post(Notice(error.localizedDescription)) }
        }
    }

    func openChatLink(_ url: URL, using query: RegistryQuery) async throws {
        let generation = navigationGeneration
        let address = try await resolveLink(url, using: query)
        guard navigationGeneration == generation else { return }
        navigate(to: address)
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

    func openTerminalFile(_ file: TerminalHyperlink.File, in place: ViewAddress.Place, machine: String,
                          checkout: Workspace?, reveal: (URL) -> Void) throws {
        let local = machine == localMachineId
        if local && !file.isLocal() { throw TerminalHyperlink.File.OpenError.anotherMachine }

        let address: ViewAddress
        do {
            address = try fileAddress(in: place, machine: machine, checkout: checkout, path: file.path, line: file.line)
        } catch where file.path.hasPrefix("/") {
            guard local else { throw RegistryQueryError("This file is on \(machineName(machine)).") }
            reveal(try file.openableURL())
            return
        }

        if local, let checkout, case .file(_, _, let path, _, _) = address.target,
           let folder = try TerminalHyperlink.File.localDirectory(path, in: checkout.path) {
            reveal(folder)
        } else {
            navigate(to: address)
        }
    }

    func stageDrop(_ drop: WorkDrop, onto id: WorkId) async throws {
        let selection = ViewAddress.Place.work(id)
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
            self?.navigate(to: .init(place: selection), focus: .composer)
        }))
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
    func setAttended(_ attended: Bool, for id: WorkId, failureAction: String? = nil) -> Task<Bool, Never>? {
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

    func bind(_ selection: ViewAddress.Place, to work: WorkId) async throws {
        guard case .session(let machine, let id) = selection, canBind(selection), projection.work(work) != nil else {
            throw WorkBindingUnavailable()
        }
        try await transport.bindSession(id, on: machine, to: work)
        if canvas == selection { navigate(to: .init(place: .work(work))) }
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

    func perform(_ action: WorkspaceAction, on selection: ViewAddress.Place) async throws -> Workspace {
        guard case .workspace(let source, let id) = selection,
              canOperateWorkspace(selection) else { throw WorkspaceUnavailable() }
        if case .move(let destination) = action {
            guard workspaceDestinations(from: selection).contains(destination) else { throw WorkMachineUnavailable() }
        }
        let workspace = try await transport.perform(action, workspace: id, on: source)
        if case .move(let destination) = action, canvas == selection {
            navigate(to: .init(place: .workspace(machineId: destination, id: workspace.id)))
        }
        return workspace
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
        let changes = Observations { self.preferences.sidebarFilter.run == .done }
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
            let focused: WorkId? = if NSApp?.isActive == true, window?.isKeyWindow == true {
                canvas.selection.flatMap(next.workID)
            } else { nil }
            attentionNotifications.publish(from: projection, to: next, focused: focused)
        }
        publishedWorkTree = workList != nil
        projection = next
        if preferences.expandedWork == nil { preferences.seedExpansion(in: next) }
        if let id = next.workID(for: canvas), previous.work(id) == nil { reveal(id) }
        for reply in checkpointReplies.values.joined() {
            guard case .held = reply.state, isLive(reply.target.machine) else { continue }
            Task {
                guard isLive(reply.target.machine) else { return }
                await reply.sendHeldAnswer(notices: notices, reply: transport.reply)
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
        throw RegistryQueryError("The link does not identify Work.")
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
