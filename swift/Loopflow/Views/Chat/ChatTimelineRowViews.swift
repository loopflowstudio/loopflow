import SwiftUI

struct ChatTimelineRowView: View {
    let row: ChatTimelineProjection.Row
    let followsTool: Bool
    let referencePrefixes: Set<String>
    let loadMore: (ChatItemKey) -> Void
    let copyTurn: () -> Void
    let model: SessionChatModel

    @Environment(\.palette) private var palette

    var body: some View {
        if row.isTool {
            VStack(alignment: .leading, spacing: 0) {
                if followsTool { Divider() }
                content
                    .padding(.vertical, Spacing.xs)
            }
            .padding(.horizontal, Spacing.sm)
            .background(palette.surfaceMuted)
            .padding(.top, followsTool ? 0 : Spacing.md)
        } else {
            content
                .padding(.top, Spacing.md)
        }
    }

    @ViewBuilder
    private var content: some View {
        switch row {
        case .reads(let cluster):
            let expanded = model.isExpanded(cluster)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Button {
                    model.toggleExpanded(cluster)
                } label: {
                    disclosure(expanded) {
                        Text(verbatim: cluster.label)
                            .font(Typography.textStrong)
                        if let duration = cluster.durationLabel {
                            Text(verbatim: "· \(duration)")
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                        }
                    }
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")
                if expanded {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(cluster.items) { item in
                            Divider()
                            itemContent(item)
                                .padding(.vertical, Spacing.xs)
                        }
                    }
                    .padding(.leading, Spacing.lg)
                }
            }
        case .item(let item):
            itemContent(item)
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
            prose(body, key: item.key)
                .contextMenu { Button("Copy turn", action: copyTurn) }
        case .thought(let body):
            let expanded = model.density == .all || model.expandedKeys.contains(item.key)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                if model.density == .all {
                    Text("Thought").font(Typography.meta)
                } else {
                    Button {
                        model.toggleExpanded(item.key)
                    } label: {
                        disclosure(expanded) { Text("Thought").font(Typography.meta) }
                    }
                    .buttonStyle(.plain)
                    .accessibilityValue(expanded ? "Expanded" : "Collapsed")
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
        let expanded = failed || model.expandedKeys.contains(key)
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            if hasDetails && !failed {
                Button {
                    model.toggleExpanded(key)
                } label: {
                    disclosure(expanded) { toolLabel(name, status: status) }
                }
                .buttonStyle(.plain)
                .accessibilityValue(expanded ? "Expanded" : "Collapsed")
            } else {
                HStack(spacing: Spacing.sm) { toolLabel(name, status: status) }
                    .frame(minHeight: HitTarget.control)
            }
            if expanded {
                if let input { payload(input, title: "Input") }
                if let output { payload(output, title: "Output") }
                if input?.hasMore == true || output?.hasMore == true {
                    Button("Load more") { loadMore(key) }
                        .buttonStyle(LoopflowButtonStyle())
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

    private func disclosure<Label: View>(_ expanded: Bool, @ViewBuilder label: () -> Label) -> some View {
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

    private func prose(_ body: ChatText, key: ChatItemKey) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            MarkdownBlocks(source: body.text, referencePrefixes: referencePrefixes)
                .equatable()
            if body.hasMore { loadMoreButton(body.omittedBytes, key: key) }
        }
    }

    private func payload(_ body: ChatText, title: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: title)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            Text(verbatim: body.text)
                .font(Typography.mono)
                .textSelection(.enabled)
            if body.hasMore {
                Text("\(body.omittedBytes) bytes not loaded")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
        }
    }

    private func loadMoreButton(_ bytes: UInt64, key: ChatItemKey) -> some View {
        HStack(spacing: Spacing.sm) {
            Text("\(bytes) bytes not loaded")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            Button("Load more") { loadMore(key) }
                .buttonStyle(LoopflowButtonStyle())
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
