import Loopflow
import LoopflowMobile
import Observation
import SwiftUI

/// One Task on the phone: where it stands on its Graph and which Machine runs
/// it, then its Session, Files, Changes and Shell on the Task's Machine.
struct TaskWorkspaceView: View {
    let client: RemoteMobileClient
    let feed: TaskFeed
    let task: MobileTask
    @Environment(\.theme) private var theme
    @Environment(\.dismiss) private var dismiss
    /// The pane chosen here; until then the Session, or Changes before there is one.
    @State private var chosen: Pane?
    @State private var confirmingAbandon = false
    @State private var selectedSession: TaskSession?
    @State private var showingAllSessions = false
    @State private var takeover = TerminalTakeover()
    @State private var terminalDrafts: [String: String] = [:]
    @State private var outline: WorkflowOutline?
    @State private var shellDraft = ""
    /// The Task as the Machine last read it.
    @State private var reading = Loaded<Reading>.loading
    @State private var lastRow: RoadmapTask?
    /// The conversation the Machine running the Task names, when the list's row named none.
    @State private var begun: String?
    @State private var files: TaskFilesTree
    @Environment(\.scenePhase) private var scenePhase

    init(client: RemoteMobileClient, feed: TaskFeed, task: MobileTask) {
        self.client = client
        self.feed = feed
        self.task = task
        _files = State(initialValue: TaskFilesTree(client: client, issue: task.id))
    }

    enum Pane: String, CaseIterable, Identifiable {
        case session = "Session", files = "Files", changes = "Changes", shell = "Shell"
        var id: Self { self }
    }

    @Observable @MainActor fileprivate final class TerminalTakeover {
        enum Mode: Equatable {
            case chat
            case confirming(String)
            case terminal(String)
        }

        var mode = Mode.chat
    }

    private var primarySession: String? { task.primarySession ?? begun }
    private var session: String? { selectedSession?.id ?? primarySession }
    private var taskSessions: [TaskSession] {
        guard case .value(let current) = reading else { return [] }
        return current.work.sessions
    }
    private var sessionSeed: TranscriptSession? {
        (taskSessions.first { $0.id == session } ?? selectedSession)?.transcriptSession
    }
    private var pane: Pane { chosen ?? (session == nil ? .changes : .session) }
    private var sessionStream: SessionTranscriptStream? {
        guard pane == .session, let session else { return nil }
        return feed.sessionChats.stream(for: session, task: task.id)
    }
    private var terminalTarget: String? {
        guard let stream = sessionStream, sessionSeed?.isHeadless != true,
              stream.model.session?.isHeadless != true else { return nil }
        return stream.sessionID
    }
    private var terminalSession: String? {
        guard let target = terminalTarget, takeover.mode == .terminal(target) else { return nil }
        return target
    }
    private var chatSession: String? {
        terminalSession == nil ? sessionStream?.sessionID : nil
    }

    var body: some View {
        let current = patchedReading
        VStack(spacing: 0) {
            if let (reading, row, actions) = current, feed.pendingChanges.acceptsChanges {
                header(reading, row, actions)
            }
            Picker("View", selection: Binding(get: { pane }, set: {
                if $0 != .session { takeover.mode = .chat }
                chosen = $0
            })) {
                ForEach(Pane.allCases) { Text($0.rawValue).tag($0) }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.sm)
            content
        }
        .background(theme.palette.background)
        .navigationTitle(task.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if let (_, row, actions) = current {
                ToolbarItem(placement: .topBarTrailing) {
                    metadata(row, actions)
                }
            }
        }
        .sheet(isPresented: $showingAllSessions) { sessionPicker.allSessions }
        .overlay { NoticeView(center: feed.notices) }
        .confirmationDialog("Use terminal here?", isPresented: confirmingTerminal, titleVisibility: .visible,
                            presenting: sessionToConfirm) { target in
            Button("Open terminal") {
                guard terminalTarget == target else { return }
                Perf.opening(task.id)
                takeover.mode = .terminal(target)
            }
            Button("Cancel", role: .cancel) { takeover.mode = .chat }
        } message: { _ in
            Text("Opening the terminal takes over the held terminal’s grid size while active.")
        }
        // A file pushed over Chat doesn't change the selected pane.
        .onChange(of: chatSession, initial: true) { _, session in
            feed.sessionChats.select(session.map { feed.sessionChats.stream(for: $0, task: task.id) })
        }
        .task(id: scenePhase == .active) {
            guard scenePhase == .active else { return }
            async let files: Void = files.follow()
            await watchTask()
            await files
        }
    }

    private var patchedReading: (Reading, RoadmapTask, TaskActions)? {
        guard case .value(let reading) = reading, let rawRow = reading.row else { return nil }
        let row = feed.pendingChanges.apply(to: [rawRow], readAt: reading.readAt).first ?? rawRow
        let actions = reading.actions(for: row, outline: outline,
                                      autoPending: feed.pendingChanges.autoRequest(for: row.task.identifier))
        return (reading, row, actions)
    }

    private var sessionToConfirm: String? {
        guard let target = terminalTarget, takeover.mode == .confirming(target) else { return nil }
        return target
    }

    private var confirmingTerminal: Binding<Bool> {
        Binding(get: { sessionToConfirm != nil }, set: { presented in
            if !presented, sessionToConfirm != nil { takeover.mode = .chat }
        })
    }

    private func header(_ reading: Reading, _ row: RoadmapTask, _ actions: TaskActions) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            if let machine = remoteMachine {
                Label("On \(machine)", systemImage: "desktopcomputer")
                    .font(Typography.meta)
                    .foregroundStyle(theme.palette.textSecondary)
                    .accessibilityIdentifier("task-machine")
            }
            controls(row, actions)
            if let reason = actions.primaryRefusal ?? actions.autoRefusal {
                Text(reason).font(Typography.meta).foregroundStyle(theme.palette.warning)
                    .accessibilityIdentifier("task-actions-refusal")
            }
        }
        .font(Typography.text)
        .padding(.horizontal, Spacing.sm)
        .padding(.vertical, Spacing.xs)
        .overlay(alignment: .bottom) { Rectangle().fill(theme.palette.border).frame(height: 1) }
        .task(id: reading.work.graph == nil ? row.graphName : nil) {
            outline = nil
            if reading.work.graph == nil, let name = row.graphName {
                let catalog = try? await client.query.graphCatalog(cwd: row.task.repo)
                if !Task.isCancelled { outline = catalog?.first { $0.name == name }?.workflow }
            }
        }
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
    /// A lost link resumes the same reading; one that cannot start leaves no
    /// sentence, and the Notice says why the Machine is away.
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

    private func controls(_ row: RoadmapTask, _ actions: TaskActions) -> some View {
        let (issue, directory) = (row.task.identifier, row.task.repo)
        func change(_ command: PendingCommand, _ verb: String, _ write: ServedWrite) {
            feed.change(command, issue: issue, verb: verb, write: write)
        }
        return TaskWorkflowControls(task: row, actions: actions, pending: feed.pendingChanges.controlRequest(for: issue),
            run: { run(row, from: $0, arrival: $1) },
            pause: { pause(row) },
            toggleAuto: {
                guard let auto = actions.auto else { return }
                if auto == .on {
                    change(.auto(task: issue, on: false), "taken off auto", .taskAutoOff(directory: directory, issue: issue))
                } else {
                    change(.auto(task: issue, on: true), "put on auto", .taskAutoOn(directory: directory, issue: issue))
                }
            }, complete: { feed.complete(issue: issue, directory: directory) })
            .confirmationDialog("Abandon \(issue)?", isPresented: $confirmingAbandon) {
                Button("Abandon Task", role: .destructive) { change(.abandon(task: issue), "abandoned", .taskAbandon(directory: directory, issue: issue)) }
            } message: {
                Text("Cancels the Task, closes its PRs and deletes its branches.")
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

    private func metadata(_ row: RoadmapTask, _ actions: TaskActions) -> some View {
        let (issue, directory) = (row.task.identifier, row.task.repo)
        let pending = feed.pendingChanges.controlRequest(for: issue) != nil
        func change(_ command: PendingCommand, _ verb: String, _ write: ServedWrite) {
            feed.change(command, issue: issue, verb: verb, write: write)
        }
        return Menu {
            if feed.pendingChanges.acceptsChanges {
                if row.isCompleted {
                    Button("Reopen Task") { change(.reopen(task: issue), "reopened", .taskReopen(directory: directory, issue: issue)) }
                } else {
                    if !actions.steps.isEmpty {
                        TaskStartFromMenu(steps: actions.steps) { run(row, from: $0) }
                            .disabled(!actions.canStartFrom || pending)
                    }
                    if actions.control?.action == .pause {
                        Button("Interrupt step") { change(.interrupt(task: issue), "interrupted", .taskInterrupt(directory: directory, issue: issue)) }
                            .disabled(pending)
                    } else if actions.canPause {
                        Button("Pause") { pause(row) }.disabled(pending)
                    }
                    if row.isUnassigned {
                        Button("Claim Task") { change(.claim(task: issue, owner: nil), "claimed", .taskClaim(directory: directory, issue: issue)) }
                    } else {
                        Button("Unassign Task") { change(.unassign(task: issue), "unassigned", .taskUnassign(directory: directory, issue: issue)) }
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
                Button("Open owning Wave") { feed.wave = wave; dismiss() }
            }
            Button("Copy Task ID") { UIPasteboard.general.string = row.task.identifier }
            if let link = row.reference.issueUrl {
                Button("Copy Task link") { UIPasteboard.general.url = link }
            }
            if let branch = row.reference.workspace?.branch {
                Button("Copy branch") { UIPasteboard.general.string = branch }
            }
            if let pr = row.pr?.publication?.github { Link("Open PR #\(pr.number)", destination: pr.url) }
            sessionPicker
        } label: {
            Image(systemName: "ellipsis")
        }
        .menuOrder(.fixed)
        .accessibilityLabel("Task actions")
        .accessibilityIdentifier("task-metadata-menu")
    }

    private var sessionPicker: TaskSessionPicker {
        TaskSessionPicker(sessions: taskSessions, showingAll: $showingAllSessions, open: openSession)
    }

    private func openSession(_ session: TaskSession) {
        if self.session != session.id { takeover.mode = .chat }
        selectedSession = session.id == primarySession ? nil : session
        chosen = .session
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

    @ViewBuilder private var content: some View {
        switch pane {
        case .session:
            if let stream = sessionStream {
                sessionPane(stream).id(stream.sessionID)
            } else {
                StateView("No conversation yet", sentence: "Run the Task to start one.")
            }
        case .files:
            TaskFilesTreeView(client: client, task: task, tree: files, path: "")
        case .changes:
            TaskChangesView(client: client, task: task, machine: workspace?.machineId)
        case .shell:
            TerminalView(client: client, task: task, target: .shell, draft: $shellDraft) { chosen = .changes }
        }
    }

    @ViewBuilder private func sessionPane(_ stream: SessionTranscriptStream) -> some View {
        if let session = terminalSession {
            VStack(spacing: 0) {
                Button("Back to Chat") { takeover.mode = .chat }
                    .buttonStyle(LoopflowButtonStyle())
                    .frame(maxWidth: .infinity, alignment: .trailing)
                    .padding(.horizontal, Spacing.md)
                Divider()
                TerminalView(client: client, task: task, target: .session(session), draft: Binding(
                    get: { terminalDrafts[session] ?? "" }, set: { terminalDrafts[session] = $0 }
                )) {
                    takeover.mode = .chat
                    chosen = .changes
                }
            }
        } else {
            SessionChatContainerView(client: client, task: task, notices: feed.notices,
                stream: stream, session: sessionSeed, checkout: workspace?.worktree,
                directory: lastRow?.task.repo ?? workspace?.worktree,
                pullRequest: lastRow?.pr?.publication?.github?.url ?? lastRow?.reference.pullRequest?.url,
                requestTerminal: terminalTarget.map { target in
                    { if terminalTarget == target { takeover.mode = .confirming(target) } }
                })
        }
    }
}

/// Keep the Task menu short while giving every recorded headless Session a route to Chat.
struct TaskSessionPicker: View {
    let sessions: [TaskSession]
    @Binding var showingAll: Bool
    let open: (TaskSession) -> Void

    var body: some View {
        let headless = sessions.headlessSessions(recentlyEnded: 5)
        ForEach(sessions.filter(\.interactive)) { session in
            Button("Open \(session.title)") { open(session) }
        }
        if !headless.isEmpty {
            Section("Headless Sessions") {
                ForEach(headless, content: headlessButton)
                Button("All Sessions…") { showingAll = true }
            }
        }
    }

    var allSessions: some View {
        NavigationStack {
            List(sessions.headlessSessions(), rowContent: headlessButton)
                .navigationTitle("Headless Sessions")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") { showingAll = false }
                    }
                }
        }
    }

    private func headlessButton(_ session: TaskSession) -> some View {
        Button("\(session.title) · \(session.completedAt == nil ? "Headless" : "Ended")") {
            open(session)
            showingAll = false
        }
    }
}

/// Files the Task changed from its base, each opening its diff. It reads
/// again when the Task's checkout moves to another Machine.
struct TaskChangesView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let machine: String?
    @Environment(\.theme) private var theme
    @State private var changes = Loaded<TaskChangesSnapshot>.loading
    @State private var notStarted = false

    var body: some View {
        Group {
            switch changes {
            case _ where notStarted:
                StateView("Not started", sentence: "The Task has no checkout yet.") {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .loading: ProgressView()
            case .failed(let message):
                StateView("Couldn’t load", sentence: message) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(let changes) where changes.files.isEmpty:
                StateView("No changes yet")
            case .value(let changes):
                List(changes.files) { file in
                    NavigationLink {
                        TaskDiffView(client: client, task: task, path: file.path)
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
                    .listRowBackground(theme.palette.background)
                }
                .listStyle(.plain)
                .refreshable { await load() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.background)
        .task(id: machine) { await load() }
    }

    private func load() async {
        do {
            changes = .value(try await client.query.taskChanges(issue: task.id))
            notStarted = false
        } catch let refusal as ServerError where refusal.notStarted {
            notStarted = true
        } catch {
            notStarted = false
            changes = .failed(machineConnectionMessage(error))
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
                    CodeScroll {
                        Text(content)
                            .font(Typography.mono)
                            .foregroundStyle(theme.palette.text)
                            .textSelection(.enabled)
                            .padding(Spacing.md)
                    }
                } else {
                    StateView(file.state.title)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.palette.background)
        .navigationTitle((path as NSString).lastPathComponent)
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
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
        .navigationTitle((path as NSString).lastPathComponent)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                NavigationLink("Whole file") { TaskFileView(client: client, task: task, path: path) }
            }
        }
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
