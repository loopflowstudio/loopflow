import LoopflowDesign
import SwiftUI

@MainActor
public struct SessionChatCommand: Identifiable {
    public let id: String
    let title: String
    let keys: String
    let perform: () -> Void

    public init(id: String, title: String, keys: String, perform: @escaping () -> Void) {
        self.id = id
        self.title = title
        self.keys = keys
        self.perform = perform
    }
}

/// Inline choices belong to the Work that opens the full page, which can differ from the Session's.
@MainActor
public struct ChatPages {
    public typealias Destination = (title: String, open: () -> Void)

    let comments: ReviewComments
    let read: (String, UInt64) async throws -> WorkspaceFileSnapshot
    let open: (String) -> Void
    let destination: Destination?

    public init(comments: ReviewComments, read: @escaping (String, UInt64) async throws -> WorkspaceFileSnapshot,
                open: @escaping (String) -> Void, destination: Destination? = nil) {
        self.comments = comments
        self.read = read
        self.open = open
        self.destination = destination
    }
}

@MainActor
public struct SessionChatActions {
    public typealias Complete = @MainActor (ChatCompletionTrigger) async -> ChatCompletions
    public typealias AttachImage = @MainActor (ChatImagePayload) async throws -> ChatAttachment
    public typealias RunShell = @MainActor (String) async throws -> ChatAttachment
    public typealias ForkTurn = @MainActor (_ afterOID: String) async throws -> TurnFork

    public typealias MobileCheckpoint = (checkpoint: Checkpoint, answer: @MainActor (String) async -> Void)
    public typealias ModelSwitcher = (machine: String, load: HarnessCatalogStore.Load, switchAgent: SessionChatModel.SwitchModel)

    let steer: SessionChatModel.Steer
    let loadEarlier: () -> Void
    let loadMore: (ChatItemKey) -> Void
    let retry: () -> Void
    let openTerminal: (() -> Void)?
    let openLink: @MainActor (TerminalHyperlink) -> Void
    let pages: ChatPages?
    let openChanges: ((String, String) -> Void)?
    let readTurnDiffs: (() async throws -> [SessionTurnDiff])?
    let readPatch: ChatTurnDiffCard.ReadPatch?
    let openTask: ((String) -> Void)?
    let openPullRequest: (UInt64) -> Void
    let commands: () -> [SessionChatCommand]
    let completions: Complete?
    let completionCheckout: WorkspaceIdentity?
    let attachImage: AttachImage?
    let runShell: RunShell?
    let shellUnavailable: String
    let modelSwitcher: ModelSwitcher?
    let mobileCheckpoint: MobileCheckpoint?
    let forkTurn: ForkTurn?

    public init(
        steer: @escaping SessionChatModel.Steer,
        loadEarlier: @escaping () -> Void,
        loadMore: @escaping (ChatItemKey) -> Void,
        retry: @escaping () -> Void,
        openTerminal: (() -> Void)? = nil,
        openTask: ((String) -> Void)? = nil,
        openPullRequest: @escaping (UInt64) -> Void,
        openLink: @escaping @MainActor (TerminalHyperlink) -> Void,
        pages: ChatPages? = nil,
        openChanges: ((String, String) -> Void)? = nil,
        readTurnDiffs: (() async throws -> [SessionTurnDiff])? = nil,
        readPatch: ((_ before: String, _ after: String) async throws -> WorkspaceDiffSnapshot)? = nil,
        commands: @escaping () -> [SessionChatCommand] = { [] },
        completions: Complete? = nil,
        completionCheckout: WorkspaceIdentity? = nil,
        attachImage: AttachImage? = nil,
        runShell: RunShell? = nil,
        shellUnavailable: String = "Local checkout unavailable. Use the Shell tab (⌃`).",
        modelSwitcher: ModelSwitcher? = nil,
        mobileCheckpoint: MobileCheckpoint? = nil,
        forkTurn: ForkTurn? = nil
    ) {
        self.steer = steer
        self.loadEarlier = loadEarlier
        self.loadMore = loadMore
        self.retry = retry
        self.openTerminal = openTerminal
        self.openTask = openTask
        self.openPullRequest = openPullRequest
        self.openLink = openLink
        self.pages = pages
        self.openChanges = openChanges
        self.readTurnDiffs = readTurnDiffs
        self.readPatch = readPatch
        self.commands = commands
        self.completions = completions
        self.completionCheckout = completionCheckout
        self.attachImage = attachImage
        self.runShell = runShell
        self.shellUnavailable = shellUnavailable
        self.modelSwitcher = modelSwitcher
        self.mobileCheckpoint = mobileCheckpoint
        self.forkTurn = forkTurn
    }
}

public struct ChatActivityPicker: View {
    @AppStorage(UserDefaults.chatActivityKey) private var activity = ChatActivity.grouped

    public init() {}

    public var body: some View {
        Picker("Activity", selection: $activity) {
            ForEach(ChatActivity.allCases, id: \.self) { Text(verbatim: $0.rawValue).tag($0) }
        }
    }
}

/// Transcript actions in the iPhone Chat menu.
public struct ChatHeaderControls: View {
    private let model: SessionChatModel

    public init(model: SessionChatModel) { self.model = model }

    public var body: some View {
        ChatActivityPicker()
        ChatHandoffButton(model: model)
    }
}

struct ChatHandoffButton: View {
    let model: SessionChatModel

    var body: some View {
        if let destination = model.handoffDestination {
            Button("Continue on \(destination)") { Task { await model.handoffReading() } }
                .disabled(!model.canHandoffReading)
        }
    }
}

public struct ChatLiveTailToggle: View {
    @Bindable private var model: SessionChatModel

    public init(model: SessionChatModel) { self.model = model }

    public var body: some View {
        if model.session?.interactive == true {
            Toggle("Live tail", isOn: $model.liveTailEnabled)
        }
    }
}

/// Renders the window last applied to the host-owned model. The host owns
/// subscription, paging, and the explicit Session steer write. It applies
/// receipt and delivery updates to the model separately from transcript pages.
public struct SessionChatView: View {
    let model: SessionChatModel
    let actions: SessionChatActions
    let waitingInTerminal: String?
    let referencePrefixes: Set<String>
    let hostSession: TranscriptSession?
    let windowID: UUID?
    let link: PendingChanges.Link
    let showsComposer: Bool
    let composerHeader: AnyView?
    let checkpointShortcuts: Bool
    let stageFocused: Bool

    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.copyText) private var copyText
    @Environment(\.dismissGhostHint) private var dismissGhostHint
    @AppStorage(UserDefaults.chatActivityKey) private var activity = ChatActivity.grouped
    @AppStorage(UserDefaults.chatLiveTailKey) private var liveTailEnabled = true
    @State private var position = ScrollPosition(idType: ChatTimelineTarget.self)
    @State private var restoredViewport: SessionChatModel.SavedViewport?
    @State private var visible = ChatVisibleRows()
    @State private var turnHover = ChatTurnHover()
    @State private var joining = false
    @State private var userScrolling = false
    @State private var collapseRevision: UUID?
    @State private var disclosureBeforePaging: UUID?

    public init(
        model: SessionChatModel,
        actions: SessionChatActions,
        windowID: UUID? = nil,
        session: TranscriptSession? = nil,
        waitingInTerminal: String? = nil,
        referencePrefixes: Set<String> = [],
        link: PendingChanges.Link = .connected,
        showsComposer: Bool = true,
        composerHeader: AnyView? = nil,
        checkpointShortcuts: Bool = true,
        stageFocused: Bool = true
    ) {
        self.model = model
        self.actions = actions
        self.hostSession = session
        self.windowID = windowID
        self.waitingInTerminal = waitingInTerminal
        self.referencePrefixes = referencePrefixes
        self.link = link
        self.showsComposer = showsComposer
        self.composerHeader = composerHeader
        self.checkpointShortcuts = checkpointShortcuts
        self.stageFocused = stageFocused
    }

    public var body: some View {
        VStack(spacing: 0) {
            if link == .connected, let started = model.awaitingFirstLive, model.reading.value != nil {
                wakeNotice(started: started, inTranscript: true)
            } else if link == .connected, let reason = model.reading.failure, model.reading.value != nil {
                banner(Self.staleTitle(for: model, session: session), detail: reason) { retry }
            }
            if let waitingInTerminal, let openTerminal = actions.openTerminal,
               model.lastReadSucceeded, session?.isHeadless != true {
                banner("Waiting in terminal", detail: .sentence(waitingInTerminal)) {
                    Button("Open TUI", action: openTerminal)
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
            if let notice = model.continuityNotice {
                banner("Chat continuity", detail: .sentence(notice)) {
                    Button("Dismiss", action: model.dismissContinuityNotice)
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
            VStack(spacing: 0) { transcript }
                .overlay {
                    if let find = model.find {
                        ChatFindBar(model: model, label: find.label)
                    }
                }
            composerHeader
            if showsComposer {
                ChatComposerView(model: model, session: session,
                                 actions: actions, jumpToQuote: jumpToQuote, canSend: link == .connected,
                                 checkpointShortcuts: checkpointShortcuts,
                                 stageFocused: stageFocused)
            }
        }
        .allowsHitTesting(!model.commandListOpen)
        .overlay(alignment: .top) {
            if model.commandListOpen {
                ChatCommandList(commands: model.platformReadingCommands + actions.commands() + liveTailCommands,
                                close: model.closeCommandList)
                    .padding(Spacing.md)
            }
        }
        .chatReadingShortcuts(model: model)
        .onChange(of: windowID, initial: true) {
            joining = model.joinTarget(in: windowID) != nil
            model.holdReadingPlace(in: windowID)
        }
        .onChange(of: activity, initial: true) { _, activity in model.activity = activity }
        .onChange(of: liveTailEnabled, initial: true) { _, enabled in model.liveTailEnabled = enabled }
        .task(id: FindScan(query: model.find?.query, revision: model.timelineRevision, prefixes: referencePrefixes)) {
            await model.refreshFind(referencePrefixes: referencePrefixes)
        }
        .task(id: turnDiffRefresh) { await refreshTurnDiffs() }
        .onChange(of: model.find?.current) { _, match in
            guard let match else { return }
            model.setFollowingLatest(false)
            position.scrollTo(id: ChatTimelineTarget.row(match.row), anchor: .center)
        }
        .onChange(of: model.focusedTurn) { _, key in
            guard let key, let row = model.timeline.anchor(for: key), !visible.targets.contains(.row(row.id)) else { return }
            position.scrollTo(id: ChatTimelineTarget.row(row.id), anchor: .center)
        }
        .onChange(of: model.latestJump) {
            position.scrollTo(edge: .bottom)
        }
        .onKeyPress(.escape) {
            hardwareKeyboardConnected && model.dismissReadingLayer() ? .handled : .ignored
        }
        .task(id: model.flashedQuote) {
            guard model.flashedQuote != nil else { return }
            do { try await Task.sleep(for: .milliseconds(550)) } catch { return }
            withAnimation(reduceMotion || model.reading.failure != nil ? nil : .easeOut) {
                model.clearQuoteFlash()
            }
        }
        .foregroundStyle(palette.text)
        .environment(\.openURL, linkAction(before: nil))
        .environment(\.copyText, copyText ?? copyToPasteboard)
        .transaction {
            if reduceMotion || model.reading.failure != nil {
                $0.animation = nil
                $0.disablesAnimations = true
            }
        }
    }

    private func linkAction(before key: ChatItemKey?) -> OpenURLAction {
        OpenURLAction { url in
            let directories = key.flatMap { model.reading.value?.toolWorkingDirectories(before: $0) } ?? []
            if url.scheme?.lowercased() == MarkdownReference.scheme {
                guard let reference = MarkdownReference(url: url) else { return .discarded }
                switch reference {
                case .file(let path, let line):
                    actions.openLink(TerminalHyperlink(path: path, line: line, directories: directories))
                case .task(let id): actions.openTask?(id)
                case .pullRequest(let number): actions.openPullRequest(number)
                }
            } else {
                actions.openLink(TerminalHyperlink(url: url, directories: directories))
            }
            return .handled
        }
    }

    private var session: TranscriptSession? { model.session ?? hostSession }

    @ViewBuilder
    private var transcript: some View {
        if let value = model.reading.value {
            if value.source == .noConversation || (value.source == .read && value.turns.isEmpty),
               let readingSession = (model.reading.failure == nil ? session : value.session),
               readingSession.isHeadless, turnDiffs.isEmpty {
                let title = value.source == .noConversation ? "No conversation yet" : "No messages yet"
                StateView(readingSession.isEndedHeadless ? "This Session ended with no recorded messages." : title,
                          sentence: model.reading.failure == nil && !readingSession.isEnded
                            ? headlessWaitingSentence(source: value.source) : nil) {
                    if value.hasOlder { loadEarlier }
                }
                if let digest = model.catchUpDigest, digest.activity == .outsideWindow {
                    ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
                        .readingColumn(density)
                }
            } else if case .factsOnly(let reason, let count) = value.source {
                let title = count == 1 ? "1 recorded turn" : "\(count) recorded turns"
                if model.timeline.rows.isEmpty, turnDiffs.isEmpty {
                    StateView(title, sentence: reason) {
                        if value.hasOlder { loadEarlier }
                    }
                } else {
                    banner(title, detail: .sentence(reason)) { EmptyView() }
                    timeline(hasOlder: value.hasOlder)
                }
            } else {
                timeline(hasOlder: value.hasOlder)
            }
        } else if !turnDiffs.isEmpty {
            timeline(hasOlder: false)
        } else if link == .connected, let started = model.awaitingFirstLive {
            wakeNotice(started: started, inTranscript: false)
        } else if link == .connected, let reason = model.reading.failure {
            StateView("Transcript unreadable", failure: reason) { retry }
        } else {
            StateView("Reading transcript")
        }
    }

    private var liveTailCommands: [SessionChatCommand] {
        guard model.session?.interactive == true else { return [] }
        return [SessionChatCommand(id: "live-tail", title: "Toggle live tail", keys: "") {
            model.liveTailEnabled.toggle()
        }]
    }

    private func headlessWaitingSentence(source: ChatSource) -> String {
        source == .noConversation ? "Waiting for this Session to start." : "Waiting for recorded messages."
    }

    private struct TurnDiffRefresh: Equatable {
        let connected: Bool
        let turn: ChatItemKey?
        let state: ChatTurn.State?
        let endedAt: UnixSeconds?
    }

    private var turnDiffs: [SessionTurnDiff] { model.turnDiffs.value ?? [] }

    private var turnDiffRefresh: TurnDiffRefresh {
        let latest = model.timeline.turns.last
        return TurnDiffRefresh(connected: link == .connected && model.awaitingFirstLive == nil,
                               turn: latest?.key, state: latest?.state, endedAt: session?.endedAt)
    }

    private func refreshTurnDiffs() async {
        guard let read = actions.readTurnDiffs, turnDiffRefresh.connected else { return }
        do {
            // The transcript can expose completion before the checkout ref is published.
            if !turnDiffs.isEmpty || turnDiffRefresh.turn != nil, session?.isEnded != true {
                try await Task.sleep(for: .seconds(1))
            }
            let intervals = try await read()
            try Task.checkCancellation()
            model.apply(turnDiffs: .available(intervals))
        } catch is CancellationError {
        } catch {
            guard !Task.isCancelled else { return }
            model.apply(turnDiffs: .unavailable(lastGood: nil, reason: FailureText(error)))
        }
    }

    private func willToggleDisclosure(_ wasExpanded: Bool) {
        collapseRevision = wasExpanded ? model.timelineRevision : nil
        model.setFollowingLatest(false)
    }

    private enum Space { case transcript }

    private struct Restore: Equatable {
        let target: ChatTimelineProjection.Row.ID?
        let materialize: ChatTimelineTarget?
    }

    private func timeline(hasOlder: Bool) -> some View {
        let timeline = model.timeline
        let pages = actions.pages
        let diffs = turnDiffs
        let targets = timeline.scrollTargets(diffs, hasOlder: hasOlder, includePages: pages != nil)
        // Wait for the initial bottom layout before asking the lazy stack to jump.
        let restore = model.pendingRestore
        let join = joining ? model.joinTarget(in: windowID) : nil
        let waitingForLayout = (restore != nil || join != nil) && visible.targets.isEmpty
        let target = waitingForLayout ? nil : (model.continuityScrollTarget ?? join)
        let saved = restore?.viewport.flatMap { targets.contains($0.target) ? $0 : nil }
        let anchor: UnitPoint = restore != nil && saved == nil ? .bottom : .top
        let materialize = restore == nil ? nil : visible.scrollTarget(for: target, viewport: saved, in: targets)
        return ScrollView {
            let commands = actions.commands()
            let copyShortcut = commands.first { $0.id == "chat-copy-turn" }?.keys
            let citeShortcut = commands.first { $0.id == "chat-cite" }?.keys
            LazyVStack(alignment: .leading, spacing: 0) {
                if hasOlder { loadEarlier }
                if timeline.turns.isEmpty, let digest = model.catchUpDigest, digest.activity == .outsideWindow {
                    ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
                }
                // A constant child count lets the lazy stack start at the bottom
                // without evaluating every earlier message to locate the tail.
                ForEach(targets, id: \.self) { target in
                    VStack(alignment: .leading, spacing: 0) {
                        switch target {
                        case .row(let id):
                            if let index = timeline.indexByID[id] {
                                let row = timeline.rows[index]
                                ChatTimelineRowView(row: row, turn: timeline.turns[row.turnIndex],
                                                    referencePrefixes: referencePrefixes, loadMore: loadMore,
                                                    willToggleDisclosure: willToggleDisclosure, model: model, hover: turnHover,
                                                    copyShortcut: copyShortcut, citeShortcut: citeShortcut,
                                                    workItemVisibility: visible.updateWorkItemVisibility,
                                                    linkAction: linkAction)
                            }
                        case .page(let path):
                            if let pages { ChatPageCard(path: path, pages: pages) }
                        case .diff(let id):
                            if let interval = diffs.first(where: { $0.id == id }) {
                                ChatTurnDiffCard(interval: interval, model: model, openChanges: actions.openChanges,
                                                 read: actions.readPatch, fork: actions.forkTurn,
                                                 canNote: showsComposer && session?.isEndedHeadless != true,
                                                 willToggleDisclosure: willToggleDisclosure)
                            }
                        }
                    }
                    .background {
                        TranscriptScroll.Marker(model: model, target: target)
                        // The lazy stack can revise a row's origin even after the
                        // first aligned frame. Keep the point relative to that row.
                        if let restoredViewport, restoredViewport.target == target {
                            Color.clear.onGeometryChange(for: CGFloat.self) { geometry in
                                let row = geometry.frame(in: .named(Space.transcript))
                                return row.minY + min(restoredViewport.deltaY, row.height)
                            } action: { offset in
                                position.scrollTo(point: CGPoint(x: 0, y: offset))
                            }
                        }
                    }
                }
                if link == .connected, let failure = model.turnDiffs.failure {
                    VStack(alignment: .leading, spacing: Spacing.xxs) {
                        Text("Could not read checkout snapshots.").font(Typography.meta)
                        failure.inlineText
                    }
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, density.textInset)
                    Button("Retry checkout snapshots") { Task { await refreshTurnDiffs() } }
                        .buttonStyle(LoopflowButtonStyle())
                }
                if link == .connected, model.reading.current?.turns.last?.state == .running,
                   let lines = model.liveTail {
                    ChatLiveTailRow(lines: lines)
                        .padding(.top, Spacing.md)
                }
            }
            .scrollTargetLayout()
            .padding(.vertical, Spacing.md)
            .readingColumn(density)
            .background { TranscriptScroll.Marker(model: model, windowID: windowID) }
            .coordinateSpace(name: Space.transcript)
        }
        .chatTranscriptInteraction {
            userScrolling = false
            model.setFollowingLatest(false)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        // Keep the binding aligned with the requested edge until the row lands.
        .scrollPosition($position, anchor: joining ? .bottom : anchor)
        .onScrollTargetVisibilityChange(idType: ChatTimelineTarget.self, threshold: 0.01) {
            visible.targets = $0
        }
        // Let the overlay consume the landing frame before it reports new scrolls.
        // A taller pane may show extra replies below the shared one.
        .onChange(of: joining ? visible.targets : []) { previous, current in
            if let join, !previous.isEmpty, current.contains(.row(join)) { joining = false }
        }
        .onChange(of: join) { _, row in
            if row == nil { joining = false }
        }
        .task(id: Restore(target: target, materialize: materialize)) {
            // The rule and its target are installed by the same view update.
            // Scroll after that update, not from its synchronous change callback.
            guard let target, !Task.isCancelled else { return }
            if model.continuityScrollTarget == nil {
                // Only this new pane needs to catch up. Leave the shared cursor alone.
                guard joining, target == model.joinTarget(in: windowID) else { return }
                if visible.targets.last == .row(target) { joining = false }
                else { position.scrollTo(id: ChatTimelineTarget.row(target), anchor: .bottom) }
                return
            }
            guard target == model.continuityScrollTarget else { return }
            joining = false
            // Keep the saved place authoritative until its row is visible.
            if let materialize {
                position.scrollTo(id: materialize, anchor: anchor)
                return
            }
            model.followContinuity(to: target)
            if case .item = target { restoredViewport = saved }
            else { position.scrollTo(id: ChatTimelineTarget.row(target), anchor: .top) }
        }
        .onChange(of: position.point) { _, point in
            if point == nil { restoredViewport = nil }
        }
        .onScrollPhaseChange { _, phase, context in
            let scrolling = phase.isScrolling && phase != .tracking
            turnHover.scrolling(scrolling)
            if scrolling { dismissGhostHint() }
            switch phase {
            case .interacting, .decelerating:
                joining = false
                userScrolling = true
            case .idle:
                if userScrolling { model.setFollowingLatest(ScrollExtent(context.geometry).nearLatest) }
                userScrolling = false
            default:
                break
            }
        }
        .onChange(of: model.commandListOpen) { _, open in
            if open {
                turnHover.dismiss()
                dismissGhostHint()
            }
        }
        .onScrollGeometryChange(for: ScrollExtent.self, of: ScrollExtent.init) { old, new in
            if old.offset != new.offset {
                turnHover.dismiss()
                dismissGhostHint()
            }
            let resized = old.content != new.content || old.viewport != new.viewport
            // AppKit paging keys move the clip without clearing ScrollPosition.
            if !resized, old.offset != new.offset, let point = position.point,
               abs(old.offset - point.y) <= 0.5 {
                restoredViewport = nil
            }
            guard resized || old.nearLatest != new.nearLatest else { return }
            let collapsed = old.content >= new.content && old.viewport == new.viewport
                && collapseRevision == model.timelineRevision
            if userScrolling {
                collapseRevision = nil
                if model.isFollowingLatest != new.nearLatest { model.setFollowingLatest(new.nearLatest) }
            } else if !joining && model.continuityScrollTarget == nil {
                if model.isFollowingLatest && resized {
                    // Size changes include a streamed edit to a row whose key is unchanged.
                    position.scrollTo(edge: .bottom)
                } else if collapsed && new.nearLatest {
                    // Follow the next live update without moving the trigger now.
                    collapseRevision = nil
                    model.setFollowingLatest(true)
                }
            }
        }
        .overlay(alignment: .topLeading) {
            ChatReadingOverlay(model: model, visible: visible, joining: joining, hasOlder: hasOlder, loadEarlier: loadEarlierPage,
                               revealPrompt: { position.scrollTo(id: ChatTimelineTarget.row($0), anchor: .top) })
        }
        .overlay(alignment: .bottomTrailing) {
            if let label = model.latestLabel {
                Button(action: model.jumpToLatest) {
                    Text(verbatim: label)
                        .font(Typography.meta)
                        .foregroundStyle(palette.actionInk)
                        .padding(.horizontal, Spacing.md)
                        .frame(minHeight: HitTarget.control)
                        .ground(.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                        .overlay { RoundedRectangle(cornerRadius: CornerRadius.control).strokeBorder(palette.borderStrong) }
                        .contentShape(RoundedRectangle(cornerRadius: CornerRadius.control))
                }
                .buttonStyle(.plain)
                .padding(Spacing.sm)
            }
        }
        .transaction {
            // Keep the current viewport, not SwiftUI's former bottom edge or
            // focused row, during disclosure. Earlier pages still anchor to a row.
            if !model.isFollowingLatest && disclosureBeforePaging != model.disclosureRevision {
                $0.scrollContentOffsetAdjustmentBehavior = .disabled
            }
        }
    }

    private func jumpToQuote(_ key: ChatItemKey) {
        guard model.canJumpToQuote(key) else { return }
        model.setFollowingLatest(false)
        position.scrollTo(id: ChatTimelineTarget.row(.item(key)), anchor: .center)
        if !reduceMotion && model.reading.failure == nil { model.flashQuote(key) }
    }

    private var loadEarlier: some View {
        Button("Load earlier", action: loadEarlierPage)
            .buttonStyle(LoopflowButtonStyle())
    }

    private func loadEarlierPage() {
        disclosureBeforePaging = model.disclosureRevision
        model.setFollowingLatest(false)
        actions.loadEarlier()
    }

    private func loadMore(_ key: ChatItemKey) {
        model.setFollowingLatest(false)
        actions.loadMore(key)
    }

    private var retry: some View {
        Button("Retry", action: actions.retry)
            .buttonStyle(LoopflowButtonStyle())
    }

    private func wakeNotice(started: Date, inTranscript: Bool) -> some View {
        let deadline = started.addingTimeInterval(30)
        return TimelineView(.explicit([started, deadline])) { context in
            let timedOut = max(context.date, .now) >= deadline
            let title = timedOut ? "Machine is still waking" : "Waking Machine…"
            if inTranscript {
                banner(title) { wakeRetry(timedOut) }
            } else {
                StateView(title) { wakeRetry(timedOut) }
            }
        }
        .id(started)
    }

    @ViewBuilder
    private func wakeRetry(_ timedOut: Bool) -> some View {
        if timedOut {
            Button("Try again", action: actions.retry)
                .buttonStyle(LoopflowButtonStyle())
        }
    }

    @MainActor
    public static func staleTitle(for model: SessionChatModel, session: TranscriptSession? = nil) -> String {
        let time = model.receivedAt?.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits))
        if (model.session ?? session)?.isEndedHeadless == true {
            return time.map { "As of \($0)" } ?? "Last good reading"
        }
        if model.reading.value?.turns.last?.state == .running {
            return time.map { "Was working as of \($0)" } ?? "Was working at the last good reading"
        }
        return time.map { "As of \($0) · Nothing here says it stopped" } ?? "Last good reading · Nothing here says it stopped"
    }

    private func banner<Actions: View>(
        _ title: String, detail: FailureText? = nil, @ViewBuilder actions: () -> Actions
    ) -> some View {
        let text = VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: title).contentStrongFont()
            detail?.inlineText.foregroundStyle(palette.textSecondary)
        }
        return ViewThatFits(in: .horizontal) {
            HStack(spacing: Spacing.sm) {
                text.fixedSize()
                Spacer(minLength: 0)
                actions()
            }
            VStack(alignment: .leading, spacing: Spacing.xs) {
                text
                actions()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
        .ground(.surfaceMuted)
        .overlay(alignment: .bottom) { Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline) }
    }

    private struct ScrollExtent: Equatable {
        let nearLatest: Bool
        let content: CGFloat
        let viewport: CGFloat
        let offset: CGFloat

        init(_ geometry: ScrollGeometry) {
            content = geometry.contentSize.height
            viewport = geometry.containerSize.height
            offset = geometry.contentOffset.y
            nearLatest = content - geometry.visibleRect.maxY <= Spacing.lg
        }
    }

    private struct FindScan: Equatable {
        let query: String?
        let revision: UUID
        let prefixes: Set<String>
    }
}

@MainActor @Observable
private final class ChatVisibleRows {
    var targets: [ChatTimelineTarget] = []
    private var workItems: Set<ChatItemKey> = []

    func scrollTarget(for target: ChatTimelineProjection.Row.ID?, viewport: SessionChatModel.SavedViewport?,
                      in timelineOrder: [ChatTimelineTarget]) -> ChatTimelineTarget? {
        guard let target, case .item = target else { return nil }
        if let viewport { return targets.contains(viewport.target) ? nil : viewport.target }
        // A passage peeking out at the top still needs bottom alignment unless history runs out.
        let row = ChatTimelineTarget.row(target)
        let visible = Set(targets)
        guard visible.contains(row) else { return row }
        // Use the timeline's order to locate the viewport edges.
        if let first = timelineOrder.first, visible.contains(first) { return nil }
        if timelineOrder.last(where: visible.contains) == row { return nil }
        return row
    }

    func updateWorkItemVisibility(_ key: ChatItemKey, _ isVisible: Bool) {
        if isVisible { workItems.insert(key) } else { workItems.remove(key) }
    }

    func readingPosition(in model: SessionChatModel) -> (firstTurn: ChatTurn?, bottomItem: ChatItemKey?) {
        let timeline = model.timeline
        let indices = targets.compactMap { target -> Int? in
            guard case .row(let id) = target else { return nil }
            return timeline.indexByID[id]
        }
        let firstTurn = indices.min().map { timeline.turns[timeline.rows[$0].turnIndex] }
        // Rules and seams can start a turn, but only items can be handed off.
        guard let last = indices.lazy.filter({ timeline.rows[$0].itemKey != nil }).max() else {
            return (firstTurn, nil)
        }
        let row = timeline.rows[last]
        if case .work(let burst) = row.content, model.isExpanded(burst) {
            return (firstTurn, burst.items.last { workItems.contains($0.key) }?.key ?? burst.id)
        }
        return (firstTurn, row.lastItemKey)
    }
}

/// Keep the answering header and handoff cursor out of the transcript body.
/// Only a pending restore or join needs to observe row visibility there.
private struct ChatReadingOverlay: View {
    let model: SessionChatModel
    let visible: ChatVisibleRows
    let joining: Bool
    let hasOlder: Bool
    let loadEarlier: () -> Void
    let revealPrompt: (ChatTimelineProjection.Row.ID) -> Void

    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        let position = visible.readingPosition(in: model)
        answering(position.firstTurn)
            .onChange(of: position.bottomItem) { _, key in
                if !joining { model.lastVisibleKey = key }
            }
    }

    @ViewBuilder
    private func answering(_ turn: ChatTurn?) -> some View {
        if let turn {
            if let prompt = turn.answeringPrompt,
               case .request(_, let body) = prompt.content {
                let target = ChatTimelineProjection.Row.ID.item(prompt.key)
                if !visible.targets.contains(.row(target)) {
                    let title = body.text.split(maxSplits: 1, whereSeparator: \.isNewline).first.map(String.init) ?? ""
                    Button {
                        model.setFollowingLatest(false)
                        revealPrompt(target)
                    } label: {
                        answeringHeader(title.isEmpty ? "Prompt" : title)
                    }
                    .buttonStyle(.plain)
                }
            } else if turn.key == nil && hasOlder {
                Button(action: loadEarlier) {
                    answeringHeader("Load earlier")
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func answeringHeader(_ title: String) -> some View {
        HStack(spacing: Spacing.sm) {
            Text("Answering").contentStrongFont()
            Text(verbatim: title)
                .lineLimit(1)
                .foregroundStyle(palette.textSecondary)
            Spacer(minLength: 0)
        }
        .contentFont()
        .padding(.horizontal, density.textInset)
        .readingColumn(density)
        .frame(minHeight: HitTarget.control)
        .ground(.stage)
        .overlay(alignment: .bottom) { Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline) }
        .contentShape(Rectangle())
    }
}
