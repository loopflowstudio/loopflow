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
    let readVisibility: (ChatItemKey, Bool) -> Void

    @Environment(\.palette) private var palette
    @Environment(\.copyText) private var copyText

    private func copyTurn() {
        copyText?(turn.markdown)
    }

    var body: some View {
        content.overlay {
            if let key = row.itemKey, key == model.focusedTurn || key == model.flashedQuote {
                RoundedRectangle(cornerRadius: CornerRadius.row)
                    .strokeBorder(palette.keyboardFocus)
                    .allowsHitTesting(false)
                    .accessibilityHidden(true)
            }
        }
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
        case .reads(let cluster):
            toolRow { reads(cluster) }
        case .handoffRule(let handoff):
            ChatContinuityRule("Read on \(handoff.from.device) up to here")
        case .catchUpDigest(let digest):
            ChatContinuityRule(digest.label, dismiss: { model.setCatchUpDigest(nil) })
        case .item(let item):
            if row.content.isTool {
                toolRow { itemContent(item) }
            } else {
                itemContent(item).padding(.top, Spacing.md)
            }
        }
    }

    private func toolRow<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            if row.followsTool { Divider() }
            content().padding(.vertical, Spacing.xs)
        }
        .padding(.horizontal, Spacing.sm)
        .background(palette.surfaceMuted)
        .padding(.top, row.followsTool ? 0 : Spacing.md)
    }

    private func reads(_ cluster: ChatTimelineProjection.ReadCluster) -> some View {
        let expanded = model.isExpanded(cluster)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            disclosure(expanded, toggle: { model.toggleExpanded(cluster) }) {
                Text(verbatim: cluster.label).font(Typography.textStrong)
                if let duration = cluster.durationLabel {
                    Text(verbatim: "· \(duration)")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
            }
            if expanded {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(cluster.items) { item in
                        Divider()
                        itemContent(item)
                            .padding(.vertical, Spacing.xs)
                            .onScrollVisibilityChange(threshold: 0.01) { readVisibility(item.key, $0) }
                            .onDisappear { readVisibility(item.key, false) }
                    }
                }
                .padding(.leading, Spacing.lg)
            }
        }
    }

    @ViewBuilder
    private func itemContent(_ item: ChatItem) -> some View {
        switch item.content {
        case .request(let from, let body):
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(from == .person ? "You" : "Injected request")
                    .font(Typography.textStrong)
                    .foregroundStyle(palette.textSecondary)
                prose(body, key: item.key)
            }
            .padding(.leading, Spacing.md)
            .overlay(alignment: .leading) {
                Rectangle()
                    .fill(from == .person ? palette.accentInk : palette.border)
                    .frame(width: Spacing.xxs)
                    .accessibilityHidden(true)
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
            let expanded = model.density == .all || model.isExpanded(item.key)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if model.density == .all {
                    Text("Thought").font(Typography.meta)
                } else {
                    disclosure(expanded, toggle: { model.toggleExpanded(item.key) }) {
                        Text("Thought").font(Typography.meta)
                    }
                }
                if expanded { prose(body, key: item.key) }
            }
            .foregroundStyle(palette.textSecondary)
        case .tool(let name, _, let status, let input, let output, _):
            tool(item.key, name: name, status: status, input: input, output: output)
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
        _ key: ChatItemKey, name: String, status: ChatItem.ToolStatus, input: ChatText?, output: ChatText?
    ) -> some View {
        let failed = status == .failed
        let hasDetails = input != nil || output != nil
        let expanded = failed || model.isExpanded(key)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            if hasDetails && !failed {
                disclosure(expanded, toggle: { model.toggleExpanded(key) }) {
                    toolLabel(name, status: status)
                }
            } else {
                HStack(spacing: Spacing.sm) { toolLabel(name, status: status) }
                    .frame(minHeight: HitTarget.control)
            }
            if expanded {
                if let input { payload(input, title: "Input", key: key, field: .input) }
                if let output {
                    // The window reads input chunks before output chunks.
                    payload(output, title: "Output", key: key, field: .output,
                            canLoadMore: input?.hasMore != true)
                }
            }
        }
        .padding(.leading, failed ? Spacing.sm : 0)
        .overlay(alignment: .leading) {
            if failed {
                Rectangle()
                    .fill(palette.failure)
                    .frame(width: Spacing.xxs)
                    .accessibilityHidden(true)
            }
        }
    }

    @ViewBuilder
    private func toolLabel(_ name: String, status: ChatItem.ToolStatus) -> some View {
        Text(verbatim: name).font(Typography.textStrong)
        if status != .completed {
            Text(verbatim: status.label)
                .font(Typography.meta)
                .foregroundStyle(status == .failed ? palette.failure : palette.textSecondary)
        }
    }

    private func disclosure<Label: View>(
        _ expanded: Bool, toggle: @escaping () -> Void, @ViewBuilder label: () -> Label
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
                Spacer(minLength: 0)
            }
            .frame(minHeight: HitTarget.control)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityValue(expanded ? "Expanded" : "Collapsed")
    }

    private func prose(_ body: ChatText, key: ChatItemKey, selectableCitation: Bool = false) -> some View {
        let markdown = MarkdownBlocks(source: body.text, highlight: model.find?.proseHighlight(for: key),
                                      referencePrefixes: referencePrefixes).equatable()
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

private extension ChatItem.ToolStatus {
    var label: String {
        switch self {
        case .pending: "Pending"
        case .running: "Running"
        case .completed: "Completed"
        case .failed: "Failed"
        case .interrupted: "Interrupted"
        }
    }
}
