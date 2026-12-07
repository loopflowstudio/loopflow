import SwiftUI
#if os(macOS)
import AppKit

private struct TranscriptScrollMarker: NSViewRepresentable {
    let model: SessionChatModel

    func makeNSView(context: Context) -> NSView { NSView() }
    func updateNSView(_ view: NSView, context: Context) { model.transcriptScrollMarkers.add(view) }
}

extension SessionChatModel {
    /// AppKit sends paging keys to the pane's reading responder, not its sibling scroll view.
    public func scrollTranscript(for key: NSEvent.SpecialKey?, in window: NSWindow?) -> Bool {
        guard let window, let marker = transcriptScrollMarkers.allObjects.first(where: { $0.window === window }),
              let scroll = marker.enclosingScrollView else { return false }
        let clip = scroll.contentView
        var bounds = clip.bounds
        let start = clip.documentRect.minY
        let end = max(start, clip.documentRect.maxY - bounds.height)
        let readingDown: CGFloat = clip.isFlipped ? 1 : -1
        switch key {
        case .pageUp: bounds.origin.y -= readingDown * bounds.height
        case .pageDown: bounds.origin.y += readingDown * bounds.height
        case .home: bounds.origin.y = clip.isFlipped ? start : end
        case .end: bounds.origin.y = clip.isFlipped ? end : start
        default: return false
        }
        let origin = clip.constrainBoundsRect(bounds).origin
        let latest = clip.isFlipped ? end : start
        setFollowingLatest(abs(origin.y - latest) <= Spacing.lg)
        clip.scroll(to: origin)
        scroll.reflectScrolledClipView(clip)
        return true
    }
}
#endif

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
    public typealias RunShell = @MainActor (String) async throws -> ChatAttachment

    let steer: SessionChatModel.Steer
    let loadEarlier: () -> Void
    let loadMore: (ChatItemKey) -> Void
    let retry: () -> Void
    let openTerminal: (() -> Void)?
    let openReference: (MarkdownReference) -> Void
    let commands: () -> [SessionChatCommand]
    let completions: Complete?
    let completionCheckout: WorkspaceIdentity?
    let runShell: RunShell?
    let shellUnavailable: String

    public init(
        steer: @escaping SessionChatModel.Steer,
        loadEarlier: @escaping () -> Void,
        loadMore: @escaping (ChatItemKey) -> Void,
        retry: @escaping () -> Void,
        openTerminal: (() -> Void)? = nil,
        openReference: @escaping (MarkdownReference) -> Void,
        commands: @escaping () -> [SessionChatCommand] = { [] },
        completions: Complete? = nil,
        completionCheckout: WorkspaceIdentity? = nil,
        runShell: RunShell? = nil,
        shellUnavailable: String = "Local checkout unavailable. Use the Shell tab (⌃`)."
    ) {
        self.steer = steer
        self.loadEarlier = loadEarlier
        self.loadMore = loadMore
        self.retry = retry
        self.openTerminal = openTerminal
        self.openReference = openReference
        self.commands = commands
        self.completions = completions
        self.completionCheckout = completionCheckout
        self.runShell = runShell
        self.shellUnavailable = shellUnavailable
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

    @Environment(\.hardwareKeyboardConnected) private var hardwareKeyboardConnected
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.copyText) private var copyText
    @Environment(\.openURL) private var openURL
    @State private var position = ScrollPosition(idType: ChatTimelineProjection.Row.ID.self)
    @State private var visible: Set<ChatTimelineProjection.Row.ID> = []
    @State private var visibleReads: Set<ChatItemKey> = []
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
        link: PendingChanges.Link = .connected
    ) {
        self.model = model
        self.actions = actions
        self.hostSession = session
        self.waitingInTerminal = waitingInTerminal
        self.referencePrefixes = referencePrefixes
        self.link = link
    }

    public var body: some View {
        VStack(spacing: 0) {
            toolbar
            Divider()
            if let find = model.find {
                ChatFindBar(model: model, label: find.label)
                Divider()
            }
            if link == .connected, let reason = model.reading.failure, model.reading.value != nil {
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
            transcript
            ChatComposerView(model: model, isReadOnly: session?.isEndedHeadless == true,
                             actions: actions, jumpToQuote: jumpToQuote, canSend: link == .connected)
                .overlay(alignment: .top) {
                    let fade = Spacing.sm + Spacing.xxs
                    LinearGradient(colors: [palette.background.opacity(0), palette.background],
                                   startPoint: .top, endPoint: .bottom)
                        .frame(height: fade)
                        .offset(y: -fade)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
        }
        .allowsHitTesting(!model.commandListOpen)
        .overlay(alignment: .top) {
            if model.commandListOpen {
                ChatCommandList(commands: model.platformReadingCommands + actions.commands(), close: model.closeCommandList)
                    .padding(Spacing.md)
            }
        }
        .chatReadingShortcuts(model: model)
        .task(id: FindScan(query: model.find?.query, revision: model.timelineRevision, prefixes: referencePrefixes)) {
            await model.refreshFind(referencePrefixes: referencePrefixes)
        }
        .onChange(of: model.find?.current) { _, match in
            guard let match else { return }
            model.setFollowingLatest(false)
            position.scrollTo(id: match.row, anchor: .center)
        }
        .onChange(of: model.focusedTurn) { _, key in
            guard let key, let row = model.timeline.anchor(for: key), !visible.contains(row.id) else { return }
            position.scrollTo(id: row.id, anchor: .center)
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
        .background(palette.background)
        .environment(\.openURL, OpenURLAction { url in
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

    private var toolbar: some View {
        @Bindable var model = model
        let density = Picker("Transcript detail", selection: $model.density) {
            ForEach(ChatDensity.allCases, id: \.self) { density in
                Text(verbatim: density.rawValue).tag(density)
            }
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .fixedSize()
        let layout = ViewThatFits(in: .horizontal) {
            HStack(spacing: Spacing.md) {
                toolbarTitle.fixedSize()
                Spacer(minLength: 0)
                handoffButton()
                density
            }
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if session?.isHeadless == true { toolbarTitle }
                HStack(spacing: Spacing.sm) {
                    handoffButton()
                    Spacer(minLength: 0)
                    density
                }
            }
        }
        return layout.padding(.horizontal, Spacing.md).padding(.vertical, Spacing.xs)
    }

    private var toolbarTitle: some View {
        let headless = session.flatMap { $0.isHeadless ? $0 : nil }
        let heading = headless.map { session in
            if let skill = session.skill, skill != session.title {
                return "\(skill) · \(session.title)"
            }
            return session.title
        } ?? "Transcript"
        return VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: heading)
                .font(Typography.textStrong)
                .lineLimit(1)
                .accessibilityAddTraits(.isHeader)
            if let headless {
                HStack(spacing: Spacing.xs) {
                    badge("Headless")
                    if headless.isEnded { badge("Ended") }
                }
                .fixedSize()
            }
        }
    }

    @ViewBuilder
    private func handoffButton() -> some View {
        if let destination = model.handoffDestination {
            Button("Continue on \(destination)") {
                Task { await model.handoffReading() }
            }
            .buttonStyle(LoopflowButtonStyle())
            .disabled(!model.canHandoffReading)
            .fixedSize()
        }
    }

    private func badge(_ label: String) -> some View {
        Text(verbatim: label)
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .padding(.horizontal, Spacing.xs)
            .background(palette.surfaceMuted, in: Capsule())
    }

    @ViewBuilder
    private var transcript: some View {
        if let value = model.reading.value {
            if let title = value.emptyTitle {
                let isFresh = model.reading.failure == nil
                let readingSession = isFresh ? session : value.session
                StateView(readingSession?.isEndedHeadless == true ? "This Session ended with no recorded messages." : title,
                          sentence: isFresh ? emptySentence(source: value.source) : nil) {
                    if value.hasOlder { loadEarlier }
                }
                if let digest = model.catchUpDigest, digest.activity == .outsideWindow {
                    ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
                        .padding(.horizontal, Spacing.lg)
                }
            } else if case .factsOnly(let reason, let count) = value.source {
                let title = count == 1 ? "1 recorded turn" : "\(count) recorded turns"
                if model.timeline.rows.isEmpty {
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
        } else if link == .connected, let reason = model.reading.failure {
            StateView("Transcript unreadable", sentence: reason) { retry }
        } else {
            StateView("Reading transcript")
        }
    }

    private func emptySentence(source: ChatSource) -> String? {
        if session?.isHeadless == true {
            guard session?.isEnded != true else { return nil }
            return source == .noConversation ? "Waiting for this Session to start." : "Waiting for recorded messages."
        }
        return source == .noConversation ? "Send a message to start the conversation." : "Send a message or wait for the next reply."
    }

    private func timeline(hasOlder: Bool) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if hasOlder { loadEarlier }
                ForEach(model.timeline.rows) { row in
                    ChatTimelineRowView(row: row, turn: model.timeline.turns[row.turnIndex],
                                        referencePrefixes: referencePrefixes, loadMore: loadMore,
                                        willToggleDisclosure: { wasExpanded in
                                            collapseRevision = wasExpanded ? model.timelineRevision : nil
                                        }, model: model, hover: turnHover,
                                        readVisibility: updateReadVisibility)
                        .id(row.id)
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.md)
            #if os(macOS)
            .background(TranscriptScrollMarker(model: model))
            #endif
        }
        .chatTranscriptInteraction {
            userScrolling = false
            model.setFollowingLatest(false)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .scrollPosition($position, anchor: .top)
        .onScrollTargetVisibilityChange(idType: ChatTimelineProjection.Row.ID.self, threshold: 0.01) {
            visible = Set($0)
        }
        .onChange(of: bottomVisibleKey, initial: true) { _, key in model.lastVisibleKey = key }
        .task(id: model.continuityScrollTarget) { [target = model.continuityScrollTarget] in
            // The rule and its target are installed by the same view update.
            // Scroll after that update, not from its synchronous change callback.
            guard let target, !Task.isCancelled, target == model.continuityScrollTarget else { return }
            model.followContinuity(to: target)
            let anchor: UnitPoint = switch target {
            case .item, .reads: .bottom
            default: .top
            }
            position.scrollTo(id: target, anchor: anchor)
        }
        .onScrollPhaseChange { _, phase, context in
            turnHover.scrolling(phase.isScrolling && phase != .tracking)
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
            if open { turnHover.dismiss() }
        }
        .onScrollGeometryChange(for: ScrollExtent.self, of: ScrollExtent.init) { old, new in
            if old.offset != new.offset { turnHover.dismiss() }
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
        .overlay(alignment: .topLeading) { answering(hasOlder: hasOlder) }
        .overlay(alignment: .bottomTrailing) {
            if let label = model.latestLabel {
                Button(action: model.jumpToLatest) {
                    Text(verbatim: label)
                        .font(Typography.textStrong)
                        .foregroundStyle(palette.actionInk)
                        .padding(.horizontal, Spacing.md)
                        .frame(minHeight: HitTarget.control)
                        .background(palette.surface, in: Capsule())
                        .overlay { Capsule().strokeBorder(palette.borderStrong) }
                        .contentShape(Capsule())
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

    private var bottomVisibleKey: ChatItemKey? {
        visible.compactMap { model.timeline.indexByID[$0] }.sorted(by: >).lazy.compactMap { index in
            let row = model.timeline.rows[index]
            if case .reads(let cluster) = row.content, model.isExpanded(cluster) {
                return cluster.items.last { visibleReads.contains($0.key) }?.key ?? cluster.id
            }
            return row.lastItemKey
        }.first
    }

    private func updateReadVisibility(_ key: ChatItemKey, _ isVisible: Bool) {
        if isVisible { visibleReads.insert(key) } else { visibleReads.remove(key) }
    }

    private func jumpToQuote(_ key: ChatItemKey) {
        guard model.canJumpToQuote(key) else { return }
        model.setFollowingLatest(false)
        position.scrollTo(id: ChatTimelineProjection.Row.ID.item(key), anchor: .center)
        if !reduceMotion && model.reading.failure == nil { model.flashQuote(key) }
    }

    @ViewBuilder
    private func answering(hasOlder: Bool) -> some View {
        if let first = visible.compactMap({ model.timeline.indexByID[$0] }).min() {
            let turn = model.timeline.turns[model.timeline.rows[first].turnIndex]
            if let prompt = turn.answeringPrompt,
               case .request(_, let body) = prompt.content {
                let target = ChatTimelineProjection.Row.ID.item(prompt.key)
                if !visible.contains(target) {
                    let title = body.text.split(maxSplits: 1, whereSeparator: \.isNewline).first.map(String.init) ?? ""
                    Button {
                        model.setFollowingLatest(false)
                        position.scrollTo(id: target, anchor: .top)
                    } label: {
                        answeringHeader(title.isEmpty ? "Prompt" : title)
                    }
                    .buttonStyle(.plain)
                }
            } else if turn.key == nil && hasOlder {
                Button(action: loadEarlierPage) {
                    answeringHeader("Load earlier")
                }
                .buttonStyle(.plain)
            }
        }
    }

    private func answeringHeader(_ title: String) -> some View {
        HStack(spacing: Spacing.sm) {
            Text("Answering").font(Typography.textStrong)
            Text(verbatim: title)
                .lineLimit(1)
                .foregroundStyle(palette.textSecondary)
            Spacer(minLength: 0)
        }
        .font(Typography.text)
        .padding(.horizontal, Spacing.lg)
        .frame(minHeight: HitTarget.control)
        .background(palette.surface)
        .overlay(alignment: .bottom) { Divider() }
        .contentShape(Rectangle())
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
        _ title: String, sentence: String, @ViewBuilder actions: () -> Actions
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
        .overlay(alignment: .bottom) { Divider() }
    }

    private func bannerText(_ title: String, sentence: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: title).font(Typography.textStrong)
            Text(verbatim: sentence).font(Typography.meta).foregroundStyle(palette.textSecondary)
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
