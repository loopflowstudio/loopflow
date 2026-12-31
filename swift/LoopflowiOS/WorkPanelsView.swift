import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI

/// The Work's two panels share one reading, one files tree and one detail sheet.
struct WorkPanelsView: View {
    let feed: WorkFeed
    private var client: RemoteMobileClient { feed.client }
    private var ready: MobileReadyFeed { feed.ready }
    let work: MobileWork
    let deck: MobilePanelDeck
    let width: CGFloat
    let sheet: MobileSheetStack
    let terminal: MobileTerminal
    let showPanel: (MobilePanelDeck.Panel) -> Void
    let showAgents: () -> Void
    let openWork: (MobileWork) -> Void
    let connectionRetry: Int
    @Binding var selectedSession: String?
    let openDeepLink: (URL) -> Void
    @State private var reviewTarget: ViewAddress.Target = .review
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
    @State private var files: WorkFilesTree

    init(feed: WorkFeed, work: MobileWork, deck: MobilePanelDeck, width: CGFloat,
         sheet: MobileSheetStack, terminal: MobileTerminal, showPanel: @escaping (MobilePanelDeck.Panel) -> Void,
         showAgents: @escaping () -> Void, openWork: @escaping (MobileWork) -> Void, connectionRetry: Int,
         selectedSession: Binding<String?>, openDeepLink: @escaping (URL) -> Void) {
        self.feed = feed
        self.work = work
        self.deck = deck
        self.width = width
        self.sheet = sheet
        self.terminal = terminal
        self.showPanel = showPanel
        self.showAgents = showAgents
        self.openWork = openWork
        self.connectionRetry = connectionRetry
        _selectedSession = selectedSession
        self.openDeepLink = openDeepLink
        _files = State(initialValue: WorkFilesTree(client: feed.client, work: work.id))
    }

    /// The Work as the Machines last read it, with this phone's pending changes.
    private var row: MobileWorkRow? { feed.row(work.id) }
    private var primarySession: String? { row?.primarySession ?? work.primarySession }
    private var session: String? { selectedSession ?? primarySession }
    private var sessionSeed: TranscriptSession? {
        taskSessions.first { $0.id == session }?.transcriptSession
    }
    private var sessionStream: SessionTranscriptStream? {
        session.map { feed.sessionChats.stream(for: $0, work: work.id) }
    }

    private var sheetStream: SessionTranscriptStream? {
        sheet.shownSession.map { feed.sessionChats.stream(for: $0.id, work: work.id) }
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
        guard deck.resting == .chat, rawChatTerminal == nil else { return nil }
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
            .ground(.stage)
            .preference(key: MobilePanelAsOf.self, value: chatAsOf)
            .mobilePanel(.chat, in: deck, width: width, covered: inSheet)

            VStack(spacing: 0) {
                panelHeader(.companion, row: current)
                companion.frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            .ground(.stage)
            .mobilePanel(.companion, in: deck, width: width, covered: inSheet)
        }
        .sheet(isPresented: Binding(get: { inSheet }, set: { if !$0 { sheet.dismissAll() } })) {
            MobileSheetContainerView(stack: sheet, sessionModel: sheetStream?.model) { page in
                sheetPage(page)
                    .overlay(alignment: .top) {
                        NoticeView(center: feed.notices).fixedSize(horizontal: false, vertical: true)
                    }
            }
        }
        .confirmationDialog("Use terminal here?", isPresented: confirmingTerminal, titleVisibility: .visible,
                            presenting: terminal.confirming) { target in
            Button("Open terminal") {
                guard deck.resting == .chat, terminalTarget == target else { return }
                terminal.open(.session(target), client: client, work: work)
            }
            Button("Cancel", role: .cancel, action: terminal.close)
        } message: { _ in
            Text("Opening the terminal takes over the held terminal’s grid size while active.")
        }
        .confirmationDialog("Abandon \(current?.noticeName ?? work.title)?", isPresented: $confirmingAbandon,
                            presenting: current) { row in
            Button("Abandon Work", role: .destructive) {
                feed.change(.workAbandon(work: row.id), for: row, verb: "abandoned")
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

    private func panelHeader(_ panel: MobilePanelDeck.Panel, row: MobileWorkRow?) -> some View {
        let raw = panel == .chat ? rawChatTerminal : nil
        let chat = panel == .chat ? sessionStream : nil
        let name = panel == .chat ? (chat?.model.session ?? sessionSeed)?.headlessTitle ?? work.title : work.title
        return VStack(spacing: 0) {
            HStack(spacing: Spacing.xs) {
                Button(action: showAgents) {
                    Image(systemName: "square.grid.2x2").frame(minWidth: HitTarget.touch, minHeight: HitTarget.touch)
                }
                .accessibilityLabel("Agents")
                .accessibilityIdentifier("task-agents")
                Button(action: showAgents) {
                    title(name)
                        .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint("Show Agents")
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
            if let machine = feed.remoteMachineName(workspace?.machineId) {
                Label("On \(machine)", systemImage: "desktopcomputer")
                    .font(Typography.meta)
                    .foregroundStyle(theme.palette.textSecondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Spacing.lg)
                    .padding(.bottom, Spacing.xs)
                    .accessibilityIdentifier("task-machine")
            }
            if panel == deck.resting, raw == nil, let callout = feed.checkoutCallout(for: work.id) {
                callout.padding(.horizontal, Spacing.sm)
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
        let watch = client.observeSessions(work: work.id, machine: row?.workspace?.machine ?? row?.owner)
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
        feed.notices.post(Notice("Sessions couldn’t be read", failure: machineConnectionMessage(error),
                                 key: "task-sessions-\(work.id.rawValue)"))
    }

    private func readDetails() async {
        var next = Details()
        let query = client.query
        let primary = row?.primaryRun
        workflow = .loading
        do {
            let detail = try await query.workDetail(work.id)
            try Task.checkCancellation()
            brief = .value(detail)
            next.link = detail.work.tracker?.url.flatMap(URL.init(string:))
        } catch {
            guard !Task.isCancelled else { return }
            brief = .failed(machineConnectionMessage(error))
        }
        if let repository = row?.repository, let path = try? await query.repositoryPath(repository) {
            next.repositoryPath = path
        }
        if let primary {
            let run: Run
            do {
                run = try await query.runShow(primary.status.id, work: work.id, machine: primary.machine)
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

    private func run(_ row: MobileWorkRow, from step: String?) {
        feed.change(.runContinue(work: row.id, from: step), for: row, verb: "started")
    }

    private func pause(_ row: MobileWorkRow, stop: Bool) {
        guard let running = row.runningRun else { return }
        feed.change(.runPause(work: row.id, run: running.status.id, stop: stop, machine: running.machine),
                    for: row, verb: stop ? "interrupted" : "paused")
    }

    private func metadata(_ row: MobileWorkRow?, chat: SessionTranscriptStream?) -> some View {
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
            if let row { workMetadata(row) }
        } label: {
            Image(systemName: "ellipsis")
        }
        .menuOrder(.fixed)
        .accessibilityLabel("Work actions")
        .accessibilityIdentifier("task-metadata-menu")
    }

    @ViewBuilder
    private func workMetadata(_ row: MobileWorkRow) -> some View {
        let pending = feed.pendingChanges.hasPendingRunControl(for: work.id)
        if feed.pendingChanges.acceptsChanges {
            if row.ended {
                Button("Reopen Work") {
                    feed.change(.workReopen(work: row.id), for: row, verb: "reopened")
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
                        feed.change(.workUnassign(work: row.id), for: row, verb: "unassigned")
                    }
                } else {
                    Button("Claim Work") {
                        feed.change(.workClaim(work: row.id), for: row, verb: "claimed")
                    }
                }
                if !row.isRepository {
                    Button("Abandon Work…", role: .destructive) { confirmingAbandon = true }
                }
            }
            Divider()
        }
        Button("Copy Work ID") { UIPasteboard.general.string = row.identifier ?? row.id.rawValue }
        if let link = details.link {
            Button("Copy Work link") { UIPasteboard.general.url = link }
        }
        if let branch = row.workspace?.workspace.branch {
            Button("Copy branch") { UIPasteboard.general.string = branch }
        }
        if let pr = row.workspace?.workspace.pullRequest, let number = pr.number,
           let url = TerminalHyperlink(target: pr.url).webURL {
            Link("Open PR #\(number)", destination: url)
        }
        WorkSessionPicker(sessions: taskSessions, sheet: sheet, open: openSession)
    }

    /// Run / Continue / Pause, Auto, Attend and Complete.
    @ViewBuilder
    private func runItems(_ row: MobileWorkRow, pending: Bool) -> some View {
        if let unread = row.unread {
            // The owner's execution is unknown, so nothing here starts or stops it.
            Text(unread).accessibilityIdentifier("task-actions-refusal")
        } else if ready.readyTarget(for: work.id) != nil {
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
            feed.change(.workAuto(work: row.id, auto: !row.auto, reason: nil, machine: nil),
                        for: row, verb: row.auto ? "taken off auto" : "put on auto")
        }
        .disabled(!row.auto && pending)
        .accessibilityIdentifier("task-auto")
        Button(row.attended ? "Unattend" : "Attend") {
            feed.change(.workAttend(work: row.id, attended: !row.attended, machine: nil),
                        for: row, verb: row.attended ? "left unattended" : "attended")
        }
        .accessibilityIdentifier("task-attend")
        if !row.isRepository {
            Button("Complete Work") { feed.complete(row) }
                .accessibilityIdentifier("task-complete")
        }
        Divider()
    }

    private func openSession(_ session: TaskSession) {
        if self.session != session.id { terminal.close() }
        selectedSession = session.id == primarySession ? nil : session.id
        showPanel(.chat)
    }

    private func turnCheckout(for id: String) -> WorkspaceAddress? {
        let sheetSession = sheet.shownSession
        let session = taskSessions.first { $0.id == id } ?? (sheetSession?.id == id ? sheetSession : nil)
        guard let row else { return session?.checkout }
        return row.turnCheckout(for: id, listed: session?.checkout)
    }

    private var workspace: WorkspaceIdentity? { row?.location ?? work.workspace }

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
        let visible = raw == nil && !inSheet && deck.allowsHitTesting(.chat)
        return ZStack {
            VStack(spacing: 0) {
                TerminalRecoveryView(replies: client.terminalReplies(for: work.id), title: replyTitle)
                if let stream = sessionStream {
                    chat(stream, seed: sessionSeed, visible: visible).id(stream.sessionID)
                } else if ready.readyTarget(for: work.id) != nil || ready.hasRecovery(for: work.id) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Spacing.md) {
                            CheckpointReceipts(feed: feed, visible: visible, work: work.id)
                            if let target = ready.readyTarget(for: work.id) {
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
                TerminalView(link: raw, replyTitle: replyTitle, chatModel: sessionStream?.model, openLink: links.open) {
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
            case .failed(let failure):
                StateView("Brief unavailable", failure: failure) {
                    Button("Retry") { retryDetails += 1 }.buttonStyle(LoopflowButtonStyle())
                }
            case .value(let detail):
                ScrollView {
                    VStack(alignment: .leading, spacing: Spacing.lg) {
                        if let sentence = row?.context ?? detail.execution?.sentence {
                            Text(verbatim: sentence).font(Typography.meta)
                        }
                        if detail.brief.isEmpty { StateView("No brief yet") }
                        else {
                            MarkdownBlocks(source: detail.brief)
                                .textSelection(.enabled)
                                .environment(\.openURL, OpenURLAction { url in
                                    links.open(TerminalHyperlink(url: url))
                                    return .handled
                                })
                        }
                        if row?.primaryRun != nil, CompanionMode.modes(for: work.id).contains(.workflow) {
                            Button("View Workflow") { deck.mode = .workflow }.buttonStyle(LoopflowButtonStyle())
                        }
                        ProofOfWorkStrip(revision: detailKey) { try await client.query.workProof(work: work.id) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Spacing.lg)
                }
                .refreshable { retryDetails += 1 }
            }
        case .mode(.changes):
            WorkChangesView(client: client, work: work, checkout: row?.checkout, sheet: sheet,
                            reportsAsOf: link != .connected && deck.resting == .companion,
                            connectionRetry: connectionRetry)
                .id(row?.checkout)
        case .mode(.files):
            WorkFilesTreeView(tree: files, path: "", open: sheet.present)
                .preference(key: MobilePanelAsOf.self, value: link != .connected && deck.resting == .companion
                            ? MobileConnectionLine.asOf(filesAsOf) : nil)
                .task(id: scenePhase == .active ? connectionRetry : nil) {
                    guard scenePhase == .active else { return }
                    if !files.listings.isEmpty { await files.reload() }
                    await files.follow()
                }
        case .mode(.workflow):
            MobileWorkflowView(query: client.query, work: work.id, machine: detailKey.machine,
                               primary: detailKey.run?.id, current: workflow, retry: { retryDetails += 1 },
                               waiting: ready.readyTarget(for: work.id), open: { id in
                if let id { selectedSession = id }
                showPanel(.chat)
            })
            .id(detailKey)
        case .mode(.review):
            MobileReviewView(feed: feed, work: work.id, title: work.title, target: $reviewTarget,
                             connectionRetry: connectionRetry, openWork: openWork, showChat: { showPanel(.chat) },
                             links: links)
        case .shell:
            if deck.resting == .companion, let link = terminal.link {
                TerminalView(link: link, replyTitle: replyTitle, openLink: links.open) {
                    terminal.close()
                    deck.mode = .changes
                }
            }
        }
    }

    private var links: MobileLinks {
        MobileLinks(notices: feed.notices,
                    files: workspace.map { .workspace(checkout: $0.worktree, sheet: sheet) } ?? .unavailable("No Workspace yet."),
                    openWork: openDeepLink, leave: { [openURL] in openURL($0) })
    }

    private func chat(_ stream: SessionTranscriptStream, seed: TranscriptSession?, visible: Bool) -> some View {
        SessionChatContainerView(feed: feed, stream: stream, session: seed,
            machine: row?.owner ?? workspace?.machineId,
            pullRequest: row?.workspace?.workspace.pullRequest?.url,
            links: links,
            pages: ChatPages(comments: feed.reviewQueues[work.id], read: { path, maxBytes in
                try await client.file(work: work.id, path: path, maxBytes: maxBytes)
            }, open: { path in
                if inSheet { sheet.push(.reviewPage(path: path)) }
                else {
                    guard let placement = row?.workspace else {
                        feed.notices.post(Notice("No Workspace yet.", key: "review-page"))
                        return
                    }
                    reviewTarget = .page(machineId: placement.machine, workspace: placement.workspace.id, path: path)
                    deck.mode = .review
                    showPanel(.companion)
                }
            }), checkout: turnCheckout(for: stream.sessionID), visible: visible)
    }

    @ViewBuilder private func sheetPage(_ page: MobileSheetStack.Page) -> some View {
        switch page {
        case .fileReference(let reference):
            SessionFileReferenceView(client: client, work: work, sheet: sheet, reference: reference,
                                     checkout: row?.checkout)
                .id(row?.checkout)
        case .file(let path, let line):
            WorkFileView(client: client, work: work, path: path, line: line)
        case .reviewPage(let path, let fragment):
            let openLink = links.reviewHandler { sheet.push(.reviewPage(path: $0, fragment: $1)) }
            WorkFileView(client: client, work: work, path: path, review: (feed.reviewQueues[work.id], fragment, openLink, {
                sheet.replace(page, with: .reviewPage(path: path, fragment: $0))
            }))
        case .diff(let path, let line):
            WorkDiffView(client: client, work: work, path: path, line: line, sheet: sheet, checkout: row?.checkout)
                .id(row?.checkout)
        case .directory(let path):
            WorkFilesTreeView(tree: files, path: path, open: sheet.push)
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

/// Keep the Work menu short while giving every recorded headless Session a route to Chat.
struct WorkSessionPicker: View {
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

/// Files the Work changed from its base, each opening its diff. It reads
/// again when the Work's checkout moves to another Machine.
struct WorkChangesView: View {
    let client: RemoteMobileClient
    let work: MobileWork
    let checkout: WorkspaceAddress?
    let sheet: MobileSheetStack
    let reportsAsOf: Bool
    let connectionRetry: Int
    @Environment(\.theme) private var theme
    @State private var changes = Loaded<WorkspaceChangesSnapshot?>.loading
    @State private var receivedAt: Date?

    var body: some View {
        Group {
            switch changes {
            case .value(nil):
                StateView("No Workspace yet") {
                    Button("Retry") { Task { await load() } }.buttonStyle(LoopflowButtonStyle())
                }
            case .loading: ProgressView()
            case .failed(let failure):
                StateView("Changes unavailable", failure: failure) {
                    Button("Retry") { Task { await load() } }.buttonStyle(LoopflowButtonStyle())
                }
            case .value(let changes?):
                List {
                    ProofOfWorkStrip(revision: receivedAt.map { String($0.timeIntervalSinceReferenceDate) } ?? "") {
                        try await client.query.workProof(work: work.id)
                    }
                    .id(work.id)
                    .listRowGround()
                    if changes.files.isEmpty {
                        Text("No changes yet").foregroundStyle(theme.palette.textSecondary)
                            .listRowGround()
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
                        .listRowGround()
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .refreshable { await load() }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .ground(.stage)
        .preference(key: MobilePanelAsOf.self, value: reportsAsOf ? MobileConnectionLine.asOf(receivedAt) : nil)
        .task(id: connectionRetry) { await load() }
    }

    private func load() async {
        do {
            let snapshot = try await client.changes(work: work.id, checkout: checkout)
            try Task.checkCancellation()
            changes = .value(snapshot)
            receivedAt = .now
        } catch is WorkNotStarted {
            guard !Task.isCancelled else { return }
            changes = .value(nil)
            receivedAt = .now
        } catch {
            guard !Task.isCancelled else { return }
            changes = .failed(machineConnectionMessage(error))
            receivedAt = nil
        }
    }

    private func detail(_ file: WorkspaceChangedFile) -> String {
        let folder = (file.path as NSString).deletingLastPathComponent
        let state = file.untracked ? "new" : file.unstaged || file.staged ? "uncommitted" : "committed"
        return folder.isEmpty ? state : "\(folder) · \(state)"
    }
}

/// One file as it stands in the Work's checkout.
struct WorkFileView: View {
    let client: RemoteMobileClient
    let work: MobileWork
    let path: String
    var line: Int? = nil
    var review: (comments: ReviewComments, fragment: String?, openLink: @MainActor (TerminalHyperlink) -> Void,
                 fragmentChanged: @MainActor (String?) -> Void)?
    @State private var file = Loaded<WorkspaceFileSnapshot>.loading
    @State private var attempt = 0

    var body: some View {
        Group {
            switch file {
            case .loading: ProgressView()
            case .failed(let failure):
                StateView("Couldn’t load", failure: failure) {
                    Button("Try again") { attempt += 1 }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(let file):
                if file.state != .text {
                    StateView(file.state.title)
                } else if let content = file.content, !content.isEmpty {
                    if let review {
                        MobileReviewPage(html: content, path: path, fragment: review.fragment, client: client,
                                         interaction: (review.comments, {
                            try await client.file(work: work.id, path: $0)
                        }), openLink: review.openLink, fragmentChanged: review.fragmentChanged)
                    } else {
                        CodeSurface(source: content, path: path, line: line, inset: Spacing.md)
                    }
                } else {
                    StateView(file.content == nil ? "No readable text" : "This file is empty")
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .ground(.stage)
        .task(id: attempt) {
            file = .loading
            let result: Loaded<WorkspaceFileSnapshot>
            do {
                result = .value(try await client.file(work: work.id, path: path))
            } catch {
                result = .failed(machineConnectionMessage(error))
            }
            if !Task.isCancelled { file = result }
        }
    }
}

struct WorkDiffView: View {
    let client: RemoteMobileClient
    let work: MobileWork
    let path: String
    let line: Int?
    let sheet: MobileSheetStack
    let checkout: WorkspaceAddress?
    @State private var diff = Loaded<Patch>.loading

    private struct Patch: Sendable {
        let rows: [DiffSurface.Row]
        let maximum: Int
        let target: Int?
        let binary: Bool
        let truncated: Bool

        @concurrent
        init(_ snapshot: WorkspaceDiffSnapshot, line: Int?) async {
            let file = snapshot.binary ? nil : ReviewDiff.parse(snapshot.patch).files.first
            binary = snapshot.binary || file?.status == .binary
            truncated = snapshot.truncated
            rows = binary ? [] : file?.rows ?? []
            maximum = rows.reduce(0) { max($0, $1.old ?? 0, $1.new ?? 0) }
            target = if let line { rows.firstIndex { $0.new == line } } else { nil }
        }
    }

    var body: some View {
        Group {
            switch diff {
            case .loading: ProgressView()
            case .failed(let failure):
                StateView("Couldn’t load", failure: failure) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(let diff) where diff.binary:
                StateView("Binary file")
            case .value(let diff):
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    if diff.truncated {
                        InlineCallout.diffTruncation
                            .padding([.horizontal, .top], Spacing.md)
                    }
                    if diff.rows.isEmpty {
                        StateView("No text changes")
                    } else {
                        DiffSurface(rows: diff.rows, maximum: diff.maximum, cursor: diff.target, inset: Spacing.md)
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .ground(.stage)
        .task { await load() }
    }

    private func load() async {
        do {
            let snapshot = try await client.diff(work: work.id, path: path, checkout: checkout)
            guard !Task.isCancelled else { return }
            let patch = await Patch(snapshot, line: line)
            guard !Task.isCancelled else { return }
            if let line, patch.target == nil {
                sheet.replace(.diff(path: path, line: line), with: .file(path: path, line: line))
                return
            }
            diff = .value(patch)
        } catch {
            guard !Task.isCancelled else { return }
            diff = .failed(machineConnectionMessage(error))
        }
    }
}
