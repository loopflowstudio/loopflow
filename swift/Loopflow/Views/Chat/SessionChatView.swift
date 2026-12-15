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

@MainActor
public struct SessionChatActions {
    public typealias Complete = @MainActor (ChatCompletionTrigger) async -> ChatCompletions
    public typealias AttachImage = @MainActor (ChatImagePayload) async throws -> ChatAttachment
    public typealias RunShell = @MainActor (String) async throws -> ChatAttachment
    public typealias ForkTurn = @MainActor (_ afterOID: String) async throws -> TurnFork

    public typealias ModelSwitcher = (machine: String, load: HarnessCatalogStore.Load, switchAgent: SessionChatModel.SwitchModel)

    let steer: SessionChatModel.Steer
    let loadEarlier: () -> Void
    let loadMore: (ChatItemKey) -> Void
    let retry: () -> Void
    let openTerminal: (() -> Void)?
    let openDeepLink: ((URL) -> Void)?
    let reviewComments: ReviewComments?
    let readPage: ((String, UInt64) async throws -> TaskFileSnapshot)?
    let openChanges: ((String, String) -> Void)?
    let openPage: ((String) -> Void)?
    let readTurnDiffs: (() async throws -> [SessionTurnDiff])?
    let readPatch: ChatTurnDiffCard.ReadPatch?
    let openReference: (MarkdownReference) -> Void
    let commands: () -> [SessionChatCommand]
    let completions: Complete?
    let completionCheckout: WorkspaceIdentity?
    let attachImage: AttachImage?
    let runShell: RunShell?
    let shellUnavailable: String
    let modelSwitcher: ModelSwitcher?
    let mobileCheckpoint: (submit: CheckpointReply.Submit, read: CheckpointReply.Read)?
    let forkTurn: ForkTurn?

    public init(
        steer: @escaping SessionChatModel.Steer,
        loadEarlier: @escaping () -> Void,
        loadMore: @escaping (ChatItemKey) -> Void,
        retry: @escaping () -> Void,
        openTerminal: (() -> Void)? = nil,
        openReference: @escaping (MarkdownReference) -> Void,
        openDeepLink: ((URL) -> Void)? = nil,
        reviewComments: ReviewComments? = nil,
        readPage: ((String, UInt64) async throws -> TaskFileSnapshot)? = nil,
        openPage: ((String) -> Void)? = nil,
        openChanges: ((String, String) -> Void)? = nil,
        readTurnDiffs: (() async throws -> [SessionTurnDiff])? = nil,
        readPatch: ((_ before: String, _ after: String) async throws -> TaskDiffSnapshot)? = nil,
        commands: @escaping () -> [SessionChatCommand] = { [] },
        completions: Complete? = nil,
        completionCheckout: WorkspaceIdentity? = nil,
        attachImage: AttachImage? = nil,
        runShell: RunShell? = nil,
        shellUnavailable: String = "Local checkout unavailable. Use the Shell tab (⌃`).",
        modelSwitcher: ModelSwitcher? = nil,
        mobileCheckpoint: (submit: CheckpointReply.Submit, read: CheckpointReply.Read)? = nil,
        forkTurn: ForkTurn? = nil
    ) {
        self.steer = steer
        self.loadEarlier = loadEarlier
        self.loadMore = loadMore
        self.retry = retry
        self.openTerminal = openTerminal
        self.openReference = openReference
        self.openDeepLink = openDeepLink
        self.reviewComments = reviewComments
        self.readPage = readPage
        self.openChanges = openChanges
        self.openPage = openPage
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
    let link: PendingChanges.Link
    let showsComposer: Bool
    let composerHeader: AnyView?
    let readyCheckpoint: WaitingStop?
    let checkpointShortcuts: Bool
    let stageFocused: Bool

    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.copyText) private var copyText
    @Environment(\.openURL) private var openURL
    @Environment(\.dismissGhostHint) private var dismissGhostHint
    @AppStorage(UserDefaults.chatActivityKey) private var activity = ChatActivity.grouped
    @AppStorage(UserDefaults.chatLiveTailKey) private var liveTailEnabled = true
    @State private var position = ScrollPosition(idType: ChatTimelineTarget.self)
    @State private var visible = ChatVisibleRows()
    @State private var turnDiffs: [SessionTurnDiff] = []
    @State private var turnDiffFailure: String?
    @State private var turnHover = ChatTurnHover()
    @State private var userScrolling = false
    @State private var collapseRevision: UUID?
    @State private var disclosureBeforePaging: UUID?

    public init(
        model: SessionChatModel,
        actions: SessionChatActions,
        session: TranscriptSession? = nil,
        waitingInTerminal: String? = nil,
        referencePrefixes: Set<String> = [],
        link: PendingChanges.Link = .connected,
        showsComposer: Bool = true,
        composerHeader: AnyView? = nil,
        readyCheckpoint: WaitingStop? = nil,
        checkpointShortcuts: Bool = true,
        stageFocused: Bool = true
    ) {
        self.model = model
        self.actions = actions
        self.hostSession = session
        self.waitingInTerminal = waitingInTerminal
        self.referencePrefixes = referencePrefixes
        self.link = link
        self.showsComposer = showsComposer
        self.composerHeader = composerHeader
        self.readyCheckpoint = readyCheckpoint
        self.checkpointShortcuts = checkpointShortcuts
        self.stageFocused = stageFocused
    }

    public var body: some View {
        VStack(spacing: 0) {
            if link == .connected, let started = model.awaitingFirstLive, model.reading.value != nil {
                wakeNotice(started: started, inTranscript: true)
            } else if link == .connected, let reason = model.reading.failure, model.reading.value != nil {
                banner(Self.staleTitle(for: model, session: session), sentence: reason) { retry }
            }
            if let waitingInTerminal, let openTerminal = actions.openTerminal,
               model.lastReadSucceeded, session?.isHeadless != true {
                banner("Waiting in terminal", sentence: waitingInTerminal) {
                    Button("Open TUI", action: openTerminal)
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
            if let notice = model.continuityNotice {
                banner("Chat continuity", sentence: notice) {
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
                                 readyCheckpoint: readyCheckpoint,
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
            guard let key, let row = model.timeline.anchor(for: key), !visible.rows.contains(row.id) else { return }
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
        .environment(\.openURL, OpenURLAction { url in
            if url.scheme?.lowercased() == "loopflow", let route = actions.openDeepLink {
                route(url)
                return .handled
            }
            guard url.scheme?.lowercased() == MarkdownReference.scheme else {
                openURL(url)
                return .handled
            }
            guard let reference = MarkdownReference(url: url) else { return .discarded }
            actions.openReference(reference)
            return .handled
        })
        .environment(\.copyText, copyText ?? copyToPasteboard)
        .transaction {
            if reduceMotion || model.reading.failure != nil {
                $0.animation = nil
                $0.disablesAnimations = true
            }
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
                    banner(title, sentence: reason) { EmptyView() }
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
            StateView("Transcript unreadable", sentence: reason) { retry }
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
            turnDiffs = intervals
            turnDiffFailure = nil
        } catch is CancellationError {
        } catch {
            guard !Task.isCancelled else { return }
            turnDiffFailure = error.localizedDescription
        }
    }

    private var pageCard: ((String) -> ChatPageCard)? {
        guard let comments = actions.reviewComments, let read = actions.readPage, let open = actions.openPage else { return nil }
        return { ChatPageCard(path: $0, comments: comments, read: read, open: open) }
    }

    private func willToggleDisclosure(_ wasExpanded: Bool) {
        collapseRevision = wasExpanded ? model.timelineRevision : nil
        model.setFollowingLatest(false)
    }

    private func timeline(hasOlder: Bool) -> some View {
        // A remounted lazy stack reports its visible rows after laying out its
        // document. Wait for that before comparing its size to the saved one.
        let target = model.chatViewport != nil && visible.targets.isEmpty ? nil : model.continuityScrollTarget
        let timeline = model.timeline
        let pageCard = pageCard
        let targets = timeline.scrollTargets(turnDiffs, hasOlder: hasOlder, includePages: pageCard != nil)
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
                                                    workItemVisibility: visible.updateWorkItemVisibility)
                            }
                        case .page(let path):
                            pageCard?(path)
                        case .diff(let interval):
                            ChatTurnDiffCard(interval: interval, openChanges: actions.openChanges, read: actions.readPatch,
                                             fork: actions.forkTurn, comments: actions.reviewComments, model: model,
                                             canNote: showsComposer && session?.isEndedHeadless != true,
                                             willToggleDisclosure: willToggleDisclosure)
                        }
                    }
                }
                if link == .connected, let turnDiffFailure {
                    Text("Could not read checkout snapshots. \(turnDiffFailure)")
                        .font(Typography.meta)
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
            .background { model.transcriptScroll }
        }
        .chatTranscriptInteraction {
            userScrolling = false
            model.setFollowingLatest(false)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .scrollPosition($position, anchor: .top)
        .onScrollTargetVisibilityChange(idType: ChatTimelineTarget.self, threshold: 0.01) {
            visible.targets = $0
        }
        .task(id: target) {
            // The rule and its target are installed by the same view update.
            // Scroll after that update, not from its synchronous change callback.
            guard let target, !Task.isCancelled, target == model.continuityScrollTarget else { return }
            let savedOffset: CGFloat?
            if case .item = target { savedOffset = model.takeChatOffset() }
            else { savedOffset = nil }
            model.followContinuity(to: target)
            if let savedOffset {
                position.scrollTo(y: savedOffset)
                return
            }
            let anchor: UnitPoint = switch target {
            case .item: .bottom
            default: .top
            }
            position.scrollTo(id: ChatTimelineTarget.row(target), anchor: anchor)
        }
        .onScrollPhaseChange { _, phase, context in
            let scrolling = phase.isScrolling && phase != .tracking
            turnHover.scrolling(scrolling)
            if scrolling { dismissGhostHint() }
            switch phase {
            case .interacting, .decelerating:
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
            guard resized || old.nearLatest != new.nearLatest else { return }
            let collapsed = old.content >= new.content && old.viewport == new.viewport
                && collapseRevision == model.timelineRevision
            if userScrolling {
                collapseRevision = nil
                if model.isFollowingLatest != new.nearLatest { model.setFollowingLatest(new.nearLatest) }
            } else if model.continuityScrollTarget == nil {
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
            ChatReadingOverlay(model: model, visible: visible, hasOlder: hasOlder, loadEarlier: loadEarlierPage,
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
                        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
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
        _ title: String, sentence: String? = nil, @ViewBuilder actions: () -> Actions
    ) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: Spacing.sm) {
                bannerText(title, sentence: sentence).fixedSize()
                Spacer(minLength: 0)
                actions()
            }
            VStack(alignment: .leading, spacing: Spacing.xs) {
                bannerText(title, sentence: sentence)
                actions()
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
        .background(palette.surfaceMuted)
        .overlay(alignment: .bottom) { Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline) }
    }

    private func bannerText(_ title: String, sentence: String?) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: title).contentStrongFont()
            if let sentence {
                Text(verbatim: sentence).font(Typography.meta).foregroundStyle(palette.textSecondary)
            }
        }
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

enum ChatTimelineTarget: Hashable {
    case row(ChatTimelineProjection.Row.ID)
    case page(String)
    case diff(SessionTurnDiff)
}

extension ChatTimelineProjection {
    func scrollTargets(_ diffs: [SessionTurnDiff], hasOlder: Bool, includePages: Bool) -> [ChatTimelineTarget] {
        let intervals = placing(diffs, hasOlder: hasOlder)
        var targets: [ChatTimelineTarget] = []
        targets.reserveCapacity(rows.count + diffs.count)
        for diff in intervals[nil] ?? [] { targets.append(.diff(diff)) }
        for row in rows {
            let id = row.id
            targets.append(.row(id))
            if includePages, let pages = reviewPages[id] {
                for path in pages { targets.append(.page(path)) }
            }
            for diff in intervals[id] ?? [] { targets.append(.diff(diff)) }
        }
        return targets
    }
}

@MainActor @Observable
private final class ChatVisibleRows {
    var targets: [ChatTimelineTarget] = []
    var rows: [ChatTimelineProjection.Row.ID] {
        targets.compactMap {
            if case .row(let id) = $0 { return id }
            return nil
        }
    }
    private var workItems: Set<ChatItemKey> = []

    func updateWorkItemVisibility(_ key: ChatItemKey, _ isVisible: Bool) {
        if isVisible { workItems.insert(key) } else { workItems.remove(key) }
    }

    func bottomItem(in model: SessionChatModel) -> ChatItemKey? {
        rows.compactMap { model.timeline.indexByID[$0] }.sorted(by: >).lazy.compactMap { index in
            let row = model.timeline.rows[index]
            if case .work(let burst) = row.content, model.isExpanded(burst) {
                return burst.items.last { self.workItems.contains($0.key) }?.key ?? burst.id
            }
            return row.lastItemKey
        }.first
    }
}

/// Keep the answering header and handoff cursor out of the transcript body.
/// Only a pending offset restore needs to observe row visibility there.
private struct ChatReadingOverlay: View {
    let model: SessionChatModel
    let visible: ChatVisibleRows
    let hasOlder: Bool
    let loadEarlier: () -> Void
    let revealPrompt: (ChatTimelineProjection.Row.ID) -> Void

    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        answering(rows: visible.rows)
            .onChange(of: visible.bottomItem(in: model)) { _, key in
                model.lastVisibleKey = key
            }
    }

    @ViewBuilder
    private func answering(rows: [ChatTimelineProjection.Row.ID]) -> some View {
        if let first = rows.compactMap({ model.timeline.indexByID[$0] }).min() {
            let turn = model.timeline.turns[model.timeline.rows[first].turnIndex]
            if let prompt = turn.answeringPrompt,
               case .request(_, let body) = prompt.content {
                let target = ChatTimelineProjection.Row.ID.item(prompt.key)
                if !rows.contains(target) {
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
        .background(palette.stage)
        .overlay(alignment: .bottom) { Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline) }
        .contentShape(Rectangle())
    }
}
