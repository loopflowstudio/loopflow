import SwiftUI

struct ChatCitationSelection {
    let source: ChatItemKey
    let text: String
}

struct ChatContinuityRule: View {
    let label: String
    let dismiss: (() -> Void)?
    @Environment(\.palette) private var palette

    init(_ label: String, dismiss: (() -> Void)? = nil) {
        self.label = label
        self.dismiss = dismiss
    }

    var body: some View {
        HStack(spacing: Spacing.sm) {
            hairline
            Text(verbatim: label)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
            hairline
            if let dismiss {
                Button(action: dismiss) {
                    Image(systemName: "xmark")
                        .font(Typography.meta)
                        .frame(minWidth: HitTarget.control, minHeight: HitTarget.control)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss catch-up")
            }
        }
        .padding(.vertical, Spacing.xs)
    }

    private var hairline: some View {
        VStack(spacing: 0) { Divider() }
            .frame(minWidth: Spacing.sm)
            .accessibilityHidden(true)
    }
}

struct ChatTimelineRowView: View {
    let row: ChatTimelineProjection.Row
    let turn: ChatTurn
    let referencePrefixes: Set<String>
    let loadMore: (ChatItemKey) -> Void
    let willToggleDisclosure: (Bool) -> Void
    let model: SessionChatModel
    let hover: ChatTurnHover
    let workItemVisibility: (ChatItemKey, Bool) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.copyText) private var copyText

    private func copyTurn() {
        copyText?(turn.markdown)
    }

    var body: some View {
        let envelope = content
            .overlay(alignment: .topTrailing) {
                if let anchor = row.turnAnchor, row.itemKey == anchor, !isRequest {
                    // Request-less turns already have an inset before the
                    // first item. Use it without changing the lazy row height.
                    turnActions(anchor).offset(y: -Spacing.sm)
                }
            }
            .overlay {
                if let key = row.itemKey, key == model.focusedTurn || key == model.flashedQuote {
                    RoundedRectangle(cornerRadius: CornerRadius.row)
                        .strokeBorder(palette.keyboardFocus)
                        .allowsHitTesting(false)
                        .accessibilityHidden(true)
                }
            }
            .onDisappear { hover.exit(row.id) }
        #if os(macOS)
        envelope.background {
            if let anchor = row.turnAnchor, row.itemKey != nil {
                ChatTurnHoverRegion(enter: { hover.enter(row.id, turn: anchor, moved: $0) },
                                    exit: { hover.exit(row.id) })
            }
        }
        #else
        envelope.onContinuousHover { phase in
            guard let anchor = row.turnAnchor, row.itemKey != nil else { return }
            switch phase {
            case .active: hover.enter(row.id, turn: anchor, moved: true)
            case .ended: hover.exit(row.id)
            }
        }
        #endif
    }

    private var isRequest: Bool {
        if case .item(let item) = row.content, case .request = item.content { return true }
        return false
    }

    private func turnActions(_ anchor: ChatItemKey) -> some View {
        HoverRevealed(when: { hover.turn == anchor }) {
            HStack(spacing: Spacing.sm) {
                if let date = turn.startedAt.flatMap(ChatTimestampFormatter.recordedDate) {
                    Text(verbatim: ChatTimestampFormatter.label(for: date)).monospacedDigit()
                }
                Button(action: copyTurn) { turnActionLabel("Copy") }
                    .accessibilityLabel("Copy turn")
                if turn.items.contains(where: \.isAgentMessage) {
                    Button { model.cite(turn: turn) } label: { turnActionLabel("Cite") }
                        .accessibilityLabel("Cite turn")
                }
            }
            .buttonStyle(.plain)
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .lineLimit(1)
            .fixedSize(horizontal: true, vertical: false)
            .frame(minHeight: HitTarget.minimum)
        }
    }

    private func turnActionLabel(_ title: LocalizedStringKey) -> some View {
        Text(title).frame(minWidth: HitTarget.minimum, minHeight: HitTarget.minimum)
            .contentShape(Rectangle())
    }

    @ViewBuilder
    private var content: some View {
        switch row.content {
        case .seam(let conversation, _):
            HStack(spacing: Spacing.sm) {
                Text(conversation.harness.map { "New \($0) conversation" } ?? "New conversation")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .accessibilityAddTraits(.isHeader)
                VStack(spacing: 0) { Divider() }.accessibilityHidden(true)
            }
            .padding(.top, Spacing.lg)
        case .work(let burst):
            workBurst(burst)
                .padding(.top, row.followsWork ? 0 : Spacing.sm)
        case .handoffRule(let handoff):
            ChatContinuityRule("Read on \(handoff.from.device) up to here")
        case .catchUpDigest(let digest):
            ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
        case .item(let item):
            itemContent(item).padding(.top, itemSpacing)
        }
    }

    private var itemSpacing: CGFloat {
        if row.content.isWork { return row.followsWork ? 0 : Spacing.sm }
        if isRequest { return row.turnIndex == 0 ? 0 : Spacing.xl }
        return Spacing.md
    }

    private func workBurst(_ burst: ChatTimelineProjection.WorkBurst) -> some View {
        let expanded = model.isExpanded(burst)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            disclosure(expanded, toggle: { model.toggleExpanded(burst) }) {
                Text(verbatim: burst.label)
                if let duration = burst.durationLabel {
                    Text(verbatim: "· \(duration)")
                }
            }
            if expanded {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(burst.items) { item in
                        itemContent(item, inBurst: true)
                            .onScrollVisibilityChange(threshold: 0.01) { workItemVisibility(item.key, $0) }
                            .onDisappear { workItemVisibility(item.key, false) }
                    }
                }
                .modifier(ChatTraceGuide(color: palette.border))
                .padding(.leading, Spacing.xs)
            }
        }
    }

    @ViewBuilder
    private func itemContent(_ item: ChatItem, inBurst: Bool = false) -> some View {
        switch item.content {
        case .request(let from, let body):
            VStack(alignment: .leading, spacing: Spacing.xs) {
                HStack(spacing: Spacing.sm) {
                    Text(from == .person ? "You" : "Injected request")
                        .font(Typography.textStrong)
                        .foregroundStyle(palette.textSecondary)
                    Spacer(minLength: 0)
                    if row.turnAnchor == item.key { turnActions(item.key) }
                }
                prose(body, key: item.key)
            }
            .padding(.horizontal, Spacing.md)
            .padding(.vertical, Spacing.sm)
            .background {
                if from == .person {
                    RoundedRectangle(cornerRadius: CornerRadius.row).fill(palette.surfaceMuted)
                }
            }
            .contextMenu { Button("Copy turn", action: copyTurn) }
        case .message(let body):
            prose(body, key: item.key, selectableCitation: true)
                .contextMenu {
                    Button("Copy turn", action: copyTurn)
                    #if canImport(AppKit)
                    Button("Cite") { model.cite(turn: turn) }
                    #endif
                }
        case .thought(let body):
            let expanded = inBurst || model.density == .all || model.isExpanded(item.key)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if inBurst || model.density == .all {
                    Text("Thought")
                        .font(Typography.meta)
                        .padding(.top, Spacing.xs)
                } else {
                    disclosure(expanded, toggle: { model.toggleExpanded(item.key) }) {
                        Text("Thought")
                    }
                }
                if expanded {
                    prose(body, key: item.key, style: .secondary)
                        .modifier(ChatTraceGuide(color: palette.border))
                }
            }
            .foregroundStyle(palette.textSecondary)
        case .tool(let name, let effect, let status, let subject, let input, let output, let duration):
            tool(item.key, presentation: ChatToolPresentation(name: name, effect: effect, status: status,
                                                             subject: subject, duration: duration),
                 input: input, output: output)
        case .omittedRecord(let reason, let sourceBytes):
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Record not shown (\(sourceBytes) bytes)")
                    .font(Typography.textStrong)
                Text(verbatim: reason)
                    .font(Typography.meta)
            }
            .foregroundStyle(palette.textSecondary)
        }
    }

    private func tool(
        _ key: ChatItemKey, presentation: ChatToolPresentation, input: ChatText?, output: ChatText?
    ) -> some View {
        let failed = presentation.status == .failed
        let hasDetails = presentation.hasDetails(input: input, output: output)
        let expanded = failed || model.isExpanded(key)
        let reference = presentation.reference(trackerPrefixes: referencePrefixes)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(spacing: Spacing.sm) {
                if hasDetails && !failed {
                    disclosure(expanded, fillsRow: reference == nil, toggle: { model.toggleExpanded(key) }) {
                        toolTitle(presentation, includesSubject: reference == nil)
                        if reference == nil { toolDetail(presentation) }
                    }
                } else {
                    toolTitle(presentation, includesSubject: reference == nil)
                    if reference == nil { toolDetail(presentation) }
                }
                if let reference, let subject = presentation.subject {
                    Link(destination: reference) {
                        Text(verbatim: subject.text)
                            .font(Typography.mono)
                            .foregroundStyle(palette.accentInk)
                            .lineLimit(1)
                            .frame(minHeight: HitTarget.control)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    toolDetail(presentation)
                }
            }
            .frame(minHeight: HitTarget.control)
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            if expanded && hasDetails {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if presentation.name != presentation.title {
                        Text(verbatim: presentation.name).font(Typography.meta)
                    }
                    if let input { payload(input, title: "Input", key: key, field: .input) }
                    if let output {
                        // The window reads input chunks before output chunks.
                        payload(output, title: "Output", key: key, field: .output,
                                canLoadMore: input?.hasMore != true)
                    }
                }
                .foregroundStyle(palette.textSecondary)
                .modifier(ChatTraceGuide(color: failed ? nil : palette.border))
            }
        }
        .modifier(ChatTraceGuide(color: failed ? palette.failure : nil))
    }

    @ViewBuilder
    private func toolTitle(_ presentation: ChatToolPresentation, includesSubject: Bool) -> some View {
        Text(verbatim: presentation.title).lineLimit(1).layoutPriority(1)
        if includesSubject, let subject = presentation.subject {
            Text(verbatim: subject.text).font(Typography.mono).lineLimit(1)
        }
    }

    @ViewBuilder
    private func toolDetail(_ presentation: ChatToolPresentation) -> some View {
        if let detail = presentation.detail {
            Text(verbatim: "· \(detail)")
                .font(Typography.meta)
                .foregroundStyle(presentation.status == .failed ? palette.failure : palette.textSecondary)
        }
    }

    private func disclosure<Label: View>(
        _ expanded: Bool, fillsRow: Bool = true, toggle: @escaping () -> Void, @ViewBuilder label: () -> Label
    ) -> some View {
        Button {
            willToggleDisclosure(expanded)
            toggle()
        } label: {
            HStack(spacing: Spacing.sm) {
                Image(systemName: expanded ? "chevron.down" : "chevron.right")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .accessibilityHidden(true)
                label()
                if fillsRow { Spacer(minLength: 0) }
            }
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .frame(minHeight: HitTarget.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(expanded ? "Expanded" : "Collapsed")
    }

    private func prose(
        _ body: ChatText, key: ChatItemKey, selectableCitation: Bool = false, style: MarkdownBlocks.Style = .body
    ) -> some View {
        let markdown = MarkdownBlocks(source: body.text, highlight: model.find?.proseHighlight(for: key),
                                      referencePrefixes: referencePrefixes, style: style).equatable()
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            if selectableCitation {
                markdown.chatSelectionCitation(source: key, model: model)
            } else {
                markdown
            }
            if body.hasMore { previewFooter(body, key: key) }
        }
    }

    private func payload(_ body: ChatText, title: String, key: ChatItemKey, field: ChatFindState.Field,
                         canLoadMore: Bool = true) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: title)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            Text(highlighted(body.text, key: key, field: field))
                .font(Typography.mono)
                .textSelection(.enabled)
            if body.hasMore { previewFooter(body, key: key, canLoadMore: canLoadMore) }
        }
    }

    private func highlighted(_ text: String, key: ChatItemKey, field: ChatFindState.Field) -> AttributedString {
        var result = AttributedString(text)
        if let match = model.find?.current, match.key == key, match.field == field,
           let range = Range(match.range, in: result) {
            result[range].backgroundColor = palette.keyboardFocus.opacity(0.45)
        }
        return result
    }

    private func previewFooter(_ body: ChatText, key: ChatItemKey, canLoadMore: Bool = true) -> some View {
        HStack(spacing: Spacing.sm) {
            Text("\(body.omittedBytes) bytes not loaded")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            if canLoadMore {
                Button("Load more") { loadMore(key) }
                    .buttonStyle(LoopflowButtonStyle())
            }
        }
    }
}

private struct ChatTraceGuide: ViewModifier {
    let color: Color?

    func body(content: Content) -> some View {
        content
            .padding(.leading, color == nil ? 0 : Spacing.sm)
            .overlay(alignment: .leading) {
                if let color {
                    Rectangle().fill(color).frame(width: 1)
                        .accessibilityHidden(true)
                }
            }
    }
}
