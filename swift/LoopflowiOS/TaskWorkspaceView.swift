import Loopflow
import LoopflowMobile
import SwiftUI

/// The Task's two panels share one reading, one files tree and one detail sheet.
struct TaskWorkspaceView: View {
    let client: RemoteMobileClient
    let feed: TaskFeed
    let ready: MobileReadyFeed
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
    @State private var reviewComments = ReviewComments()
    @Environment(\.theme) private var theme
    @Environment(\.scenePhase) private var scenePhase
    @State private var confirmingAbandon = false
    @State private var terminalDrafts: [String: String] = [:]
    @State private var outline: WorkflowOutline?
    @State private var checkoutPane = CheckoutPane.changes
    @State private var openedFiles = false
    @State private var shellDraft = ""
    /// The Task as the Machine last read it.
    @State private var reading = Loaded<Reading>.loading
    @State private var lastRow: RoadmapTask?
    /// The conversation the Machine running the Task names, when the list's row named none.
    @State private var begun: String?
    @State private var files: TaskFilesTree

    init(client: RemoteMobileClient, feed: TaskFeed, ready: MobileReadyFeed, task: MobileTask, deck: MobilePanelDeck, width: CGFloat,
         sheet: MobileSheetStack, terminal: MobileTerminal, showPanel: @escaping (MobilePanelDeck.Panel) -> Void,
         openOverview: @escaping () -> Void, connectionRetry: Int,
         selectedSession: Binding<String?>, openDeepLink: @escaping (URL) -> Void) {
        self.client = client
        self.feed = feed
        self.ready = ready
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
        _files = State(initialValue: TaskFilesTree(client: client, issue: task.id))
    }

    private enum CheckoutPane: String, CaseIterable, Identifiable {
        case changes = "Changes", files = "Files", shell = "Shell"
        var id: Self { self }
    }

    private var primarySession: String? { task.primarySession ?? begun }
    private var session: String? { selectedSession ?? primarySession }
    private var taskSessions: [TaskSession] {
        guard case .value(let current) = reading else { return [] }
        return current.work.sessions
    }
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
    private var checkoutSelection: CheckoutPane { terminal.link?.target == .shell ? .shell : checkoutPane }
    private var filesAsOf: Date? {
        guard case .value(let listing) = files.listings[""] else { return nil }
        return listing.receivedAt
    }

    var body: some View {
        let current = patchedReading
        ZStack {
            VStack(spacing: 0) {
                panelHeader(.chat, reading: current)
                stage { chatPanel }
            }
            .background(theme.palette.desk)
            .preference(key: MobilePanelAsOf.self, value: chatAsOf)
            .mobilePanel(.chat, in: deck, width: width, covered: inSheet)

            VStack(spacing: 0) {
                panelHeader(.checkout, reading: current)
                stage { checkoutPanel }
            }
            .background(theme.palette.desk)
            .mobilePanel(.checkout, in: deck, width: width, covered: inSheet)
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
        .confirmationDialog("Abandon \(current?.1.task.identifier ?? task.id)?", isPresented: $confirmingAbandon,
                            presenting: current?.1) { row in
            Button("Abandon Task", role: .destructive) {
                let issue = row.task.identifier
                feed.change(.abandon(task: issue), issue: issue, verb: "abandoned",
                            write: .taskAbandon(directory: row.task.repo, issue: issue))
            }
        } message: { _ in
            Text("Cancels the Task, closes its PRs and deletes its branches.")
        }
        .onChange(of: [session, sheet.shownSession?.id, previewSession], initial: true) {
            feed.sessionChats.show(deck: sessionStream, sheet: sheetStream, previewSessionID: previewSession)
        }
        .onChange(of: begun) { _, begun in
            if begun != nil, deck.allowsHitTesting(.checkout), checkoutSelection == .changes, !inSheet {
                showPanel(.chat)
            }
        }
        .onChange(of: terminalTarget) { _, target in
            if case .session(let open) = terminal.link?.target, open != target { terminal.close() }
        }
        .task(id: scenePhase == .active ? connectionRetry : nil) {
            guard scenePhase == .active else { return }
            async let files: Void = files.follow()
            await watchTask()
            await files
        }
        .task(id: current?.0.work.graph == nil ? current?.1.graphName : nil) {
            outline = nil
            if let (_, row, _) = current, current?.0.work.graph == nil, let name = row.graphName {
                let catalog = try? await client.query.graphCatalog(cwd: row.task.repo)
                if !Task.isCancelled { outline = catalog?.first { $0.name == name }?.workflow }
            }
        }
    }

    /// One 44 pt instrument line: Overview grid, the Task's spine pill, the `...` menu.
    private func panelHeader(_ panel: MobilePanelDeck.Panel, reading: (Reading, RoadmapTask, TaskActions)?) -> some View {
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
                    HStack(spacing: Spacing.sm) {
                        Rectangle().fill(theme.palette.accentInk).frame(width: 2, height: 16)
                        title(name)
                    }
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
                if reading != nil || menuChat != nil {
                    metadata(reading, chat: menuChat)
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
        .background(theme.palette.desk)
    }

    /// A panel body lit on the Stage inside the Desk.
    private func stage<Content: View>(@ViewBuilder _ content: () -> Content) -> some View {
        content()
            .background(theme.palette.stage)
            .clipShape(RoundedRectangle(cornerRadius: CornerRadius.pane))
            .overlay(RoundedRectangle(cornerRadius: CornerRadius.pane).strokeBorder(theme.palette.stageEdge, lineWidth: 1))
            .padding(.horizontal, Spacing.xs)
            .padding(.bottom, Spacing.xs)
    }

    private func title(_ text: String) -> some View {
        Text(verbatim: text)
            .font(Typography.textStrong)
            .lineLimit(2)
            .accessibilityAddTraits(.isHeader)
    }

    private var patchedReading: (Reading, RoadmapTask, TaskActions)? {
        guard case .value(let reading) = reading, let rawRow = reading.row else { return nil }
        let row = feed.pendingChanges.apply(to: [rawRow], readAt: reading.readAt).first ?? rawRow
        let actions = reading.actions(for: row, outline: outline,
                                      autoPending: feed.pendingChanges.autoRequest(for: row.task.identifier))
        return (reading, row, actions)
    }

    private var confirmingTerminal: Binding<Bool> {
        Binding(get: { terminal.confirming != nil }, set: { if !$0, terminal.confirming != nil { terminal.close() } })
    }

    /// What a Machine read of one Task: its work (the Graph it took up and
    /// its Sessions), its row, and its auto mark.
    struct Reading: Equatable {
        let work: TaskOverview
        let row: RoadmapTask?
        let execution: TaskExecution?
        let readAt: Revisions?

        func actions(for row: RoadmapTask, outline: WorkflowOutline? = nil, autoPending: Bool? = nil) -> TaskActions {
            TaskActions(work: work, row: row, execution: execution, outline: outline, autoPending: autoPending)
        }
    }

    /// Follow the Task's reading while the screen shows and the app is active.
    /// A brief link loss can resume the same reading. The deck handles outages.
    private func watchTask() async {
        guard scenePhase == .active else { return }
        let watch = client.observeTask(issue: task.id)
        let key = "task-\(task.id)"
        defer {
            watch.cancel()
            feed.pendingChanges.ended(key)
        }
        do {
            for try await frame in watch.updates {
                let next = Self.reading(in: frame, task: task.id)
                reading = next
                if case .value(let value) = next {
                    if let row = value.row { lastRow = row }
                    feed.pendingChanges.read(key, Loopflow.Reading.available(value.work, readAt: value.readAt))
                }
                await openConversation()
            }
        } catch is CancellationError {
            return
        } catch {
            reading = .failed(machineConnectionMessage(error))
        }
    }

    /// A Task whose row named no conversation gets one here once the Machine
    /// running it names its primary. A reading that lists none yet asks nothing.
    private func openConversation() async {
        guard task.primarySession == nil, begun == nil else { return }
        do {
            begun = try await Self.conversation(after: reading) { [client, id = task.id] in
                try await client.primarySession(task: id)
            }
        } catch {
            guard !ServerLink.lostLink(error) else { return }
            feed.notices.post(Notice("The conversation couldn’t be opened: \(machineConnectionMessage(error))",
                                     key: "task-conversation-\(task.id)"))
        }
    }

    /// The conversation to open after `reading`: once it lists a Session, the
    /// primary one the Machine running the Task names.
    static func conversation(after reading: Loaded<Reading>,
                             primary: () async throws -> String?) async throws -> String? {
        guard case .value(let reading) = reading, !reading.work.sessions.isEmpty else { return nil }
        return try await primary()
    }

    /// One frame of the Task's reading.
    static func reading(in frame: RawJSON, task: String) -> Loaded<Reading> {
        do {
            let scope = WorkScope(repo: nil, headless: false, task: task, activity: nil, taskListWave: nil)
            let frame = try WorkFrame.decode(part: .task, scope: scope, sequence: 0, line: frame.bytes)
            guard case .task(let part?) = frame.content else {
                return .failed(frame.unavailable ?? "Task reading is unavailable")
            }
            return .value(Reading(work: part.work, row: part.row, execution: part.execution, readAt: frame.readAt))
        } catch {
            return .failed(error.localizedDescription)
        }
    }

    private func run(_ row: RoadmapTask, from step: String?, arrival: String? = nil) {
        let issue = row.task.identifier
        feed.change(.run(task: issue), issue: issue, verb: "started",
                    write: .taskRun(directory: row.task.repo, issue: issue, graph: nil, from: step, agent: nil,
                                    approve: false, atArrival: arrival, decision: nil, reason: nil))
    }

    private func pause(_ row: RoadmapTask) {
        feed.pendingChanges.pause(issue: row.task.identifier, directory: row.task.repo, notices: feed.notices, show: nil) {
            await feed.refresh()
        }
    }

    private func metadata(_ reading: (Reading, RoadmapTask, TaskActions)?, chat: SessionTranscriptStream?) -> some View {
        Menu {
            if let chat {
                ChatHeaderControls(model: chat.model)
                ChatLiveTailToggle(model: chat.model)
                if let target = terminalTarget {
                    Button("Use terminal here") {
                        if terminalTarget == target { terminal.confirm(target) }
                    }
                }
                if reading != nil { Divider() }
            }
            if let (_, row, actions) = reading { taskMetadata(row, actions) }
        } label: {
            Image(systemName: "ellipsis")
        }
        .menuOrder(.fixed)
        .accessibilityLabel("Task actions")
        .accessibilityIdentifier("task-metadata-menu")
    }

    @ViewBuilder
    private func taskMetadata(_ row: RoadmapTask, _ actions: TaskActions) -> some View {
        let (issue, directory) = (row.task.identifier, row.task.repo)
        let pending = feed.pendingChanges.controlRequest(for: issue) != nil
        if feed.pendingChanges.acceptsChanges {
            if !row.isCompleted { workflowItems(row, actions, pending: pending) }
            if row.isCompleted {
                Button("Reopen Task") {
                    feed.change(.reopen(task: issue), issue: issue, verb: "reopened",
                                write: .taskReopen(directory: directory, issue: issue))
                }
            } else {
                if !actions.steps.isEmpty {
                    TaskStartFromMenu(steps: actions.steps) { run(row, from: $0) }
                        .disabled(!actions.canStartFrom || pending)
                }
                if actions.control?.action == .pause {
                    Button("Interrupt step") {
                        feed.change(.interrupt(task: issue), issue: issue, verb: "interrupted",
                                    write: .taskInterrupt(directory: directory, issue: issue))
                    }
                        .disabled(pending)
                } else if actions.canPause {
                    Button("Pause") { pause(row) }.disabled(pending)
                }
                if row.isUnassigned {
                    Button("Claim Task") {
                        feed.change(.claim(task: issue, owner: nil), issue: issue, verb: "claimed",
                                    write: .taskClaim(directory: directory, issue: issue))
                    }
                } else {
                    Button("Unassign Task") {
                        feed.change(.unassign(task: issue), issue: issue, verb: "unassigned",
                                    write: .taskUnassign(directory: directory, issue: issue))
                    }
                }
                Button("Abandon…", role: .destructive) { confirmingAbandon = true }
            }
            Divider()
        }
        Menu("Move to Wave") {
            Button("No Wave") { move(row, to: nil) }.disabled(row.task.areaId == nil)
            ForEach(feed.waves.filter { $0.repo == row.task.repo }) { wave in
                Button(wave.displayName) { move(row, to: wave.id) }.disabled(wave.id == row.task.areaId)
            }
        }
        if let wave = row.task.areaId {
            Button("Open owning Wave") { feed.wave = wave; showPanel(.list) }
        }
        Button("Copy Task ID") { UIPasteboard.general.string = row.task.identifier }
        if let link = row.reference.issueUrl {
            Button("Copy Task link") { UIPasteboard.general.url = link }
        }
        if let branch = row.reference.workspace?.branch {
            Button("Copy branch") { UIPasteboard.general.string = branch }
        }
        if let pr = row.pr?.publication?.github { Link("Open PR #\(pr.number)", destination: pr.url) }
        TaskSessionPicker(sessions: taskSessions, sheet: sheet, open: openSession)
    }

    /// Run / Continue / Pause, Auto and Complete: the controls the header bar used to carry.
    @ViewBuilder
    private func workflowItems(_ row: RoadmapTask, _ actions: TaskActions, pending: Bool) -> some View {
        let (issue, directory) = (row.task.identifier, row.task.repo)
        if let control = actions.control {
            switch control.action {
            case .run, .continue:
                Button(control.action == .continue ? "Continue" : control.label) { run(row, from: nil, arrival: actions.breakpointArrival) }
                    .disabled(pending || actions.primaryRefusal != nil)
                    .accessibilityIdentifier("task-workflow-primary")
            case .pause:
                Button("Pause") { pause(row) }.disabled(pending || actions.primaryRefusal != nil)
                    .accessibilityIdentifier("task-workflow-primary")
            case .pausing, .wait, .done:
                Text(control.label)
            }
        }
        if let auto = actions.auto {
            Button(auto == .on ? "Turn Auto off" : "Turn Auto on") {
                if auto == .on {
                    feed.change(.auto(task: issue, on: false), issue: issue, verb: "taken off auto",
                                write: .taskAutoOff(directory: directory, issue: issue))
                } else {
                    feed.change(.auto(task: issue, on: true), issue: issue, verb: "put on auto",
                                write: .taskAutoOn(directory: directory, issue: issue))
                }
            }
            .disabled((auto != .on && pending) || actions.autoRefusal != nil)
            .accessibilityIdentifier("task-auto")
        }
        Button("Complete Task") { feed.complete(issue: issue, directory: directory) }
            .accessibilityIdentifier("task-complete")
        if let reason = actions.primaryRefusal ?? actions.autoRefusal {
            Text(reason).accessibilityIdentifier("task-actions-refusal")
        }
        Divider()
    }

    private func openSession(_ session: TaskSession) {
        if self.session != session.id { terminal.close() }
        selectedSession = session.id == primarySession ? nil : session.id
        showPanel(.chat)
    }

    private func move(_ row: RoadmapTask, to wave: String?) {
        let issue = row.task.identifier
        feed.change(.move(task: issue, wave: wave), issue: issue, verb: "moved",
                    write: .taskMove(directory: row.task.repo, issue: issue, wave: wave, machine: nil))
    }

    private var workspace: WorkspaceIdentity? { lastRow?.reference.workspace?.identity ?? task.workspace }

    private var remoteMachine: String? {
        guard let id = workspace?.machineId,
              id != StructuredIdentity.prefixed(client.savedMachine.machineID, "home_") else { return nil }
        return lastRow?.reference.workspace?.machineLabel ?? id
    }

    private var chatPanel: some View {
        let raw = rawChatTerminal
        return ZStack {
            Group {
                if let stream = sessionStream {
                    chat(stream, seed: sessionSeed).id(stream.sessionID)
                } else {
                    StateView("No conversation yet", sentence: "Run the Task to start one.")
                }
            }
            .visiblePane(raw == nil)
            .disabled(raw != nil || inSheet || deck.showingOverview || deck.resting != .chat)

            if let raw, case .session(let session) = raw.target {
                TerminalView(link: raw, draft: Binding(
                    get: { terminalDrafts[session] ?? "" }, set: { terminalDrafts[session] = $0 }
                )) {
                    checkoutPane = .changes
                    showPanel(.checkout)
                }
            }
        }
    }

    private var checkoutPanel: some View {
        VStack(spacing: 0) {
            Picker("Checkout", selection: Binding(get: { checkoutSelection }, set: { pane in
                if pane == .shell { terminal.open(.shell, client: client, task: task) }
                else {
                    terminal.close()
                    checkoutPane = pane
                    if pane == .files { openedFiles = true }
                }
            })) {
                ForEach(CheckoutPane.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.sm)

            ZStack {
                let reportsAsOf = link != .connected && deck.resting == .checkout
                TaskChangesView(client: client, task: task, machine: workspace?.machineId, sheet: sheet,
                                link: link, reportsAsOf: reportsAsOf && checkoutSelection == .changes,
                                connectionRetry: connectionRetry)
                    .visiblePane(checkoutSelection == .changes)
                if openedFiles {
                    TaskFilesTreeView(tree: files, path: "", link: link, open: sheet.present)
                        .preference(key: MobilePanelAsOf.self, value: reportsAsOf && checkoutSelection == .files
                                    ? MobileConnectionLine.asOf(filesAsOf) : nil)
                        .onChange(of: connectionRetry) { Task { await files.reload() } }
                        .visiblePane(checkoutSelection == .files)
                }
                if deck.resting == .checkout, let link = terminal.link, link.target == .shell {
                    TerminalView(link: link, draft: $shellDraft) {
                        terminal.close()
                        checkoutPane = .changes
                    }
                }
            }
        }
    }

    private func chat(_ stream: SessionTranscriptStream, seed: TranscriptSession?) -> some View {
        let row = _lastRow
        let initialDirectory = task.workspace?.worktree
        let work = WorkId(task.id)
        return SessionChatContainerView(notices: feed.notices, stream: stream, session: seed,
            machine: lastRow?.ownerMachineId ?? workspace?.machineId, checkout: workspace?.worktree,
            directory: { row.wrappedValue?.task.repo ?? initialDirectory },
            pullRequest: lastRow?.pr?.publication?.github?.url ?? lastRow?.reference.pullRequest?.url,
            link: link, openFile: { path in
                if inSheet { sheet.push(.fileReference(path: path)) }
                else { sheet.present(.fileReference(path: path)) }
            }, openDeepLink: openDeepLink, reviewComments: reviewComments,
            readPage: { path, maxBytes in
                try await client.query.taskFile(issue: task.id, path: path, maxBytes: maxBytes)
            },
            openPage: { path in
                if inSheet { sheet.push(.reviewPage(path: path)) }
                else { sheet.present(.reviewPage(path: path)) }
            }, readPatch: { before, after in
                try await client.query.taskDiff(issue: task.id, path: nil, base: before, head: after)
            }, readyCheckpoint: link == .connected ? ready.readyTarget(for: work) : nil,
            checkpoint: (submit: { value, target, id in
                guard feed.pendingChanges.link == .connected, ready.canReply(to: target) else {
                    throw RegistryQueryError("Wait for a live report of this checkpoint.")
                }
                return try await client.reply(value, to: target, requestID: id)
            }, read: client.checkpointOutcome))
    }

    @ViewBuilder private func sheetPage(_ page: MobileSheetStack.Page) -> some View {
        switch page {
        case .fileReference(let path):
            SessionFileReferenceView(client: client, task: task, sheet: sheet, path: path)
        case .file(let path, let line):
            TaskFileView(client: client, task: task, path: path, line: line)
        case .reviewPage(let path):
            TaskFileView(client: client, task: task, path: path, comments: reviewComments, openDeepLink: openDeepLink)
        case .diff(let path):
            TaskDiffView(client: client, task: task, path: path)
        case .directory(let path):
            TaskFilesTreeView(tree: files, path: path, link: link, open: sheet.push)
        case .headlessSessions:
            HeadlessSessionList(sessions: taskSessions, sheet: sheet)
        case .headlessSession(let session):
            if let sheetStream { chat(sheetStream, seed: session.transcriptSession).id(session.id) }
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
    let link: PendingChanges.Link
    let reportsAsOf: Bool
    let connectionRetry: Int
    @Environment(\.theme) private var theme
    @State private var changes = Loaded<TaskChangesSnapshot>.loading
    @State private var notStarted = false
    @State private var receivedAt: Date?

    var body: some View {
        Group {
            switch changes {
            case _ where notStarted:
                StateView("Not started", sentence: "The Task has no checkout yet.") {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .loading: ProgressView()
            case .failed(let message) where link == .connected:
                StateView("Couldn’t load", sentence: message) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .failed: EmptyView()
            case .value(let changes):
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
            changes = .value(try await client.query.taskChanges(issue: task.id))
            notStarted = false
            receivedAt = .now
        } catch let refusal as ServerError where refusal.notStarted {
            notStarted = true
            receivedAt = .now
        } catch {
            if ServerLink.lostLink(error), receivedAt != nil { return }
            notStarted = false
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
        .background(theme.palette.background)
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
        do { file = .value(try await client.query.taskFile(issue: task.id, path: path)) } catch {
            file = .failed(machineConnectionMessage(error))
        }
    }
}

struct TaskDiffView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let path: String
    @Environment(\.theme) private var theme
    @State private var diff = Loaded<TaskDiffSnapshot>.loading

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
                CodeScroll {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        let lines = Self.lines(diff.patch)
                        ForEach(lines.indices, id: \.self) { index in
                            Text(lines[index].text.isEmpty ? " " : String(lines[index].text))
                                .font(Typography.mono)
                                .foregroundStyle(theme.palette.text)
                                .padding(.horizontal, Spacing.md)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(tint(lines[index].kind))
                        }
                        if diff.truncated {
                            Text("The rest of this diff is too long to show.")
                                .font(Typography.meta)
                                .foregroundStyle(theme.palette.textSecondary)
                                .padding(Spacing.md)
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.background)
        .task { await load() }
    }

    private func load() async {
        do { diff = .value(try await client.query.taskDiff(issue: task.id, path: path)) } catch {
            diff = .failed(machineConnectionMessage(error))
        }
    }

    static func lines(_ patch: String) -> [(text: Substring, kind: PatchLineKind)] {
        var inHunk = false
        return patch.split(separator: "\n", omittingEmptySubsequences: false).map {
            ($0, PatchLineKind.next($0, inHunk: &inHunk))
        }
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
