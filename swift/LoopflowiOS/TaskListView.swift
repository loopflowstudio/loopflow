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
    private(set) var tasks: Reading<MobileTaskTree> = .loading {
        didSet {
            notices.read("tasks", "Work", from: oldValue.failure, to: tasks.failure, link: pendingChanges.link,
                         action: Notice.Action("Try again") { [weak self] in Task { await self?.start() } })
        }
    }
    private(set) var receivedAt: Date?
    /// This Machine's changes shown before the reading that shows them.
    let pendingChanges: PendingChanges
    /// The app's one Notice.
    let notices: NoticeCenter
    let sessionChats: SessionChats
    let ready: MobileReadyFeed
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
    /// The Wave whose Tasks are listed; nil lists every Wave's.
    var wave: String?
    @ObservationIgnored private var waiting: Interaction?
    @ObservationIgnored private let client: RemoteMobileClient
    @ObservationIgnored private let saved: SavedReadings
    @ObservationIgnored private var observation: RemoteTaskObservation?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    private enum Lifetime { case active, replaced, forgetting, forgotten }
    @ObservationIgnored private var lifetime = Lifetime.active

    init(client: RemoteMobileClient, notices: NoticeCenter) {
        self.client = client
        self.notices = notices
        sessionChats = SessionChats(client: client)
        saved = SavedReadings(machine: client.savedMachine.machineID)
        pendingChanges = PendingChanges(send: { try await client.change($0, requestID: $1) },
                                        describe: machineConnectionMessage, transportReportsLink: true)
        ready = MobileReadyFeed(client: client, changes: pendingChanges, notices: notices)
    }

    var repositories: [RepositoryTasks] { tasks.value?.repositories ?? [] }
    var waves: [MobileWave] { tasks.value?.waves ?? [] }
    var machineLabels: [String: String] { tasks.value?.machineLabels ?? [:] }
    var loaded: Bool { tasks.value != nil }
    var failed: Bool { tasks.failure != nil }
    var emptyTitle: String {
        switch filter {
        case .all: "No open Work"
        case .done: "No completed Work"
        default: "No Work is \(filter.title.lowercased())"
        }
    }

    /// The filtered Tasks with this phone's pending changes made.
    func shownRepositories(in repository: String = "") -> [RepositoryTasks] {
        let repositories = repository.isEmpty ? self.repositories : self.repositories.filter { $0.repository == repository }
        return repositories.map { entry in
            let rows = pendingChanges.apply(to: entry.tasks, readAt: tasks.readAt).filter { row in
                row.belongs(to: filter) && wave.map { row.lineage.contains(WorkId($0)) } ?? true
            }
            return RepositoryTasks(repository: entry.repository, name: entry.name, tasks: rows)
        }
    }

    /// One Task with this phone's pending changes made.
    func row(_ id: String) -> MobileTaskRow? {
        content(for: id).flatMap { pendingChanges.apply(to: [$0], readAt: tasks.readAt).first }
    }

    /// The nearest Wave above the Task.
    func wave(of work: WorkId) -> String? {
        guard let row = content(for: work.rawValue) else { return nil }
        return row.lineage.first { id in waves.contains { $0.id == id.rawValue } }?.rawValue
    }

    /// The parent a swipe is asking about: what happens to its open children.
    var completing: MobileTaskRow?

    /// The row leaves the list at once and the Notice offers Undo; a refusal brings
    /// it back and says why, its Show running `show` to open the Task. A swipe on a
    /// parent sends no `children`: the row stays and `completing` asks what happens to them.
    func complete(_ task: MobileTaskRow, children: TaskChildPolicy? = nil, show: @escaping @MainActor () -> Void) {
        completing = nil
        if children == nil, task.openChildren > 0 {
            completing = task
            return
        }
        complete(task.id, issue: task.identifier ?? task.id.rawValue, children: children,
                 show: Notice.Action("Show", perform: show))
    }

    func complete(_ work: WorkId, issue: String, children: TaskChildPolicy? = nil, show: Notice.Action? = nil) {
        if children == nil, let parent = content(for: work.rawValue), parent.openChildren > 0 {
            completing = parent
            return
        }
        notices.post(Notice("\(issue) completed", key: "complete-\(issue)", action: Notice.Action("Undo") { [weak self] in
            self?.change(.reopen(task: issue), issue: issue, verb: "reopened",
                         write: .workReopen(work: work))
        }))
        pendingChanges.make(.complete(task: issue), subject: issue, verb: "completed",
                            write: .workComplete(work: work, children: children), notices: notices,
                            show: show) { [weak self] in
            try? await self?.observation?.refresh()
        }
    }

    private func content(for issue: String) -> MobileTaskRow? {
        repositories.lazy.flatMap(\.tasks).first { $0.identifier == issue || $0.id.rawValue == issue }
    }

    /// Show `command` on the Task now and send `write`; a refusal undoes it and
    /// the Notice says "LOO-4 couldn't be `verb`: …".
    func change(_ command: PendingCommand, issue: String, verb: String, write: ServedWrite) {
        pendingChanges.make(command, subject: issue, verb: verb, write: write, notices: notices, show: nil) { [weak self] in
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
        let (saved, machine) = (saved, client.savedMachine.machineID)
        let (restored, savedAt) = await Task.detached(priority: .userInitiated) {
            (RemoteTaskObservation.restore(saved, machine: machine), saved.savedAt(.works))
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
            client.observeTasks(saved: saved)
        }
        self.observation = observation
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
                    if update != self.tasks { self.tasks = update }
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
        do { try await observation.refresh() } catch {
            guard self.observation === observation else { return }
            stop()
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
        pendingChanges.ended("tasks")
    }

    /// Retire the old pairing before a verified replacement opens the same files.
    func invalidate() {
        lifetime = .replaced
        stop()
        pendingChanges.invalidate()
        ready.invalidate()
        sessionChats.invalidate()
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
        try saved.forget()
        try recovery.get()
        lifetime = .forgotten
    }
}

struct TaskListView: View {
    let client: RemoteMobileClient
    let feed: TaskFeed
    let onForget: () -> Void
    let onChangeAddress: () -> Void
    let open: (MobileTask) -> Void
    @Binding var repository: String
    @State private var search = ""
    @State private var creation: MobileTaskCreation?
    @State private var created: MobileTask?
    @State private var captureError: String?
    @Environment(\.theme) private var theme

    private var sections: [RepositoryTasks] {
        feed.project()
        let term = search.trimmingCharacters(in: .whitespacesAndNewlines)
        return feed.shownRepositories(in: repository).compactMap { entry in
            let tasks = term.isEmpty ? entry.tasks : entry.tasks.filter {
                $0.title.localizedStandardContains(term) || $0.location?.worktree.localizedStandardContains(term) == true
            }
            guard !tasks.isEmpty else { return nil }
            return RepositoryTasks(repository: entry.repository, name: entry.name, tasks: tasks)
        }
    }

    private var title: String {
        guard !repository.isEmpty else { return "All repositories" }
        guard let wave = waves.first(where: { $0.id == feed.wave }) else { return name(repository) }
        return "\(name(repository)) · \(wave.name)"
    }

    /// The shown repository's Waves; a Wave is chosen within a repository, as on Desktop.
    private var waves: [MobileWave] { feed.waves.filter { $0.repository == repository } }

    var body: some View {
        @Bindable var feed = feed
        return NavigationStack {
            List {
                ForEach(sections, id: \.repository) { section in
                    let quiet = section.tasks.filter { $0.primarySession == nil }
                    Section {
                        ForEach(section.tasks.filter { $0.primarySession != nil }) { link($0) }
                        if !quiet.isEmpty {
                            // Started Tasks nobody has opened a conversation for stay one tap away.
                            DisclosureGroup("\(quiet.count) without a conversation") {
                                ForEach(quiet) { link($0) }
                            }
                            .font(Typography.meta)
                            .foregroundStyle(theme.palette.textSecondary)
                            .listRowBackground(theme.palette.stage)
                        }
                    } header: {
                        if repository.isEmpty {
                            Text(section.name)
                                .font(Typography.meta)
                                .foregroundStyle(theme.palette.textSecondary)
                                .textCase(nil)
                        }
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .background(theme.palette.stage)
            .overlay {
                if !feed.loaded && !feed.failed {
                    ProgressView()
                } else if sections.isEmpty && feed.loaded {
                    if search.isEmpty {
                        StateView(feed.emptyTitle) {
                            Button("New Work", action: newTask).buttonStyle(LoopflowButtonStyle(.accent))
                        }
                    } else {
                        StateView("No results for “\(search)”") {
                            Button("Clear search") { search = "" }.buttonStyle(LoopflowButtonStyle(.accent))
                        }
                    }
                }
            }
            .refreshable { await feed.refresh() }
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbarTitleMenu {
                Picker("Repository", selection: $repository) {
                    Text("All repositories").tag("")
                    ForEach(feed.repositories.map(\.repository).sorted { name($0) < name($1) }, id: \.self) {
                        Text(name($0)).tag($0)
                    }
                }
            }
            .searchable(text: $search, prompt: "Search Work")
            .textInputAutocapitalization(.never)
            .onChange(of: feed.reading) { _, _ in feed.observed() }
            .sheet(item: $creation, onDismiss: {
                if let created { open(created) }
                created = nil
            }) { model in
                MobileNewTaskView(model: model) { opening in
                    opening.presented()
                    created = opening.task
                    creation = nil
                }
            }
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Menu {
                        Picker("Show", selection: $feed.filter) {
                            ForEach(WorkStatusFilter.allCases, id: \.self) { Text($0.title).tag($0) }
                        }
                        if !waves.isEmpty {
                            Picker("Wave", selection: $feed.wave) {
                                Text("Every Wave").tag(String?.none)
                                ForEach(waves) { Text($0.name).tag(String?.some($0.id)) }
                            }
                        }
                    } label: {
                        Image(systemName: feed.filter == .all && feed.wave == nil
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
                        Text(client.savedMachine.endpoint.host ?? "Machine")
                        Button(InteractionFrame.isEnabled ? "Stop visual timing" : "Start visual timing…") {
                            Task {
                                do {
                                    if InteractionFrame.isEnabled { await InteractionFrame.disableCapture() }
                                    else { try await InteractionFrame.enableCapture() }
                                } catch { captureError = error.localizedDescription }
                            }
                        }
                        Button("Change address", action: onChangeAddress)
                        Button("Forget Machine", role: .destructive) {
                            do {
                                try feed.forget()
                                onForget()
                            } catch {
                                feed.notices.post(Notice("Couldn’t delete this Machine’s saved transcripts and drafts. Try Forget Machine again."))
                            }
                        }
                    } label: { Image(systemName: "desktopcomputer") }
                        .accessibilityLabel("Machine")
                }
            }
        }
        .confirmationDialog(
            feed.completing.map { TaskChildPolicy.question(issue: $0.identifier ?? $0.id.rawValue, openChildren: $0.openChildren) }
                ?? "Complete Work?",
            isPresented: Binding(get: { feed.completing != nil }, set: { if !$0 { feed.completing = nil } }),
            titleVisibility: .visible,
            presenting: feed.completing
        ) { task in
            Button("Move Children Up") { feed.complete(task, children: .rehome) { open(MobileTask(task)) } }
            Button("Abandon Children", role: .destructive) {
                feed.complete(task, children: .abandon) { open(MobileTask(task)) }
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Move children up to keep them open, or abandon open children (merged ones are marked done).")
        }
        .alert("Visual timing unavailable", isPresented: Binding(get: { captureError != nil }, set: { if !$0 { captureError = nil } })) {
            Button("OK") { captureError = nil }
        } message: { Text(captureError ?? "") }
        .tint(theme.palette.text)
    }

    private func newTask() {
        created = nil
        creation = MobileTaskCreation(client: client)
    }

    /// A repository's folder name; one the Machine cannot place keeps its short ID,
    /// so two of them stay told apart.
    private func name(_ repository: String) -> String {
        feed.repositories.first { $0.repository == repository }?.name ?? "Repository"
    }

    func link(_ task: MobileTaskRow) -> some View {
        Button {
            open(MobileTask(task))
        } label: {
            // The list reading carries no issue link: the whole row opens the Task.
            TaskRow(id: task.id.rawValue, title: task.title, identifier: task.identifier, status: task.status,
                    auto: task.auto, context: task.context)
                .contentShape(Rectangle())
                .accessibilityElement(children: .combine)
        }
            .buttonStyle(.plain)
            .swipeActions(edge: .trailing) {
                Button("Complete", systemImage: "checkmark") { feed.complete(task) { open(MobileTask(task)) } }
                    .tint(theme.palette.success)
                    .disabled(!feed.pendingChanges.acceptsChanges)
            }
            // With the row's own padding the title starts where the section header does.
            .listRowInsets(EdgeInsets(top: Spacing.xs, leading: Spacing.xs, bottom: Spacing.xs, trailing: Spacing.xs))
            .listRowBackground(theme.palette.stage)
    }
}
