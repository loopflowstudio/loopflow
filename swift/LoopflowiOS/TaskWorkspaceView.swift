import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// The Task's two panels share one reading, one files tree and one detail sheet.
struct TaskWorkspaceView: View {
    let feed: TaskFeed
    private var client: RemoteMobileClient { feed.client }
    private var ready: MobileReadyFeed { feed.ready }
    let task: MobileTask
    let deck: MobilePanelDeck
    let width: CGFloat
    let sheet: MobileSheetStack
    let terminal: MobileTerminal
    let showPanel: (MobilePanelDeck.Panel) -> Void
    let openOverview: () -> Void
    let connectionRetry: Int
    @Binding var selectedSession: String?
    let openDeepLink: (URL) -> Void
    @State private var requestedPage: String?
    @State private var reviewComments = ReviewComments()
    @Environment(\.theme) private var theme
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @State private var confirmingAbandon = false
    @State private var retryDetails = 0
    @State private var brief = Loaded<WorkDetail>.loading
    @State private var workflow = Loaded<Run>.loading
    /// What the row doesn't carry, read as the screen shows.
    @State private var details = Details()
    /// The Work's unfinished Sessions on the Machine that runs it.
    @State private var taskSessions: [TaskSession] = []
    @State private var files: TaskFilesTree

    init(feed: TaskFeed, task: MobileTask, deck: MobilePanelDeck, width: CGFloat,
         sheet: MobileSheetStack, terminal: MobileTerminal, showPanel: @escaping (MobilePanelDeck.Panel) -> Void,
         openOverview: @escaping () -> Void, connectionRetry: Int,
         selectedSession: Binding<String?>, openDeepLink: @escaping (URL) -> Void) {
        self.feed = feed
        self.task = task
        self.deck = deck
        self.width = width
        self.sheet = sheet
        self.terminal = terminal
        self.showPanel = showPanel
        self.openOverview = openOverview
        self.connectionRetry = connectionRetry
        _selectedSession = selectedSession
        self.openDeepLink = openDeepLink
        _files = State(initialValue: TaskFilesTree(client: feed.client, issue: task.id))
    }

    private var work: WorkId { WorkId(task.id) }
    /// The Task as the Machines last read it, with this phone's pending changes.
    private var row: MobileTaskRow? { feed.row(work) }
    private var primarySession: String? { row?.primarySession ?? task.primarySession }
    private var session: String? { selectedSession ?? primarySession }
    private var sessionSeed: TranscriptSession? {
        taskSessions.first { $0.id == session }?.transcriptSession
    }
    private var sessionStream: SessionTranscriptStream? {
        session.map { feed.sessionChats.stream(for: $0, task: task.id) }
    }

    private var sheetStream: SessionTranscriptStream? {
        sheet.shownSession.map { feed.sessionChats.stream(for: $0.id, task: task.id) }
    }

    private var terminalTarget: String? {
        guard let stream = sessionStream, sessionSeed?.isHeadless != true,
              stream.model.session?.isHeadless != true else { return nil }
        return stream.sessionID
    }

    private var rawChatTerminal: TerminalLink? {
        guard deck.resting == .chat, let link = terminal.link, case .session = link.target else { return nil }
        return link
    }

    private var inSheet: Bool { sheet.top != nil }
    private var link: PendingChanges.Link { feed.pendingChanges.link }
    private var previewSession: String? {
        guard link == .connected else { return nil }
        if inSheet { return sheet.shownSession?.id }
        guard deck.resting == .chat, !deck.showingOverview, rawChatTerminal == nil else { return nil }
        return session
    }

    private var chatAsOf: String? {
        guard link != .connected, deck.resting == .chat, terminal.link == nil,
              let model = sessionStream?.model, model.receivedAt != nil else { return nil }
        return SessionChatView.staleTitle(for: model, session: sessionSeed)
    }
    private var mode: MobileCompanion { MobileCompanion(deck.mode, terminal: terminal) }
    private var filesAsOf: Date? {
        guard case .value(let listing) = files.listings[""] else { return nil }
        return listing.receivedAt
    }

    /// What `work.show`, `repo.path`, `run.show` and `flow.ls` add to the row.
    struct Details: Equatable {
        var link: URL?
        var repositoryPath: String?
        /// Where "Start from" can restart the primary Run.
        var steps: [String] = []
    }

    private struct DetailKey: Hashable {
        let machine: String?
        let run: RunStatus?
        let connection: Int
        let retry: Int
    }

    private var detailKey: DetailKey {
        DetailKey(machine: row?.primaryRun?.machine ?? row?.owner, run: row?.primaryRun?.status,
                  connection: connectionRetry, retry: retryDetails)
    }

    private struct SessionsKey: Hashable {
        let machine: String?
        let connection: Int?
    }

    var body: some View {
        let current = row
        ZStack {
            VStack(spacing: 0) {
                panelHeader(.chat, row: current)
                chatPanel.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(theme.palette.stage)
            .preference(key: MobilePanelAsOf.self, value: chatAsOf)
            .mobilePanel(.chat, in: deck, width: width, covered: inSheet)

            VStack(spacing: 0) {
                panelHeader(.companion, row: current)
                companion.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .background(theme.palette.stage)
            .mobilePanel(.companion, in: deck, width: width, covered: inSheet)
        }
        .sheet(isPresented: Binding(get: { inSheet }, set: { if !$0 { sheet.dismissAll() } })) {
            MobileSheetContainerView(stack: sheet, sessionModel: sheetStream?.model) { page in
                sheetPage(page)
            }
        }
        .confirmationDialog("Use terminal here?", isPresented: confirmingTerminal, titleVisibility: .visible,
                            presenting: terminal.confirming) { target in
            Button("Open terminal") {
                guard deck.resting == .chat, terminalTarget == target else { return }
                terminal.open(.session(target), client: client, task: task)
            }
            Button("Cancel", role: .cancel, action: terminal.close)
        } message: { _ in
            Text("Opening the terminal takes over the held terminal’s grid size while active.")
        }
        .confirmationDialog("Abandon \(current?.identifier ?? task.title)?", isPresented: $confirmingAbandon,
                            presenting: current) { row in
            Button("Abandon Work", role: .destructive) {
                feed.change(.workAbandon(work: work), issue: row.issue, verb: "abandoned")
            }
        } message: { _ in
            Text("Cancels the Work, closes its PRs and deletes its branches.")
        }
        .onChange(of: [session, sheet.shownSession?.id, previewSession], initial: true) {
            feed.sessionChats.show(deck: sessionStream, sheet: sheetStream, previewSessionID: previewSession)
        }
        // A conversation that begins while the screen shows takes the screen.
        .onChange(of: primarySession) { previous, next in
            if previous == nil, next != nil, deck.allowsHitTesting(.companion), mode == .mode(.brief), !inSheet {
                showPanel(.chat)
            }
        }
        .onChange(of: terminalTarget) { _, target in
            if case .session(let open) = terminal.link?.target, open != target { terminal.close() }
        }
        .task(id: SessionsKey(machine: current?.workspace?.machine ?? current?.owner,
                              connection: scenePhase == .active ? connectionRetry : nil)) {
            await watchSessions()
        }
        .task(id: detailKey) { await readDetails() }
    }

    private func panelHeader(_ panel: MobilePanelDeck.Panel, row: MobileTaskRow?) -> some View {
        let raw = panel == .chat ? rawChatTerminal : nil
        let chat = panel == .chat ? sessionStream : nil
        let name = panel == .chat ? (chat?.model.session ?? sessionSeed)?.headlessTitle ?? task.title : task.title
        return VStack(spacing: 0) {
            HStack(spacing: Spacing.xs) {
                Button(action: openOverview) {
                    Image(systemName: "square.grid.2x2").frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
                }
                .accessibilityLabel("Session Overview")
                .accessibilityIdentifier("task-overview")
                Button(action: openOverview) {
                    title(name)
                        .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Open Session Overview")
                if raw != nil {
                    Button("Back to Chat", systemImage: "bubble.left", action: terminal.close)
                        .labelStyle(.iconOnly)
                        .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
                }
                let menuChat = raw == nil ? chat : nil
                if row != nil || menuChat != nil {
                    metadata(row, chat: menuChat)
                        .frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
                }
            }
            .padding(.horizontal, Spacing.xs)
            if let machine = remoteMachine {
                Label("On \(machine)", systemImage: "desktopcomputer")
                    .font(Typography.meta)
                    .foregroundStyle(theme.palette.textSecondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Spacing.lg)
                    .padding(.bottom, Spacing.xs)
                    .accessibilityIdentifier("task-machine")
            }
        }
        .tint(theme.palette.text)
        .foregroundStyle(theme.palette.text)
    }

    private func title(_ text: String) -> some View {
        Text(verbatim: text)
            .font(Typography.textStrong)
            .lineLimit(2)
            .accessibilityAddTraits(.isHeader)
    }

    private var confirmingTerminal: Binding<Bool> {
        Binding(get: { terminal.confirming != nil }, set: { if !$0, terminal.confirming != nil { terminal.close() } })
    }

    /// Follow the Work's Sessions while the screen shows and the app is active.
    /// A lost link keeps the last list; the deck says the Machine is away.
    private func watchSessions() async {
        guard scenePhase == .active else { return }
        let watch = client.observeSessions(work: work, machine: row?.workspace?.machine ?? row?.owner)
        defer { watch.cancel() }
        do {
            for try await update in watch.updates {
                if let page = update.body { taskSessions = page.entries.map(TaskSession.init) }
            }
        } catch is CancellationError {
            return
        } catch {
            sessionsFailed(error)
        }
    }

    private func sessionsFailed(_ error: any Error) {
        guard !ServerLink.lostLink(error) else { return }
        feed.notices.post(Notice("Sessions couldn’t be read: \(machineConnectionMessage(error))",
                                 key: "task-sessions-\(task.id)"))
    }

    private func readDetails() async {
        var next = Details()
        let query = client.query
        let primary = row?.primaryRun
        workflow = .loading
        do {
            let detail = try await query.workDetail(task.id)
            try Task.checkCancellation()
            brief = .value(detail)
            next.link = detail.work.tracker?.url.flatMap(URL.init(string:))
        } catch {
            guard !Task.isCancelled else { return }
            brief = .failed(machineConnectionMessage(error))
        }
        if let repository = row?.lineage.last, let path = try? await query.repositoryPath(repository.rawValue) {
            next.repositoryPath = path
        }
        if let primary {
            let run: Run
            do {
                run = try await query.runShow(primary.status.id, work: work, machine: primary.machine)
                try Task.checkCancellation()
                workflow = .value(run)
            } catch {
                guard !Task.isCancelled else { return }
                workflow = .failed(machineConnectionMessage(error))
                details = next
                return
            }
            switch run.flow {
            case .named(let name):
                if let path = next.repositoryPath, let catalog = try? await query.graphCatalog(cwd: path),
                   let outline = catalog.first(where: { $0.name == name })?.workflow {
                    next.steps = Self.starts(outline.steps.filter { $0.kind != .breakpoint }.map(\.name))
                }
            case .ephemeral:
                next.steps = Self.starts(run.steps.map(\.name))
            }
        }
        if !Task.isCancelled { details = next }
    }

    private static func starts(_ names: [String]) -> [String] {
        var seen: Set<String> = [TaskGraph.start]
        return [TaskGraph.start] + names.filter { seen.insert($0).inserted }
    }

    private func run(_ row: MobileTaskRow, from step: String?) {
        feed.change(.runContinue(work: work, from: step), issue: row.issue, verb: "started")
    }

    private func pause(_ row: MobileTaskRow, stop: Bool) {
        guard let running = row.runningRun else { return }
        feed.change(.runPause(work: work, run: running.status.id, stop: stop, machine: running.machine),
                    issue: row.issue, verb: stop ? "interrupted" : "paused")
    }

    private func metadata(_ row: MobileTaskRow?, chat: SessionTranscriptStream?) -> some View {
        Menu {
            if let chat {
                ChatHeaderControls(model: chat.model)
                ChatLiveTailToggle(model: chat.model)
                if let target = terminalTarget {
                    Button("Use terminal here") {
                        if terminalTarget == target { terminal.confirm(target) }
                    }
                }
                if row != nil { Divider() }
            }
            if let row { taskMetadata(row) }
        } label: {
            Image(systemName: "ellipsis")
        }
        .menuOrder(.fixed)
        .accessibilityLabel("Work actions")
        .accessibilityIdentifier("task-metadata-menu")
    }

    @ViewBuilder
    private func taskMetadata(_ row: MobileTaskRow) -> some View {
        let issue = row.issue
        let pending = feed.pendingChanges.hasPendingRunControl(for: work)
        if feed.pendingChanges.acceptsChanges {
            if row.ended {
                Button("Reopen Work") {
                    feed.change(.workReopen(work: work), issue: issue, verb: "reopened")
                }
            } else {
                runItems(row, pending: pending)
                if !details.steps.isEmpty && row.unread == nil && row.runningRun == nil {
                    TaskStartFromMenu(steps: details.steps) { run(row, from: $0) }
                        .disabled(pending)
                }
                if row.runningRun != nil {
                    Button("Interrupt step") { pause(row, stop: true) }.disabled(pending)
                }
                if row.owned {
                    Button("Unassign Work") {
                        feed.change(.workUnassign(work: work), issue: issue, verb: "unassigned")
                    }
                } else {
                    Button("Claim Work") {
                        feed.change(.workClaim(work: work), issue: issue, verb: "claimed")
                    }
                }
                Button("Abandon Work…", role: .destructive) { confirmingAbandon = true }
            }
            Divider()
        }
        if let wave = feed.wave(of: work) {
            Button("Open owning Wave") { feed.wave = wave; showPanel(.list) }
        }
        Button("Copy Work ID") { UIPasteboard.general.string = row.identifier ?? row.id.rawValue }
        if let link = details.link {
            Button("Copy Work link") { UIPasteboard.general.url = link }
        }
        if let branch = row.workspace?.workspace.branch {
            Button("Copy branch") { UIPasteboard.general.string = branch }
        }
        if let pr = row.workspace?.workspace.pullRequest, let number = pr.number,
           let url = pr.url.flatMap(URL.init(string:)) {
            Link("Open PR #\(number)", destination: url)
        }
        TaskSessionPicker(sessions: taskSessions, sheet: sheet, open: openSession)
    }

    /// Run / Continue / Pause, Auto, Attend and Complete.
    @ViewBuilder
    private func runItems(_ row: MobileTaskRow, pending: Bool) -> some View {
        let issue = row.issue
        if let unread = row.unread {
            // The owner's execution is unknown, so nothing here starts or stops it.
            Text(unread).accessibilityIdentifier("task-actions-refusal")
        } else if ready.readyTarget(for: work) != nil {
            Button("Review checkpoint") { showPanel(.chat) }
                .accessibilityIdentifier("task-workflow-primary")
        } else if row.runningRun != nil {
            Button("Pause") { pause(row, stop: false) }.disabled(pending)
                .accessibilityIdentifier("task-workflow-primary")
        } else {
            Button(row.state == .stopped ? "Continue" : "Run") { run(row, from: nil) }.disabled(pending)
                .accessibilityIdentifier("task-workflow-primary")
        }
        Button(row.auto ? "Turn Auto off" : "Turn Auto on") {
            feed.change(.workAuto(work: work, auto: !row.auto, reason: nil, machine: nil),
                        issue: issue, verb: row.auto ? "taken off auto" : "put on auto")
        }
        .disabled(!row.auto && pending)
        .accessibilityIdentifier("task-auto")
        Button(row.attended ? "Unattend" : "Attend") {
            feed.change(.workAttend(work: work, attended: !row.attended, machine: nil),
                        issue: issue, verb: row.attended ? "left unattended" : "attended")
        }
        .accessibilityIdentifier("task-attend")
        Button("Complete Work") { feed.complete(row) }
            .accessibilityIdentifier("task-complete")
        Divider()
    }

    private func openSession(_ session: TaskSession) {
        if self.session != session.id { terminal.close() }
        selectedSession = session.id == primarySession ? nil : session.id
        showPanel(.chat)
    }

    private var workspace: WorkspaceIdentity? { row?.location ?? task.workspace }

    private var remoteMachine: String? {
        guard let id = workspace?.machineId,
              id != StructuredIdentity.prefixed(client.savedMachine.machineID, "home_") else { return nil }
        return feed.machineLabels[id] ?? id
    }

    private func replyTitle(_ address: TerminalAddress) -> MetaText {
        switch address {
        case .session(let id):
            return MetaText("Session", feed.sessionTitle(id))
        case .shell(let machine, let workspace, _):
            let source = row?.placements.first { $0.machine == machine }
            let branch = source?.execution.workspaces.first { $0.id == workspace }?.branch
            return MetaText("Shell", branch, feed.machineName(machine))
        }
    }

    private var chatPanel: some View {
        let raw = rawChatTerminal
        let visible = raw == nil && !inSheet && !deck.showingOverview && deck.allowsHitTesting(.chat)
        return ZStack {
            VStack(spacing: 0) {
                TerminalRecoveryView(replies: client.terminalReplies(for: task.id), title: replyTitle)
                if let stream = sessionStream {
                    chat(stream, seed: sessionSeed, visible: visible).id(stream.sessionID)
                } else if ready.readyTarget(for: work) != nil || ready.hasRecovery(for: work) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Spacing.md) {
                            CheckpointReceipts(feed: feed, visible: visible, work: work)
                            if let target = ready.readyTarget(for: work) {
                                ReadyCheckpointView(target: target, ready: ready)
                            }
                        }
                        .padding(Spacing.lg)
                    }
                } else {
                    StateView("No conversation yet")
                }
            }
            .visiblePane(raw == nil)
            .disabled(!visible)
            .onChange(of: visible, initial: true) { _, shown in
                if shown { ready.checkPending() }
            }

            if let raw {
                TerminalView(link: raw, replyTitle: replyTitle, openLink: openTerminalLink) {
                    deck.mode = .changes
                    showPanel(.companion)
                }
            }
        }
    }

    @ViewBuilder private var companion: some View {
        switch mode {
        case .mode(.brief):
            switch brief {
            case .loading: StateView("Reading brief…")
            case .failed(let message):
                StateView("Brief unavailable", sentence: message) {
                    Button("Retry") { retryDetails += 1 }.buttonStyle(LoopflowButtonStyle())
                }
            case .value(let detail):
                ScrollView {
                    VStack(alignment: .leading, spacing: Spacing.lg) {
                        if let sentence = row?.context ?? detail.execution?.sentence {
                            Text(verbatim: sentence).font(Typography.meta)
                        }
                        if detail.brief.isEmpty { StateView("No brief yet") }
                        else { MarkdownBlocks(source: detail.brief).textSelection(.enabled) }
                        if row?.primaryRun != nil {
                            Button("View Workflow") { deck.mode = .workflow }.buttonStyle(LoopflowButtonStyle())
                        }
                        ProofOfWorkStrip(revision: detailKey) { try await client.query.workProof(work: task.id) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Spacing.lg)
                }
                .refreshable { retryDetails += 1 }
            }
        case .mode(.changes):
            TaskChangesView(client: client, task: task, machine: workspace?.machineId, sheet: sheet,
                            reportsAsOf: link != .connected && deck.resting == .companion,
                            connectionRetry: connectionRetry)
                .id(workspace)
        case .mode(.files):
            TaskFilesTreeView(tree: files, path: "", open: sheet.present)
                .preference(key: MobilePanelAsOf.self, value: link != .connected && deck.resting == .companion
                            ? MobileConnectionLine.asOf(filesAsOf) : nil)
                .task(id: scenePhase == .active ? connectionRetry : nil) {
                    guard scenePhase == .active else { return }
                    if !files.listings.isEmpty { await files.reload() }
                    await files.follow()
                }
        case .mode(.workflow):
            MobileWorkflowView(query: client.query, work: work, machine: detailKey.machine,
                               primary: detailKey.run?.id, current: workflow, retry: { retryDetails += 1 },
                               waiting: ready.readyTarget(for: work), open: { id in
                if let id { selectedSession = id }
                showPanel(.chat)
            })
            .id(detailKey)
        case .mode(.pages):
            let current = row
            if let placement = current?.workspace {
                let address = WorkspaceAddress(workspace: placement.workspace.id, machine: placement.machine)
                let checkpoints = current?.placements.first { $0.machine == address.machine }?.execution.checkpoints ?? []
                CompanionPages(query: client.query, address: address, checkpoints: checkpoints,
                               requested: $requestedPage, message: machineConnectionMessage) { path, html in
                    MobileReviewPage(html: html, path: path, comments: reviewComments, client: client, openDeepLink: openDeepLink)
                }
                .id(address).id(connectionRetry)
                .buttonStyle(LoopflowButtonStyle())
            } else if let message = current?.unread {
                StateView("Pages unavailable", sentence: message) {
                    Button("Retry") { Task { await feed.refresh() } }.buttonStyle(LoopflowButtonStyle())
                }
            } else { StateView("No Workspace yet") }
        case .shell:
            if deck.resting == .companion, let link = terminal.link {
                TerminalView(link: link, replyTitle: replyTitle, openLink: openTerminalLink) {
                    terminal.close()
                    deck.mode = .changes
                }
            }
        }
    }

    private func openTerminalLink(_ link: TerminalHyperlink) {
        switch link {
        case .file(let file):
            guard let workspace else {
                feed.notices.post(Notice("No Workspace yet.", key: "terminal-link"))
                return
            }
            guard let page = MobileSheetStack.Page(fileReference: file.path, checkout: workspace.worktree,
                                                   line: file.line) else {
                feed.notices.post(Notice(Notice.outsideWorkspace, key: "terminal-link"))
                return
            }
            sheet.present(page)
        case .work(let url):
            openDeepLink(url)
        case .defaultApp(let url):
            feed.notices.post(Notice(terminalLink: url) { [openURL] in openURL($0) })
        case .externalScheme(let url):
            feed.notices.post(Notice(TerminalHyperlink.externalSchemeMessage(for: url), key: "terminal-link"))
        case .refused(let reason):
            feed.notices.post(Notice(reason, key: "terminal-link"))
        }
    }

    private func chat(_ stream: SessionTranscriptStream, seed: TranscriptSession?, visible: Bool) -> some View {
        let details = _details
        let initialDirectory = task.workspace?.worktree
        return SessionChatContainerView(feed: feed, stream: stream, session: seed,
            machine: row?.owner ?? workspace?.machineId, checkout: workspace?.worktree,
            directory: { details.wrappedValue.repositoryPath ?? initialDirectory },
            pullRequest: row?.workspace?.workspace.pullRequest?.url.flatMap(URL.init(string:)),
            openFile: { page in
                if inSheet { sheet.push(page) }
                else { sheet.present(page) }
            }, openDeepLink: openDeepLink, reviewComments: reviewComments,
            readPage: { path, maxBytes in
                try await client.file(task: task.id, path: path, maxBytes: maxBytes)
            },
            openPage: { path in
                if inSheet { sheet.push(.reviewPage(path: path)) }
                else {
                    requestedPage = path
                    deck.mode = .pages
                    showPanel(.companion)
                }
            }, readPatch: { before, after in
                try await client.query.workDiff(work: work, base: before, head: after, machine: workspace?.machineId)
            }, visible: visible)
    }

    @ViewBuilder private func sheetPage(_ page: MobileSheetStack.Page) -> some View {
        switch page {
        case .fileReference(let path, let line):
            SessionFileReferenceView(client: client, task: task, sheet: sheet, path: path, line: line,
                                     machine: workspace?.machineId)
        case .file(let path, let line):
            TaskFileView(client: client, task: task, path: path, line: line)
        case .reviewPage(let path):
            TaskFileView(client: client, task: task, path: path, comments: reviewComments, openDeepLink: openDeepLink)
        case .diff(let path, let line):
            TaskDiffView(client: client, task: task, path: path, line: line, sheet: sheet, machine: workspace?.machineId)
        case .directory(let path):
            TaskFilesTreeView(tree: files, path: path, open: sheet.push)
        case .headlessSessions:
            HeadlessSessionList(sessions: taskSessions, sheet: sheet)
        case .headlessSession(let session):
            if let sheetStream {
                chat(sheetStream, seed: session.transcriptSession, visible: true)
                    .id(session.id)
                    .onAppear { ready.checkPending() }
            }
        }
    }
}

private extension View {
    func visiblePane(_ visible: Bool) -> some View {
        opacity(visible ? 1 : 0).allowsHitTesting(visible).accessibilityHidden(!visible)
    }
}

/// Keep the Task menu short while giving every recorded headless Session a route to Chat.
struct TaskSessionPicker: View {
    let sessions: [TaskSession]
    let sheet: MobileSheetStack
    let open: (TaskSession) -> Void

    var body: some View {
        let headless = sessions.headlessSessions(forMenu: true)
        ForEach(sessions.filter(\.interactive)) { session in
            Button("Open \(session.title)") { open(session) }
        }
        if !headless.isEmpty {
            Section("Headless Sessions") {
                ForEach(headless) { session in
                    Button(session.headlessLabel) { sheet.present(.headlessSession(session)) }
                }
                Button("All Sessions…") { sheet.present(.headlessSessions) }
            }
        }
    }
}

struct HeadlessSessionList: View {
    let sessions: [TaskSession]
    let sheet: MobileSheetStack

    var body: some View {
        List(sessions.headlessSessions()) { session in
            Button(session.headlessLabel) { sheet.push(.headlessSession(session)) }
        }
        .listStyle(.plain)
    }
}

private extension TaskSession {
    var headlessLabel: String { "\(title) · \(completedAt == nil ? "Headless" : "Ended")" }
}

/// Files the Task changed from its base, each opening its diff. It reads
/// again when the Task's checkout moves to another Machine.
struct TaskChangesView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let machine: String?
    let sheet: MobileSheetStack
    let reportsAsOf: Bool
    let connectionRetry: Int
    @Environment(\.theme) private var theme
    @State private var changes = Loaded<TaskChangesSnapshot?>.loading
    @State private var receivedAt: Date?

    var body: some View {
        Group {
            switch changes {
            case .value(nil):
                StateView("No Workspace yet") {
                    Button("Retry") { Task { await load() } }.buttonStyle(LoopflowButtonStyle())
                }
            case .loading: ProgressView()
            case .failed(let message):
                StateView("Changes unavailable", sentence: message) {
                    Button("Retry") { Task { await load() } }.buttonStyle(LoopflowButtonStyle())
                }
            case .value(let changes?):
                List {
                    ProofOfWorkStrip(revision: receivedAt.map { String($0.timeIntervalSinceReferenceDate) } ?? "") {
                        try await client.query.workProof(work: task.id)
                    }
                    .id(task.id)
                    .listRowBackground(theme.palette.stage)
                    if changes.files.isEmpty {
                        Text("No changes yet").foregroundStyle(theme.palette.textSecondary)
                            .listRowBackground(theme.palette.stage)
                    }
                    ForEach(changes.files) { file in
                        Button {
                            sheet.present(.diff(path: file.path))
                        } label: {
                            VStack(alignment: .leading, spacing: Spacing.xs) {
                                Text((file.path as NSString).lastPathComponent)
                                    .font(Typography.textStrong)
                                    .foregroundStyle(theme.palette.text)
                                Text(detail(file))
                                    .font(Typography.meta)
                                    .foregroundStyle(theme.palette.textSecondary)
                                    .lineLimit(2)
                            }
                        }
                        .listRowBackground(theme.palette.stage)
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .refreshable { await load() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.stage)
        .preference(key: MobilePanelAsOf.self, value: reportsAsOf ? MobileConnectionLine.asOf(receivedAt) : nil)
        .task(id: [machine, String(connectionRetry)]) { await load() }
    }

    private func load() async {
        do {
            let snapshot = try await client.query.workChanges(work: WorkId(task.id), machine: machine)
            try Task.checkCancellation()
            changes = .value(snapshot)
            receivedAt = .now
        } catch let refusal as ServerError where refusal.notStarted {
            guard !Task.isCancelled else { return }
            changes = .value(nil)
            receivedAt = .now
        } catch {
            guard !Task.isCancelled else { return }
            changes = .failed(machineConnectionMessage(error))
            receivedAt = nil
        }
    }

    private func detail(_ file: TaskChangedFile) -> String {
        let folder = (file.path as NSString).deletingLastPathComponent
        let state = file.untracked ? "new" : file.unstaged || file.staged ? "uncommitted" : "committed"
        return folder.isEmpty ? state : "\(folder) · \(state)"
    }
}

/// Code that scrolls both ways and starts at the top left, as the states beside it do.
/// A two-axis scroll view centres content shorter or narrower than itself.
private struct CodeScroll<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        GeometryReader { proxy in
            ScrollView([.vertical, .horizontal]) {
                content.frame(minWidth: proxy.size.width, minHeight: proxy.size.height, alignment: .topLeading)
            }
        }
    }
}

/// One file as it stands in the Task's checkout.
struct TaskFileView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let path: String
    var line: Int? = nil
    var comments: ReviewComments? = nil
    var openDeepLink: ((URL) -> Void)? = nil
    @Environment(\.theme) private var theme
    @State private var file = Loaded<TaskFileSnapshot>.loading

    var body: some View {
        Group {
            switch file {
            case .loading: ProgressView()
            case .failed(let message):
                StateView("Couldn’t load", sentence: message) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(let file):
                if let content = file.content {
                    if let comments, let openDeepLink,
                       content.contains(ReviewPageBridge.stamp) {
                        MobileReviewPage(html: content, path: path, comments: comments, client: client, openDeepLink: openDeepLink)
                    } else {
                        source(content)
                    }
                } else {
                    StateView(file.state.title)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.stage)
        .task { await load() }
    }

    private func source(_ content: String) -> some View {
        ScrollViewReader { proxy in
            CodeScroll {
                Group {
                    if let line, let parts = Self.around(line, in: content) {
                        VStack(alignment: .leading, spacing: 0) {
                            if !parts.before.isEmpty { Text(verbatim: parts.before) }
                            Text(verbatim: parts.line.isEmpty ? " " : parts.line)
                                .background(theme.palette.surfaceMuted)
                                .id(line)
                            if !parts.after.isEmpty { Text(verbatim: parts.after) }
                        }
                        .task(id: line) { proxy.scrollTo(line, anchor: .topLeading) }
                    } else {
                        Text(verbatim: content)
                    }
                }
                .font(Typography.mono)
                .foregroundStyle(theme.palette.text)
                .textSelection(.enabled)
                .padding(Spacing.md)
            }
        }
    }

    private static func around(_ line: Int, in content: String) -> (before: String, line: String, after: String)? {
        let lines = content.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        guard lines.indices.contains(line - 1) else { return nil }
        return (lines.prefix(line - 1).joined(separator: "\n"), String(lines[line - 1]),
                lines.dropFirst(line).joined(separator: "\n"))
    }

    private func load() async {
        do { file = .value(try await client.file(task: task.id, path: path)) } catch {
            file = .failed(machineConnectionMessage(error))
        }
    }
}

struct TaskDiffView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let path: String
    let line: Int?
    let sheet: MobileSheetStack
    let machine: String?
    @Environment(\.theme) private var theme
    @State private var diff = Loaded<Patch>.loading

    private struct Patch {
        let rows: [(text: Substring, kind: PatchLineKind)]
        let target: Int?
        let binary: Bool
        let truncated: Bool
    }

    var body: some View {
        Group {
            switch diff {
            case .loading: ProgressView()
            case .failed(let message):
                StateView("Couldn’t load", sentence: message) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(let diff) where diff.binary:
                StateView("Binary file")
            case .value(let diff):
                ScrollViewReader { proxy in
                    CodeScroll {
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(diff.rows.indices, id: \.self) { index in
                                let row = diff.rows[index]
                                Text(verbatim: row.text.isEmpty ? " " : String(row.text))
                                    .font(Typography.mono)
                                    .foregroundStyle(theme.palette.text)
                                    .padding(.horizontal, Spacing.md)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .background(tint(row.kind))
                            }
                            if diff.truncated {
                                Text("The rest of this diff is too long to show.")
                                    .font(Typography.meta)
                                    .foregroundStyle(theme.palette.textSecondary)
                                    .padding(Spacing.md)
                            }
                        }
                        .task {
                            if let target = diff.target { proxy.scrollTo(target, anchor: .topLeading) }
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.stage)
        .task { await load() }
    }

    private func load() async {
        do {
            let snapshot = try await client.query.workDiff(work: WorkId(task.id), path: path, machine: machine)
            guard !Task.isCancelled else { return }
            let rows = snapshot.binary ? [] : Self.lines(snapshot.patch)
            let target = line.flatMap { Self.rowIndex(forNewLine: $0, in: rows) }
            if let line, target == nil {
                sheet.replace(.diff(path: path, line: line), with: .file(path: path, line: line))
                return
            }
            diff = .value(Patch(rows: rows, target: target, binary: snapshot.binary, truncated: snapshot.truncated))
        } catch {
            diff = .failed(machineConnectionMessage(error))
        }
    }

    static func lines(_ patch: String) -> [(text: Substring, kind: PatchLineKind)] {
        var inHunk = false
        // Git delimits rows with LF. Swift treats CRLF as one character.
        return patch.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "\n" || $0 == "\r\n" }).map {
            ($0, PatchLineKind.next($0, inHunk: &inHunk))
        }
    }

    static func rowIndex(forNewLine line: Int, in rows: [(text: Substring, kind: PatchLineKind)]) -> Int? {
        var next = 0
        for (index, row) in rows.enumerated() {
            switch row.kind {
            case .hunk:
                next = ReviewDiff.hunkSpan(String(row.text)).new
                if next > line { return nil }
            case .added, .context:
                // Git's no-newline marker and the final empty split consume no line.
                guard row.text.first == "+" || row.text.first == " " else { continue }
                if next == line { return index }
                next += 1
            default:
                continue
            }
        }
        return nil
    }

    private func tint(_ kind: PatchLineKind) -> Color {
        switch kind {
        case .added: theme.palette.successTone.fill
        case .removed: theme.palette.failureTone.fill
        case .hunk: theme.palette.surface
        case .header, .context: .clear
        }
    }
}
