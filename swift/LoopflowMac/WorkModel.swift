import AppKit
import Foundation
import Loopflow
import Observation

/// One Wave's share of the planning reading. `sequence` moves with each
/// planning frame; a nil `snapshot` says why the Wave has no live reading.
struct StreamedWaveDetail: Sendable {
    let wave: String
    let sequence: Int
    let snapshot: WaveRoadmap?
    let reason: String?
}

extension PendingChanges {
    /// Desktop's Machine: every window reads and writes through this one server.
    static var thisMachine: PendingChanges { DesktopMachine.changes }
}

/// A named `send`: a closure in a static initializer cannot be main actor-isolated.
@MainActor
private enum DesktopMachine {
    static let changes = PendingChanges(send: send)

    private static func send(_ write: ServedWrite, _ requestID: String) async throws -> Revisions? {
        try await RegistryQueryLocal.shared.change(write, requestID: requestID)
    }
}

/// What the workspace is waiting on: the one loading vocabulary every surface uses.
enum WorkReadingStatus: Equatable {
    /// Nothing to show yet; only a first launch without a saved workspace.
    case loading
    /// The saved workspace is shown while this launch's first reads finish.
    case updating
    case current
    /// The last refresh failed; what is shown is the last good reading.
    case failed(String)

    var message: String? {
        switch self {
        case .loading: "Loading work…"
        case .updating: "Updating…"
        case .current: nil
        case .failed(let reason): reason
        }
    }

    /// What the sidebar says while reads finish; a failure is the Notice's.
    var progress: String? {
        if case .failed = self { return nil }
        return message
    }
}

/// Readings keyed by planning Task id, so a late response can only settle
/// its own Task.
struct TaskReadings<Value> {
    fileprivate var values: [String: Reading<Value>] = [:]
    private var generations: [String: Int] = [:]
    private(set) var inFlight: Set<String> = []

    subscript(taskId: String) -> Reading<Value> { values[taskId] ?? .loading }

    fileprivate mutating func begin(_ taskId: String) -> Int {
        let generation = (generations[taskId] ?? 0) &+ 1
        generations[taskId] = generation
        inFlight.insert(taskId)
        return generation
    }

    fileprivate mutating func receive(_ value: Value, for taskId: String) {
        generations[taskId] = (generations[taskId] ?? 0) &+ 1
        inFlight.remove(taskId)
        values[taskId] = .available(value)
    }

    /// Whether `generation` is still the newest read for its Task.
    fileprivate mutating func finish(_ taskId: String, generation: Int) -> Bool {
        guard generations[taskId] == generation else { return false }
        inFlight.remove(taskId)
        return true
    }
}

/// A New Task submission from the click until its conversation is installed.
struct StartingTask: Equatable {
    let id: String
    let request: String
    let wave: WaveSnapshot?
    let graph: String?
    var error: String?
}

/// One resolved opening: its companion must never outlive or drift from the Session.
struct LinkedSession {
    let generation: Int
    let record: SessionRecord
    let task: RoadmapTask
    /// `record` came from preparing it, so its `open_argv` launches as is.
    var prepared: Bool
}

struct LinkedTaskPage: Equatable {
    let generation: Int
    let taskID: String
    let repo: String
}

@MainActor
@Observable
final class WorkModel {
    @ObservationIgnored private(set) var workspaceRegistry: SessionsWorkspaceRegistry?
    @ObservationIgnored private var workspaceRepository: String?

    private var viewOpening: UUID?
    private var selectionOpening: DesktopOpening?
    /// This Machine's changes shown before the readings that show them, shared
    /// by every window on it.
    let pendingChanges: PendingChanges
    private(set) var dashboardSaving = false

    private var selectionReadings: [RepositoryReadingKey: Reading<[WorkViewPlan]>] = [:] {
        didSet { reported(WorkPart.selections.rawValue, "Views", from: oldValue, to: selectionReadings) }
    }
    private(set) var selectionPlans: Reading<[WorkViewPlan]> {
        get { selectionReadings[repositoryReadingKey(repoPath ?? "")] ?? .loading }
        set { selectionReadings[repositoryReadingKey(repoPath ?? "")] = newValue }
    }

    /// The Working list for the repository or Wave the sidebar shows.
    private var taskListReadings: [RepositoryReadingKey: (wave: String?, reading: Reading<WorkViewPlan>)] = [:] {
        didSet {
            reported(WorkPart.taskList.rawValue, "Tasks", from: oldValue.mapValues(\.reading),
                     to: taskListReadings.mapValues(\.reading))
        }
    }
    private var taskListGeneration = 0

    func applyTaskList(_ plan: WorkViewPlan?, wave: String?, reason: String, readAt: Revisions? = nil) {
        taskListGeneration &+= 1
        let key = repositoryReadingKey(repoPath ?? "")
        let previous = taskListReadings[key]
        let kept = previous?.wave == wave ? previous?.reading : nil
        let next: Reading<WorkViewPlan> = plan.map { .available($0, readAt: readAt) }
            ?? (kept?.failed(reason) ?? .unavailable(lastGood: nil, reason: reason))
        guard previous?.wave != wave || previous?.reading != next else { return }
        // Hold the open Task's group from the reading it was seen in, before this one moves it.
        if previous?.wave == wave { holdSelectedStatusGroup() }
        taskListReadings[key] = (wave, next)
        holdSelectedStatusGroup()
        endLaunchWhenCurrent()
    }

    private var taskListWave: String? {
        if case .wave(let id) = navigation.sidebarScope { id } else { nil }
    }

    /// The list once it answers for the sidebar's current scope.
    var taskListReading: Reading<WorkViewPlan> {
        guard let entry = taskListReadings[repositoryReadingKey(repoPath ?? "")], entry.wave == taskListWave else { return .loading }
        return entry.reading
    }

    private var taskList: WorkViewPlan? {
        let wave = taskListWave
        let reading = taskListReading
        guard !pendingChanges.changes.isEmpty else { return reading.value }
        let plan = pendingChanges.apply(to: reading, wave: wave) { [self] content in
            content.identifier ?? task(id: content.work.id)?.task.task.identifier
        }
        guard wave == nil else { return plan }
        return pendingChanges.workingOrder(plan, machine: observingMachineId, readAt: reading.readAt)
    }

    func applySelectionPlans(_ plans: [WorkViewPlan]?, reason: String, readAt: Revisions? = nil) {
        guard let plans else {
            selectionPlans = selectionPlans.failed(reason)
            return
        }
        let previous = selectionPlans.value ?? []
        let next = Reading.available(plans.map { plan in
            guard let id = plan.dashboardID, let old = previous.first(where: { $0.dashboardID == id }),
                  (old.savedRevision ?? 0) > (plan.savedRevision ?? 0) else { return plan }
            return old
        }, readAt: readAt)
        // A write notifies even when equal. The sidebar, Dashboards and title
        // read these plans, so an unchanged frame must not republish them.
        if selectionPlans != next { selectionPlans = next }
        reconcileSelectionRepository()
        presentSelectionPlans()
    }

    private func presentSelectionPlans() {
        switch navigation.destination {
        case .dashboard, .workingTasks: if let plan = selectedViewPlan { presentView(plan) }
        case .work: presentWaveTiles()
        case .view, .entered: break
        }
    }

    private func reconcileSelectionRepository() {
        guard let registry = workspaceRegistry else { return }
        if let repository = selectionPlans.value?.first?.repository,
           let previous = workspaceRepository, previous != repository {
            registry.reassociateRepository(from: previous, to: repository)
            workspaceRepository = repository
        }
    }

    func workspaceKey(for reference: WorkReference?, repository requestedRepository: String) -> WorkWorkspaceKey {
        let repository = workspaceRepository ?? requestedRepository
        guard let reference, reference.kind != .repository else { return WorkWorkspaceKey(repository: repository, kind: .repository, id: repository) }
        if reference.kind == .task {
            let task = task(id: reference.id)?.task
            let key = WorkWorkspaceKey(repository: repository, kind: .task, id: task?.runtime?.workId ?? task?.id ?? reference.id)
            if let task {
                workspaceRegistry?.canonicalize(WorkWorkspaceKey(repository: repository, kind: .task, id: task.id), as: key)
            }
            return key
        }
        return WorkWorkspaceKey(repository: repository, kind: .wave, id: reference.id)
    }

    func workspaceTitle(_ key: WorkWorkspaceKey) -> String {
        let memberTitle = selectionPlans.value?.lazy.flatMap(\.contents).first { $0.work == key }?.title
        switch key.kind {
        case .repository: return repoPath.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "Repository unavailable"
        case .wave: return visibleRoadmaps.first { $0.wave.id == key.id }?.wave.name ?? memberTitle ?? workspaceRegistry?.retained(key)?.title ?? "Wave unavailable"
        case .task: return taskPresentation(id: key.id, repository: key.repository).title
        }
    }

    func bindWorkspaces(_ registry: SessionsWorkspaceRegistry, repository: String) {
        guard workspaceRegistry !== registry else { return }
        workspaceRegistry = registry
        registry.taskSessionInventory = { [weak self] in self?.taskSessionInventory($0) }
        let retainedRepository = registry.keys.first?.repository
        workspaceRepository = retainedRepository ?? repository
        reconcileSelectionRepository()
        guard retainedRepository != nil, taskOpening?.status != .opening else {
            registry.loadWarmIntent(repository: workspaceRepository ?? repository)
            openSelectedWorkspace(deliberate: false)
            return
        }
        // Retained Work may all be hidden; nil selection must not reopen it.
        setSelection(registry.selectedWork?.reference)
        if let key = registry.selectedWork, let workspace = registry.retained(key) {
            navigation.workspacePresentation = workspace.presentation
            navigation.selectedSessionId = workspace.presentation.selectedSessionId
        }
    }

    private func startPersistence(_ workspace: SessionsWorkspace) {
        workspace.measurementRepository = repoPath
        guard let paneLayouts else { return }
        workspace.startPersistence(layouts: paneLayouts, query: query) { [weak self] in
            self?.openWarmConversations()
        }
    }

    func openSelectedWorkspace(deliberate: Bool = true) {
        if let plan = selectedViewPlan { presentView(plan); return }
        guard let registry = workspaceRegistry, let repository = workspaceRepository else { return }
        let key = workspaceKey(for: selection, repository: repository)
        let location: WorkspaceIdentity?
        if key.kind == .task, !showsSavedPlanning, let task = task(id: key.id)?.task {
            location = taskWorkspaceIdentity(task)
        } else if key.kind != .task, let machine = registry.localMachineId, let repoPath {
            location = WorkspaceIdentity(machineId: machine, worktree: repoPath)
        } else { location = nil }
        let workspace = registry.open(key, title: workspaceTitle(key), location: location, deliberate: deliberate)
        startPersistence(workspace)
        navigation.workspacePresentation = workspace.presentation
        navigation.selectedSessionId = workspace.presentation.selectedSessionId
        openWarmConversations()
        presentWaveTiles()
    }

    /// Working Tasks and the repository and Wave primaries initialize their
    /// conversation; navigation never takes input from another terminal, launches
    /// a Graph or runs an operator.
    func openWarmConversations() {
        guard let registry = workspaceRegistry, let repository = workspaceRepository,
              let repoPath, !showsSavedWork, roadmap.failure == nil,
              let machine = registry.localMachineId, sessions.failure == nil, let records = sessions.value else { return }
        prefetchConversations(in: registry, repository: repository,
                              primaries: WorkspaceIdentity(machineId: machine, worktree: repoPath))
        let store = registry.sessionStore(repository: repository, repoPath: repoPath, query: query)
        store.reconcile(records)
        let warm = registry.warmWork
        // Off-page tiles too: focusing one opens it from this state, with no refresh between.
        for key in Set(warm + registry.openWork) where key.kind == .task {
            guard let workspace = registry.retained(key), let task = task(id: key.id)?.task else { continue }
            // A failed opening does not outlive the Task that now works.
            if !workspace.opensConversationAutomatically, task.opensConversationAutomatically {
                workspace.conversationError = nil
            }
            workspace.opensConversationAutomatically = task.opensConversationAutomatically
            follow(task, in: workspace, store: store)
            workspace.location = taskWorkspaceIdentity(task)
            registry.updateCompletion(key, completed: task.isCompleted)
        }
        for key in warm {
            guard let workspace = registry.retained(key), !workspace.conversationClosed else { continue }
            if key.kind == .task, let record = records.first(where: { $0.taskPrimary && $0.names(task: key.id) }) {
                Perf.retarget(.startTask, from: key.id, to: record.id, owner: navigation.performanceOwner)
                Perf.retarget(.taskWorkspaceReady, from: key.id, to: record.id, owner: navigation.performanceOwner)
            }
            startPersistence(workspace)
            if !workspace.isLoadingSavedLayout, workspace.multiplexer.sessionPane?.sessionId == nil,
               let record = records.first(where: { record in
                   switch key.kind {
                   case .repository: record.primaryScope == "repository"
                   case .wave: record.primaryScope == "wave" && record.namedWorkId?.rawValue == key.id
                   case .task: record.taskPrimary && record.names(task: key.id)
                   }
               }) {
                workspace.conversationError = nil
                registry.presentSession(record, in: workspace)
            }
        }
        registry.openWarmConversations(store: store)
    }

    /// Includes a working Task or a primary queued behind the preparation slots or
    /// before its Sessions read lands. Close, a failure or a missing location leaves
    /// a person something to do instead.
    func conversationIsOpening(_ workspace: SessionsWorkspace) -> Bool {
        guard workspace.canOpenTerminals else { return false }
        if workspace.openingConversation { return true }
        guard !workspace.conversationClosed, !showsSavedWork,
              workspace.conversationError == nil,
              roadmap.failure == nil, sessions.failure == nil else { return false }
        guard workspace.key.taskId != nil else { return workspaceRegistry?.localMachineId != nil && repoPath != nil }
        guard let id = workspace.key.taskId, let task = task(id: id)?.task else { return false }
        return task.opensConversationAutomatically
            && (taskWorkspaceIdentity(task) != nil || (!task.awaitsStart && task.runtime?.owner != nil))
    }

    /// The Task's workspace follows its owner. A move clears the checkout this
    /// Mac prepared and retires the old Machine's viewer, so the next opening
    /// prepares the conversation where the Task runs now.
    private func follow(_ task: RoadmapTask, in workspace: SessionsWorkspace, store: SessionsStore) {
        workspace.awaitsStart = task.awaitsStart
        guard workspace.follow(owner: task.ownerMachineId) else { return }
        navigation.preparedTaskWorktrees[task.id] = nil
        if let id = workspace.multiplexer.sessionPane?.sessionId { store.release(id) }
    }

    /// A repository whose plan was read and holds nothing, with no conversation
    /// attached, opening or failed: `NoPlannedWork` stands in for its page until
    /// a conversation opens or a Task exists.
    func repositoryIsEmpty(_ workspace: SessionsWorkspace) -> Bool {
        workspace.key.legacy?.kind == .repository && roadmap.value != nil && !showsSavedWork
            && visibleWaves.isEmpty && visibleTasks.isEmpty
            && workspace.conversationError == nil && !conversationIsOpening(workspace)
            && !workspace.multiplexer.layout.allPanes.contains { $0.sessionId != nil }
    }

    /// Where the Task's checkout is: one this Mac prepared while the Task runs
    /// here, else the plan's. A checkout on a Machine the Task has left is not it.
    func taskWorkspaceIdentity(_ task: RoadmapTask) -> WorkspaceIdentity? {
        let owner = task.ownerMachineId
        if let prepared = navigation.preparedTaskWorktrees[task.id], owner == nil || prepared.machineId == owner {
            return prepared
        }
        return task.reference.workspace?.identity
    }

    /// The repository and every Wave open beside the Task bound; fresh working
    /// Tasks lead that bound and saved unfinished Tasks fill its remaining capacity.
    private func prefetchConversations(in registry: SessionsWorkspaceRegistry, repository: String, primaries location: WorkspaceIdentity) {
        registry.loadWarmIntent(repository: repository)
        let repositoryKey = workspaceKey(for: nil, repository: repository)
        registry.prefetchPrimary(repositoryKey, title: workspaceTitle(repositoryKey), location: location)
        for roadmap in visibleRoadmaps {
            let key = workspaceKey(for: .wave(id: roadmap.wave.id), repository: repository)
            registry.prefetchPrimary(key, title: roadmap.wave.name, location: location)
        }
        let savedOrder = Dictionary(registry.restoreCandidates.enumerated().map { ($0.element, $0.offset) },
                                    uniquingKeysWith: min)
        let working = visibleTasks.filter(\.opensConversationAutomatically).map { task in
            (task: task, key: workspaceKey(for: .task(id: task.id), repository: repository))
        }.sorted {
            let firstVisit = savedOrder[$0.key] ?? Int.max
            let secondVisit = savedOrder[$1.key] ?? Int.max
            if firstVisit != secondVisit { return firstVisit < secondVisit }
            let first = $0.task.runtime?.updatedAt ?? "", second = $1.task.runtime?.updatedAt ?? ""
            return first == second ? $0.task.id < $1.task.id : first > second
        }
        for (task, key) in working {
            guard let location = task.reference.workspace?.identity else { continue }
            registry.prefetch(key, title: task.task.title, location: location, completed: false)
        }
        for key in registry.restoreCandidates {
            guard let task = task(id: key.id)?.task,
                  let location = task.reference.workspace?.identity else { continue }
            registry.prefetch(key, title: task.task.title, location: location, completed: task.isCompleted)
        }
    }

    @ObservationIgnored var openRepository: ((String, LinkedWork?) -> Void)?
    @ObservationIgnored var openResolvedWorkLink: ((WorkLink) async throws -> Void)?

    private(set) var taskLink: TaskLink?
    private(set) var taskLinkReading: Reading<RoadmapSnapshot> = .loading {
        didSet { reported("task-link", "The linked Task", from: oldValue, to: taskLinkReading) }
    }
    var showsTaskLink = false
    private(set) var linkedTaskPage: LinkedTaskPage?
    private(set) var taskOpening: DesktopOpening?
    @ObservationIgnored private var destinationGeneration = 0

    @ObservationIgnored private var taskLinkExpectedID: String?
    @ObservationIgnored private var taskLinkConversation = false

    func openTaskLink(_ link: TaskLink, expectedTaskID: String? = nil) async {
        guard !Task.isCancelled else { return }
        dismissTaskLink()
        let generation = destinationGeneration
        taskOpening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .opening, reason: nil)
        defer {
            if Task.isCancelled, destinationGeneration == generation { dismissTaskLink() }
        }
        // Observation invalidates on every write, changed or not. Reopening
        // what is already open must not redraw the window.
        if taskLink != link { taskLink = link }
        taskLinkExpectedID = expectedTaskID
        taskLinkConversation = link.conversation
        if showsTaskLink { showsTaskLink = false }
        do {
            // Already observed planning opens directly, like the outline and palette.
            // Unscoped links and identity mismatches still resolve through a read.
            if let loaded = loadedTask(link), expectedTaskID == nil || loaded.task.id == expectedTaskID {
                try await openLinkedTask(wave: loaded.wave, task: loaded.task, link: link, generation: generation)
                return
            }
            taskLinkReading = .loading
            let result = try await query.taskDestination(issue: link.issue, repo: link.repo)
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            let matches = result.tasks.items.map { task in (result.waves.first { $0.wave.id == task.task.areaId }, task) }
            let unavailable = result.tasks.unavailableReason != nil
            if let expectedTaskID {
                guard matches.allSatisfy({ $0.1.id == expectedTaskID && $0.1.task.repo.normalizedFilePath == link.repo?.normalizedFilePath }) else {
                    throw RegistryQueryError("The recent Task no longer resolves to its recorded identity.")
                }
                if matches.isEmpty, !unavailable {
                    navigation.recentDestinations.removeAll { $0.id == .task(expectedTaskID) }
                }
            }
            taskLinkReading = .available(result)
            if matches.count == 1, link.repo != nil || !unavailable, let match = matches.first {
                try await openLinkedTask(wave: match.0, task: match.1, link: link, generation: generation)
            } else {
                taskOpening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .failed, reason: "Task lookup is missing, ambiguous or unavailable; choose a repository-qualified Task.")
                showsTaskLink = true
            }
        } catch {
            Perf.agentInput("opening_failed", task: expectedTaskID ?? "")
            failTaskLink(error, link: link, generation: generation)
        }
    }

    func dismissTaskLink() {
        if let opening = taskOpening, opening.status == .opening {
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: .failed, reason: "Opening canceled by navigation or a newer request.")
        }
        destinationGeneration &+= 1
        if showsTaskLink { showsTaskLink = false }
        if linkedTaskPage != nil { linkedTaskPage = nil }
    }

    func chooseLinkedTask(wave: WaveRoadmap?, task: RoadmapTask) async {
        guard let taskLink else { return }
        dismissTaskLink()
        let generation = destinationGeneration
        taskOpening = DesktopOpening(revision: UUID().uuidString, url: taskLink.address, status: .opening, reason: nil)
        defer {
            if Task.isCancelled, destinationGeneration == generation { dismissTaskLink() }
        }
        do {
            try await openLinkedTask(wave: wave, task: task, link: taskLink, generation: generation)
        } catch {
            failTaskLink(error, link: taskLink, generation: generation)
        }
    }

    private func failTaskLink(_ error: Error, link: TaskLink, generation: Int) {
        guard !Task.isCancelled, destinationGeneration == generation else { return }
        taskOpening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .failed, reason: error.localizedDescription)
        taskLinkReading = .unavailable(lastGood: nil, reason: error.localizedDescription)
        // A sidebar opening already has its retained Task error and retry.
        // Only unresolved external links need the lookup sheet.
        let hasTaskPage = taskLinkConversation
            && taskLinkExpectedID.map { selection == .task(id: $0) } == true
        showsTaskLink = !hasTaskPage
    }

    /// The one Task a repository-qualified link names in planning this window holds.
    private func loadedTask(_ link: TaskLink) -> (wave: WaveRoadmap?, task: RoadmapTask)? {
        guard let repo = link.repo?.normalizedFilePath else { return nil }
        guard let snapshot = roadmap.current else { return nil }
        let matches = snapshot.tasks.items.filter {
            $0.task.repo.normalizedFilePath == repo && ($0.task.identifier == link.issue || $0.id == link.issue || $0.runtime?.workId == link.issue)
        }.map { task in (snapshot.waves.first { $0.wave.id == task.task.areaId }, task) }
        return matches.count == 1 ? matches[0] : nil
    }

    private func openLinkedTask(wave: WaveRoadmap?, task: RoadmapTask, link: TaskLink, generation: Int) async throws {
        let opensConversation = link.file == nil && (link.session != nil || taskLinkConversation)
        let isLocalRepository = repoPath?.normalizedFilePath == task.task.repo.normalizedFilePath
        let key = workspaceKey(for: .task(id: task.id), repository: workspaceRepository ?? "")
        // The Task's workspace carries the opening's spinner and error, retained or not.
        let workspace = opensConversation && isLocalRepository
            ? workspaceRegistry?.workspace(for: key, title: task.task.title, location: nil) : nil
        let request = UUID()
        workspace?.conversationError = nil
        if opensConversation, isLocalRepository {
            openTaskDestination(wave: wave, task: task, preservingOpening: true)
            navigation.content = .terminals
        }
        // Saved planning temporarily detaches the workspace during navigation.
        // The explicit opening owns its request after that presentation change.
        workspace?.conversationRequest = request
        defer { if workspace?.conversationRequest == request { workspace?.conversationRequest = nil } }
        do {
            try await prepareLinkedTask(wave: wave, task: task, link: link, generation: generation, workspace: workspace, request: request)
        } catch {
            if destinationGeneration == generation, workspace?.conversationRequest == request { workspace?.conversationError = error.localizedDescription }
            throw error
        }
    }

    private func prepareLinkedTask(wave: WaveRoadmap?, task: RoadmapTask, link: TaskLink, generation: Int, workspace: SessionsWorkspace?, request: UUID) async throws {
        try Task.checkCancellation()
        guard destinationGeneration == generation else { return }
        var task = task
        if let openRepository, repoPath?.normalizedFilePath != task.task.repo.normalizedFilePath {
            openRepository(task.task.repo, taskLink.map(LinkedWork.task))
            // The receiving window owns the opening now.
            taskOpening = nil
            return
        }
        if let path = link.file {
            let snapshot = try await query.taskFile(issue: task.runtime?.workId ?? task.id, path: path)
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            guard snapshot.state != .missing else {
                throw RegistryQueryError("The file could not be found in the Task’s checkout.")
            }
            guard let registry = workspaceRegistry, let repository = workspaceRepository else {
                throw RegistryQueryError("The repository workspace is unavailable.")
            }
            let key = workspaceKey(for: .task(id: task.id), repository: repository)
            let location = taskWorkspaceIdentity(task) ?? link.machine.map { WorkspaceIdentity(machineId: $0, worktree: "") }
            let workspace = registry.workspace(for: key, title: task.task.title, location: location)
            let place = try workspace.filesPlace(taskId: task.id, task: task, location: location)
            openTaskDestination(wave: wave, task: task, preservingOpening: true)
            navigation.content = .terminals
            try await workspace.revealFile(snapshot, line: link.line, at: place, query: query)
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .usable, reason: nil)
            return
        }
        // The server prepares the conversation wherever the Task runs; its
        // record names that Machine and checkout.
        guard link.session != nil || taskLinkConversation else {
            openTaskDestination(wave: wave, task: task, preservingOpening: true)
            linkedTaskPage = LinkedTaskPage(generation: generation, taskID: task.id, repo: task.task.repo.normalizedFilePath)
            return
        }
        let issue = task.runtime?.workId ?? task.id
        let sameRepo = repoPath?.normalizedFilePath == task.task.repo.normalizedFilePath
        let retainedRecords = sameRepo ? sessions.value ?? [] : []
        let sessionID: String
        var preparation: SessionRecord?
        if let selected = link.session {
            sessionID = selected
        } else {
            // Reuse the primary-Session owner rather than creating another
            // conversation or replaying a retained terminal's launch command.
            Perf.agentInput("primary_begin", task: task.id)
            let record = try await query.prepareTaskSession(issue: issue, cwd: task.task.repo)
            Perf.agentInput("primary_returned", task: task.id, session: record.id, detail: "provider=\(record.provider ?? "unknown")")
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            sessionID = record.id
            preparation = record
            // Preparation may have supplied a checkout/runtime absent from the
            // planning read. Refresh this exact Task, never the current selection.
            let refreshed = try await query.taskDestination(issue: task.task.identifier, repo: task.task.repo)
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            guard let current = refreshed.tasks.items.first(where: { $0.id == task.id }) else {
                throw RegistryQueryError("The prepared Task is no longer available; its Session was not retargeted.")
            }
            task = current
        }
        Perf.retarget(.startTask, from: task.id, to: sessionID, owner: navigation.performanceOwner)
        Perf.retarget(.taskWorkspaceReady, from: task.id, to: sessionID, owner: navigation.performanceOwner)
        var records: [SessionRecord] = []
        if let preparation {
            // Preparation already returned this Session's authoritative reading.
            // Opening one Task must not wait for every repository Session.
            records = [preparation]
        } else if retainedRecords.contains(where: { $0.id == sessionID }) {
            records = retainedRecords
        } else {
            // Find the addressed conversation among the Task's Sessions, wherever
            // it runs, without waiting for unrelated history.
            var after: String?
            repeat {
                let page = try await query.sessionPage(includingHeadless: true, after: after, cwd: task.task.repo, task: issue)
                guard !Task.isCancelled, destinationGeneration == generation else { return }
                records += page.entries
                after = page.next
            } while after != nil && !records.contains(where: { $0.id == sessionID })
        }
        guard let record = records.first(where: { $0.id == sessionID }), record.names(task: issue) else {
            throw RegistryQueryError("Session \(sessionID) was not found in Task \(task.task.identifier). Retry after its Session is available.")
        }
        guard !Task.isCancelled, destinationGeneration == generation else { return }
        if let workspace {
            guard workspace.conversationRequest == request, !workspace.conversationClosed else {
                taskOpening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .failed, reason: "Opening was closed or released.")
                return
            }
        }
        // This Mac's plan has no checkout for a Task another Machine runs.
        if task.reference.workspace == nil, let place = record.workspace?.identity {
            navigation.preparedTaskWorktrees[task.id] = place
        }
        openTaskDestination(wave: wave, task: task, preservingOpening: true)
        supersedeSessions()
        if preparation != nil || link.session != nil {
            // One explicitly opened Session updates its own reading. Merge the
            // latest inventory: it may have refreshed during preparation.
            records = [record] + (sessions.value ?? []).filter { $0.id != record.id }
        }
        if let reason = sessions.failure {
            // One successful acquisition does not repair an unrelated inventory failure.
            sessions = .unavailable(lastGood: records, reason: reason)
        } else {
            sessions = .available(records)
        }
        let destination = LinkedSession(generation: generation, record: record, task: task, prepared: preparation != nil)
        try await installConversation(destination, repository: task.task.repo)
    }

    /// Install the record and pane synchronously, before preparation can end.
    /// Native readiness is observed separately and never chooses navigation.
    private func installConversation(_ destination: LinkedSession, repository: String) async throws {
        guard let registry = workspaceRegistry, let repositoryID = workspaceRepository else {
            throw RegistryQueryError("The repository workspace is not available; retry opening it.")
        }
        guard registry.localMachineId != nil else {
            throw RegistryQueryError(registry.machineError ?? "Workspace Machine is unavailable; retry opening it.")
        }
        let store = registry.sessionStore(repository: repositoryID, repoPath: repository, query: query)
        let record = destination.record
        store.reconcile(sessions.value ?? [])
        let key = workspaceKey(for: .task(id: destination.task.id), repository: repositoryID)
        let target = registry.workspace(for: key, title: destination.task.task.title, location: record.workspace?.identity)
        let workspace = placeSession(record, in: target, store: store, registry: registry)
        await connectLinkedOpening(destination, store: store, workspace: workspace)
    }

    /// Exact contextual links share the same synchronous pane placement as Task entry.
    func openSession(_ record: SessionRecord, store: SessionsStore) {
        if !record.interactive {
            if let task = record.taskIds.lazy.compactMap({ self.task(id: $0)?.task }).first {
                openHeadlessSession(record.id, task: task)
            }
            return
        }
        let owner = navigation.performanceOwner
        Perf.userAction(.taskWorkspaceReady, scenario: "session", id: record.id,
                        repository: repoPath, liveSessions: liveSessionCount, owner: owner) {
            guard placeExactSession(record, store: store) != nil else { return }
            Perf.acknowledged(.taskWorkspaceReady, id: record.id, owner: owner)
            if let item = store.sessions.first(where: { $0.id == record.id }) { store.selectTerminal(item) }
        }
    }

    func openHeadlessSession(_ id: String, task: RoadmapTask) {
        guard let registry = workspaceRegistry, let repository = workspaceRepository else { return }
        let reference = WorkReference.task(id: task.id)
        let key = workspaceKey(for: reference, repository: repository)
        let location = taskWorkspaceIdentity(task)
        let workspace = registry.workspace(for: key, title: task.task.title, location: location)
        workspace.showSession(id, at: location)
        workspace.conversationError = nil
        select(reference)
    }

    func taskSessionInventory(_ id: String) -> [TaskSession]? {
        if let sessions = taskWork[id].value?.sessions { return sessions }
        return task(id: id).flatMap { taskWork[$0.task.id].value?.sessions }
    }

    func headlessSession(_ id: String, in workspace: SessionsWorkspace) -> TaskSession? {
        workspace.headlessSession(id, inventory: taskSessionInventory)
    }

    private func placeExactSession(_ record: SessionRecord, store: SessionsStore) -> SessionsWorkspace? {
        guard let registry = workspaceRegistry, let repository = workspaceRepository else { return nil }
        if let retained = registry.key(containingSession: record.id) {
            select(retained.reference)
        } else {
            let selectedKey = workspaceKey(for: selection, repository: repository)
            if selection?.kind == .task, record.names(task: selectedKey.id) {
                select(selection)
            } else if selection?.kind == .wave, record.namedWorkId?.rawValue == selectedKey.id {
                select(selection)
            } else {
                select(projection.subject(for: record.id))
            }
        }
        let key = workspaceKey(for: selection, repository: repository)
        let target = registry.workspace(for: key, title: workspaceTitle(key), location: record.workspace?.identity)
        store.reconcile([record])
        return placeSession(record, in: target, store: store, registry: registry)
    }

    private func placeSession(_ record: SessionRecord, in target: SessionsWorkspace,
                              store: SessionsStore, registry: SessionsWorkspaceRegistry,
                              navigating: Bool = true) -> SessionsWorkspace {
        Perf.begin(Perf.taskWorkspaceReady, "session", id: record.id, repository: repoPath, liveSessions: liveSessionCount, owner: navigation.performanceOwner)
        let workspace: SessionsWorkspace
        if case .shell(let id, let machine) = store.localTerminal(for: record),
           let key = registry.key(containingShell: id, machineId: machine),
           let retained = registry.retained(key) {
            workspace = retained
            if navigating { select(key.reference, preservingOpening: true) }
            workspace.multiplexer.selectShell(id)
            store.surfaces.focus(.shell(id, machineId: machine))
        } else {
            workspace = target
            registry.revealSession(record, in: workspace)
            if let pane = workspace.multiplexer.pane(forSessionId: record.id),
               let key = SessionTranscriptKey(pane: pane, workspace: workspace) {
                SessionTranscriptRegistry.shared.setMode(.tui, for: key)
            }
            if let machine = record.workspace?.machineId {
                store.surfaces.focus(.session(record.id, machineId: machine))
            }
        }
        workspace.multiplexer.updateSessionLocation(record.id, location: record.workspace?.identity)
        workspace.prepareTaskPanes(query: store.query)
        workspace.presentation.selectedSessionId = record.id
        workspace.presentation.content = .terminals
        store.beginPaneLoad(record.id)
        return workspace
    }

    /// Called by the requested Task's mounted page (or its unavailable surface).
    /// A callback from an older rendering of the same Task is not this request.
    func finishTaskPage(_ request: LinkedTaskPage, error: String? = nil) {
        guard !Task.isCancelled, linkedTaskPage == request, request.generation == destinationGeneration,
              repoPath?.normalizedFilePath == request.repo,
              let opening = taskOpening, opening.status == .opening else { return }
        taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: error == nil ? .usable : .failed, reason: error)
        linkedTaskPage = nil
    }

    /// Observe the existing Session owner, never a second readiness store.
    /// Each callback retains the request generation, including repeated identical URLs.
    private func connectLinkedOpening(_ destination: LinkedSession, store: SessionsStore, workspace: SessionsWorkspace) async {
        guard destination.generation == destinationGeneration, taskOpening?.status == .opening else { return }
        let layout = workspace.multiplexer.layout
        let sessionPane: PaneState?
        if case .shell(let id, _) = store.localTerminal(for: destination.record) {
            sessionPane = workspace.multiplexer.shell(id) == nil ? nil : workspace.multiplexer.shellPane
        } else { sessionPane = layout.allPanes.first { $0.sessionId == destination.record.id } }
        guard let sessionPane else {
            taskOpening = taskOpening.map { DesktopOpening(revision: UUID().uuidString, url: $0.url, status: .failed, reason: "Opening panes are no longer available.") }
            return
        }
        if destination.prepared { store.adoptPreparation(destination.record) }
        else { await store.select(destination.record.id) }
        guard !Task.isCancelled, destination.generation == destinationGeneration, taskOpening?.status == .opening else { return }
        observeOpeningOwners(generation: destination.generation, record: destination.record, store: store, workspace: workspace, pane: sessionPane)
    }

    private func observeOpeningOwners(generation: Int, record: SessionRecord, store: SessionsStore, workspace: SessionsWorkspace, pane: PaneState) {
        guard generation == destinationGeneration, taskOpening?.status == .opening else { return }
        withObservationTracking {
            updateLinkedOpening(generation: generation, record: record, store: store, workspace: workspace, pane: pane)
        } onChange: { [weak self, weak store, weak workspace] in
            Task { @MainActor in
                guard let self, let store, let workspace else { return }
                self.observeOpeningOwners(generation: generation, record: record, store: store, workspace: workspace, pane: pane)
            }
        }
    }

    private func updateLinkedOpening(generation: Int, record: SessionRecord, store: SessionsStore, workspace: SessionsWorkspace, pane: PaneState) {
        guard generation == destinationGeneration,
              let opening = taskOpening, opening.status == .opening else { return }
        // Observe the pane even before the Session reading arrives. Its absence
        // cannot hide a definitive close, replacement or visibility change.
        guard (workspaceRegistry == nil || workspaceRegistry?.selectedWork == workspace.key.legacy),
              workspace.multiplexer.isVisible(pane) else {
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: .failed, reason: "Opening panes were hidden, closed or replaced.")
            return
        }
        guard let item = store.sessions.first(where: { $0.id == record.id }) else { return }
        let reason: String?
        if item.record.workspace?.machineId == nil {
            reason = "Session Machine unavailable."
        } else if item.record.workspace?.identity != record.workspace?.identity {
            reason = "The Session checkout changed while opening; retry its current location."
        } else {
            switch item.state {
            case .failed(let message), .ended(let message): reason = message
            case .pending where item.record.action == nil:
                reason = "Session has no available opening action."
            default: reason = nil
            }
        }
        if let reason {
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: .failed, reason: reason)
            return
        }
        switch store.attachment(record.id) {
        case .failed:
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: .failed,
                reason: store.connectionReading(record.id)?.message ?? "Conversation attachment failed or ended.")
        case .usable:
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: opening.url, status: .usable, reason: nil)
        default: break
        }
    }

    func openTaskDestination(wave: WaveRoadmap?, task: RoadmapTask) {
        openTaskDestination(wave: wave, task: task, preservingOpening: false)
    }

    private func openTaskDestination(wave: WaveRoadmap?, task: RoadmapTask, preservingOpening: Bool) {
        if let openRepository, repoPath?.normalizedFilePath != task.task.repo.normalizedFilePath {
            openRepository(task.task.repo, .task(TaskLink(issue: task.task.identifier, repo: task.task.repo)))
            taskOpening = nil
            return
        }
        setRepoPath(task.task.repo, preservingOpening: preservingOpening)
        if navigation.selectedTaskEvidence.map({ $0.wave != wave || $0.task != task }) ?? true {
            navigation.selectedTaskEvidence = (wave, task)
        }
        // Reopening a Task must not clear its focused Session or retrigger entry.
        let isSelected = selection?.kind == .task
            && (selection?.id == task.id || selection?.id == task.runtime?.workId)
        if !isSelected { select(.task(id: task.id), preservingOpening: preservingOpening) }
        else { openSelectedWorkspace() }
        remember(.task(task.id))
    }

    func remember(_ destination: WorkDestination) {
        guard let row = paletteRows().first(where: { $0.id == destination }) else { return }
        let recent = Array(([row] + navigation.recentDestinations.filter { $0.id != destination }).prefix(20))
        if navigation.recentDestinations != recent { navigation.recentDestinations = recent }
    }

    func openTaskConversation(_ id: String) async {
        guard let found = task(id: id) else {
            guard let repoPath else { return }
            await openTaskLink(TaskLink(issue: id, repo: repoPath, conversation: true))
            return
        }
        let link = TaskLink(issue: found.task.task.identifier, repo: found.task.task.repo, conversation: true)
        let retainedConversation = showsTaskConversation(found.task)
        Perf.agentInput("workspace_selected", task: id, detail: "retained=\(retainedConversation)")
        if retainedConversation {
            openTaskDestination(wave: found.wave, task: found.task)
            navigation.content = .terminals
        } else {
            await openTaskLink(link, expectedTaskID: found.task.id)
        }
    }

    /// The placeholder's one action for any Work whose conversation is not open
    /// here. A primary, or a Task shown in a tile of any presented board, opens in place through
    /// the warm opener. A selected Task's pane opens through its link, which can
    /// resolve the checkout its opening creates. Automatic opening runs through the
    /// warm queue.
    func openConversation(in workspace: SessionsWorkspace, store: SessionsStore) async {
        guard let key = workspace.key.legacy else { return }
        if let id = workspace.multiplexer.sessionPane?.sessionId, headlessSession(id, in: workspace) != nil { return }
        // A presented board: a Dashboard, Working Tasks, a Wave view or the repository page.
        let boardShown = selectedViewPlan != nil || navigation.waveView != nil
        let inTile = boardShown && workspaceRegistry?.openWork.contains(key) == true
        guard key.kind == .task, !inTile else {
            guard let registry = workspaceRegistry else { return }
            switch key.kind {
            case .task:
                if let task = task(id: key.id)?.task {
                    follow(task, in: workspace, store: store)
                    if workspace.location == nil { workspace.location = taskWorkspaceIdentity(task) }
                }
            case .wave, .repository: break
            }
            await registry.openConversation(in: workspace, store: store)
            return
        }
        await openTaskConversation(key.id)
    }

    /// Whether the Task's retained workspace shows a Session, as its pane would.
    private func showsTaskConversation(_ task: RoadmapTask) -> Bool {
        guard let registry = workspaceRegistry, let repository = workspaceRepository, let repoPath,
              repoPath.normalizedFilePath == task.task.repo.normalizedFilePath,
              let workspace = registry.retained(workspaceKey(for: .task(id: task.id), repository: repository))
        else { return false }
        let held = Set(registry.sessionStore(repository: repository, repoPath: repoPath, query: query).sessions.map(\.id))
        return workspace.showsConversation(held: held, inventory: taskSessionInventory)
    }

    func openPaletteWave(_ id: String) {
        guard let wave = wave(id: id)?.wave else { return }
        if let openRepository, repoPath?.normalizedFilePath != wave.repo.normalizedFilePath {
            openRepository(wave.repo, .wave(id: id, address: nil))
        } else { select(.wave(id: id)) }
    }

    func receiveWorkLink(_ link: LinkedWork) async {
        switch link {
        case .task(let link): await openTaskLink(link)
        case .session(let id, let address): await openSessionLink(id, address: address)
        case .wave(let id, _):
            if wave(id: id) == nil { await refresh() }
            select(.wave(id: id))
        case .view(let expression, let address): await openView(expression: expression, url: URL(string: address))
        }
    }

    private func openSessionLink(_ id: String, address: String) async {
        guard !Task.isCancelled else { return }
        dismissTaskLink()
        var generation = destinationGeneration
        taskOpening = DesktopOpening(revision: UUID().uuidString, url: address, status: .opening, reason: nil)
        defer {
            if Task.isCancelled, destinationGeneration == generation { dismissTaskLink() }
        }
        do {
            guard let registry = workspaceRegistry, let repository = workspaceRepository, let repoPath else {
                throw RegistryQueryError("The repository workspace is unavailable; retry opening it.")
            }
            let record = try await query.prepareSession(id: id, cwd: repoPath)
            try Task.checkCancellation()
            guard destinationGeneration == generation else { return }
            let records = [record] + (sessions.value ?? []).filter { $0.id != id }
            supersedeSessions()
            if let reason = sessions.failure { sessions = .unavailable(lastGood: records, reason: reason) }
            else { sessions = .available(records) }
            let store = registry.sessionStore(repository: repository, repoPath: repoPath, query: query)
            // Use the same exact-Session placement as the conversation picker.
            // Selecting Work can invalidate an opening; this request follows that navigation.
            guard let workspace = placeExactSession(record, store: store) else {
                throw RegistryQueryError("The Session workspace is unavailable; retry opening it.")
            }
            let pane: PaneState?
            if case .shell = store.localTerminal(for: record) { pane = workspace.multiplexer.shellPane }
            else { pane = workspace.multiplexer.pane(forSessionId: id) }
            guard let pane else { throw RegistryQueryError("The Session pane is unavailable; retry opening it.") }
            generation = destinationGeneration
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: address, status: .opening, reason: nil)
            await store.select(id)
            observeOpeningOwners(generation: generation, record: record, store: store, workspace: workspace, pane: pane)
        } catch {
            guard !Task.isCancelled, destinationGeneration == generation else { return }
            taskOpening = DesktopOpening(revision: UUID().uuidString, url: address, status: .failed, reason: error.localizedDescription)
        }
    }

    func openPaletteTask(_ id: String) async {
        if let task = roadmap.value?.tasks.items.first(where: { $0.id == id }),
           repoPath?.normalizedFilePath != task.task.repo.normalizedFilePath {
            let wave = roadmap.value?.waves.first { $0.wave.id == task.task.areaId }
            openTaskDestination(wave: wave, task: task)
            return
        }
        if let found = task(id: id) {
            openTaskDestination(wave: found.wave, task: found.task)
            return
        }
        guard let recent = navigation.recentDestinations.first(where: { $0.id == .task(id) }),
              let repoPath else { return }
        await openTaskLink(TaskLink(issue: recent.key, repo: repoPath), expectedTaskID: id)
    }

    func retryTaskLink() async {
        guard let taskLink else { return }
        await openTaskLink(taskLink, expectedTaskID: taskLinkExpectedID)
    }

    func inspectDesktop(repository: String, window: UUID, workspaces: SessionsWorkspaceRegistry) -> DesktopWindowInspection {
        if let previous = workspaceRepository, previous != repository {
            workspaces.reassociateRepository(from: previous, to: repository)
            workspaceRepository = repository
        }
        let reading: String
        switch workStatus {
        case .loading: reading = "loading"
        case .updating: reading = "updating"
        case .current: reading = "current"
        case .failed: reading = "unavailable"
        }
        return DesktopWindowInspection(repository: repository, window: window.uuidString,
            path: repoPath, destination: desktopDestination(repository: repository), history: desktopHistory,
            reading: reading, reason: workStatus.message,
            task: inspectSelectedTask(), session: inspectSelectedSession(),
            list: desktopList(repository: workspaceRepository ?? repository),
            actions: DesktopAction.all.map(\.descriptor), workspaces: workspaces.inspect(), openWork: workspaces.openWork,
            view: selectedViewPlan ?? navigation.waveView.flatMap { boardPlan($0) }, viewParts: desktopViewParts(repository: repository),
            opening: selectionOpening ?? taskOpening)
    }

    /// A Wave view's backlog, conversation and strip; other views have no named parts yet.
    func desktopViewParts(repository: String) -> [DesktopViewPart] {
        guard let view = navigation.waveView else { return [] }
        let plan = boardPlan(view)
        let tiles = plan?.taskTiles ?? []
        let pages = plan?.slots.pages(tiles) ?? [tiles]
        let page = pageIndex(view, of: pages)
        let ratios = navigation.waveRatios[view] ?? WaveViewRatios()
        let zoomed = zoomedPart(in: view)
        return [
            DesktopViewPart(name: "backlog", kind: .backlog, work: nil, text: backlogText(view),
                            page: nil, pages: nil, visible: [], hidden: isHidden(.backlog, in: view),
                            ratio: 1 - ratios.session, zoomed: zoomed == .backlog,
                            actions: ["hide", "show", "zoom", "resize"]),
            DesktopViewPart(name: "session", kind: .session, work: viewWork(view, repository: workspaceRepository ?? repository),
                            text: nil, page: nil, pages: nil, visible: [],
                            hidden: isHidden(.session, in: view), ratio: ratios.session, zoomed: zoomed == .session,
                            actions: []),
            DesktopViewPart(name: "tiles", kind: .strip, work: nil, text: nil,
                            page: page + 1, pages: pages.count, visible: pages[page].map(\.work),
                            hidden: isHidden(.tiles, in: view), ratio: 1 - ratios.band, zoomed: zoomed == .tiles,
                            actions: ["page", "hide", "show", "zoom", "resize"]),
        ]
    }

    /// The Work whose conversation a Wave view shows.
    private func viewWork(_ view: WorkNavigation.Board, repository: String) -> WorkWorkspaceKey {
        if case .wave(let id) = view { WorkWorkspaceKey(repository: repository, kind: .wave, id: id) }
        else { WorkWorkspaceKey(repository: repository, kind: .repository, id: repository) }
    }

    /// The retained workspace of the Work this window shows.
    var shownWorkspace: SessionsWorkspace? {
        workspaceRegistry?.selectedWork.flatMap { workspaceRegistry?.retained($0) }
    }

    /// The Wave view's conversation workspace, once it is retained.
    private func viewWorkspace(_ view: WorkNavigation.Board) -> SessionsWorkspace? {
        guard let repository = workspaceRepository else { return nil }
        return workspaceRegistry?.retained(viewWork(view, repository: repository))
    }

    /// The backlog and strip hide in navigation; the conversation hides as its session
    /// pane does, so `lf desktop hide -p session` and the hover button agree.
    func isHidden(_ part: WaveViewPart, in view: WorkNavigation.Board) -> Bool {
        guard part == .session else { return navigation.hiddenViewParts[view, default: WaveViewPart.hiddenByDefault].contains(part) }
        guard let store = viewWorkspace(view)?.multiplexer, let pane = store.sessionPane else { return false }
        return store.collapsedPaneIds.contains(pane.id)
    }

    func setHidden(_ part: WaveViewPart, _ hidden: Bool, in view: WorkNavigation.Board) {
        // A hidden part is no longer zoomed; a collapsed session pane unzooms itself.
        guard part == .session else {
            if hidden {
                navigation.hiddenViewParts[view, default: WaveViewPart.hiddenByDefault].insert(part)
                if navigation.zoomedViewParts[view] == part { navigation.zoomedViewParts[view] = nil }
            } else { navigation.hiddenViewParts[view, default: WaveViewPart.hiddenByDefault].remove(part) }
            return
        }
        guard let workspace = viewWorkspace(view), let pane = workspace.multiplexer.sessionPane else { return }
        workspace.setCollapsed(paneId: pane.id, collapsed: hidden)
    }

    /// The part filling a Wave view. The backlog and strip zoom in navigation; the
    /// conversation zooms as its session pane, so `lf desktop zoom -p session` agrees.
    func zoomedPart(in view: WorkNavigation.Board) -> WaveViewPart? {
        if let part = navigation.zoomedViewParts[view] { return part }
        guard let store = viewWorkspace(view)?.multiplexer, let pane = store.sessionPane,
              store.zoomedPaneId == pane.id else { return nil }
        return .session
    }

    /// Zoom one part to fill the view, or return the view to its layout with nil.
    func setZoomed(_ part: WaveViewPart?, in view: WorkNavigation.Board) {
        navigation.zoomedViewParts[view] = part == .session ? nil : part
        guard let workspace = viewWorkspace(view), let pane = workspace.multiplexer.sessionPane else { return }
        let zoomed = part == .session
        if (workspace.multiplexer.zoomedPaneId == pane.id) != zoomed {
            workspace.multiplexer.setZoom(pane.id, enabled: zoomed)
        }
    }

    /// A Wave view's backlog as `lf desktop capture -p backlog` reads it.
    private func backlogText(_ view: WorkNavigation.Board) -> String? {
        let scope = view == .repository ? "Repository" : "Wave"
        switch viewTasks(view) {
        case .available:
            let heading = if case .wave(let id) = view, let roadmap = wave(id: id) { BacklogList.heading(roadmap) }
                else { [repositoryName] }
            return backlog(view).text(heading: heading)
        case .unavailable(let reason): return "\(scope) planning unavailable · \(reason)"
        case nil: return nil
        }
    }

    /// A Wave view's backlog: its open Tasks nobody is running, in rank order, filtered and selected as the view left them.
    func backlog(_ view: WorkNavigation.Board) -> BacklogList {
        let waveNames = Dictionary(visibleRoadmaps.map { ($0.wave.id, $0.wave.displayName) }, uniquingKeysWith: { first, _ in first })
        let scope: String? = if case .wave(let id) = view { id } else { nil }
        let tasks = viewTasks(view)
        return BacklogList(tasks: tasks?.items ?? [], truncated: tasks?.truncated ?? false,
                           wave: scope, waveNames: waveNames,
                           state: navigation.backlogs[view] ?? BacklogState())
    }

    /// A Wave view's Tasks: the Wave's, or every Task in the repository.
    func viewTasks(_ view: WorkNavigation.Board) -> WorkEvidence<RoadmapTask>? {
        if case .wave(let id) = view { return wave(id: id).map { shown($0.tasks, wave: id) } }
        guard view == .repository, let tasks = roadmap.value?.tasks else { return nil }
        guard case .available(_, let truncated) = tasks else { return tasks }
        return .available(items: visibleTasks, truncated: truncated)
    }

    var repositoryName: String { repoPath.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "Repository" }

    /// The sidebar rows ⌘1–9 select, in that order and named as the sidebar names them.
    func desktopList(repository: String) -> [DesktopListEntry] {
        sidebarTaskIDs.enumerated().map { index, id in
            let presentation = taskPresentation(id: id)
            return DesktopListEntry(position: index + 1,
                work: WorkWorkspaceKey(repository: repository, kind: .task, id: resolvedTaskID(id)),
                identifier: presentation.identifier, title: presentation.title)
        }
    }

    /// The window's destination with durable Work keys, as `lf desktop state` reports it.
    func desktopDestination(repository: String) -> DesktopDestination {
        func key(_ work: WorkReference?) -> WorkWorkspaceKey {
            let repository = workspaceRepository ?? repository
            guard let work else { return WorkWorkspaceKey(repository: repository, kind: .repository, id: repository) }
            return work.kind == .task
                ? WorkWorkspaceKey(repository: repository, kind: .task, id: resolvedTaskID(work.id))
                : WorkWorkspaceKey(repository: repository, kind: .wave, id: work.id)
        }
        switch navigation.destination {
        case .work(let work): return .work(key(work))
        case .dashboard(let id): return .dashboard(id: id)
        case .view(let plan): return .view(selection: plan.selection)
        case .workingTasks: return .workingTasks
        case .entered(.saved(let id), let work): return .entered(from: .dashboard(id), work: key(work))
        case .entered(.workingTasks, let work): return .entered(from: .workingTasks, work: key(work))
        case .entered(.wave(let id), let work): return .entered(from: .wave(id), work: key(work))
        case .entered(.repository, let work): return .entered(from: .repository, work: key(work))
        }
    }

    var desktopHistory: DesktopHistory {
        DesktopHistory(back: navigation.backStack.count, forward: navigation.forwardStack.count)
    }

    private func inspectSelectedTask() -> DesktopTaskInspection? {
        guard let selection, selection.kind == .task else { return nil }
        // Never use task(id:): its historical fallback remains useful for
        // display after removal, but is not a current action reading.
        let task = currentTask(id: selection.id)?.task
        let state: String
        let reason: String?
        if roadmap.isLoading {
            (state, reason) = ("loading", "Planning has not been read")
        } else if let error = roadmap.failure {
            (state, reason) = ("unavailable", error)
        } else if showsSavedPlanning {
            (state, reason) = ("saved", "Saved planning is not a current action reading")
        } else if task == nil {
            (state, reason) = ("unavailable", "Selected Task is not available in the current planning reading")
        } else {
            (state, reason) = ("current", nil)
        }
        return DesktopTaskInspection(id: selection.id, reading: state, reason: reason,
            roadmapGeneratedAt: roadmap.value?.generatedAt, conditionObservedAt: task?.condition.observedAt,
            actions: state == "current" ? task?.actions : nil,
            runControl: state == "current" ? task?.runControl : nil)
    }

    private func inspectSelectedSession() -> DesktopSessionInspection? {
        guard let id = navigation.selectedSessionId else { return nil }
        let record = sessions.value?.first { $0.id == id }
        let state: String
        let reason: String?
        if sessions.isLoading {
            (state, reason) = ("loading", "Sessions have not been read")
        } else if let error = sessions.failure {
            (state, reason) = ("unavailable", error)
        } else if savedSessionRepos.contains(repositoryReadingKey(repoPath ?? "")) {
            (state, reason) = ("saved", "Saved Sessions are not a current action reading")
        } else if sessionsRefresh?.repo == repoPath {
            (state, reason) = ("updating", "Session enumeration is not complete")
        } else if record == nil {
            (state, reason) = ("unavailable", "Selected Session is absent from the current Session reading")
        } else {
            (state, reason) = ("current", nil)
        }
        return DesktopSessionInspection(id: id, machineId: record?.workspace?.machineId,
            reading: state, reason: reason, observedAt: nil, action: state == "current" ? record?.action : nil)
    }

    @ObservationIgnored private(set) var historyLookup: Task<Void, Never>?
    var repoPath: String?
    var selection: WorkReference? { navigation.selection }
    @ObservationIgnored private var navigationByRepo: [String: WorkNavigation] = [:]

    var navigation: WorkNavigation {
        let key = repoPath ?? ""
        if let existing = navigationByRepo[key] { return existing }
        let state = WorkNavigation()
        navigationByRepo[key] = state
        pendingChanges.report(to: state.notices)
        return state
    }

    var projection: WorkProjection {
        Perf.project(owner: navigation.performanceOwner) {
            WorkProjection(roadmaps: visibleRoadmaps, inventory: visibleTasks, sessions: sessions.value ?? [])
        }
    }
    /// Built from the whole projection, so it is computed once per change to
    /// what it reads, not on each of the several reads per window render.
    var breadcrumb: WorkBreadcrumb? {
        _ = breadcrumbGeneration
        if let memo = breadcrumbMemo { return memo.value }
        let value = withObservationTracking { currentBreadcrumb() } onChange: { [weak self] in
            MainActor.assumeIsolated {
                guard let self else { return }
                self.breadcrumbMemo = nil
                self.breadcrumbGeneration &+= 1
            }
        }
        breadcrumbMemo = BreadcrumbMemo(value: value)
        return value
    }
    private var breadcrumbGeneration = 0
    @ObservationIgnored private var breadcrumbMemo: BreadcrumbMemo?
    private struct BreadcrumbMemo { let value: WorkBreadcrumb? }

    private func currentBreadcrumb() -> WorkBreadcrumb? {
        // A Dashboard heads its own trail; no member Task or Session does.
        if navigation.showsSelection { return nil }
        if let current = projection.breadcrumb(selection: selection, sessionId: navigation.selectedSessionId) {
            return current
        }
        guard let retained = navigation.selectedTaskEvidence, selection == .task(id: retained.task.id) else { return nil }
        // Exact lookup evidence supports inspection without joining the current plan.
        return WorkProjection(roadmaps: [retained.wave].compactMap { $0 }, inventory: [retained.task], sessions: sessions.value ?? [])
            .breadcrumb(selection: selection, sessionId: navigation.selectedSessionId)
    }

    /// Visibility never changes Task membership or retained native surfaces.
    var visibleSessions: [SessionRecord] {
        (sessions.value ?? []).filter(isSessionVisible)
    }

    func isSessionVisible(_ session: SessionRecord) -> Bool {
        session.state != .closed && session.interactive
    }

    var visibleWork: WorkProjection {
        Perf.project(owner: navigation.performanceOwner) {
            WorkProjection(roadmaps: visibleRoadmaps, inventory: visibleTasks, sessions: visibleSessions)
        }
    }

    private(set) var roadmap: Reading<RoadmapSnapshot> = .loading {
        didSet {
            reported(WorkPart.planning.rawValue, "The plan", from: oldValue, to: roadmap)
            taskIndexCache = nil
            // Retain the latest observed Task across temporary project membership
            // gaps, including selections saved in another repository.
            for navigation in navigationByRepo.values {
                guard let selection = navigation.selection, selection.kind == .task else { continue }
                if let task = roadmap.value?.tasks.items.first(where: { $0.id == selection.id || $0.runtime?.workId == selection.id }) {
                    let wave = roadmap.value?.waves.first { $0.wave.id == task.task.areaId }
                    // A tuple is not Equatable, so an unchanged write would still notify.
                    if navigation.selectedTaskEvidence?.task != task || navigation.selectedTaskEvidence?.wave != wave {
                        navigation.selectedTaskEvidence = (wave, task)
                    }
                }
            }
        }
    }
    /// The latest row from a Task's own subscription, current after the Task leaves
    /// the plan (completed, canceled). It reports the `task` part's failures for its
    /// work, comments and runs, which arrive in the same frame.
    private var subscribedTaskRow: Reading<RoadmapTask> = .loading {
        didSet { reported(WorkPart.task.rawValue, "The Task", from: oldValue, to: subscribedTaskRow) }
    }
    private(set) var waves: Reading<[Wave]> = .loading
    private struct RepositoryReadingKey: Hashable {
        let machineId: String?
        let repository: String
    }
    private func repositoryReadingKey(_ repo: String) -> RepositoryReadingKey {
        RepositoryReadingKey(machineId: observingMachineId, repository: repo)
    }
    private var sessionReadings: [RepositoryReadingKey: Reading<[SessionRecord]>] = [:] {
        didSet { reported(WorkPart.sessions.rawValue, "Sessions", from: oldValue, to: sessionReadings) }
    }
    /// The Sessions as the Machine last read them.
    private var sessionsRead: Reading<[SessionRecord]> { sessionReadings[repositoryReadingKey(repoPath ?? "")] ?? .loading }
    private var repositoryPlanReadings: [RepositoryReadingKey: Reading<RepositoryPlan>] = [:] {
        didSet { reported(WorkPart.planHome.rawValue, "Planning", from: oldValue, to: repositoryPlanReadings) }
    }
    private(set) var repositoryPlan: Reading<RepositoryPlan> {
        get { repositoryPlanReadings[repositoryReadingKey(repoPath ?? "")] ?? .loading }
        set { repositoryPlanReadings[repositoryReadingKey(repoPath ?? "")] = newValue }
    }
    private var repositoryPlanGeneration = 0
    @ObservationIgnored private(set) var liveSessionCount: Int?
    /// The repository's Sessions with this Machine's pending renames made.
    private(set) var sessions: Reading<[SessionRecord]> {
        get {
            let read = sessionsRead
            guard !pendingChanges.changes.isEmpty else { return read }
            return read.map { pendingChanges.apply(to: $0, readAt: read.readAt) }
        }
        set {
            sessionReadings[repositoryReadingKey(repoPath ?? "")] = newValue
            liveSessionCount = newValue.value.map { $0.filter { $0.state == .active }.count }
            navigation.liveSessionCount = liveSessionCount
        }
    }
    private(set) var workActivity: Reading<WorkActivitySnapshot> = .loading {
        didSet { reported(WorkPart.workActivity.rawValue, "Activity", from: oldValue, to: workActivity) }
    }
    /// Selectable Graphs per repository, read once on demand; never per repaint.
    private var graphCatalogReadings: [String: Reading<[GraphCatalogEntry]>] = [:] {
        didSet { reported("graphs", "Graphs", from: oldValue, to: graphCatalogReadings) }
    }
    @ObservationIgnored private var definitionRevision = 0
    @ObservationIgnored private var graphCatalogRevisions: [String: Int] = [:]
    @ObservationIgnored private var graphCatalogRequests: [String: UUID] = [:]
    private var graphCatalogKey: String { repoPath ?? "" }
    var graphCatalog: Reading<[GraphCatalogEntry]> {
        graphCatalogReadings[graphCatalogKey] ?? .loading
    }
    /// Comment threads, read on demand for the shown Task.
    private(set) var comments = TaskReadings<TaskComments>()
    /// The shown Task's work, from the workspace reader's `task` part.
    private(set) var taskWork = TaskReadings<TaskOverview>()
    /// Its recorded Sessions and auto setting, from the same part.
    private(set) var taskExecution = TaskReadings<TaskExecution>()
    /// That Task's Graph processes keyed by Graph process, from the same part.
    private(set) var graphProcesses: [String: GraphProcessDetail] = [:]
    /// Conversation history, read only on disclosure.
    private(set) var sessionHistory = TaskReadings<[SessionHistory]>() {
        didSet { reported("session-history", "Session history", from: oldValue.values, to: sessionHistory.values) }
    }
    private(set) var taskContext = TaskReadings<ContextReport>() {
        didSet { reported("task-context", "The Task's context", from: oldValue.values, to: taskContext.values) }
    }
    private(set) var workActivityScope = WorkActivityScope(
        wave: nil,
        project: nil,
        task: nil
    )
    private(set) var repos: [PortfolioRepo] = []
    private(set) var isRefreshing = false

    private let query: RegistryQuery
    @ObservationIgnored private let cache: WorkCache?
    /// Where this Mac keeps Work pane layouts; `nil` keeps them only in memory.
    @ObservationIgnored private let paneLayouts: PaneLayoutStore?
    /// The Machine the saved workspace was read from, until `confirmMachine` checks it.
    @ObservationIgnored private(set) var savedMachineId: String?
    var observingMachineId: String? { workMachine ?? savedMachineId }
    /// Parts still showing saved text instead of a read from this launch.
    private(set) var showsSavedPlanning = false
    private var savedSessionRepos: Set<RepositoryReadingKey> = []
    private var usesFixedFixture = false
    private var sessionsGeneration = 0
    @ObservationIgnored private var sessionsRefresh: (repo: String, generation: Int, task: Task<Void, Never>)?
    private var roadmapGeneration = 0
    /// Moves with every planning frame, for views that derive from planning.
    private(set) var planningSequence = 0
    @ObservationIgnored private var workObservation: WorkObservation?
    private var workMachine: String?
    private var workDataDirectory: String?
    @ObservationIgnored private var workOpened = ContinuousClock.now
    @ObservationIgnored private var nextRequestId = 0
    @ObservationIgnored private var sentScope: WorkScope?
    @ObservationIgnored private var appliedSequence: [String: Int] = [:]
    /// Frames read before these requests predate a local change and are ignored.
    @ObservationIgnored private var planningFloor = 0
    @ObservationIgnored private var sessionsFloor = 0
    @ObservationIgnored private var scopeFloor = 0
    @ObservationIgnored private var taskFloor = 0
    @ObservationIgnored private var planningWaiters: [(id: Int, resume: CheckedContinuation<Void, Never>)] = []
    @ObservationIgnored private var checkpointWaiters: [(id: Int, resume: CheckedContinuation<Void, any Error>, deadline: Task<Void, Never>)] = []
    private var workActivityGeneration = 0

    /// A launch repository taken from the saved workspace without running
    /// `git`; `applyPortfolio` checks it off the main thread.
    @ObservationIgnored private var unverifiedRepoPath: String?

    init(query: RegistryQuery, repoPath: String? = nil, cache: WorkCache? = nil) {
        self.query = query
        pendingChanges = PendingChanges(send: { try await query.change($0, requestID: $1) })
        self.cache = cache
        paneLayouts = nil
        self.repoPath = repoPath.map(WaveOrigin.resolve)
        if let saved = cache?.load() { restore(saved) }
    }

    /// A window's model, scoped to the first candidate that names a repository.
    /// One the saved workspace was last scoped to opens without running `git`.
    init(query: RegistryQuery, launchCandidates: [String], cache: WorkCache?, paneLayouts: PaneLayoutStore?,
         pendingChanges: PendingChanges? = nil) {
        self.query = query
        self.pendingChanges = pendingChanges ?? PendingChanges(send: { try await query.change($0, requestID: $1) })
        self.cache = cache
        self.paneLayouts = paneLayouts
        let saved = cache?.load()
        for candidate in launchCandidates {
            let path = candidate.normalizedFilePath
            if saved?.repositories[path] != nil {
                repoPath = path
                unverifiedRepoPath = path
                WaveOrigin.remember(origin: path)
            } else {
                repoPath = PortfolioDiscovery.resolveLaunchRepo(candidate)
            }
            if repoPath != nil { break }
        }
        if let saved { restore(saved) }
    }

    /// The model every window builds: saved workspace first, except in fixture
    /// and proof runs, which render only what they read.
    static func window(query: RegistryQuery, launchCandidates: [String] = []) -> WorkModel {
        let live = AppTestMode.current() == nil
        let model = WorkModel(query: query, launchCandidates: launchCandidates,
                              cache: live ? .home : nil, paneLayouts: live ? .home : nil,
                              pendingChanges: live ? .thisMachine : nil)
        LaunchJournal.home.mark(.restored, ["cache": model.showsSavedWork ? "hit" : "miss"])
        WorkFixture.applyIfRequested(to: model)
        return model
    }

    var workStatus: WorkReadingStatus {
        let errors = [roadmap.failure, repoPath == nil ? nil : taskListReading.failure,
                      repoPath == nil ? nil : sessions.failure].compactMap { $0 }
        let unique = errors.reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        if !unique.isEmpty { return .failed("Couldn't update: " + unique.joined(separator: "; ")) }
        if showsSavedWork { return .updating }
        if roadmap.isLoading || (repoPath != nil && (sessions.isLoading || taskListReading.isLoading)) { return .loading }
        return .current
    }

    /// Whether any part shown is saved text instead of a read from this launch.
    var showsSavedWork: Bool {
        showsSavedPlanning || savedSessionRepos.contains(repositoryReadingKey(repoPath ?? ""))
    }

    /// Task lists saved beside the workspace, per Machine; none without a cache.
    private func savedReadings(_ machine: String?) -> SavedReadings? {
        guard let cache, let machine else { return nil }
        return SavedReadings(machine: machine, directory: cache.directory)
    }

    static func taskListSubscription(repo: String, wave: String?) -> String {
        "task_list-\(repo.normalizedFilePath)-\(wave ?? "")"
    }

    /// The sidebar's first frame: the Working list saved for `repo` under the
    /// scope its navigation opens with.
    private func restoreTaskList(repo: String, saved: SavedReadings) {
        let wave: String? = if case .wave(let id) = navigationByRepo[repo]?.sidebarScope { id } else { nil }
        let scope = WorkScope(repo: repo, headless: false, task: nil, activity: nil, taskListWave: wave)
        guard let line = saved.load(Self.taskListSubscription(repo: repo, wave: wave)),
              let frame = try? WorkFrame.decode(part: .taskList, scope: scope, sequence: 0, line: line),
              case .taskList(let plan?) = frame.content else { return }
        taskListReadings[RepositoryReadingKey(machineId: saved.machine, repository: repo)] =
            (wave, .available(plan, readAt: frame.readAt))
    }

    /// Show the saved workspace before any read. Text that no longer decodes is skipped.
    private func restore(_ saved: WorkSnapshot) {
        savedMachineId = saved.machineId
        if let text = saved.roadmap, let value = try? RegistryQuery.decode(RoadmapSnapshot.self, from: text) {
            roadmap = .available(value)
            showsSavedPlanning = true
        }
        if let text = saved.waves, let value = try? RegistryQuery.decode([WaveSnapshot].self, from: text) {
            waves = .available(value.map { $0.toWave() })
        }
        for (repo, entry) in saved.repositories {
            if let pages = entry.sessionPages,
               let records = try? pages.flatMap({ try RegistryQuery.decode(SessionPage.self, from: $0).entries }) {
                sessionReadings[RepositoryReadingKey(machineId: saved.machineId, repository: repo)] = .available(records)
                savedSessionRepos.insert(RepositoryReadingKey(machineId: saved.machineId, repository: repo))
            }
            let navigation = WorkNavigation()
            navigation.selection = entry.selection
            navigationByRepo[repo] = navigation
            pendingChanges.report(to: navigation.notices)
        }
        if let readings = savedReadings(saved.machineId) {
            for repo in Set(saved.repositories.keys).union(repoPath.map { [$0] } ?? []) {
                restoreTaskList(repo: repo, saved: readings)
            }
        }
    }

    private func endLaunchWhenCurrent() {
        guard workStatus == .current else { return }
        Perf.end(Perf.workspaceCurrent, id: "launch")
        LaunchJournal.home.mark(.fresh)
    }

    /// Reads now come from `id`. A workspace saved under another Machine is dropped
    /// unless this launch has already replaced it.
    func confirmMachine(_ id: String) {
        let changed = workMachine != id
        if changed, workMachine != nil { dropMachineContent() }
        workMachine = id
        // Readings are keyed by Machine: one taken before this confirmation is
        // out of reach, and a quiet repository would never send another.
        if changed { supersedeSessions() }
        if let savedMachineId, savedMachineId != id {
            if showsSavedPlanning {
                roadmap = .loading
                waves = .loading
                showsSavedPlanning = false
                // Work chosen from the other Machine's rows names nothing here.
                for navigation in navigationByRepo.values {
                    navigation.clearSelection()
                }
            }
            for repo in savedSessionRepos { sessionReadings[repo] = nil }
            savedSessionRepos = []
        }
        savedMachineId = id
        cache?.confirmMachine(id)
    }

    var visibleRoadmaps: [WaveRoadmap] {
        filterByRepo(roadmap.value?.waves ?? [], repo: { $0.wave.repo })
    }

    /// One Wave's detail, from the planning reading the window already subscriptions.
    func waveDetail(id: String) -> StreamedWaveDetail? {
        guard !roadmap.isLoading else { return nil }
        let wave = roadmap.value?.waves.first { $0.wave.id == id }
        let reason = roadmap.failure ?? (wave == nil ? "This Wave is not in the current plan" : nil)
        return StreamedWaveDetail(wave: id, sequence: planningSequence,
                                  snapshot: reason == nil ? wave : nil, reason: reason)
    }

    /// The Waves the planning store knows, in the selected repository. `lf` registers
    /// a repository's authored directories when it joins the portfolio, so one reader
    /// serves Desktop and the CLI; a removed Wave's kept directory stays removed.
    var visibleWaves: [WaveViewModel] {
        filterByRepo(waves.value ?? [], repo: { $0.repo }).map { wave in
            let objective = roadmap.value?.waves.first(where: { $0.wave.id == wave.id })?.wave.goal ?? ""
            let plan = objective.isEmpty ? nil : WavePlan(objective: objective)
            return WaveViewModel(api: wave, plan: plan)
        }.sorted {
            $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending
        }
    }

    var visibleRepos: [PortfolioRepo] {
        guard let repoPath else { return allRepos }
        let target = repoIdentity(repoPath)
        return allRepos.filter { repoIdentity($0.path) == target }
    }

    var allRepos: [PortfolioRepo] {
        var result: [PortfolioRepo] = []
        var seen = Set<String>()
        let selectedPath = repoPath?.normalizedFilePath
        let orderedRepos = repos.sorted { left, right in
            let leftIsSelected = left.path.normalizedFilePath == selectedPath
            let rightIsSelected = right.path.normalizedFilePath == selectedPath
            return leftIsSelected && !rightIsSelected
        }
        for repo in orderedRepos {
            let identity = repoIdentity(repo.path)
            guard seen.insert(identity).inserted else { continue }
            result.append(repo)
        }
        return result.sorted {
            $0.displayName.localizedCaseInsensitiveCompare($1.displayName) == .orderedAscending
        }
    }

    /// Desktop's planning clock. Each shown Wave's planning is refreshed in the
    /// app, as `lf wave sync` refreshes it, every five minutes, every
    /// 30 seconds while a saved change waits for delivery, and after a failure
    /// (a provider rate limit, say) from 30 seconds doubling to five minutes.
    /// The Work observation shows what each refresh wrote. A refresh never
    /// makes a tracker Project; an unbound Project's `unbound` line names what does.
    func keepPlanningCurrent() async {
        guard !usesFixedFixture, query.streamsWork else { return }
        var failures = 0
        while !Task.isCancelled {
            failures = await syncPlanning() ? 0 : failures + 1
            let delay: Duration = failures > 0
                ? min(.seconds(15) * (1 << min(failures, 5)), .seconds(300))
                : planningPending ? .seconds(30) : .seconds(300)
            do { try await Task.sleep(for: delay) } catch { return }
        }
    }

    /// Sync each shown Wave's planning once; true when every refresh succeeded.
    private func syncPlanning(_ waves: [WaveSnapshot]? = nil) async -> Bool {
        var succeeded = true
        for wave in waves ?? visibleRoadmaps.map(\.wave) {
            guard !Task.isCancelled else { break }
            do { try await query.syncPlanning(wave: wave.name, cwd: wave.repo) } catch { succeeded = false }
        }
        return succeeded
    }

    /// A saved Project or Task change has not reached its tracker.
    private var planningPending: Bool {
        visibleRoadmaps.contains { roadmap in
            (roadmap.project.present?.sync.actions.contains { $0.phase == .queued } ?? false)
                || roadmap.tasks.items.contains { $0.task.sync.actions.contains { $0.phase == .queued } }
        }
    }

    /// The window's one refresh owner: one reader process whose frames say
    /// what changed. Runs until cancelled, reopening the reader when it ends.
    func keepWorkCurrent() async {
        if usesFixedFixture { return }
        guard query.streamsWork else {
            // This transport has no reader: one reading, shown until asked again.
            await refresh()
            return
        }
        var retry = WorkObservationRetry()
        while !Task.isCancelled {
            var observation: WorkObservation?
            do {
                let opened = try await query.subscribeWork()
                observation = opened
                guard !Task.isCancelled else { await opened.cancel(); return }
                // A new reader numbers its frames from one and reads the store
                // as it is now, which includes every local write so far.
                // Every reader reads the Machine's one store.
                workDataDirectory = ""
                workObservation = opened
                workOpened = .now
                appliedSequence = [:]
                definitionRevision = 0
                graphCatalogRevisions = [:]
                graphCatalogRequests = [:]
                (planningFloor, sessionsFloor, scopeFloor, taskFloor, sentScope) = (0, 0, 0, 0, nil)
                syncWorkScope()
                for try await frame in opened.frames {
                    guard !Task.isCancelled else { break }
                    retry.receive(frame, scope: workScope, at: .now)
                    pendingChanges.linkReturned()
                    Perf.begin(Perf.workFrameApply, frame.content.part, id: String(frame.sequence))
                    let (waited, started) = (frame.received.elapsedMs, ContinuousClock.now)
                    await apply(frame)
                    Perf.end(Perf.workFrameApply, id: String(frame.sequence))
                    LaunchJournal.home.applied(frame.content.part, waited: waited, ms: started.elapsedMs)
                }
                if !Task.isCancelled { throw RegistryQueryError("Workspace observation ended") }
            } catch {
                if !Task.isCancelled {
                    pendingChanges.linkLost()
                    workUnavailable(error.localizedDescription)
                }
            }
            for part in [WorkPart.planning, .taskList, .selections, .sessions, .task] { pendingChanges.ended(readingKey(part.rawValue)) }
            let delay = retry.failed(at: .now)
            workObservation = nil
            await observation?.cancel()
            resumePlanningWaiters(through: .max)
            finishCheckpoints(through: .max, reason: "Work observation ended before the update was confirmed")
            do { try await Task.sleep(for: delay) } catch { return }
        }
    }

    var workScope: WorkScope {
        let shown = selection.flatMap { $0.kind == .task ? task(id: $0.id) : nil }
        return WorkScope(
            repo: repoPath,
            headless: false,
            task: shown?.task.task.identifier,
            activity: activityScope(for: selection),
            taskListWave: taskListWave)
    }

    /// Tell the reader what this window shows now. Frames for the previous
    /// scope are ignored from here on.
    func syncWorkScope() {
        guard workObservation != nil else {
            if !query.streamsWork && taskListReading.isLoading { Task { await refreshTaskList() } }
            return
        }
        let scope = workScope
        guard scope != sentScope else { return }
        if scope.task != sentScope?.task {
            pendingChanges.ended(readingKey(WorkPart.task.rawValue))
        }
        sentScope = scope
        scopeFloor = send { .scope(id: $0, scope) }
    }

    /// After sleep, events may have been missed.
    func rescanWork() {
        guard workObservation != nil else { return }
        _ = send { .refresh(id: $0) }
    }

    private func send(_ request: (Int) -> WorkRequest) -> Int {
        nextRequestId += 1
        workObservation?.request(request(nextRequestId))
        return nextRequestId
    }

    /// A local write changed Session rows; a frame read before it is stale.
    private func supersedeSessions() {
        sessionsGeneration &+= 1
        guard workObservation != nil else { return }
        sessionsFloor = send { .checkpoint(id: $0, replay: ["sessions"]) }
    }

    private func finishCheckpoints(through answered: Int, reason: String?) {
        let ready = checkpointWaiters.filter { $0.id <= answered }
        checkpointWaiters.removeAll { $0.id <= answered }
        for waiter in ready {
            waiter.deadline.cancel()
            if let reason { waiter.resume.resume(throwing: RegistryQueryError(reason)) }
            else { waiter.resume.resume() }
        }
    }

    /// Confirmation follows the command's commit. Subscriptions choose what
    /// to read; an unrelated frame cannot confirm a saved draft.
    func confirmWorkUpdate(after home: String? = nil) async throws {
        if let home, home != workDataDirectory {
            throw RegistryQueryError("Machine changed before the update was confirmed")
        }
        guard workObservation != nil else {
            if query.streamsWork { throw RegistryQueryError("Update accepted; Work observation is unavailable") }
            // One-shot transports have no subscription to deliver their writes.
            await refresh()
            if let reason = roadmap.failure { throw RegistryQueryError(reason) }
            return
        }
        let id = send { .checkpoint(id: $0, replay: []) }
        try await withCheckedThrowingContinuation { continuation in
            let deadline = Task { [weak self] in
                do { try await Task.sleep(for: .seconds(10)) } catch { return }
                guard let self, let index = self.checkpointWaiters.firstIndex(where: { $0.id == id }) else { return }
                let waiter = self.checkpointWaiters.remove(at: index)
                waiter.resume.resume(throwing: RegistryQueryError("Refresh was not confirmed within 10 seconds"))
            }
            checkpointWaiters.append((id, continuation, deadline))
        }
    }

    private func resumePlanningWaiters(through answered: Int) {
        let ready = planningWaiters.filter { $0.id <= answered }
        planningWaiters.removeAll { $0.id <= answered }
        for waiter in ready { waiter.resume.resume() }
    }

    /// The reader ended. What is shown stays, marked as no longer current.
    private func workUnavailable(_ reason: String) {
        subscribedTaskRow = .unavailable(lastGood: subscribedTaskRow.value, reason: reason)
        roadmap = .unavailable(lastGood: roadmap.value, reason: reason)
        if let value = waves.value { waves = .unavailable(lastGood: value, reason: reason) }
        if repoPath != nil, sessionsRead.value != nil { sessions = sessionsRead.failed(reason) }
        repositoryPlanReadings = repositoryPlanReadings.mapValues {
            .unavailable(lastGood: $0.value, reason: reason)
        }
        if repoPath != nil {
            applySelectionPlans(nil, reason: reason)
            applyTaskList(nil, wave: taskListWave, reason: reason)
        }
        if repoPath != nil { repositoryPlan = .unavailable(lastGood: repositoryPlan.value, reason: reason) }
        taskExecution.values = taskExecution.values.mapValues { .unavailable(lastGood: $0.value, reason: reason) }
        taskWork.values = taskWork.values.mapValues { .unavailable(lastGood: $0.value, reason: reason) }
        if let selection, selection.kind == .task {
            taskWork.values[selection.id] = .unavailable(lastGood: taskWork[selection.id].value, reason: reason)
        }
    }

    private func apply(_ frame: WorkFrame) async {
        let part = frame.content.part
        if case .checkpoint = frame.content {
            // A confirmed command may have changed Workflow definitions.
            await observeDefinitions()
            finishCheckpoints(through: frame.answers ?? 0, reason: frame.unavailable)
            return
        }
        guard frame.sequence > appliedSequence[part] ?? 0 else { return }
        let answers = frame.answers ?? 0
        let reason = frame.unavailable ?? "Work reader returned no \(part) reading"
        switch frame.content {
        case .planning(let body):
            guard answers >= planningFloor else { return }
            await applyPlanning(body, wire: frame.wire, reason: reason)
            if body != nil, roadmap.failure == nil, roadmap.readAt != frame.readAt, let value = roadmap.value {
                roadmap = .available(value, readAt: frame.readAt)
            }
            if body != nil, answers >= scopeFloor { await refreshSelectedView() }
            planningSequence = frame.sequence
            resumePlanningWaiters(through: answers)
        case .selections(let body):
            guard answers >= max(planningFloor, scopeFloor) else { return }
            applySelectionPlans(body, reason: reason, readAt: frame.readAt)
            if body != nil { await refreshSelectedView() }
        case .taskList(let body):
            guard answers >= max(planningFloor, scopeFloor) else { return }
            guard let sentScope else { return }
            let wave = sentScope.taskListWave
            applyTaskList(body, wave: wave, reason: reason, readAt: frame.readAt)
            if let line = frame.wire?.taskList, let repoPath {
                savedReadings(observingMachineId)?.save(line, Self.taskListSubscription(repo: repoPath, wave: wave))
            }
        case .planHome(let body):
            guard answers >= max(planningFloor, scopeFloor), let repoPath else { return }
            guard let body else {
                repositoryPlan = .unavailable(lastGood: repositoryPlan.value, reason: reason)
                break
            }
            guard body.repo.normalizedFilePath == repoPath.normalizedFilePath else { return }
            repositoryPlanGeneration &+= 1
            let next = Reading.available(body.plan)
            if repositoryPlan != next { repositoryPlan = next }
        case .sessions(let body):
            guard answers >= max(sessionsFloor, scopeFloor), let repoPath else { return }
            guard let body else {
                sessions = sessionsRead.failed(reason)
                break
            }
            guard body.repo.normalizedFilePath == repoPath.normalizedFilePath,
                  !body.includesHeadless else { return }
            let remote = (sessionsRead.value ?? []).filter {
                guard let machine = $0.workspace?.machineId else { return false }
                return workMachine == nil || machine != workMachine
            }
            let next = Reading.available(body.entries + remote, readAt: frame.readAt)
            if sessionsRead != next { sessions = next }
            if savedSessionRepos.remove(repositoryReadingKey(repoPath)) != nil {
                LaunchJournal.home.refreshed("sessions", ms: workOpened.elapsedMs, ok: true)
            }
            openWarmConversations()
            endLaunchWhenCurrent()
            if let page = frame.wire?.sessionPage {
                cache?.saveSessions([page], repo: repoPath)
            }
        case .task(let body):
            guard answers >= max(taskFloor, scopeFloor) else { return }
            // A frame about its own Task stays true after the selection moves on.
            if let body, let row = body.row, row.task.identifier == body.task {
                if subscribedTaskRow != .available(row) {
                    subscribedTaskRow = .available(row)
                    // The owner's standing can be what starts a Task only a
                    // peer has run; its Session opens now, not at the next list.
                    openWarmConversations()
                }
            } else if body == nil {
                subscribedTaskRow = .unavailable(lastGood: subscribedTaskRow.value, reason: reason)
            }
            guard let shown = selection, shown.kind == .task,
                  let task = task(id: shown.id)?.task else { return }
            guard let body else {
                taskWork.values[task.id] = .unavailable(lastGood: taskWork[task.id].value, reason: reason)
                comments.values[task.id] = .unavailable(lastGood: comments[task.id].value, reason: reason)
                taskExecution.values[task.id] = .unavailable(lastGood: taskExecution[task.id].value, reason: reason)
                break
            }
            guard body.task == task.task.identifier else { return }
            if comments[task.id] != .available(body.comments) { comments.values[task.id] = .available(body.comments) }
            let next = Reading.available(body.work, readAt: frame.readAt)
            if taskWork[task.id] != next {
                let membershipChanged = taskWork[task.id].value?.sessions != body.work.sessions
                taskWork.values[task.id] = next
                if membershipChanged { workspaceRegistry?.continueOpenings() }
            }
            let runs = Dictionary(body.graphProcesses.map { ($0.entry.id, $0) }) { _, newer in newer }
            if graphProcesses != runs { graphProcesses = runs }
            if let execution = body.execution, taskExecution[task.id] != .available(execution) {
                taskExecution.values[task.id] = .available(execution)
            }
        case .workActivity(let body):
            guard answers >= scopeFloor, let scope = activityScope(for: selection) else { return }
            guard let body else {
                workActivity = .unavailable(lastGood: workActivity.value, reason: reason)
                break
            }
            guard body.scope == scope else { return }
            if workActivityScope != scope { workActivityScope = scope }
            let next = Reading.available(body.snapshot)
            if workActivity != next { workActivity = next }
        case .checkpoint:
            break
        }
        switch frame.content {
        case .planning: pendingChanges.read(readingKey(part), roadmap)
        case .taskList: pendingChanges.read(readingKey(part), taskListReading)
        case .selections: pendingChanges.read(readingKey(part), selectionPlans)
        case .sessions: pendingChanges.read(readingKey(part), sessionsRead)
        case .task:
            if let shown = selection, shown.kind == .task, let task = task(id: shown.id)?.task {
                pendingChanges.read(readingKey(part), taskWork[task.id])
            }
        default: break
        }
        appliedSequence[part] = frame.sequence
        // A changed plan may come with changed Workflow definitions.
        if part == WorkPart.planning.rawValue { await observeDefinitions() }
    }

    private func observeDefinitions() async {
        definitionRevision &+= 1
        if graphCatalogReadings[graphCatalogKey] != nil { await loadGraphCatalog() }
    }

    private func applyPlanning(_ body: WorkFrame.Planning?, wire: WorkFrame.Wire?, reason: String) async {
        // Failed stream readings supersede older one-shot requests too.
        roadmapGeneration &+= 1
        guard let body else {
            roadmap = .unavailable(lastGood: roadmap.value, reason: reason)
            return
        }
        await Self.resolveRepoOrigins(body.waves.map(\.repo))
        let reportsLaunch = showsSavedPlanning || roadmapGeneration == 1
        guard publishRoadmap(.success((body.roadmap, wire?.roadmap)), lastGood: roadmap.value) else { return }
        reconcileSelectionRepository()
        let nextWaves = Reading.available(body.waves.map { $0.toWave() })
        if waves != nextWaves { waves = nextWaves }
        if reportsLaunch {
            LaunchJournal.home.refreshed("planning", ms: workOpened.elapsedMs, ok: true)
        }
        if let text = wire?.waves { cache?.saveWaves(text) }
        endLaunchWhenCurrent()
        selectRequestedWaveIfNeeded()
        if visibleRoadmaps.allSatisfy({ wave in
            if case .available(_, false) = wave.tasks { return true }
            return false
        }) {
            clearSelectionIfOutsideScope()
        }
        // Names in the scope come from planning.
        syncWorkScope()
    }

    private func dropMachineContent() {
        applySelectionPlans(nil, reason: "Work reading changed; showing retained membership")
        selectionReadings = [:]
        taskListReadings = [:]
        taskListGeneration &+= 1
        definitionRevision = 0
        graphCatalogRevisions = [:]
        graphCatalogRequests = [:]
        graphCatalogReadings = [:]
        roadmap = .loading
        waves = .loading
        subscribedTaskRow = .loading
        showsSavedPlanning = false
        for navigation in navigationByRepo.values {
            navigation.clearSelection()
        }
        sessionReadings = [:]
        repositoryPlanReadings = [:]
        repositoryPlanGeneration &+= 1
        savedSessionRepos = []
        taskWork = TaskReadings<TaskOverview>()
        taskExecution = TaskReadings<TaskExecution>()
        graphProcesses = [:]
    }

    /// Explicit Retry/recovery, or a one-shot transport without subscriptions.
    func refresh() async {
        if workObservation != nil {
            // Frames read before this request may predate the caller's write.
            let id = send { .refresh(id: $0) }
            (planningFloor, sessionsFloor, taskFloor) = (id, id, id)
            await withCheckedContinuation { planningWaiters.append((id, $0)) }
            return
        }
        async let sessions: Void = refreshSessions()
        async let destinations: Void = refreshRepositoryPlan()
        async let list: Void = refreshTaskList()
        await refreshPlanning()
        await sessions
        await destinations
        await list
    }

    private func refreshTaskList() async {
        guard !usesFixedFixture, let repo = repoPath else { return }
        let key = repositoryReadingKey(repo)
        let wave = taskListWave
        taskListGeneration &+= 1
        let generation = taskListGeneration
        let plan: WorkViewPlan?
        var reason = ""
        do { plan = try await query.viewPlan(expression: TaskList.started.expression(wave: wave), repoPath: repo) }
        catch {
            plan = nil
            reason = error.localizedDescription
        }
        guard generation == taskListGeneration, repoPath == repo, repositoryReadingKey(repo) == key,
              taskListWave == wave else { return }
        applyTaskList(plan, wave: wave, reason: reason)
    }

    private func refreshRepositoryPlan() async {
        guard !usesFixedFixture, let repo = repoPath else { return }
        repositoryPlanGeneration &+= 1
        let generation = repositoryPlanGeneration
        let key = repositoryReadingKey(repo)
        let result: Result<RepositoryPlan, Error>
        do { result = .success(try await query.repositoryPlan(cwd: repo)) }
        catch { result = .failure(error) }
        guard generation == repositoryPlanGeneration, repo == repoPath, key == repositoryReadingKey(repo) else { return }
        repositoryPlan = reading(from: result, lastGood: repositoryPlan.value)
    }

    func refreshPlanning() async {
        guard !usesFixedFixture else { return }
        guard !isRefreshing else { return }
        isRefreshing = true
        defer { isRefreshing = false }

        let started = ContinuousClock.now
        let previousRoadmap = roadmap.value
        let generation = roadmapGeneration
        let previousWaves = waves.value
        if previousRoadmap == nil { roadmap = .loading }
        if previousWaves == nil { waves = .loading }

        async let roadmapResult = readRoadmap()
        async let wavesResult = readWaves()
        let nextWaves = reading(from: await wavesResult, lastGood: previousWaves)
        if waves != nextWaves { waves = nextWaves }
        let result = await roadmapResult
        if generation == roadmapGeneration { publishRoadmap(result, lastGood: previousRoadmap) }
        LaunchJournal.home.refreshed("planning", ms: started.elapsedMs, ok: roadmap.failure == nil)
        endLaunchWhenCurrent()
        selectRequestedWaveIfNeeded()
        if visibleRoadmaps.allSatisfy({ wave in
            if case .available(_, false) = wave.tasks { return true }
            return false
        }) {
            clearSelectionIfOutsideScope()
        }
        await refreshWorkActivity()
    }

    private var portfolioGeneration = 0

    /// Consume the shared membership.
    func applyPortfolio(_ discovered: [PortfolioRepo], initialRepoPath: String?) async {
        guard !usesFixedFixture, !Task.isCancelled else { return }
        portfolioGeneration &+= 1
        let generation = portfolioGeneration
        await Self.resolveRepoOrigins(discovered.map(\.path))
        guard generation == portfolioGeneration, !Task.isCancelled else { return }
        if let trusted = unverifiedRepoPath {
            unverifiedRepoPath = nil
            let checked = await Task.detached { PortfolioDiscovery.resolveLaunchRepo(trusted) }.value
            if repoPath == trusted, checked != trusted { setRepoPath(checked) }
        }
        guard generation == portfolioGeneration, !Task.isCancelled else { return }
        repos = discovered
        if repoPath == nil, let initialRepoPath {
            repoPath = PortfolioDiscovery.resolveLaunchRepo(initialRepoPath)
        }
        // Repository discovery cannot establish that selected Work was removed.
        // Planning refresh owns that reconciliation once its evidence is complete.
    }

    /// Add a Wave and let the planning stream deliver its row.
    /// The receipt's `summary` names anything left to finish.
    @discardableResult
    func addWave(name: String, objective: String? = nil, repo: String) async throws -> WaveAdded {
        let added = try await query.addWave(name: name, objective: objective, cwd: repo)
        await refreshPlanning()
        return added
    }

    /// Rename a Wave under its existing ID so selection stays on it.
    func renameWave(id: String, newName: String, repo: String) async throws -> WaveRenamed {
        let renamed = try await query.renameWave(wave: id, newName: newName, cwd: repo)
        await refreshPlanning()
        return renamed
    }

    /// Apply a Wave removal and refresh planning to drop its row.
    func removeWave(name: String, preview: Bool, repo: String) async throws -> WaveRemoval {
        let removal = try await query.removeWave(name: name, preview: preview, cwd: repo)
        if !preview { await refreshPlanning() }
        return removal
    }

    func setRepoPath(_ path: String?) {
        setRepoPath(path, preservingOpening: false)
    }

    /// The router has observed the same durable repository at a new address.
    /// Retain navigation and native owners; refresh readers in their new scope.
    func relocateRepository(to path: String) {
        guard repoPath != path else { return }
        historyLookup?.cancel()
        historyLookup = nil
        sessionsGeneration &+= 1
        repositoryPlanGeneration &+= 1
        taskListGeneration &+= 1
        workActivityGeneration &+= 1
        repoPath = path
        rescanWork()
    }

    private func setRepoPath(_ path: String?, preservingOpening: Bool) {
        if navigation.palette == .search || navigation.palette == .sidebarSearch { navigation.palette = nil }
        if let openRepository, let path,
           repoPath?.normalizedFilePath != WaveOrigin.resolve(path).normalizedFilePath {
            openRepository(path, nil)
            return
        }
        if !preservingOpening { dismissTaskLink() }
        let path = path.map(WaveOrigin.resolve)
        if repoPath?.normalizedFilePath != path?.normalizedFilePath {
            historyLookup?.cancel()
            historyLookup = nil
            sessionsGeneration &+= 1
            repositoryPlanGeneration &+= 1
            taskListGeneration &+= 1
            workActivityGeneration &+= 1
            if !usesFixedFixture { workActivity = .loading }
        }
        // Navigation is already scoped to this repository. A partial planning
        // read cannot invalidate its saved selection merely because we return.
        if repoPath != path { repoPath = path }
    }


    func updateTaskDirective(task: RoadmapTask, text: String) async throws {
        let home = workDataDirectory
        try await query.updateTaskDirective(id: task.id, text: text, cwd: task.task.repo)
        let observed: Reading<RoadmapSnapshot>
        if query.streamsWork {
            try await confirmWorkUpdate(after: home)
            observed = roadmap
        } else {
            // Polls started before this write must not restore the old directive.
            roadmapGeneration &+= 1
            let generation = roadmapGeneration
            let result = await readRoadmap()
            if generation == roadmapGeneration { publishRoadmap(result, lastGood: roadmap.value) }
            observed = reading(from: result.map { $0.0 }, lastGood: nil)
        }
        if let reason = observed.failure {
            throw RegistryQueryError("Update accepted, but planning refresh failed: \(reason)")
        }
        guard observed.value?.tasks.items.contains(where: { $0.id == task.id }) == true else {
            throw RegistryQueryError("Update accepted, but the Task is absent from refreshed planning. Your draft is retained.")
        }
    }

    /// A Task on the shown Dashboard or Wave view keeps that view in the trail, as its
    /// tile does; the strip turns to the Task's page.
    func select(_ requested: WorkReference?) {
        if let requested, requested.kind == .task, let board = navigation.trailBoard,
           taskIDs(on: board).contains(resolvedTaskID(requested.id)) {
            return enter(requested, from: board)
        }
        select(requested, preservingOpening: false)
    }

    /// Working Tasks: the repository plan's started, uncompleted Tasks, in plan order.
    var workingTaskIDs: [String] { taskIDs(on: .workingTasks) }

    /// The Wave the sidebar lists, while its planning is current.
    var sidebarWave: WaveRoadmap? {
        navigation.sidebarWaveID.flatMap { id in visibleRoadmaps.first { $0.wave.id == id } }
    }

    /// Every Wave at the repository; a scoped Wave's child Waves; a Dashboard's Wave members.
    var sidebarWaves: [WaveRoadmap] {
        let members: [WorkMemberRef]
        switch navigation.sidebarScope {
        case .repository: return visibleRoadmaps
        case .wave(let id): members = builtInPlan(.wave(id))?.resolution.members ?? []
        case .dashboard(let id): members = dashboard(id)?.projection.visible ?? []
        }
        return members.filter { $0.work.kind == .wave }
            .compactMap { member in visibleRoadmaps.first { $0.wave.id == member.work.id } }
    }

    private func builtInPlan(_ expression: WorkSelection.Expression) -> WorkViewPlan? {
        let reading = selectionPlans
        let plan = reading.value?.first { $0.dashboardID == nil && $0.selection.expression == expression }
        guard expression == .repository else { return plan }
        return pendingChanges.workingOrder(plan, machine: observingMachineId, readAt: reading.readAt)
    }

    /// A Dashboard's visible Tasks in arrangement order; Working Tasks and a Wave's in plan order.
    private func taskIDs(on board: WorkNavigation.Board) -> [String] {
        taskIDs(in: boardTiles(board))
    }

    private func resolvedTaskID(_ id: String) -> String { task(id: id)?.task.id ?? id }

    /// Members name Tasks by Work ID; rows use the planning ID when it is known.
    private func taskIDs(in members: [WorkMemberRef]) -> [String] {
        var seen = Set<String>()
        return members.map { resolvedTaskID($0.work.id) }
            .filter { seen.insert($0).inserted }
    }

    struct SidebarTaskRow: Identifiable {
        let id: String
        let work: WorkWorkspaceKey
        let states: [WorkSelectionState]
        let workingGroup: WorkingGroup?
        let graphStep: String?
    }

    var sidebarTaskIDs: [String] { sidebarRows.map(\.id) }

    private var filteredSidebarRows: [SidebarTaskRow] {
        let plan: WorkViewPlan?
        var requiredStates: [WorkSelectionState]
        switch navigation.sidebarScope {
        case .repository, .wave:
            plan = taskList
            requiredStates = [.working]
        case .dashboard(let id):
            plan = dashboard(id)
            requiredStates = []
        }
        guard let plan else { return [] }
        switch navigation.sidebarFilter {
        case .working: break
        case .available: requiredStates.append(.available)
        case .busy: requiredStates.append(.busy)
        }
        let contents = Dictionary(plan.contents.map { ($0.work, $0) }, uniquingKeysWith: { first, _ in first })
        var seen = Set<String>()
        return plan.taskTiles.compactMap { member in
            let id = resolvedTaskID(member.work.id)
            guard seen.insert(id).inserted else { return nil }
            let content = contents[member.work]
            let states = content?.states ?? []
            guard requiredStates.allSatisfy(states.contains) else { return nil }
            return SidebarTaskRow(id: id, work: member.work, states: states, workingGroup: content?.workingGroup, graphStep: content?.graphStep)
        }
    }

    var sidebarRows: [SidebarTaskRow] {
        let rows = filteredSidebarRows
        guard navigation.sidebarScope.isWorkingList else { return rows }
        let groups = Dictionary(grouping: rows, by: \.workingGroup)
        return WorkingGroup.allCases.flatMap { orderedWithinGroup(groups[$0] ?? []) }
    }

    private func orderedWithinGroup(_ rows: [SidebarTaskRow]) -> [SidebarTaskRow] {
        guard navigation.sidebarSortByStatus else { return rows }
        let held = navigation.heldStatusGroup
        // Grouping retains the shared Task order within each status.
        let groups = Dictionary(grouping: rows) { row in
            if let held, held.taskID == row.id { return held.group }
            return WorkNavigation.StatusGroup(row.states)
        }
        return WorkNavigation.StatusGroup.allCases.flatMap { groups[$0] ?? [] }
    }

    func toggleSidebarSortByStatus() {
        navigation.heldStatusGroup = nil
        navigation.sidebarSortByStatus.toggle()
        holdSelectedStatusGroup()
    }

    private func holdSelectedStatusGroup() {
        guard navigation.sidebarSortByStatus, navigation.sidebarScope.isWorkingList,
              let selection, selection.kind == .task else { return }
        let id = resolvedTaskID(selection.id)
        guard navigation.heldStatusGroup?.taskID != id else { return }
        navigation.heldStatusGroup = filteredSidebarRows.first { $0.id == id }.map {
            (id, WorkNavigation.StatusGroup($0.states))
        }
    }

    /// A Wave or repository row's count: its Working Tasks.
    func startedTaskCount(_ board: WorkNavigation.Board) -> Int? {
        guard case .available(let rows, false) = viewTasks(board) else { return nil }
        return rows.count { $0.section == .working }
    }

    /// Display identity comes from the same scoped readings as membership, never from IDs.
    struct TaskPresentation {
        let title: String
        let identifier: String?
        let context: String?
    }

    func taskPresentation(id: String, repository: String? = nil) -> TaskPresentation {
        let records = taskRecords(id: id)
        let workID = records.first.map { $0.task.runtime?.workId ?? $0.task.id } ?? id
        let candidates = records.map {
            TaskPresentation(title: $0.task.task.title, identifier: $0.task.task.identifier, context: $0.context)
        }
        if let current = candidates.first(where: { $0.context == nil }) { return current }
        var retained = candidates.first
        let sources = [
            (plans: taskListReading.value.map { [$0] } ?? [], error: taskListReading.failure),
            (plans: selectionPlans.value ?? [], error: selectionPlans.failure),
        ]
        var missingFacts = false
        for source in sources {
            let contents = source.plans.lazy
                .filter { repository == nil || $0.repository == repository }
                .flatMap(\.contents).filter {
                    $0.work.kind == .task && ($0.work.id == workID || $0.work.id == id)
                }
            missingFacts = missingFacts || contents.first?.unavailable.isEmpty == false
            if let member = contents.first(where: {
                $0.title != $0.work.id && !$0.title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            }) {
                let candidate = TaskPresentation(title: member.title, identifier: member.identifier,
                    context: source.error != nil ? "Last known" : nil)
                if candidate.context == nil { return candidate }
                if retained == nil { retained = candidate }
            }
        }
        if let retained { return retained }
        let failed = roadmap.failure != nil || taskListReading.failure != nil
            || selectionPlans.failure != nil || missingFacts
        if let repository = repository ?? workspaceRepository, let retained = workspaceRegistry?.retained(.init(repository: repository, kind: .task, id: workID)),
           retained.title != workID, retained.title != "Loading Task…", retained.title != "Task unavailable" {
            return TaskPresentation(title: retained.title, identifier: nil, context: failed ? "Last known" : "Updating…")
        }
        return TaskPresentation(title: failed ? "Task unavailable" : "Loading Task…", identifier: nil,
                                context: failed ? "Planning unavailable" : "Loading planning…")
    }

    func taskSessions(_ id: String) -> [SessionRecord] {
        return (sessions.value ?? []).filter { $0.names(task: id) }
    }

    /// What a Task's programs report, for its row and the title bar.
    func programStatus(task id: String) -> SessionProgramStatus {
        SessionProgramStatus(sessions: taskSessions(id), unavailable: sessions.failure)
    }

    /// ⌘N: the Nth Task row on screen.
    func selectSidebarTask(slot: Int) {
        let ids = sidebarTaskIDs
        guard ids.indices.contains(slot) else { return }
        select(.task(id: ids[slot]))
    }

    /// ⌃⇥: the next Task row on screen, wrapping.
    func cycleSidebarTask(_ offset: Int) {
        let ids = sidebarTaskIDs
        guard !ids.isEmpty else { return }
        let index = ids.firstIndex { isSelected(.task(id: $0)) }
        let next = index.map { ($0 + offset + ids.count) % ids.count } ?? (offset > 0 ? 0 : ids.count - 1)
        select(.task(id: ids[next]))
    }

    func goBack() {
        guard let previous = navigation.backStack.popLast() else { return }
        navigation.forwardStack.append(navigation.destination)
        selectDestination(previous)
    }

    func goForward() {
        guard let next = navigation.forwardStack.popLast() else { return }
        navigation.backStack.append(navigation.destination)
        selectDestination(next)
    }

    func isSelected(_ reference: WorkReference) -> Bool {
        if selection == reference { return true }
        guard let selection, selection.kind == .task, reference.kind == .task else { return false }
        guard let selected = task(id: selection.id) else { return false }
        return selected.task.id == task(id: reference.id)?.task.id
    }

    private func select(_ requested: WorkReference?, preservingOpening: Bool, recordingHistory: Bool = true) {
        if navigation.palette == .search || navigation.palette == .sidebarSearch { navigation.palette = nil }
        if !preservingOpening {
            dismissTaskLink()
            // Going elsewhere leaves a submitted New Task to its row and recovery.
            if navigation.startingTask != nil { navigation.startingTask = nil }
        }
        historyLookup?.cancel()
        historyLookup = nil
        if let requested, requested.kind == .task {
            Perf.begin(Perf.workflowReady, "task", id: requested.id, owner: navigation.performanceOwner)
        }
        if let requested, requested.kind != .project {
            Perf.begin(Perf.taskWorkspaceReady, requested.kind == .task ? "task" : "wave", id: requested.id, repository: repoPath, liveSessions: liveSessionCount, owner: navigation.performanceOwner)
        }
        let selection: WorkReference?
        if let requested, requested.kind == .project {
            if let wave = waveForProject(projectId: requested.id) {
                selection = .wave(id: wave.wave.id)
            } else {
                historyLookup = Task { await openHistoricalReference(requested.id) }
                return
            }
        } else { selection = requested }
        if recordingHistory, navigation.destination != .work(selection) {
            navigation.backStack.append(navigation.destination)
            navigation.forwardStack = []
        }
        if workspaceRegistry == nil {
            navigation.selectedSessionId = nil
            navigation.content = selection == nil ? .overview : .details
        }
        if navigation.showsSelection { workspaceRegistry?.clearPresentation() }
        setSelection(selection)
        if let selection { Perf.acknowledged(Perf.taskWorkspaceReady, id: selection.id, owner: navigation.performanceOwner) }
        if selection == nil { navigation.sidebarWaveID = nil }
        if let selection, selection.kind == .wave {
            navigation.sidebarWaveID = selection.id
            // Opening a Wave refreshes its planning now, not at the next tick.
            if !usesFixedFixture, query.streamsWork,
               let wave = roadmap.value?.waves.first(where: { $0.wave.id == selection.id })?.wave {
                Task { _ = await syncPlanning([wave]) }
            }
        }
        clearSelectionIfOutsideScope()
        openSelectedWorkspace()
    }

    private func openHistoricalReference(_ reference: String) async {
        for wave in visibleRoadmaps {
            guard !Task.isCancelled else { return }
            let result = try? await query.status(wave: wave.wave.name, cwd: wave.wave.repo)
            guard !Task.isCancelled else { return }
            if result?.project.present?.matches(reference: reference) == true {
                select(.wave(id: wave.wave.id))
                return
            }
        }
    }

    func refreshWorkActivity() async {
        guard !usesFixedFixture else { return }
        if workObservation != nil {
            if activityScope(for: selection) == nil {
                workActivity = .unavailable(lastGood: nil, reason: "Selected Work is absent from the latest Work evidence")
            }
            syncWorkScope()
            return
        }
        workActivityGeneration &+= 1
        let generation = workActivityGeneration
        let requestedSelection = selection
        guard let scope = activityScope(for: requestedSelection) else {
            workActivity = .unavailable(
                lastGood: nil,
                reason: "Selected Work is absent from the latest Work evidence"
            )
            return
        }

        let previous = workActivityScope == scope ? workActivity.value : nil
        workActivityScope = scope
        if previous == nil { workActivity = .loading }

        let result = await readWorkActivity(scope: scope)

        guard selection == requestedSelection, workActivityGeneration == generation else { return }
        workActivity = reading(from: result, lastGood: previous)
    }

    func refreshSessions() async {
        guard !usesFixedFixture else { return }
        if workObservation != nil {
            syncWorkScope()
            return
        }
        guard let repoPath else {
            sessions = .available([])
            return
        }
        // The periodic reader and full refresh share one enumeration. Joining
        // also lets callers wait for all pages instead of invalidating each other.
        if let refresh = sessionsRefresh,
           refresh.repo == repoPath, refresh.generation == sessionsGeneration {
            await refresh.task.value
            return
        }
        sessionsGeneration &+= 1
        let generation = sessionsGeneration
        let task = Task { await readSessions(repoPath: repoPath, generation: generation) }
        sessionsRefresh = (repoPath, generation, task)
        await task.value
        if sessionsRefresh?.generation == generation { sessionsRefresh = nil }
    }

    private func readSessions(repoPath: String, generation: Int) async {
        let key = repositoryReadingKey(repoPath)
        let initialIDs = Set((sessions.value ?? []).map(\.id))
        var records: [SessionRecord] = []
        var after: String?
        let wire = WireCapture()
        let query = query.recording(wire.record)
        let started = ContinuousClock.now
        do {
            repeat {
                let page = try await query.sessionPage(includingHeadless: false, after: after, cwd: repoPath)
                guard sessionsGeneration == generation, self.repoPath == repoPath,
                      repositoryReadingKey(repoPath) == key,
                      !Task.isCancelled else { return }
                records += page.entries
                let seen = Set(records.map(\.id))
                // Keep prior rows until enumeration finishes, and preserve records
                // added locally during this read. Native panes have their own lifetime.
                let retained = (sessions.value ?? []).filter {
                    !seen.contains($0.id) && (page.next != nil || !initialIDs.contains($0.id) || (workMachine != nil && $0.workspace?.machineId != nil && $0.workspace?.machineId != workMachine))
                }
                let next = Reading.available(records + retained)
                if sessions != next { sessions = next }
                after = page.next
            } while after != nil
            savedSessionRepos.remove(repositoryReadingKey(repoPath))
            openWarmConversations()
            LaunchJournal.home.refreshed("sessions", ms: started.elapsedMs, ok: true)
            endLaunchWhenCurrent()
            cache?.saveSessions(wire.texts, repo: repoPath)
        } catch {
            guard sessionsGeneration == generation, self.repoPath == repoPath,
                      repositoryReadingKey(repoPath) == key,
                  !Task.isCancelled else { return }
            LaunchJournal.home.refreshed("sessions", ms: started.elapsedMs, ok: false)
            let next = Reading.unavailable(lastGood: sessions.value, reason: error.localizedDescription)
            if sessions != next { sessions = next }
        }
    }

    func loadSessionHistory(task: RoadmapTask) async {
        await loadTaskReading(\.sessionHistory, task: task.id) { [query] in
            try await query.taskHistory(task: task.task.identifier)
        }
    }

    func loadTaskContext(task: RoadmapTask) async {
        await loadTaskReading(\.taskContext, task: task.id) { [query] in
            try await query.taskContext(task: task.task.identifier)
        }
    }

    /// A failure keeps the last good value, marked unavailable; an older
    /// response never replaces a newer one. Leaving the Task cancels its read,
    /// which is not evidence the read failed.
    private func loadTaskReading<Value: Sendable>(
        _ readings: ReferenceWritableKeyPath<WorkModel, TaskReadings<Value>>,
        task taskId: String,
        read: () async throws -> Value
    ) async {
        let generation = self[keyPath: readings].begin(taskId)
        let result: Result<Value, Error>
        do { result = .success(try await read()) } catch { result = .failure(error) }
        guard self[keyPath: readings].finish(taskId, generation: generation) else { return }
        if case .failure = result, Task.isCancelled { return }
        self[keyPath: readings].values[taskId] = reading(from: result, lastGood: self[keyPath: readings][taskId].value)
    }

    /// File definitions have no store revision. Returning from an editor
    /// rereads only catalogues this window has opened.
    func rereadDefinitions() async {
        if graphCatalogReadings[graphCatalogKey] != nil { await loadGraphCatalog(force: true) }
    }

    /// Read the Graph catalogue for the current repository the first time it
    /// is needed, again after a stored definition change, or when `force`d.
    /// The Workflow catalogue is the same read.
    func loadGraphCatalog(force: Bool = false) async {
        let key = graphCatalogKey
        if !force, graphCatalogReadings[key]?.value != nil,
           graphCatalogRevisions[key] == definitionRevision { return }
        let revision = definitionRevision
        let home = workDataDirectory
        let request = UUID()
        graphCatalogRequests[key] = request
        let previous = graphCatalogReadings[key]?.value
        let result: Result<[GraphCatalogEntry], Error>
        do { result = .success(try await query.graphCatalog(cwd: repoPath)) }
        catch { result = .failure(error) }
        guard home == workDataDirectory, graphCatalogRequests[key] == request else { return }
        graphCatalogReadings[key] = reading(from: result, lastGood: previous)
        graphCatalogRevisions[key] = revision
    }

    /// The repository file that defines graph `name`; a builtin is first copied
    /// into `.lf/graphs/` so the edit is committed with the code.
    func definitionFile(_ name: String) async throws -> URL {
        let path = try await query.customizeGraph(name, cwd: repoPath)
        await rereadDefinitions()
        return URL(fileURLWithPath: path)
    }

    /// Run the Task's Workflow through `lf task run`, then confirm its subscription
    /// update. `graph` takes up that graph; `from` starts at that step, and an
    /// interactive `from` only puts the Task there. Without either, Rust continues
    /// after the step the Task waits at, taking up its Wave's or repository's default first.
    /// The outcome settles only the Task and repository that started it; a
    /// refusal is kept on that Task's draft and changes nothing else.
    func startTaskFromInput(_ graph: String?, from step: String? = nil, arrival: String? = nil, task: RoadmapTask) {
        let owner = navigation.performanceOwner
        Perf.userAction(.startTask, scenario: "start_to_typing", id: task.id, repository: repoPath,
                        machine: machineKind, liveSessions: liveSessionCount, owner: owner) {
            Perf.acknowledged(.startTask, id: task.id, owner: owner)
            startTask(graph, from: step, arrival: arrival, task: task) {
                Perf.finish(.startTask, id: task.id, owner: owner, outcome: .failed)
            }
        }
    }

    /// An independent conversation with Task context in the Task's checkout,
    /// opened by `open`. A failure posts to the window that asked, with "Try again".
    func newTaskSession(_ taskID: String, open: @escaping @MainActor (String) async throws -> Void) {
        let owner = navigation
        guard owner.startingTaskSessions.insert(taskID).inserted else { return }
        let key = "new-session-\(taskID)"
        let identifier = task(id: taskID)?.task.task.identifier ?? taskID
        owner.notices.clear(key: key)
        Perf.userAction(.newConversation, scenario: "new_session_to_typing", id: taskID,
                        repository: repoPath, liveSessions: liveSessionCount, owner: owner.performanceOwner) {
            Perf.acknowledged(.newConversation, id: taskID, owner: owner.performanceOwner)
            Task { @MainActor in
                defer { owner.startingTaskSessions.remove(taskID) }
                do { try await open(taskID) }
                catch {
                    Perf.finish(.newConversation, id: taskID, owner: owner.performanceOwner, outcome: .failed)
                    owner.notices.post(Notice(
                        "\(identifier) New session failed: \(error.localizedDescription)", key: key,
                        action: Notice.Action("Try again") { [weak self] in self?.newTaskSession(taskID, open: open) }))
                }
            }
        }
    }

    /// A Warp window at the Task's checkout.
    func openWorktree(_ workspace: TaskWorktreeSnapshot) {
        var components = URLComponents()
        components.scheme = "warp"
        components.host = "action"
        components.path = "/new_window"
        components.queryItems = [URLQueryItem(name: "path", value: workspace.worktree)]
        guard let url = components.url, NSWorkspace.shared.open(url) else {
            navigation.notices.post(Notice("Warp could not open \(workspace.worktree)."))
            return
        }
    }

    func startTask(_ graph: String?, from: String? = nil, arrival: String? = nil, task: RoadmapTask, refused: @escaping @MainActor () -> Void = {}) {
        let issue = task.task.identifier
        change(task, .run(task: issue), .taskRun(directory: directory(task), issue: issue, graph: graph,
                                                 from: from, agent: nil, approve: false, atArrival: arrival, decision: nil, reason: nil), "started", refused: refused)
    }

    /// The graph a new Task in each scope would take up, keyed by repository and
    /// Wave. Rust resolves it; the New Task sheet only shows it.
    private(set) var graphDefaults: [String: Reading<WaveGraph>] = [:] {
        didSet { reported("graph-defaults", "Graph defaults", from: oldValue, to: graphDefaults) }
    }

    func graphDefaultKey(wave: WaveSnapshot?) -> String { "\(repoPath ?? ""):\(wave?.id ?? "")" }

    func loadGraphDefault(wave: WaveSnapshot?) async {
        let key = graphDefaultKey(wave: wave)
        let previous = graphDefaults[key]?.value
        let result: Result<WaveGraph, Error>
        do { result = .success(try await query.waveGraph(wave: wave?.name, cwd: repoPath)) }
        catch { result = .failure(error) }
        graphDefaults[key] = reading(from: result, lastGood: previous)
    }

    /// New Task: one `lf task create REQUEST --run` files it in `wave` (nil: the
    /// repository) with its conversation admitted. The click has closed the
    /// sheet; the words stand in until the answer's Session is installed, and
    /// nothing else is read or prepared for it. A failure before filing keeps the
    /// words and Try again; after the answer, the Task exists, so a failure
    /// opening it belongs to its workspace. A submitted request whose answer is
    /// lost hands uncertainty to recovery.
    func createTask(request: String, wave: WaveSnapshot?, graph: String?, requestID: String) async throws {
        let owner = navigation
        let starting = StartingTask(id: requestID, request: request, wave: wave, graph: graph)
        owner.startingTask = starting
        let presentation = owner.paletteGeneration
        let destination = destinationGeneration
        let created: TaskCreated
        do {
            created = try await query.createTask(request: request, wave: wave?.name, graph: graph, run: true, cwd: repoPath, requestID: requestID)
        } catch is SubmittedCreationError {
            Perf.finish(.startTask, id: requestID, owner: owner.performanceOwner, outcome: .unmeasured)
            // The saved submission owns recovery. Keeping a submit button here
            // would turn a lost answer into another creation identity.
            if owner.startingTask?.id == requestID { owner.startingTask = nil }
            return
        } catch {
            if owner.startingTask?.id == requestID { owner.startingTask?.error = error.localizedDescription }
            throw error
        }
        let receipt = created.receipt
        Perf.retarget(.startTask, from: requestID, to: receipt.sessionId ?? receipt.task.id,
                      owner: owner.performanceOwner)
        CreationRecovery.shared.awaitingPresentation(requestID, of: .task(receipt.task.id))
        if owner.startingTask?.id == requestID, owner.paletteGeneration == presentation,
           navigation === owner, destinationGeneration == destination {
            await openCreatedTask(created)
        }
        if owner.startingTask?.id == requestID { owner.startingTask = nil }
    }

    /// New Task, filed only: `lf task create REQUEST` puts it in `wave`'s backlog
    /// (nil: the repository's) and starts nothing. Its row is selected there,
    /// with the filter and search out of its way. Throws while nothing is filed;
    /// a request whose answer is lost belongs to recovery, as in `createTask`.
    func fileTask(request: String, wave: WaveSnapshot?, graph: String?) async throws {
        let requestID = UUID().uuidString
        let created: TaskCreated
        do {
            created = try await query.createTask(request: request, wave: wave?.name, graph: graph, run: false,
                                                 cwd: repoPath, requestID: requestID)
        } catch is SubmittedCreationError { return }
        let view: WorkNavigation.Board = wave.map { .wave($0.id) } ?? .repository
        var state = navigation.backlogs[view] ?? BacklogState()
        state.filter = .all
        state.query = ""
        state.selection = []
        state.select(created.receipt.task.id)
        state.notice = .did("Filed \(created.receipt.task.identifier)")
        navigation.backlogs[view] = state
        // Its backlog row is the Task's presentation; nothing opens.
        await CreationRecovery.shared.presented([requestID])
    }

    /// Install a created Task's conversation from the answer: its row selects the
    /// Task (retained evidence until planning lists it) and its Session opens as
    /// prepared. Nothing saved can exist
    /// for a new Task, so its layout starts empty instead of being read. An
    /// opening failure is its workspace's `conversationError`.
    private func openCreatedTask(_ created: TaskCreated) async {
        guard let row = created.row else {
            let task = created.receipt.task
            await openTaskLink(TaskLink(issue: task.identifier, repo: repoPath, conversation: true), expectedTaskID: task.id)
            return
        }
        let found = task(id: row.id) ?? (row.task.areaId.flatMap { taskIndex.waves[$0] }, row)
        guard let record = created.session, let registry = workspaceRegistry, let repository = workspaceRepository else {
            openTaskDestination(wave: found.wave, task: found.task)
            return
        }
        let key = workspaceKey(for: .task(id: found.task.id), repository: repository)
        let workspace = registry.workspace(for: key, title: found.task.task.title, location: record.workspace?.identity)
        workspace.measurementRepository = repoPath
        if let paneLayouts { workspace.startNewLayout(layouts: paneLayouts, query: query) }
        workspace.conversationError = nil
        let request = UUID()
        workspace.conversationRequest = request
        defer { if workspace.conversationRequest == request { workspace.conversationRequest = nil } }
        let records = [record] + (sessions.value ?? []).filter { $0.id != record.id }
        if let reason = sessions.failure { sessions = .unavailable(lastGood: records, reason: reason) }
        else { sessions = .available(records) }
        let link = TaskLink(issue: found.task.task.identifier, repo: found.task.task.repo, conversation: true)
        let opening = DesktopOpening(revision: UUID().uuidString, url: link.address, status: .opening, reason: nil)
        taskOpening = opening
        openTaskDestination(wave: found.wave, task: found.task, preservingOpening: true)
        navigation.content = .terminals
        let destination = LinkedSession(generation: destinationGeneration, record: record, task: found.task,
                                        prepared: true)
        do {
            try await installConversation(destination, repository: found.task.task.repo)
        } catch {
            if destinationGeneration == destination.generation, workspace.conversationRequest == request {
                workspace.conversationError = error.localizedDescription
            }
            if taskOpening?.revision == opening.revision { taskOpening = nil }
        }
    }

    /// Turn auto on and run the Task, as `lf task auto on` does. The switch
    /// turns in the click; a refusal turns it back and the Notice says why.
    func turnAutoOn(_ task: RoadmapTask) {
        let issue = task.task.identifier
        change(task, .auto(task: issue, on: true), .taskAutoOn(directory: directory(task), issue: issue), "put on auto")
    }

    func interruptStep(_ task: RoadmapTask) {
        let issue = task.task.identifier
        change(task, .interrupt(task: issue), .taskInterrupt(directory: directory(task), issue: issue), "interrupted")
    }

    func pauseTask(_ task: RoadmapTask) {
        pendingChanges.pause(issue: task.task.identifier, directory: directory(task), notices: navigation.notices,
                                show: Notice.Action("Show") { [weak self] in self?.select(.task(id: task.id)) }) { [weak self] in
            try? await self?.confirmWorkUpdate()
        }
    }

    func turnAutoOff(_ task: RoadmapTask) {
        let issue = task.task.identifier
        change(task, .auto(task: issue, on: false), .taskAutoOff(directory: directory(task), issue: issue), "taken off auto")
    }

    /// The Work the Machine control describes: the current started Task, else the
    /// selected Wave. Repository and Dashboard views, and unstarted Tasks, have none.
    var machineTarget: WorkMachineTarget? {
        if let task = breadcrumb?.task?.task {
            return task.runtime?.owner == nil ? nil : .task(issue: task.task.identifier)
        }
        if let work = selection, work.kind == .wave, navigation.dashboardID == nil { return .wave(id: work.id) }
        return nil
    }

    var localMachineId: String? { workspaceRegistry?.localMachineId }

    /// `local` when this window's Work runs on this Mac's Machine, `remote` when
    /// on another; unknown until both are read. Start's timings split by it.
    var machineKind: String? {
        guard let observed = observingMachineId, let local = localMachineId else { return nil }
        return observed == local ? "local" : "remote"
    }

    /// The Machine the target runs on, from planning. A Wave without its own
    /// default runs here; a started Task without one is unknown.
    func machine(of target: WorkMachineTarget) -> (id: String?, label: String?) {
        switch target {
        case .task:
            let machine = breadcrumb?.task?.task.runtime?.owner?.machine
            return (machine?.id, machine?.label)
        case .wave(let id):
            guard let machine = wave(id: id)?.wave.machine else { return (localMachineId, nil) }
            return (machine.id, machine.label)
        }
    }

    /// The Machines Work can run on, read when a Machine control appears.
    private(set) var machines: Reading<[Machine]> = .loading {
        didSet { reported("machines", "Machines", from: oldValue, to: machines) }
    }

    func loadMachines() async {
        let result: Result<[Machine], Error>
        do { result = .success(try await query.machines()) }
        // A newer load or a navigation cancels this one; that is not a failure to show.
        catch is CancellationError { return }
        catch { result = .failure(error) }
        machines = reading(from: result, lastGood: machines.value)
    }

    /// Hand off the Task or set the Wave's default, then confirm the Work update
    /// so planning and other windows read the same Machine.
    func useMachine(_ machine: String, for target: WorkMachineTarget) async throws {
        let home = workDataDirectory
        try await query.useMachine(machine, for: target, cwd: machineCwd(target))
        try await confirmWorkUpdate(after: home)
    }

    private func machineCwd(_ target: WorkMachineTarget) -> String? {
        if case .task = target, let task = breadcrumb?.task { return WaveOrigin.resolve(task.task.task.repo) }
        return repoPath
    }

    func assignTask(_ task: RoadmapTask, claimed: Bool) {
        let issue = task.task.identifier
        if claimed {
            change(task, .claim(task: issue, owner: viewer(for: task)),
                   .taskClaim(directory: directory(task), issue: issue), "claimed")
        } else {
            change(task, .unassign(task: issue), .taskUnassign(directory: directory(task), issue: issue), "unassigned")
        }
    }

    func moveTask(_ task: RoadmapTask, toWave wave: String?) {
        let issue = task.task.identifier
        change(task, .move(task: issue, wave: wave),
               .taskMove(directory: directory(task), issue: issue, wave: wave, machine: nil), "moved")
    }

    func completeTaskFromInput(_ task: RoadmapTask, children: TaskChildPolicy?) {
        let owner = navigation.performanceOwner
        Perf.userAction(.completeTask, scenario: "complete_to_row_gone", id: task.id,
                        repository: repoPath, liveSessions: liveSessionCount, owner: owner) {
            Perf.acknowledged(.completeTask, id: task.id, owner: owner)
            completeTask(task, children: children)
        }
    }

    /// Where rehoming moves the Task's open children: its nearest open ancestor,
    /// or nil for the top level, as Rust's `rehome_destination` reads it.
    func rehomeDestination(of task: RoadmapTask) -> RoadmapTask? {
        var seen: Set<String> = [task.task.id]
        var parent = task.task.parentId
        while let id = parent, seen.insert(id).inserted, let ancestor = self.task(id: id)?.task {
            if !ancestor.isCompleted { return ancestor }
            parent = ancestor.task.parentId
        }
        return nil
    }

    func hasOpenChildren(_ task: RoadmapTask) -> Bool {
        openChildCount(task) > 0
    }

    func openChildCount(_ task: RoadmapTask) -> Int {
        taskIndex.openChildren[task.task.id]?.count ?? 0
    }

    func openDescendantTree(of task: RoadmapTask) -> [(task: RoadmapTask, depth: Int)] {
        let children = taskIndex.openChildren
        var descendants: [(task: RoadmapTask, depth: Int)] = []
        var seen: Set<String> = [task.task.id]
        func visit(_ parentId: String, depth: Int) {
            for child in children[parentId] ?? [] where seen.insert(child.task.id).inserted {
                descendants.append((child, depth))
                visit(child.task.id, depth: depth + 1)
            }
        }
        visit(task.task.id, depth: 0)
        return descendants
    }

    /// Complete immediately when no open children exist; otherwise ask what happens to them.
    func beginComplete(_ task: RoadmapTask) {
        if !hasOpenChildren(task) {
            completeTaskFromInput(task, children: nil)
        } else {
            navigation.completing = task.id
        }
    }

    /// Put the Task at `rank` in its Project, from 0; Rust renumbers the rest and moves it in Linear.
    func rankTask(_ task: RoadmapTask, rank: Int) async throws {
        let home = workDataDirectory
        try await query.rankTask(issue: task.task.identifier, rank: rank, cwd: directory(task))
        try? await confirmWorkUpdate(after: home)
    }

    /// The row is gone and the next Task selected in the click, and the Notice
    /// says "LOO-4 completed · Undo"; a refusal brings the row back and says why.
    func completeTask(_ task: RoadmapTask, children: TaskChildPolicy?) {
        let owner = navigation.performanceOwner
        let issue = task.task.identifier
        moveSelection(past: task)
        navigation.notices.post(Notice("\(issue) completed", key: "complete-\(issue)",
                                       action: Notice.Action("Undo") { [weak self] in
                                           self?.reopenTask(task)
                                           self?.select(.task(id: task.id))
                                       }))
        change(task, .complete(task: issue),
               .taskComplete(directory: directory(task), issue: issue, children: children), "completed") {
            Perf.completionAccepted(id: task.id, owner: owner)
        }
    }

    func reopenTask(_ task: RoadmapTask) {
        let issue = task.task.identifier
        change(task, .reopen(task: issue), .taskReopen(directory: directory(task), issue: issue), "reopened")
    }

    /// Why no change to Work can be requested now; nil when one can.
    var changeRefusal: String? {
        if !pendingChanges.acceptsChanges { return PendingChanges.awayText }
        if showsSavedPlanning { return WorkCache.savedReason }
        return nil
    }

    /// Why no run of `task` can be started now; nil when one can.
    func runRefusal(_ task: RoadmapTask) -> String? {
        changeRefusal ?? pendingChanges.controlRequest(for: task.task.identifier) ?? task.runControl.unavailable
    }

    /// Abandon… asks first: the window confirms before `abandonTask`.
    func beginAbandon(_ task: RoadmapTask) {
        navigation.abandoning = task.id
    }

    /// The row leaves every list and the selection moves on in the click; PR,
    /// branch and checkout cleanup finish after. A refusal puts the row back.
    func abandonTask(_ task: RoadmapTask) {
        let issue = task.task.identifier
        moveSelection(past: task)
        change(task, .abandon(task: issue), .taskAbandon(directory: directory(task), issue: issue), "abandoned")
    }

    // MARK: Read failures

    /// Every reading a window shows arrives through here, for `NoticeCenter.read`'s
    /// rule; views show the last good value or nothing.
    private func reported<Value>(_ part: String, _ what: String, from previous: Reading<Value>?, to next: Reading<Value>?) {
        reported(part, what, from: previous?.failure, to: next?.failure)
    }

    /// A read a view makes itself, by its failure: another Machine's Task, a step's history.
    func reported(_ part: String, _ what: String, from previous: String?, to next: String?) {
        navigation.notices.read(part, what, from: previous, to: next, link: pendingChanges.link)
    }

    private func reported<Key, Value>(_ part: String, _ what: String, from previous: [Key: Reading<Value>],
                                      to next: [Key: Reading<Value>]) {
        for (key, reading) in next { reported(part, what, from: previous[key], to: reading) }
    }

    // MARK: Changes in the click

    /// This window's subscription named for the Machine's changes, which every window shares.
    private func readingKey(_ part: String) -> String { "\(ObjectIdentifier(self).hashValue)/\(part)" }

    /// Planning rows with this Machine's pending changes made. `wave` filters
    /// them to one Wave; a Task moved into it comes from the inventory.
    private func shown(_ tasks: [RoadmapTask], wave: String? = nil) -> [RoadmapTask] {
        guard !pendingChanges.changes.isEmpty else { return tasks }
        return pendingChanges.apply(to: tasks, readAt: roadmap.readAt, wave: wave,
                                    inventory: wave == nil ? [] : taskIndex.tasks)
    }

    private func shown(_ tasks: WorkEvidence<RoadmapTask>, wave: String? = nil) -> WorkEvidence<RoadmapTask> {
        guard case .available(let items, let truncated) = tasks else { return tasks }
        return .available(items: shown(items, wave: wave), truncated: truncated)
    }

    private func directory(_ task: RoadmapTask) -> String { WaveOrigin.resolve(task.task.repo) }

    /// Who a Claim makes owner, as a reading of the Task's repository says.
    private func viewer(for task: RoadmapTask) -> TaskOwner? {
        let repo = repoIdentity(task.task.repo)
        return taskListReadings.values.lazy.compactMap(\.reading.value)
            .first { repoIdentity($0.repositoryPath) == repo }?.viewer
    }

    /// Complete and Abandon select the next row below, else the one above, else nothing.
    private func moveSelection(past task: RoadmapTask) {
        guard isSelected(.task(id: task.id)) else { return }
        let rows = sidebarTaskIDs
        let index = rows.firstIndex(of: task.id) ?? rows.count
        let next = rows.dropFirst(index + 1).first ?? rows.prefix(index).last
        select(next.map { .task(id: $0) })
    }

    /// Show `command` on every list now; the Machine's answer or refusal arrives through the Notice.
    private func change(_ task: RoadmapTask, _ command: PendingCommand, _ write: ServedWrite, _ verb: String,
                        refused: @escaping @MainActor () -> Void = {}, accepted: (() -> Void)? = nil) {
        let show = Notice.Action("Show") { [weak self] in self?.select(.task(id: task.id)) }
        pendingChanges.make(command, subject: task.task.identifier, verb: verb, write: write,
                            notices: navigation.notices, show: show, answered: { [weak self] in
            accepted?()
            try? await self?.confirmWorkUpdate()
        }, refused: refused)
    }

    func beginSessionRename(_ record: SessionRecord) {
        guard navigation.renaming?.sessionId != record.id else { return }
        navigation.renaming = SessionRenameDraft(sessionId: record.id, text: record.title)
    }

    /// Submit the current rename: the new title shows in the click; a refusal
    /// puts the old one back and the Notice says why.
    func commitSessionRename() {
        guard let repo = repoPath, let draft = navigation.renaming else { return }
        navigation.renaming = nil
        let shown = sessions.value?.first { $0.id == draft.sessionId }?.title ?? draft.sessionId
        pendingChanges.make(.renameSession(session: draft.sessionId, title: draft.text), subject: shown, verb: "renamed",
                            write: .sessionRename(directory: repo, id: draft.sessionId, name: draft.text),
                            notices: navigation.notices, show: nil) { [weak self] in
            // A read started before the rename must not restore the old name.
            self?.supersedeSessions()
            await self?.refreshSessions()
        }
    }

    func cancelSessionRename() {
        navigation.renaming = nil
    }

    func beginSessionBinding(_ record: SessionRecord) {
        guard navigation.binding == nil else { return }
        navigation.binding = SessionBindingDraft(
            sessionId: record.id, title: record.title,
            assignedTaskId: record.work?.kind == .task ? record.work?.id : nil,
            taskTitle: record.title)
    }

    func previewSessionBinding() async {
        guard repoPath != nil, let draft = navigation.binding, !draft.submitting else { return }
        let owner = navigation
        owner.binding?.submitting = true
        owner.binding?.error = nil
        do {
            let preview = try await query.previewSessionBinding(
                id: draft.sessionId, task: draft.selector.trimmingCharacters(in: .whitespacesAndNewlines))
            guard owner.binding?.id == draft.id else { return }
            owner.binding?.preview = preview
            owner.binding?.submitting = false
        } catch {
            guard owner.binding?.id == draft.id else { return }
            owner.binding?.submitting = false
            owner.binding?.error = error.localizedDescription
        }
    }

    func commitSessionBinding() async {
        guard let repo = repoPath, let draft = navigation.binding, !draft.submitting,
              let taskId = draft.assignedTaskId ?? draft.preview?.taskId else { return }
        let owner = navigation
        let key = repositoryReadingKey(repo)
        owner.binding?.submitting = true
        owner.binding?.error = nil
        do {
            let record = try await query.bindSession(id: draft.sessionId, taskId: taskId, cwd: repo)
            supersedeSessions()
            replaceSession(record, key: key)
            // Refresh the Task's other conversations after their primary changes.
            await refreshSessions()
            if owner.selectedSessionId == record.id { owner.selection = record.work }
            if owner.binding?.id == draft.id { owner.binding = nil }
        } catch {
            guard owner.binding?.id == draft.id else { return }
            owner.binding?.submitting = false
            owner.binding?.error = error.localizedDescription
        }
    }

    func createTaskFromSession() async {
        guard let repo = repoPath, let draft = navigation.binding, !draft.submitting else { return }
        let owner = navigation
        owner.binding?.submitting = true
        owner.binding?.error = nil
        do {
            let requestID = UUID().uuidString
            let task = try await query.createTaskFromSession(
                id: draft.sessionId, title: draft.taskTitle, cwd: repo, requestID: requestID)
            CreationRecovery.shared.awaitingPresentation(requestID, of: .task(task.id))
            // Keep the selected Session, its retained terminal and composer.
            // Promotion changes its Work address, never its input attachment.
            supersedeSessions()
            await refreshSessions()
            if owner.selectedSessionId == draft.sessionId { owner.selection = .task(id: task.id) }
            if owner.binding?.id == draft.id { owner.binding = nil }
        } catch is SubmittedCreationError {
            // The saved submission now owns recovery; another form submission
            // would create a different request for the same conversation.
            if owner.binding?.id == draft.id { owner.binding = nil }
        } catch {
            guard owner.binding?.id == draft.id else { return }
            owner.binding?.submitting = false
            owner.binding?.error = error.localizedDescription
        }
    }

    func cancelSessionBinding() {
        guard navigation.binding?.submitting == false else { return }
        navigation.binding = nil
    }

    private func replaceSession(_ record: SessionRecord, key: RepositoryReadingKey) {
        let replace = { (records: [SessionRecord]) in
            records.map { $0.id == record.id ? record : $0 }
        }
        guard let reading = sessionReadings[key], reading.value != nil else { return }
        sessionReadings[key] = reading.map(replace)
    }


    func wave(id: String) -> WaveRoadmap? {
        roadmap.value?.waves.first { $0.wave.id == id }
    }

    func rosterWave(id: String) -> WaveViewModel? {
        visibleWaves.first { $0.id == id }
    }

    func waveForProject(projectId: String) -> WaveRoadmap? {
        roadmap.value?.waves.first { $0.project.present?.matches(reference: projectId) == true }
    }

    /// Current repository inventory only; retained navigation evidence is display-only.
    var visibleTasks: [RoadmapTask] { shown(taskIndex.tasks) }

    /// The repository's Tasks with lookups by ID and identifier. Every
    /// sidebar row looks Tasks up on each update; a filtered scan per lookup made
    /// returning to a long list take over a second.
    private struct TaskIndex {
        let key: (revision: Int, repoPath: String?)
        let tasks: [RoadmapTask]
        let positions: [String: Int]
        let openChildren: [String: [RoadmapTask]]
        let waves: [String: WaveRoadmap]
    }
    @ObservationIgnored private var taskIndexCache: TaskIndex?

    private var taskIndex: TaskIndex {
        let tasks = roadmap.value?.tasks.items ?? []
        let key = (revision: WaveOrigin.revision, repoPath: repoPath)
        if let cached = taskIndexCache, cached.key == key { return cached }
        let visible = repoPath.map { path in
            let repository = repoIdentity(path)
            return tasks.filter { repoIdentity($0.task.repo) == repository }
        } ?? tasks
        // The first Task matching any of its keys wins, as a scan in order would.
        var positions: [String: Int] = [:]
        var openChildren: [String: [RoadmapTask]] = [:]
        for (index, task) in visible.enumerated() {
            if let parent = task.task.parentId, !task.isCompleted {
                openChildren[parent, default: []].append(task)
            }
            for name in [task.id, task.task.identifier] where positions[name] == nil {
                positions[name] = index
            }
        }
        let waves = Dictionary(visibleRoadmaps.map { ($0.wave.id, $0) }, uniquingKeysWith: { first, _ in first })
        let index = TaskIndex(key: key, tasks: visible, positions: positions, openChildren: openChildren, waves: waves)
        taskIndexCache = index
        return index
    }

    private func currentTask(id: String) -> (wave: WaveRoadmap?, task: RoadmapTask)? {
        let index = taskIndex
        guard let position = index.positions[id] else { return nil }
        let task = index.tasks[position]
        return (task.task.areaId.flatMap { index.waves[$0] }, task)
    }

    func task(id: String) -> (wave: WaveRoadmap?, task: RoadmapTask)? {
        guard let evidence = taskRecords(id: id).first else { return nil }
        return (evidence.wave, evidence.task)
    }

    private typealias TaskRecord = (wave: WaveRoadmap?, task: RoadmapTask, context: String?)

    /// The plan lists only this Machine's store, which never sees a Graph that
    /// ran elsewhere; for a Task another Machine runs, its routed reading says
    /// whether it has started.
    private func ownerStanding(_ task: RoadmapTask) -> RoadmapTask {
        guard let owner = task.ownerMachineId, let local = localMachineId,
              owner != StructuredIdentity.prefixed(local, "home_"),
              let reading = subscribedTaskRow.value,
              reading.task.identifier == task.task.identifier else { return task }
        return task.standing(as: reading)
    }

    /// Every record naming the Task, in authority order (roadmap, subscription, retained selection),
    /// each with its own reading's freshness.
    private func taskRecords(id: String) -> [TaskRecord] {
        var records: [TaskRecord] = []
        if let current = currentTask(id: id) {
            let context: String? = roadmap.failure != nil ? "Last known" : showsSavedPlanning ? "Updating…" : nil
            records.append((current.wave, ownerStanding(current.task), context))
        }
        if let row = subscribedTaskRow.value, row.id == id || row.runtime?.workId == id,
           repoPath.map({ repoIdentity(row.task.repo) == repoIdentity($0) }) ?? true {
            records.append((row.task.areaId.flatMap { taskIndex.waves[$0] }, row,
                            subscribedTaskRow.failure != nil ? "Last known" : nil))
        }
        if let retained = navigation.selectedTaskEvidence, retained.task.id == id || retained.task.runtime?.workId == id {
            records.append((retained.wave, retained.task, "Updating…"))
        }
        return records
    }

    func waveId(for work: WorkReference) -> String? {
        switch work.kind {
        case .repository:
            nil
        case .wave:
            work.id
        case .project:
            waveForProject(projectId: work.id)?.wave.id
        case .task:
            task(id: work.id)?.task.task.areaId
        }
    }

    func clearSelectionIfOutsideScope() {
        guard navigation.dashboardID == nil, let selection else { return }
        if selection.kind == .task, taskIDs(in: taskList?.taskTiles ?? []).contains(selection.id) { return }
        if selectionPlans.value?.contains(where: { plan in
            plan.contents.contains { $0.work.reference == selection }
        }) == true { return }
        if let repository = workspaceRepository,
           workspaceRegistry?.retained(workspaceKey(for: selection, repository: repository)) != nil { return }
        if selection.kind == .task, navigation.selectedTaskEvidence?.task.id == selection.id { return }
        // The repository's Session reading retains Work even when current
        // planning no longer contains it. Keep that conversation's selection.
        if let records = sessions.value {
            if records.contains(where: { $0.work == selection }) { return }
            if let selected = navigation.selectedSessionId,
               let session = records.first(where: { $0.id == selected }),
               session.work?.kind == .task,
               navigation.selectedTaskEvidence?.task.runtime?.workId == session.work?.id {
                return
            }
        }
        let visibleIds = Set(visibleWaves.map(\.id) + visibleRoadmaps.map { $0.wave.id })
        guard let waveId = waveId(for: selection), visibleIds.contains(waveId) else {
            setSelection(nil)
            return
        }

        switch selection.kind {
        case .repository, .wave:
            break
        case .project:
            setSelection(.wave(id: waveId))
        case .task:
            if task(id: selection.id) == nil {
                setSelection(.wave(id: waveId))
            }
        }
    }

    func applyFixture(
        roadmap: Reading<RoadmapSnapshot>,
        waves: Reading<[Wave]>,
        workActivity: Reading<WorkActivitySnapshot>,
        repos: [PortfolioRepo],
        fixed: Bool = false
    ) {
        self.roadmap = roadmap
        if fixed { self.sessions = .available([]) }
        self.waves = waves
        self.workActivity = workActivity
        self.repos = repos
        usesFixedFixture = fixed
        clearSelectionIfOutsideScope()
    }

    private func filterByRepo<Value>(
        _ values: [Value],
        repo: (Value) -> String
    ) -> [Value] {
        guard let repoPath else { return values }
        let target = repoIdentity(repoPath)
        return values.filter { repoIdentity(repo($0)) == target }
    }

    /// Every repository filter asks this once per Wave on each render, and one
    /// answer standardizes three file URLs. Answers hold until another origin
    /// is recorded.
    @ObservationIgnored private var repoIdentities: (revision: Int, byPath: [String: String]) = (0, [:])

    func repoIdentity(_ path: String) -> String {
        let revision = WaveOrigin.revision
        if repoIdentities.revision != revision { repoIdentities = (revision, [:]) }
        if let known = repoIdentities.byPath[path] { return known }
        let identity = WaveOrigin.cached(path.normalizedFilePath).normalizedFilePath
        repoIdentities.byPath[path] = identity
        return identity
    }

    /// Resolve the origins of paths not seen before. Readings arrive often and
    /// name the same repositories, so a reading with nothing new stays on the
    /// main actor instead of waiting for a background thread and back.
    private static func resolveRepoOrigins(_ paths: [String]) async {
        let unknown = Set(paths.map(\.normalizedFilePath)).filter { !WaveOrigin.isKnown($0) }
        guard !unknown.isEmpty else { return }
        await Task.detached {
            for path in unknown {
                _ = WaveOrigin.resolve(path)
            }
        }.value
    }

    private func activityScope(for selection: WorkReference?) -> WorkActivityScope? {
        guard let selection else {
            return WorkActivityScope(wave: nil, project: nil, task: nil)
        }
        switch selection.kind {
        case .repository:
            return WorkActivityScope(wave: nil, project: nil, task: nil)
        case .wave:
            let name: String
            if let wave = wave(id: selection.id)?.wave {
                name = wave.name
            } else if let wave = rosterWave(id: selection.id) {
                name = wave.api.name
            } else {
                return nil
            }
            return WorkActivityScope(
                wave: name,
                project: nil,
                task: nil
            )
        case .project:
            return nil
        case .task:
            guard let selected = task(id: selection.id) else { return nil }
            return WorkActivityScope(
                wave: selected.wave?.wave.name,
                project: nil,
                task: selected.task.task.identifier
            )
        }
    }

    private func setSelection(_ selection: WorkReference?) {
        viewOpening = nil
        selectionOpening = nil
        defer { holdSelectedStatusGroup() }
        guard navigation.destination != .work(selection) else { return }
        workActivityGeneration &+= 1
        navigation.selectedTaskEvidence = selection.flatMap { $0.kind == .task ? task(id: $0.id) : nil }
        navigation.selection = selection
        cache?.saveSelection(selection, repo: repoPath ?? "")
        if !usesFixedFixture { workActivity = .loading }
    }

    private func selectRequestedWaveIfNeeded() {
        guard selection == nil, let requested = AppTestMode.selectBranch else { return }
        guard let wave = visibleRoadmaps.first(where: { $0.wave.name == requested }) else { return }
        select(.wave(id: wave.wave.id))
    }

    /// The snapshot with the wire text it was decoded from.
    private func readRoadmap() async -> Result<(RoadmapSnapshot, String?), Error> {
        let wire = WireCapture()
        do {
            let snapshot = try await query.recording(wire.record).roadmap()
            return .success((snapshot, wire.texts.last))
        } catch {
            return .failure(error)
        }
    }

    /// Stream and one-shot reads share the decision to replace visible planning
    /// and its cache. A failed replacement leaves both intact.
    @discardableResult
    private func publishRoadmap(_ result: Result<(RoadmapSnapshot, String?), Error>, lastGood: RoadmapSnapshot?) -> Bool {
        if case .success(let (snapshot, _)) = result, let reason = planningFailure(snapshot, replacing: lastGood) {
            roadmap = .unavailable(lastGood: lastGood ?? snapshot, reason: reason)
            return false
        }
        let next = reading(from: result.map(\.0), lastGood: lastGood)
        if roadmap != next { roadmap = next }
        guard case .success(let (_, text)) = result else { return false }
        showsSavedPlanning = false
        if let text { cache?.saveRoadmap(text) }
        openWarmConversations()
        return true
    }

    /// Do not replace previously readable planning with a failed partial frame.
    /// An already unavailable Wave must not prevent other Waves from refreshing.
    private func planningFailure(_ snapshot: RoadmapSnapshot, replacing previous: RoadmapSnapshot?) -> String? {
        if let reason = snapshot.tasks.unavailableReason { return reason }
        if case .available(_, true) = snapshot.tasks { return "Task reading is incomplete" }
        for wave in snapshot.waves {
            guard let old = previous?.waves.first(where: { $0.wave.id == wave.wave.id }) else { continue }
            if case .available = old.project, let reason = wave.project.unavailableReason {
                return "\(wave.wave.displayName): \(reason)"
            }
            if case .available = old.tasks {
                if let reason = wave.tasks.unavailableReason { return "\(wave.wave.displayName): \(reason)" }
                if case .available(_, true) = wave.tasks { return "\(wave.wave.displayName): Task reading is incomplete" }
            }
        }
        return nil
    }

    private func readWaves() async -> Result<[Wave], Error> {
        let wire = WireCapture()
        do {
            let waves = try await query.recording(wire.record).allWaves()
            await Self.resolveRepoOrigins(waves.map(\.repo))
            if let text = wire.texts.last { cache?.saveWaves(text) }
            return .success(waves)
        } catch {
            return .failure(error)
        }
    }

    private func readWorkActivity(
        scope: WorkActivityScope
    ) async -> Result<WorkActivitySnapshot, Error> {
        do {
            return .success(try await query.workActivity(
                wave: scope.wave,
                project: scope.project,
                task: scope.task
            ))
        } catch {
            return .failure(error)
        }
    }

    private func reading<Value>(
        from result: Result<Value, Error>,
        lastGood: Value?
    ) -> Reading<Value> {
        switch result {
        case .success(let value):
            .available(value)
        case .failure(let error):
            .unavailable(lastGood: lastGood, reason: error.localizedDescription)
        }
    }
}

extension WorkModel {
    var dashboards: [WorkViewPlan] { selectionPlans.value?.filter { $0.dashboardID != nil } ?? [] }
    func dashboard(_ id: String) -> WorkViewPlan? { selectionPlans.value?.first { $0.dashboardID == id } }

    private func selectDestination(_ destination: WorkNavigation.Destination, recordingHistory: Bool = false) {
        switch destination {
        case .work(let work): select(work, preservingOpening: false, recordingHistory: recordingHistory)
        case .entered(let board, let work):
            // Re-selecting the zoomed member (⌘N on the open row) is not a new visit.
            select(work, preservingOpening: false, recordingHistory: recordingHistory && navigation.destination != destination)
            navigation.destination = .entered(from: board, work: work)
        case .dashboard, .view, .workingTasks:
            if recordingHistory, navigation.destination != destination {
                navigation.backStack.append(navigation.destination)
                navigation.forwardStack = []
            }
            dismissTaskLink()
            viewOpening = nil
            selectionOpening = nil
            navigation.destination = destination
            navigation.palette = nil
            navigation.selectedSessionId = nil
            if let plan = selectedViewPlan { presentView(plan) }
        }
    }

    /// Dashboards are repository-level; their sidebar's back control returns to the repository.
    func selectDashboard(_ id: String) {
        navigation.sidebarWaveID = nil
        selectDestination(.dashboard(id), recordingHistory: true)
    }

    func selectWorkingTasksDashboard() {
        navigation.sidebarWaveID = nil
        selectDestination(.workingTasks, recordingHistory: true)
    }

    /// Entering from a Wave view turns its strip to the entered Task's page.
    func enter(_ work: WorkReference, from board: WorkNavigation.Board) {
        showWaveTile(work, in: board)
        selectDestination(.entered(from: board, work: work), recordingHistory: true)
    }

    /// Turn a Wave view's footer to the page holding `work`; positions count the whole list.
    private func showWaveTile(_ work: WorkReference, in view: WorkNavigation.Board) {
        guard let plan = boardPlan(view),
              let index = taskIDs(in: plan.taskTiles).firstIndex(of: resolvedTaskID(work.id)) else { return }
        navigation.boardPages[view] = index / max(1, plan.slots.count)
    }

    /// Arriving tiles open; departing ones return to the warm bound.
    func turnPage(_ board: WorkNavigation.Board?, to page: Int) {
        navigation.boardPages[board] = page
        if let plan = selectedViewPlan { presentView(plan) } else { presentWaveTiles() }
    }

    private func pageIndex(_ board: WorkNavigation.Board?, of pages: [[WorkMemberRef]]) -> Int {
        min(navigation.boardPages[board] ?? 0, pages.count - 1)
    }

    /// A board's Task tiles: a Dashboard's visible ones in arrangement order, a Wave's
    /// in the shared order; the repository page's are its Working Tasks.
    func boardTiles(_ board: WorkNavigation.Board) -> [WorkMemberRef] {
        boardPlan(board)?.taskTiles ?? []
    }

    func boardPlan(_ board: WorkNavigation.Board) -> WorkViewPlan? {
        switch board {
        case .saved(let id): dashboard(id)
        case .workingTasks, .repository: builtInPlan(.repository)
        case .wave(let id): builtInPlan(.wave(id))
        }
    }

    /// The Wave view stays selected; its Tasks open after it, in tile order, so a
    /// script addresses them as it does a Dashboard's.
    private func presentWaveTiles() {
        guard let view = navigation.waveView, let key = workspaceRegistry?.selectedWork, key.kind != .task,
              let plan = boardPlan(view) else { return }
        presentBoard(plan, plan.taskTiles, on: view, after: [key])
    }

    private func presentView(_ plan: WorkViewPlan) {
        // Working Tasks renders the repository plan's Tasks; its Waves stay in the sidebar.
        let members = if case .workingTasks = navigation.destination { plan.taskTiles } else { plan.projection.visible }
        presentBoard(plan, members, on: navigation.trailBoard)
    }

    /// Every tile gets a workspace for `lf desktop` addressing; only the current page counts as shown.
    private func presentBoard(_ plan: WorkViewPlan, _ members: [WorkMemberRef], on board: WorkNavigation.Board?,
                              after lead: [WorkWorkspaceKey] = []) {
        guard let registry = workspaceRegistry else { return }
        let tiles = members.map(\.work)
        for content in plan.contents where tiles.contains(content.work) {
            let entry = registry.workspace(for: content.work, title: content.title,
                location: content.location.map { WorkspaceIdentity(machineId: $0.machineID, worktree: $0.cwd) })
            startPersistence(entry)
            if !entry.isLoadingSavedLayout, let primary = content.primarySession, entry.multiplexer.sessionPane?.sessionId == nil {
                entry.multiplexer.load(sessionId: primary, location: entry.location, focus: false)
            }
        }
        let pages = plan.slots.pages(members)
        registry.present(open: lead + tiles, shown: lead + pages[pageIndex(board, of: pages)].map(\.work))
        openWarmConversations()
    }

    /// Whether the Dashboard saved; a failure raises the Notice.
    @discardableResult
    func saveDashboard(id: String, expression: String, name: String, pinned: Bool, revision: Int64?) async -> Bool {
        guard !dashboardSaving, let repoPath else { return false }
        dashboardSaving = true
        defer { dashboardSaving = false }
        do {
            var saved = try await query.editDashboardQuery(id: id, expression: expression, revision: revision, repoPath: repoPath)
            if saved.name != name {
                saved = try await query.renameDashboard(id: id, name: name, revision: saved.revision, repoPath: repoPath)
            }
            if saved.pinned != pinned {
                _ = try await query.pinDashboard(id: id, pinned: pinned, revision: saved.revision, repoPath: repoPath)
            }
            try await refreshDashboard(id, repoPath: repoPath)
            if self.repoPath == repoPath { selectDashboard(id) }
            return true
        } catch {
            navigation.notices.post(Notice(error.localizedDescription))
            // A preceding metadata write may have succeeded; read effects, never replay writes.
            try? await refreshDashboard(id, repoPath: repoPath)
            return false
        }
    }

    /// Hide or show a tile, as `lf desktop hide`/`show` do; its place is kept.
    func setDashboardTile(_ id: String, member: WorkWorkspaceKey, hidden: Bool) async {
        guard !dashboardSaving, let repoPath else { return }
        dashboardSaving = true
        defer { dashboardSaving = false }
        do {
            _ = try await query.setDashboardTile(id: id, member: member, hidden: hidden, repoPath: repoPath)
            try await refreshDashboard(id, repoPath: repoPath)
        } catch { navigation.notices.post(Notice(error.localizedDescription)) }
    }

    /// A tile drop: the dragged Work takes the target's place in the Dashboard's order.
    func reorderDashboard(_ id: String, member: WorkWorkspaceKey, to target: WorkWorkspaceKey) async {
        guard member != target, !dashboardSaving, let repoPath else { return }
        dashboardSaving = true
        defer { dashboardSaving = false }
        do {
            _ = try await query.reorderDashboard(id: id, member: member, to: target, repoPath: repoPath)
            try await refreshDashboard(id, repoPath: repoPath)
        } catch { navigation.notices.post(Notice(error.localizedDescription)) }
    }

    func setDashboardSlots(_ id: String, slots: DashboardSlotLayout?, revision: Int64) async {
        guard !dashboardSaving, let repoPath else { return }
        dashboardSaving = true
        defer { dashboardSaving = false }
        do {
            _ = try await query.saveDashboardSlots(id: id, slots: slots, revision: revision, repoPath: repoPath)
            try await refreshDashboard(id, repoPath: repoPath)
        } catch { navigation.notices.post(Notice(error.localizedDescription)) }
    }

    /// Both drop surfaces place the Task on the side chosen in the displayed order.
    @discardableResult
    func reorderWorkingTask(_ member: WorkWorkspaceKey, to target: String, side: DropSide?) -> Task<Void, Never> {
        guard member.id != target, let repoPath else { return Task {} }
        let scope = repositoryReadingKey(repoPath)
        let write = ServedWrite.desktopDashboardMove(directory: repoPath, board: "working-tasks", member: member.selector,
                                                     destination: "task:" + target, side: side)
        let task = pendingChanges.make(.reorder(machine: observingMachineId, member: member, target: target, side: side),
                                       subject: taskPresentation(id: member.id).identifier ?? member.id, verb: "reordered", write: write,
                                       notices: navigation.notices, show: nil) { [self] in
            try await refreshWorkingOrder(in: scope)
        }
        presentSelectionPlans()
        return task
    }

    private func refreshWorkingOrder(in scope: RepositoryReadingKey) async throws {
        guard repoPath.map(repositoryReadingKey) == scope else { return }
        presentSelectionPlans()
        if query.streamsWork {
            try await confirmWorkUpdate()
        } else {
            async let grid: Void = refreshPlan(nil, in: scope)
            if taskListReading.value != nil { await refreshTaskList() }
            try await grid
        }
    }

    private func refreshDashboard(_ id: String, repoPath: String) async throws {
        try await refreshPlan("query:" + id, in: repositoryReadingKey(repoPath))
    }

    /// Re-read one plan after a write; nil reads the repository's built-in plan.
    private func refreshPlan(_ expression: String?, in scope: RepositoryReadingKey) async throws {
        let plan = try await query.viewPlan(expression: expression, repoPath: scope.repository)
        guard self.repoPath.map(repositoryReadingKey) == scope else { return }
        replacePlan(plan)
    }

    /// A Dashboard plan replaces its Dashboard's; a built-in plan replaces its expression's.
    private func replacePlan(_ plan: WorkViewPlan) {
        var plans = selectionPlans.value ?? []
        plans.removeAll { other in
            other.dashboardID == plan.dashboardID
                && (plan.dashboardID != nil || other.selection.expression == plan.selection.expression)
        }
        plans.append(plan)
        // Replacing one Dashboard leaves the repository members at their original read revision.
        applySelectionPlans(plans, reason: "", readAt: plan.dashboardID == nil ? nil : selectionPlans.readAt)
    }
}


extension WorkModel {
    var selectedViewPlan: WorkViewPlan? {
        switch navigation.destination {
        case .work, .entered: nil
        case .dashboard(let id): dashboard(id)
        case .view(let plan): plan
        case .workingTasks: builtInPlan(.repository)
        }
    }

    private func refreshSelectedView() async {
        guard case .view(let previous) = navigation.destination, let repoPath else { return }
        do {
            let plan = try await query.viewPlan(expression: previous.selection.queryText, repoPath: repoPath)
            guard self.repoPath == repoPath, navigation.destination == .view(previous) else { return }
            navigation.destination = .view(plan)
            presentView(plan)
        } catch {
            guard self.repoPath == repoPath, navigation.destination == .view(previous) else { return }
            navigation.notices.post(Notice(error.localizedDescription))
        }
    }

    func openView(expression: String, url: URL? = nil) async {
        guard let repoPath else { return }
        let request = UUID()
        viewOpening = request
        let link = url?.absoluteString ?? "loopflow://open"
        selectionOpening = DesktopOpening(revision: UUID().uuidString, url: link, status: .opening, reason: nil)
        do {
            let plan = try await query.viewPlan(expression: expression, repoPath: repoPath)
            guard viewOpening == request, self.repoPath == repoPath else { return }
            if plan.dashboardID != nil { replacePlan(plan) }
            selectDestination(plan.dashboardID.map { .dashboard($0) } ?? .view(plan), recordingHistory: true)
            selectionOpening = DesktopOpening(revision: UUID().uuidString, url: link, status: .usable, reason: nil)
        } catch {
            guard viewOpening == request else { return }
            viewOpening = nil
            navigation.notices.post(Notice(error.localizedDescription))
            selectionOpening = DesktopOpening(revision: UUID().uuidString, url: link, status: .failed, reason: error.localizedDescription)
        }
    }
}

/// Drag payload for moving a Task in the shared Working Tasks order.
enum TaskOrderDrag {
    static func side<Member: Equatable>(moving source: Member, onto target: Member, in order: [Member]) -> DropSide? {
        guard let from = order.firstIndex(of: source), let to = order.firstIndex(of: target) else { return nil }
        return from < to ? .after : .before
    }

    static func token(_ workID: String) -> String { "task-order:" + workID }
    static func taskID(_ token: String) -> String? {
        token.hasPrefix("task-order:") ? String(token.dropFirst("task-order:".count)) : nil
    }
}

extension WorkModel {
    /// The Wave a Task is filed in, else the repository.
    func scopeName(_ wave: WaveSnapshot?) -> String { wave?.displayName ?? repositoryName }

    /// Whose choice a workflow is, from the layer Rust says chose it: "your
    /// default", "loopflow's default" for the scope it follows, "the default"
    /// for the builtin, and "for this Task only" when the Task has its own.
    func workflowChoice(source: String?, wave: WaveSnapshot?) -> String {
        switch source {
        case nil: "for this Task only"
        case "personal": "your default"
        case "repository": "\(scopeName(wave))'s default"
        default: "the default"
        }
    }

    /// The named workflow as the catalog outlines it; nil until the catalog is
    /// read, or for a Graph that does not load.
    func workflowOutline(_ name: String?) -> WorkflowOutline? {
        name.flatMap { name in graphCatalog.value?.first { $0.name == name }?.workflow }
    }

    /// The workflow a Task's first run takes up and whose choice it is:
    /// "feature, loopflow's default".
    func workflowSelection(_ task: RoadmapTask) -> String? {
        task.graphName.map { "\($0), \(workflowChoice(source: task.graphSource, wave: self.task(id: task.id)?.wave?.wave))" }
    }
}
