import LoopflowDesign
import Loopflow
import Observation
import SwiftUI
import LoopflowMobile

/// The Machine's Tasks under one filter, kept current while the list is on screen.
@MainActor
@Observable
final class TaskFeed {
    /// The last reading; while reads fail it keeps what the list showed and the Notice says why.
    private(set) var tasks: Reading<MobileWorkTree> = .loading {
        didSet {
            notices.read("tasks", "Work", from: oldValue.failure, to: tasks.failure, link: pendingChanges.link,
                         action: Notice.Action("Try again") { [weak self] in Task { await self?.start() } })
        }
    }
    private(set) var receivedAt: Date?
    /// This Machine's changes shown before the reading that shows them.
    let pendingChanges: PendingChanges
    /// The app's one Notice.
    let notices = NoticeCenter()
    let sessionChats: SessionChats
    private(set) var reviewQueues = ReviewQueues()
    let ready: MobileReadyFeed
    private var readingLink: Int?

    /// A reconnect alone doesn't refresh the fleet. Wait for a reading on this link.
    var machines: [String: MachineReport] {
        guard let reports = tree?.machines else { return [:] }
        guard !failed, pendingChanges.link == .connected,
              readingLink == pendingChanges.linkGeneration else { return reports.mapValues(\.cached) }
        return reports
    }

    var liveMachines: Set<String> {
        Set(machines.compactMap { $0.value.stateReach.isLive ? $0.key : nil })
    }

    @ObservationIgnored private(set) lazy var submissions = MobileSubmissions(client: client, notices: notices) { [weak self] in
        Task { @MainActor [weak self] in try? await self?.observation?.refresh() }
    }
    var search = ""
    var term: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }
    var browsingTree: Bool { filter == .all && term.isEmpty }

    var filter = WorkStatusFilter.all {
        didSet {
            guard filter != oldValue else { return }
            requested?.finish(.superseded)
            requested = Perf.begin("find_work", scenario: filter.rawValue)
            if let requested { Perf.acknowledged(requested) }
        }
    }
    private(set) var reading = 0
    @ObservationIgnored private var requested: Interaction?
    @ObservationIgnored private var waiting: Interaction?
    let client: RemoteMobileClient
    @ObservationIgnored private var observation: RemoteTaskObservation?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    private enum Lifetime { case active, replaced, forgetting, forgotten }
    @ObservationIgnored private var lifetime = Lifetime.active

    init(client: RemoteMobileClient) {
        self.client = client
        sessionChats = SessionChats(client: client)
        pendingChanges = PendingChanges(send: { try await client.change($0, requestID: $1) },
                                        describe: machineConnectionMessage, transportReportsLink: true)
        ready = MobileReadyFeed(client: client, changes: pendingChanges, notices: notices)
    }

    var tree: MobileWorkTree? { tasks.value }
    var machineLabels: [String: String] { tasks.value?.machineLabels ?? [:] }

    func creation(retrying: MobileTaskSubmission? = nil, defaultRepository: WorkId? = nil) -> MobileTaskCreation {
        MobileTaskCreation(submissions: submissions, retrying: retrying, defaultRepository: defaultRepository, destinations: {
            let machine = self.client.machineID
            guard let reading = self.tree?.destinations(on: machine) else { return nil }
            return MobileDestinations(machineName: reading.machineName, repositories: reading.repositories,
                                      live: self.liveMachines.contains(machine))
        }, refresh: {
            await self.refresh()
            if let failure = self.tasks.failure { throw RegistryQueryError(failure) }
        })
    }

    func workTitle(_ work: WorkId) -> String? {
        ready.titles[work] ?? tree?.rows[work]?.title
    }

    func machineName(_ id: String) -> String {
        machineLabels[id] ?? ready.reports[id]?.label
            ?? (id == client.savedMachine.machineID ? "the paired Machine" : "another Machine")
    }

    func sessionTitle(_ id: String) -> String? {
        tree?.rows.values.lazy.flatMap(\.placements).flatMap(\.execution.sessions)
            .first { $0.id == id }?.title
    }

    var loaded: Bool { tasks.value != nil }
    var failed: Bool { tasks.failure != nil }
    var emptyTitle: String {
        switch filter {
        case .all: "No open Work"
        case .done: "No completed Work"
        default: "No Work is \(filter.title.lowercased())"
        }
    }

    func shown(in scope: WorkId?) -> (agents: [MobileTaskRow], rows: [MobileTaskRow]) {
        guard let tree else { return ([], []) }
        let term = self.term
        let candidates = browsingTree ? tree.rows(in: scope) : tree.descendants(of: scope)
        let rows = pendingChanges.apply(to: candidates, readAt: tasks.readAt).filter { row in
            row.belongs(to: filter) && (term.isEmpty || row.title.localizedStandardContains(term)
                || row.shortName?.localizedStandardContains(term) == true
                || row.identifier?.localizedStandardContains(term) == true
                || row.location?.worktree.localizedStandardContains(term) == true)
        }
        guard term.isEmpty, !failed, pendingChanges.link == .connected else { return ([], rows) }
        let agents = tree.agents(under: scope) { pendingChanges.apply(to: $0, readAt: tasks.readAt) }
        return (agents, rows)
    }

    /// One Task with this phone's pending changes made.
    func row(_ id: WorkId) -> MobileTaskRow? {
        tree?.rows[id].flatMap { pendingChanges.apply(to: [$0], readAt: tasks.readAt).first }
    }

    /// The parent awaiting a decision about its open children.
    var completing: MobileTaskRow?

    func complete(_ task: MobileTaskRow, children: TaskChildPolicy? = nil, show: (@MainActor () -> Void)? = nil) {
        let work = task.id
        let parent = task.openChildren > 0 ? task : tree?.rows[work]
        if children == nil, let parent, parent.openChildren > 0 {
            completing = parent
            return
        }
        completing = nil
        let issue = task.issue
        let action = Notice.Action(children == nil ? "Undo" : "Reopen") { [weak self] in
            self?.change(.workReopen(work: work), issue: issue, verb: "reopened")
        }
        notices.post(Notice("Completed \(task.noticeName)", key: "complete-\(work.rawValue)", action: action))
        change(.workComplete(work: work, children: children), issue: issue, verb: "completed",
               show: show.map { Notice.Action("Show", perform: $0) })
    }

    func change(_ write: ServedWrite, issue: String, verb: String, show: Notice.Action? = nil) {
        pendingChanges.make(write, subject: issue, verb: verb, notices: notices, show: show, inline: ready.refusals) { [weak self] in
            try? await self?.observation?.refresh()
        }
    }

    /// A read failed: the list keeps what it showed.
    private func failed(_ message: String) {
        tasks = tasks.failed(message)
    }

    func start() async {
        guard lifetime == .active else { return }
        client.reportControlLink(to: pendingChanges)
        stop()
        let current = generation
        waiting = requested ?? Perf.begin("find_work", scenario: filter.rawValue)
        requested = nil
        // The last reading, shown at once while the Machine answers.
        let saved = client.savedReadings
        let (restored, savedAt) = await Task.detached(priority: .userInitiated) {
            (RemoteTaskObservation.restore(saved), saved.savedAt(.works))
        }.value
        guard current == generation else { return }
        if let restored {
            tasks = restored
            receivedAt = savedAt
            Perf.launch("tasks_saved")
        } else {
            tasks = .loading
            receivedAt = nil
        }
        let observation = InteractionTrace.$current.withValue(waiting) {
            client.observeTasks()
        }
        self.observation = observation
        submissions.reconcile()
        reader = InteractionTrace.$current.withValue(waiting) { Task { [weak self] in
            do {
                for try await update in observation.readings {
                    guard let self, current == self.generation else { return }
                    self.pendingChanges.read("tasks", update)
                    if let reason = update.failure {
                        self.waiting?.finish(.failed)
                        self.waiting = nil
                        self.failed(reason)
                        continue
                    }
                    guard self.tasks.yields(to: update) else { continue }
                    self.readingLink = self.pendingChanges.linkGeneration
                    if update != self.tasks { self.tasks = update }
                    if let tree = update.current {
                        self.submissions.observed(tree.rows)
                    }
                    self.receivedAt = .now
                    Perf.launch("tasks_current")
                    self.reading += 1
                }
                throw RegistryQueryError("Work updates ended.")
            } catch {
                guard let self, current == self.generation else { return }
                self.waiting?.finish(.failed)
                self.stop()
                self.failed(machineConnectionMessage(error))
            }
        } }
    }

    func project() { (requested ?? waiting)?.work.project() }

    func observed() {
        guard let waiting else { return }
        Perf.end(waiting)
        Task {
            await waiting.waitForObservation()
            if self.waiting === waiting { self.waiting = nil }
        }
    }

    func refresh() async {
        guard let observation else { await start(); return }
        submissions.reconcile()
        do { try await observation.refresh() } catch {
            guard self.observation === observation, !Task.isCancelled else { return }
            failed(machineConnectionMessage(error))
        }
    }

    func stop() {
        waiting?.finish(.cancelled)
        waiting = nil
        generation += 1
        reader?.cancel()
        reader = nil
        observation?.close()
        observation = nil
        readingLink = nil
        pendingChanges.ended("tasks")
    }

    /// Retire the old pairing before a verified replacement opens the same files.
    func invalidate() {
        lifetime = .replaced
        stop()
        pendingChanges.invalidate()
        ready.invalidate()
        submissions.invalidate()
        sessionChats.invalidate()
        reviewQueues = ReviewQueues()
        client.invalidate()
        completing = nil
        tasks = .loading
        receivedAt = nil
    }

    func forget() throws {
        switch lifetime {
        case .active:
            invalidate()
            lifetime = .forgetting
        case .forgetting: break
        case .forgotten: return
        case .replaced: throw CancellationError()
        }
        // Attempt both stores. The Machine stays paired until both deletions succeed.
        let recovery = Result { try sessionChats.forget() }
        try client.savedReadings.forget()
        try recovery.get()
        lifetime = .forgotten
    }
}

extension MobileTaskRow {
    var issue: String { identifier ?? "Work" }
    var noticeName: String { shortName ?? identifier ?? title }
}

struct MachineMenu {
    let themeProblem: Notice.Action?
    let changeAddress: () -> Void
    let forget: () -> Void
}

struct TaskListView: View {
    let feed: TaskFeed
    let machineMenu: MachineMenu
    let open: (MobileTask) -> Void
    let scope: WorkId?
    let active: String?
    @Binding var agentsExpanded: Bool
    var agentsJump = 0
    let stepIn: (WorkId) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var handledAgentsJump = 0
    @State private var laidOutAgents = false
    @State private var creation: MobileTaskCreation?
    @State private var created: MobileTask?
    @State private var captureError: String?
    @Environment(\.theme) private var theme

    private func pending(matching term: String) -> [PendingCreation] {
        guard feed.filter != .done else { return [] }
        return feed.submissions.rows.filter {
            let request = $0.submission
            return (scope == nil || scope == request.repository)
                && (term.isEmpty || request.request.localizedStandardContains(term)
                    || request.repositoryName.localizedStandardContains(term))
        }
    }

    private func grouped(_ tasks: [MobileTaskRow]) -> (visible: [MobileTaskRow], quiet: [MobileTaskRow]) {
        var visible: [MobileTaskRow] = [], quiet: [MobileTaskRow] = []
        for task in tasks {
            if task.primarySession == nil, task.state?.isAgent != true,
               feed.tree?.scopes.canScope(task.id) != true, feed.submissions.note(for: task.id) == nil {
                quiet.append(task)
            } else {
                visible.append(task)
            }
        }
        return (visible, quiet)
    }

    private var current: MobileTaskRow? { scope.flatMap(feed.row) }

    var body: some View {
        @Bindable var feed = feed
        let pending = pending(matching: feed.term)
        feed.project()
        let shown = feed.shown(in: scope)
        let (visible, quiet) = grouped(shown.rows)
        let current = self.current
        let title = current?.displayName ?? "All repositories"
        let columns = typeSize.isAccessibilitySize ? 1 : 2
        let showsTiles = agentsExpanded && !shown.agents.isEmpty
        let jump = agentsExpanded ? agentsJump : 0
        let target = shown.agents.isEmpty ? nil : shown.agents.agentJumpTarget(active: active, columns: columns)
        let readyJump = laidOutAgents || target == nil ? jump : 0
        return ScrollViewReader { scroll in
            List {
                if !shown.agents.isEmpty {
                    AgentsGrid(agents: shown.agents, columns: columns, feed: feed,
                               expanded: $agentsExpanded, active: active, open: open)
                }
                if !pending.isEmpty {
                    Section {
                        ForEach(pending) { pendingRow($0) }
                    }
                }
                Section {
                    ForEach(visible) { link($0) }
                    if !quiet.isEmpty {
                        DisclosureGroup("\(quiet.count) without a conversation") {
                            ForEach(quiet) { link($0) }
                        }
                        .font(Typography.meta)
                        .foregroundStyle(theme.palette.textSecondary)
                        .listRowBackground(theme.palette.stage)
                    }
                    if pending.isEmpty && shown.rows.isEmpty && feed.loaded {
                        emptyState(title)
                            .listRowBackground(theme.palette.stage)
                            .listRowSeparator(.hidden)
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(theme.palette.stage)
            .overlay {
                if pending.isEmpty && !feed.loaded && !feed.failed { ProgressView() }
            }
            .refreshable { await feed.refresh() }
            .onChange(of: showsTiles) {
                if !showsTiles { laidOutAgents = false }
            }
            // A newly mounted List reports empty geometry before its rows lay out.
            .onScrollGeometryChange(for: CGFloat.self, of: \.contentSize.height) { _, height in
                if showsTiles, !laidOutAgents, height > 0 { laidOutAgents = true }
            }
            .onChange(of: readyJump, initial: true) {
                scrollToAgents(readyJump, target: target, in: scroll)
            }
        }
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(.inline)
        .searchable(text: $feed.search, prompt: "Search Work")
        .textInputAutocapitalization(.never)
        .sheet(item: $creation, onDismiss: {
            if let created { open(created) }
            created = nil
        }) { model in
            MobileNewTaskView(model: model) { task in
                guard creation === model else { return }
                created = task
                creation = nil
            }
        }
        .toolbar {
            if let current {
                ToolbarItem(placement: .principal) {
                    Button {
                        open(MobileTask(current))
                    } label: {
                        Text(verbatim: title)
                            .font(Typography.textStrong)
                            .foregroundStyle(.tint)
                            .lineLimit(1)
                            .minimumScaleFactor(0.8)
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .accessibilityAddTraits(.isHeader)
                    .accessibilityHint("Open Work")
                }
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Picker("Show", selection: $feed.filter) {
                        ForEach(WorkStatusFilter.allCases, id: \.self) { Text($0.title).tag($0) }
                    }
                } label: {
                    Image(systemName: feed.filter == .all
                        ? "line.3.horizontal.decrease.circle" : "line.3.horizontal.decrease.circle.fill")
                }
                .accessibilityLabel("Show")
                .accessibilityValue(feed.filter.title)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button(action: newTask) { Image(systemName: "plus") }
                    .accessibilityLabel("New Work")
            }
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Text(feed.client.savedMachine.endpoint.host ?? "Machine")
                    if let problem = machineMenu.themeProblem {
                        Button(action: problem.perform) {
                            Label(problem.title, systemImage: "exclamationmark.triangle")
                        }
                    }
                    Button(InteractionFrame.isEnabled ? "Stop visual timing" : "Start visual timing…") {
                        Task {
                            do {
                                if InteractionFrame.isEnabled { await InteractionFrame.disableCapture() }
                                else { try await InteractionFrame.enableCapture() }
                            } catch { captureError = error.localizedDescription }
                        }
                    }
                    Button("Change address", action: machineMenu.changeAddress)
                    Button("Forget Machine", role: .destructive, action: machineMenu.forget)
                } label: {
                    Image(systemName: machineMenu.themeProblem == nil
                        ? "desktopcomputer" : "desktopcomputer.trianglebadge.exclamationmark")
                }
                .accessibilityLabel("Machine")
                .accessibilityValue(machineMenu.themeProblem?.title ?? "")
            }
        }
        .alert("Visual timing unavailable", isPresented: Binding(get: { captureError != nil }, set: { if !$0 { captureError = nil } })) {
            Button("OK") { captureError = nil }
        } message: { Text(captureError ?? "") }
        .tint(theme.palette.text)
    }

    private func scrollToAgents(_ jump: Int, target: AgentGridRow?, in scroll: ScrollViewProxy) {
        guard jump > handledAgentsJump else { return }
        handledAgentsJump = jump
        guard let target else { return }
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) { scroll.scrollTo(target, anchor: .center) }
    }

    private func newTask() {
        created = nil
        creation = feed.creation(defaultRepository: current?.repository)
    }

    @ViewBuilder private func emptyState(_ title: String) -> some View {
        if feed.term.isEmpty {
            StateView(scope != nil && feed.filter == .all ? "No open Work in \(title)" : feed.emptyTitle) {
                Button("New Work", action: newTask).buttonStyle(LoopflowButtonStyle(.accent))
            }
        } else {
            StateView("No results for “\(feed.term)”") {
                Button("Clear search") { feed.search = "" }.buttonStyle(LoopflowButtonStyle(.accent))
            }
        }
    }

    private func pendingRow(_ item: PendingCreation) -> some View {
        let request = item.submission
        let status: TaskRowStatus = switch item.state {
        case .sending: .pending("Starting…")
        case .waiting: .pending("Waiting for \(request.machineName)")
        case .refused(let reason): .pending("Not started", reason: reason)
        case .unconfirmed(let explanation): .pending("Start unconfirmed", reason: explanation)
        }
        let row = TaskRow(id: item.id.uuidString, title: request.displayTitle, identifier: nil, status: status)
        return Group {
            if case .refused = item.state {
                row.opening { creation = feed.creation(retrying: request) }
                    .swipeActions {
                        Button("Delete", role: .destructive) { feed.submissions.discard(item.id) }
                    }
            } else {
                row
            }
        }
        .listRowInsets(EdgeInsets(top: Spacing.xs, leading: Spacing.xs, bottom: Spacing.xs, trailing: Spacing.xs))
        .listRowBackground(theme.palette.stage)
    }

    func link(_ task: MobileTaskRow) -> some View {
        let parent = feed.browsingTree ? feed.tree?.parentRollup(task.id) : nil
        let status = parent?.strongest.map(TaskRowStatus.init) ?? task.status
        let title = parent == nil ? task.title : task.displayName
        return Button {
            if parent != nil { stepIn(task.id) } else { open(MobileTask(task)) }
        } label: {
            TaskRow(id: task.id.rawValue, title: title, identifier: task.identifier, status: status,
                    auto: task.auto, context: parent == nil ? (task.context ?? feed.submissions.note(for: task.id)) : nil,
                    openCount: parent?.open, selected: task.id.rawValue == active)
                .contentShape(Rectangle())
                .accessibilityElement(children: .combine)
        }
        .buttonStyle(.plain)
        .swipeActions(edge: .trailing) {
            if !task.isRepository && !task.ended {
                Button("Complete", systemImage: "checkmark") { feed.complete(task) { open(MobileTask(task)) } }
                    .tint(theme.palette.success)
                    .disabled(!feed.pendingChanges.acceptsChanges)
            }
        }
        .listRowInsets(EdgeInsets(top: Spacing.xs, leading: Spacing.xs, bottom: Spacing.xs, trailing: Spacing.xs))
        .listRowBackground(theme.palette.stage)
    }
}
