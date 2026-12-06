import SwiftUI

@MainActor
public struct SessionChatActions {
    let steer: SessionChatModel.Steer
    let loadEarlier: () -> Void
    let loadMore: (ChatItemKey) -> Void
    let retry: () -> Void
    let openTerminal: () -> Void
    let openReference: (MarkdownReference) -> Void

    public init(
        steer: @escaping SessionChatModel.Steer,
        loadEarlier: @escaping () -> Void,
        loadMore: @escaping (ChatItemKey) -> Void,
        retry: @escaping () -> Void,
        openTerminal: @escaping () -> Void,
        openReference: @escaping (MarkdownReference) -> Void
    ) {
        self.steer = steer
        self.loadEarlier = loadEarlier
        self.loadMore = loadMore
        self.retry = retry
        self.openTerminal = openTerminal
        self.openReference = openReference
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

    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.copyText) private var copyText
    @Environment(\.openURL) private var openURL
    @State private var position = ScrollPosition(idType: ChatTimelineProjection.Entry.ID.self)
    @State private var visible: Set<ChatTimelineProjection.Entry.ID> = []
    @State private var userScrolling = false

    public init(
        model: SessionChatModel,
        actions: SessionChatActions,
        waitingInTerminal: String? = nil,
        referencePrefixes: Set<String> = []
    ) {
        self.model = model
        self.actions = actions
        self.waitingInTerminal = waitingInTerminal
        self.referencePrefixes = referencePrefixes
    }

    public var body: some View {
        VStack(spacing: 0) {
            toolbar
            Divider()
            if let reason = model.reading.failure, model.reading.value != nil {
                banner(staleTitle, sentence: reason) { retry }
            }
            if let waitingInTerminal, model.reading.current != nil {
                banner("Waiting in terminal", sentence: waitingInTerminal) {
                    Button("Open TUI", action: actions.openTerminal)
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
            transcript
            Divider()
            ChatComposerView(model: model, steer: actions.steer)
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

    private var toolbar: some View {
        @Bindable var model = model
        return HStack(spacing: Spacing.md) {
            Text("Transcript")
                .font(Typography.textStrong)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            Picker("Transcript detail", selection: $model.density) {
                ForEach(ChatDensity.allCases, id: \.self) { density in
                    Text(verbatim: density.rawValue).tag(density)
                }
            }
            .pickerStyle(.segmented)
            .labelsHidden()
            .fixedSize()
        }
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
    }

    @ViewBuilder
    private var transcript: some View {
        if let value = model.reading.value {
            if let title = value.emptyTitle {
                let next = value.source == .noConversation
                    ? "Send a message to start the conversation."
                    : "Send a message or wait for the next reply."
                StateView(title, sentence: next) {
                    if value.hasOlder { loadEarlier }
                }
            } else if case .factsOnly(let reason, let count) = value.source {
                let title = count == 1 ? "1 recorded turn" : "\(count) recorded turns"
                if model.timeline.entries.isEmpty {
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
        } else if let reason = model.reading.failure {
            StateView("Transcript unreadable", sentence: reason) { retry }
        } else {
            StateView("Reading transcript")
        }
    }

    private func timeline(hasOlder: Bool) -> some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                if hasOlder { loadEarlier }
                ForEach(model.timeline.entries) { entry in
                    switch entry.content {
                    case .seam(let conversation):
                        HStack(spacing: Spacing.sm) {
                            Text("New \(conversation.harness) conversation")
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                                .accessibilityAddTraits(.isHeader)
                            VStack(spacing: 0) { Divider() }.accessibilityHidden(true)
                        }
                        .padding(.top, Spacing.lg)
                    case .row(let row, let followsTool):
                        let turn = model.timeline.turns[entry.turnIndex]
                        ChatTimelineRowView(
                            row: row, followsTool: followsTool, referencePrefixes: referencePrefixes,
                            loadMore: actions.loadMore, copyTurn: { (copyText ?? copyToPasteboard)(turn.markdown) },
                            model: model
                        )
                    }
                }
            }
            .scrollTargetLayout()
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.md)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .scrollPosition($position, anchor: .top)
        .onScrollTargetVisibilityChange(idType: ChatTimelineProjection.Entry.ID.self, threshold: 0.01) {
            visible = Set($0)
        }
        .onScrollPhaseChange { _, phase, context in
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
        .onScrollGeometryChange(for: ScrollExtent.self, of: ScrollExtent.init) { old, new in
            if userScrolling {
                if model.isFollowingLatest != new.nearLatest { model.setFollowingLatest(new.nearLatest) }
            } else if model.isFollowingLatest && (old.content != new.content || old.viewport != new.viewport) {
                // Size changes include a streamed edit to a row whose key is unchanged.
                position.scrollTo(edge: .bottom)
            }
        }
        .overlay(alignment: .topLeading) { answering(hasOlder: hasOlder) }
        .overlay(alignment: .bottomTrailing) {
            if let label = model.latestLabel {
                Button {
                    model.setFollowingLatest(true)
                    position.scrollTo(edge: .bottom)
                } label: {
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
    }

    @ViewBuilder
    private func answering(hasOlder: Bool) -> some View {
        if let first = visible.compactMap({ model.timeline.indexByID[$0] }).min() {
            let entry = model.timeline.entries[first]
            let turn = model.timeline.turns[entry.turnIndex]
            if let prompt = turn.answeringPrompt,
               case .request(_, let body) = prompt.content {
                let target = ChatTimelineProjection.Entry.ID.row(.item(prompt.key))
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
            } else if turn.turn.key == nil && hasOlder {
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
        model.setFollowingLatest(false)
        actions.loadEarlier()
    }

    private var retry: some View {
        Button("Retry", action: actions.retry)
            .buttonStyle(LoopflowButtonStyle())
    }

    private var staleTitle: String {
        let time = model.receivedAt?.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits))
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

        init(_ geometry: ScrollGeometry) {
            content = geometry.contentSize.height
            viewport = geometry.containerSize.height
            nearLatest = content - geometry.visibleRect.maxY <= Spacing.lg
        }
    }
}
