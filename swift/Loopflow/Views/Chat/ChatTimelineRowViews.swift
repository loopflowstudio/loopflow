import LoopflowDesign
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
    let copyShortcut: String?
    let citeShortcut: String?
    let workItemVisibility: (ChatItemKey, Bool) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.copyText) private var copyText

    private func copyTurn() {
        copyText?(turn.markdown)
    }

    var body: some View {
        let envelope = rowContent
            .overlay(alignment: .topTrailing) {
                if let anchor = row.turnAnchor, row.itemKey == anchor, !isRequest {
                    // Request-less turns already have an inset before the
                    // first item. Use it without changing the lazy row height.
                    turnActions(anchor).offset(y: -density.turnGap)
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

    @ViewBuilder private var rowContent: some View {
        if let provenance = turn.provenance, turn.answeringPrompt == nil,
           let key = row.itemKey, key == row.turnAnchor {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if case .retried = provenance {
                    let expanded = model.isExpanded(key)
                    disclosure(expanded, toggle: { model.toggleExpanded(key) }) {
                        Text(verbatim: provenance.chatLabel)
                    }
                    if expanded { provenanceDetail(provenance) }
                } else {
                    Text(verbatim: provenance.chatLabel)
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                        .padding(.leading, density.textInset)
                }
                content
            }
        } else {
            content
        }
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
                    .ghostHint("Copy turn", shortcut: copyShortcut)
                if turn.items.contains(where: \.isAgentMessage) {
                    Button { model.cite(turn: turn) } label: { turnActionLabel("Cite") }
                        .accessibilityLabel("Cite turn")
                        .ghostHint("Cite turn", shortcut: citeShortcut)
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
            workBurst(burst).padding(.top, itemSpacing)
        case .handoffRule(let handoff):
            ChatContinuityRule("Read on \(handoff.from.device) up to here")
        case .catchUpDigest(let digest):
            ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
        case .item(let item):
            if turn.answeringPrompt?.key == item.key, let provenance = turn.provenance {
                let expanded = model.isExpanded(item.key)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    disclosure(expanded, toggle: { model.toggleExpanded(item.key) }) {
                        Text(verbatim: provenance.chatLabel)
                    }
                    if expanded {
                        provenanceDetail(provenance)
                        itemContent(item)
                    }
                }
                .padding(.top, itemSpacing)
            } else {
                itemContent(item).padding(.top, itemSpacing)
            }
        }
    }

    @ViewBuilder private func provenanceDetail(_ provenance: TranscriptTurnProvenance) -> some View {
        if case .retried(let step, let reason) = provenance {
            Text(verbatim: "\(step) · \(reason)")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .padding(.horizontal, density.textInset)
        }
    }

    private var itemSpacing: CGFloat {
        if row.content.isWork { return row.followsWork ? 0 : density.turnGap }
        if isRequest { return row.turnIndex == 0 ? 0 : density.turnGap + Spacing.md }
        return density.turnGap + Spacing.xs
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
                .overlay(alignment: .leading) { trace(palette.border, width: Mark.hairline) }
            }
        }
    }

    @ViewBuilder
    private func itemContent(_ item: ChatItem, inBurst: Bool = false) -> some View {
        switch item.content {
        case .request(let from, let body):
            let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if from == .injected {
                    Text("Injected request")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
                prose(body, key: item.key)
            }
            .padding(.horizontal, density.textInset)
            .padding(.vertical, density.requestPadV)
            .background {
                if from == .person { shape.fill(palette.requestTint) }
            }
            .overlay(alignment: .leading) {
                if from == .person { trace(palette.text, width: Mark.spine) }
            }
            .clipShape(shape)
            .overlay(alignment: .topTrailing) {
                if row.turnAnchor == item.key { turnActions(item.key) }
            }
            .contextMenu { Button("Copy turn", action: copyTurn) }
        case .message(let body):
            prose(body, key: item.key, selectableCitation: true)
                .padding(.horizontal, density.textInset)
                .contextMenu {
                    Button("Copy turn", action: copyTurn)
                    #if canImport(AppKit)
                    Button("Cite") { model.cite(turn: turn) }
                    #endif
                }
        case .thought(let body):
            let showsBody = inBurst || model.activity == .full
            let expanded = showsBody || model.isExpanded(item.key)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if showsBody {
                    Text("Thought")
                        .font(Typography.meta)
                        .padding(.horizontal, density.textInset)
                        .padding(.top, Spacing.xs)
                } else {
                    disclosure(expanded, toggle: { model.toggleExpanded(item.key) }) {
                        Text("Thought")
                    }
                }
                if expanded {
                    prose(body, key: item.key, style: .secondary)
                        .padding(.horizontal, density.textInset)
                        .overlay(alignment: .leading) { trace(palette.border, width: Mark.hairline) }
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
            .padding(.horizontal, density.textInset)
        }
    }

    private func tool(
        _ key: ChatItemKey, presentation: ChatToolPresentation, input: ChatText?, output: ChatText?
    ) -> some View {
        let failed = presentation.status == .failed
        let hasDetails = input != nil || output != nil
        let expanded = failed || model.isExpanded(key)
        let reference = presentation.reference(trackerPrefixes: referencePrefixes)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                if hasDetails && !failed {
                    disclosure(expanded, fillsRow: reference == nil, toggle: { model.toggleExpanded(key) }) {
                        toolTitle(presentation, includesSubject: reference == nil)
                    }
                } else {
                    HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                        toolTitle(presentation, includesSubject: reference == nil)
                    }
                    .padding(.leading, density.textInset)
                }
                if let reference, let subject = presentation.subject {
                    Link(destination: reference) {
                        Text(verbatim: subject.text)
                            .font(Typography.meta)
                            .underline()
                            .foregroundStyle(palette.linkInk)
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
                    if let input { payload(input, title: output == nil ? nil : "Input", key: key, field: .input) }
                    if let output {
                        // The window reads input chunks before output chunks.
                        payload(output, title: input == nil ? nil : "Output", key: key, field: .output,
                                canLoadMore: input?.hasMore != true)
                    }
                }
                .foregroundStyle(palette.textSecondary)
                .padding(.horizontal, density.textInset)
                .overlay(alignment: .leading) {
                    if !failed { trace(palette.border, width: Mark.hairline) }
                }
            }
        }
        .overlay(alignment: .leading) {
            if failed { trace(palette.failure, width: Mark.spine) }
        }
        .padding(.bottom, failed && hasDetails ? density.turnGap : 0)
    }

    @ViewBuilder
    private func toolTitle(_ presentation: ChatToolPresentation, includesSubject: Bool) -> some View {
        Text(verbatim: presentation.title).lineLimit(1).layoutPriority(1)
        if includesSubject {
            if let subject = presentation.subject {
                Text(verbatim: subject.text).font(Typography.mono).lineLimit(1)
            }
            toolDetail(presentation)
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
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                label()
                if fillsRow { Spacer(minLength: 0) }
            }
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .frame(minHeight: HitTarget.control)
            .padding(.leading, density.textInset)
            .overlay(alignment: .leading) {
                Image(systemName: expanded ? "chevron.down" : "chevron.right")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .frame(width: density.textInset)
                    .accessibilityHidden(true)
            }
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

    private func payload(_ body: ChatText, title: String?, key: ChatItemKey, field: ChatFindState.Field,
                         canLoadMore: Bool = true) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            if let title {
                Text(verbatim: title)
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
            Text(highlighted(body.text, key: key, field: field))
                .font(Typography.mono)
                .textSelection(.enabled)
                .padding(Spacing.xs)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.codeWell, in: RoundedRectangle(cornerRadius: CornerRadius.row))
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
    private func trace(_ color: Color, width: CGFloat) -> some View {
        Rectangle().fill(color).frame(width: width)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

extension TranscriptTurnProvenance {
    var chatLabel: String {
        switch self {
        case .continued: "Continued automatically"
        case .retried: "Retried after step failed"
        }
    }
}
