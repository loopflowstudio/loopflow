import LoopflowDesign
import Loopflow
import Observation
import SwiftUI
import LoopflowMobile

/// The live Work tree and the phone’s pending changes.
@MainActor
@Observable
final class WorkFeed {
    /// The last reading; while reads fail it keeps what the list showed and the Notice says why.
    private var works: Reading<MobileWorkTree> = .loading {
        didSet {
            cachedTree = nil
            notices.read("tasks", "Work", from: oldValue.failure, to: works.failure, link: pendingChanges.link,
                         action: Notice.Action("Try again") { [weak self] in Task { await self?.start() } })
        }
    }
    private(set) var receivedAt: Date?
    /// This Machine's changes shown before the reading that shows them.
    let pendingChanges: PendingChanges
    /// The app's one Notice.
    let notices = NoticeCenter()
    let sessionChats: SessionChats
    var reviewQueues: ReviewQueues { sessionChats.reviewQueues }
    let ready: MobileReadyFeed
    private var readingLink: Int?
    @ObservationIgnored private var cachedTree: MobileWorkTree?

    /// Until a reading arrives on this link, we don't know which Machines are away.
    var currentReadingLink: Int? { pendingChanges.isCurrent(readingLink) ? readingLink : nil }

    var tree: MobileWorkTree? {
        if let current = works.current, currentReadingLink != nil { return current }
        if cachedTree == nil { cachedTree = works.value?.cached }
        return cachedTree
    }

    var machines: [String: MachineReport] { tree?.machines ?? [:] }

    @ObservationIgnored private(set) lazy var submissions = MobileSubmissions(
        client: client, changes: pendingChanges, notices: notices
    ) { [weak self] in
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
    @ObservationIgnored private var observation: RemoteWorkObservation?
    @ObservationIgnored private var generation = 0
    private enum Lifetime { case active, replaced, forgetting, forgotten }
    @ObservationIgnored private var lifetime = Lifetime.active

    init(client: RemoteMobileClient) {
        self.client = client
        sessionChats = SessionChats(client: client)
        pendingChanges = PendingChanges(send: client.query.change,
                                        describe: machineConnectionMessage, transportReportsLink: true)
        ready = MobileReadyFeed(client: client, changes: pendingChanges, notices: notices)
    }

    func creation(retrying: MobileWorkSubmission? = nil, defaultRepository: WorkId? = nil) -> MobileWorkCreation {
        MobileWorkCreation(submissions: submissions, retrying: retrying, defaultRepository: defaultRepository, destinations: {
            self.tree?.destinations(on: self.client.machineID)
        }, refresh: {
            await self.refresh()
            if let failure = self.works.failure { throw RegistryQueryError(failure: failure) }
        })
    }

    func workTitle(_ work: WorkId) -> String? {
        ready.titles[work] ?? tree?.rows[work]?.title
    }

    func reportedName(_ id: String) -> String? {
        (machines[id] ?? ready.reports[id])?.name
    }

    private func isPairedMachine(_ id: String) -> Bool {
        StructuredIdentity.prefixed(id, "home_") == StructuredIdentity.prefixed(client.machineID, "home_")
    }

    func machineName(_ id: String) -> String {
        reportedName(id) ?? (isPairedMachine(id) ? "the paired Machine" : MachineReport.unnamed)
    }

    func remoteMachineName(_ id: String?) -> String? {
        guard let id, !isPairedMachine(id) else { return nil }
        return machineName(id)
    }

    func sessionTitle(_ id: String) -> String? {
        tree?.rows.values.lazy.flatMap(\.placements).flatMap(\.execution.sessions)
            .first { $0.id == id }?.title
    }

    var loaded: Bool { works.value != nil }
    var failed: Bool { works.failure != nil }
    var emptyTitle: String {
        switch filter {
        case .all: "No open Work"
        case .done: "No completed Work"
        default: "No Work is \(filter.title.lowercased())"
        }
    }

    func shown(in scope: WorkId?) -> (agents: [MobileWorkRow], rows: [MobileWorkRow]) {
        guard let tree else { return ([], []) }
        let term = self.term
        let candidates = browsingTree ? tree.rows(in: scope) : tree.descendants(of: scope)
        let revisions = tree.machineRevisions
        let rows = pendingChanges.apply(to: candidates, readAt: works.readAt, machines: revisions).filter { row in
            row.belongs(to: filter) && (term.isEmpty || row.title.localizedStandardContains(term)
                || row.shortName?.localizedStandardContains(term) == true
                || row.identifier?.localizedStandardContains(term) == true
                || row.location?.worktree.localizedStandardContains(term) == true)
        }
        guard term.isEmpty else { return ([], rows) }
        let agents = pendingChanges.apply(to: tree.agents(under: scope), readAt: works.readAt, machines: revisions)
            .filter { !$0.ended && !$0.placements.isEmpty }
        return (agents, rows)
    }

    /// A row with this phone’s pending changes applied.
    func row(_ id: WorkId) -> MobileWorkRow? {
        guard let tree, let row = tree.rows[id] else { return nil }
        return pendingChanges.apply(to: [row], readAt: works.readAt, machines: tree.machineRevisions).first
    }

    struct EndingQuestion {
        let row: MobileWorkRow
        let ending: WorkEnding
        let children: CompletionPreview?
        let show: Notice.Action?

        // Mobile previews a single Work at a time.
        private var direct: [Work] { children?.parents.first?.children ?? [] }

        var title: String { ending.question(issue: row.noticeName, openChildren: direct.count) }

        var message: String {
            var lines: [String] = []
            if let consequence = ending.consequence { lines.append(consequence) }
            if let children {
                var names = direct.prefix(5).map(\.displayName)
                if direct.count > names.count { names.append("and \(direct.count - names.count) more") }
                lines.append(names.joined(separator: "\n"))
                if children.allMerged {
                    lines.append("Every open child’s PR has merged.")
                } else if children.openGrandchildren {
                    lines.append("Abandoning also ends their open children.")
                }
            }
            return lines.joined(separator: "\n\n")
        }
    }

    var asking: EndingQuestion?
    @ObservationIgnored private var previewTask: Task<Void, Never>?

    func end(_ row: MobileWorkRow, _ ending: WorkEnding, after refusal: Notice? = nil,
             show: (@MainActor () -> Void)? = nil) {
        previewTask?.cancel()
        asking = nil

        func present(_ children: CompletionPreview?) {
            let action = refusal?.action ?? show.map { Notice.Action("Show", perform: $0) }
            let question = EndingQuestion(row: row, ending: ending, children: children, show: action)
            if children == nil && ending == .complete {
                answer(question, with: nil)
            } else {
                asking = question
            }
        }

        guard refusal != nil || row.openChildren > 0 || (tree?.rows[row.id]?.openChildren ?? 0) > 0 else {
            present(nil)
            return
        }
        previewTask = Task {
            do {
                let preview = try await client.query.workCompletion([row.id], ending: ending)
                guard !Task.isCancelled else { return }
                if !preview.parents.isEmpty {
                    present(preview)
                } else if let refusal {
                    // Nothing left to ask. Never retry a refused write on our own.
                    notices.post(refusal)
                } else {
                    present(nil)
                }
            } catch {
                guard !Task.isCancelled else { return }
                notices.post(Notice("Couldn’t check open children", failure: machineConnectionMessage(error)))
            }
        }
    }

    func answer(_ question: EndingQuestion, with policy: TaskChildPolicy?) {
        asking = nil
        let row = question.row
        let ending = question.ending
        let key = "complete-\(row.id.rawValue)"
        let choice = question.children.flatMap { preview in
            policy.map { TaskChildChoice(policy: $0, seen: preview.descendants) }
        }
        let refused: @MainActor (any Error, Notice) -> Bool = { [weak self] error, refusal in
            guard let self, (error as? ServerError)?.openChildren == true else { return false }
            notices.clear(key: key)
            end(row, ending, after: refusal)
            return true
        }
        switch ending {
        case .complete:
            var undone = false
            let action = Notice.Action(choice == nil ? "Undo" : "Reopen") { [weak self] in
                undone = true
                self?.change(.workReopen(work: row.id), for: row, verb: "reopened")
            }
            notices.post(Notice("Completed \(row.noticeName)", key: key, action: action))
            change(.workComplete(work: row.id, children: choice), for: row, verb: "completed",
                   show: question.show, received: { [weak self] result in
                guard let self, !undone else { return }
                do {
                    let receipt = try result.decode(TaskCompletionReceipt.self)
                    if let text = receipt.waitingMessage(for: row.waitingNoticeName) {
                        notices.post(Notice(text, key: key, action: action))
                    }
                } catch {
                    notices.post(Notice("Couldn’t read the completion result", failure: FailureText(error), key: key))
                }
            }, refused: refused)
        case .abandon:
            change(.workAbandon(work: row.id, children: choice), for: row, verb: "abandoned",
                   show: question.show, received: { [weak self] result in
                guard let self else { return }
                do {
                    let outcome = try result.decode(AbandonOutcome.self)
                    if let retained = outcome.retained {
                        notices.post(Notice(retained, key: key, action: question.show))
                    }
                } catch {
                    notices.post(Notice("Couldn’t read the abandon result", failure: FailureText(error), key: key))
                }
            }, refused: refused)
        }
    }

    func change(_ write: ServedWrite, for row: MobileWorkRow, verb: String, show: Notice.Action? = nil,
                received: @escaping @MainActor (RawJSON) -> Void = { _ in },
                refused: @escaping @MainActor (any Error, Notice) -> Bool = { _, _ in false }) {
        pendingChanges.make(write, subject: row.noticeName, verb: verb, notices: notices,
                            show: show, inline: ready.refusals, received: received, answered: { [weak self] in
            try? await self?.observation?.refresh()
        }, refused: refused)
    }

    func start() async {
        guard lifetime == .active else { return }
        client.reportControlLink(to: pendingChanges)
        ready.checkPending()
        stop()
        let current = generation
        waiting = requested ?? Perf.begin("find_work", scenario: filter.rawValue)
        requested = nil
        // The last reading, shown at once while the Machine answers.
        let saved = client.savedReadings
        let (restored, savedAt) = await Task.detached(priority: .userInitiated) {
            (RemoteWorkObservation.restore(saved), saved.savedAt(.works))
        }.value
        guard current == generation else { return }
        if let restored {
            works = restored
            receivedAt = savedAt
            Perf.launch("tasks_saved")
        } else {
            works = .loading
            receivedAt = nil
        }
        observation = InteractionTrace.$current.withValue(waiting) {
            client.observeWork { [weak self] result in
                guard let self, current == self.generation else { return }
                switch result {
                case .success(let update):
                    guard self.works.yields(to: update) else { return }
                    self.pendingChanges.read("tasks", update, machines: update.current?.machineRevisions ?? [:])
                    if let reason = update.failure {
                        self.waiting?.finish(.failed)
                        self.waiting = nil
                        self.works = self.works.failed(reason)
                        return
                    }
                    self.readingLink = self.pendingChanges.linkGeneration
                    if update != self.works { self.works = update }
                    if let tree = update.current {
                        self.submissions.observed(tree.rows)
                    }
                    self.receivedAt = .now
                    Perf.launch("tasks_current")
                    self.reading += 1
                case .failure(let error):
                    self.waiting?.finish(.failed)
                    self.stop()
                    self.works = self.works.failed(machineConnectionMessage(error))
                }
            }
        }
        submissions.reconcile()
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
            works = works.failed(machineConnectionMessage(error))
        }
    }

    func stop() {
        waiting?.finish(.cancelled)
        waiting = nil
        generation += 1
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
        client.invalidate()
        previewTask?.cancel()
        asking = nil
        works = .loading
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

extension MobileWorkRow {
    var noticeName: String { shortName ?? identifier ?? title }

    // Leave room for the merge sentence beside Undo in the three-line Notice.
    fileprivate var waitingNoticeName: String {
        let name = noticeName
        let prefix = name.prefix(40)
        guard prefix.endIndex < name.endIndex else { return name }
        return prefix.trimmingCharacters(in: .whitespacesAndNewlines) + "…"
    }
}

struct MachineMenu {
    let themeProblem: Notice.Action?
    let changeAddress: () -> Void
    let forget: () -> Void
}

struct WorkListView: View {
    let feed: WorkFeed
    let machineMenu: MachineMenu
    let open: (MobileWork) -> Void
    let scope: WorkId?
    let active: WorkId?
    @Binding var agentsExpanded: Bool
    var agentsJump = 0
    let stepIn: (WorkId) -> Void
    @Environment(\.dynamicTypeSize) private var typeSize
    @State private var handledAgentsJump = 0
    @State private var laidOutAgents = false
    @State private var creation: MobileWorkCreation?
    @State private var created: MobileWork?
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

    private func grouped(_ rows: [MobileWorkRow]) -> (visible: [MobileWorkRow], quiet: [MobileWorkRow]) {
        var visible: [MobileWorkRow] = [], quiet: [MobileWorkRow] = []
        for row in rows {
            if row.primarySession == nil, row.state?.isAgent != true,
               feed.tree?.scopes.canScope(row.id) != true, feed.submissions.note(for: row.id) == nil {
                quiet.append(row)
            } else {
                visible.append(row)
            }
        }
        return (visible, quiet)
    }

    private var current: MobileWorkRow? { scope.flatMap(feed.row) }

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
                        .listRowGround()
                    }
                    if pending.isEmpty && shown.rows.isEmpty && feed.loaded {
                        emptyState(title)
                            .listRowGround()
                            .listRowSeparator(.hidden)
                    }
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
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
        .modifier(MobileListSearch(prompt: "Search Work", text: $feed.search))
        .ground(.stage)
        .sheet(item: $creation, onDismiss: {
            if let created { open(created) }
            created = nil
        }) { model in
            MobileNewWorkView(model: model) { work in
                guard creation === model else { return }
                created = work
                creation = nil
            }
        }
        .toolbar {
            if let current {
                ToolbarItem(placement: .principal) {
                    Button {
                        open(MobileWork(current))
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
                Button(action: newWork) { Image(systemName: "plus") }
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

    private func newWork() {
        created = nil
        creation = feed.creation(defaultRepository: current?.repository)
    }

    @ViewBuilder private func emptyState(_ title: String) -> some View {
        if feed.term.isEmpty {
            StateView(scope != nil && feed.filter == .all ? "No open Work in \(title)" : feed.emptyTitle) {
                Button("New Work", action: newWork).buttonStyle(LoopflowButtonStyle(.accent))
            }
        } else {
            StateView("No results for “\(feed.term)”") {
                Button("Clear search") { feed.search = "" }.buttonStyle(LoopflowButtonStyle(.accent))
            }
        }
    }

    private func pendingRow(_ item: PendingCreation) -> some View {
        let request = item.submission
        let status: WorkListRowStatus = switch item.state {
        case .sending: .pending("Starting…")
        case .waiting: .pending("Waiting for \(request.machineName)")
        case .refused(let reason): .pending("Not started", reason: reason)
        case .unconfirmed(let explanation): .pending("Start unconfirmed", reason: explanation)
        }
        let row = WorkListRow(id: item.id.uuidString, title: request.displayTitle, identifier: nil, status: status)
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
        .listRowGround()
    }

    func link(_ row: MobileWorkRow) -> some View {
        let parent = feed.browsingTree ? feed.tree?.parentRollup(row.id) : nil
        let status = parent?.strongest.map(WorkListRowStatus.init) ?? row.status
        let context: String? = if case .unavailable(let reason) = status {
            feed.submissions.note(for: row.id) ?? reason
        } else if parent == nil {
            row.context ?? feed.submissions.note(for: row.id)
        } else { nil }
        let title = parent == nil ? row.title : row.displayName
        return Button {
            if parent != nil { stepIn(row.id) } else { open(MobileWork(row)) }
        } label: {
            WorkListRow(id: row.id.rawValue, title: title, identifier: row.identifier, status: status,
                        auto: row.auto, context: context,
                        openCount: parent?.open, selected: row.id == active)
                .contentShape(Rectangle())
                .accessibilityElement(children: .combine)
        }
        .buttonStyle(.plain)
        .swipeActions(edge: .trailing) {
            if !row.isRepository && !row.ended {
                Button("Complete", systemImage: "checkmark") { feed.end(row, .complete) { open(MobileWork(row)) } }
                    .tint(theme.palette.success)
                    .disabled(!feed.pendingChanges.acceptsChanges)
            }
        }
        .listRowInsets(EdgeInsets(top: Spacing.xs, leading: Spacing.xs, bottom: Spacing.xs, trailing: Spacing.xs))
        .listRowGround()
    }
}
