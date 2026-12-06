import Loopflow
import SwiftUI

struct AtlasSidebarView: View {
    let store: AtlasStore
    let search: () -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            nav("Search", icon: "magnifyingglass", hint: "⌘K", action: search)
                .keyboardShortcut("k", modifiers: .command)
            nav("All Work", icon: "list.bullet.indent", hint: "M", selected: store.canvas == .allWork) {
                store.show(.allWork)
            }
            .keyboardShortcut("m", modifiers: [])
            nav("Ready", icon: "flag", hint: store.readyCount > 0 ? String(store.readyCount) : nil,
                selected: store.canvas == .ready) {
                store.show(.ready)
            }
            Rectangle().fill(palette.border).frame(height: 1).padding(.vertical, Spacing.sm)
            Text("Open")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .padding(.horizontal, Spacing.md)
                .padding(.bottom, Spacing.xs)
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(store.projection.openEntries(store.preferences.openWork)) { entry in
                        AtlasOpenRow(store: store, entry: entry)
                    }
                }
            }
        }
        .padding(.top, Spacing.sm)
        .background(palette.surfaceMuted)
    }

    private func nav(
        _ title: String, icon: String, hint: String?, selected: Bool = false, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: Spacing.sm) {
                Image(systemName: icon)
                    .font(Typography.meta)
                    .frame(width: 14)
                Text(title)
                Spacer(minLength: 0)
                if let hint {
                    Text(hint)
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
            }
            .padding(.horizontal, Spacing.md)
            .frame(height: 26)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(selected ? palette.selectionFill : .clear)
    }
}

private struct AtlasOpenRow: View {
    let store: AtlasStore
    let entry: AtlasTreeProjection.Entry
    @Environment(\.palette) private var palette
    @State private var hovering = false

    private var parent: Work? {
        store.projection.openAncestor(of: entry.id, in: store.preferences.openWork)
    }

    private var location: String {
        let chain = store.projection.ancestors(of: entry.id)
            .prefix { $0.id != parent?.id }
            .filter { $0.parentId != nil }
            .reversed()
        return ([entry.work.shortName ?? entry.id.rawValue] + chain.map(\.title)).joined(separator: " · ")
    }

    private var parked: AtlasTreeProjection.Report<WorkState>? {
        store.projection.states[entry.id]?.first { report in
            report.cachedAt == nil && report.value.checkpoints.contains { $0.answeredAt == nil }
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            Button { store.show(.page(.work(entry.id))) } label: {
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Text(entry.work.title).font(Typography.textStrong)
                    if let parked {
                        AtlasRunRead(store: store, report: parked) { run in
                            let step = run?.steps.first { $0.id == run?.position.currentStepId }?.name
                            Text(step.map { "Checkpoint \($0)" } ?? "Checkpoint")
                                .foregroundStyle(palette.accentInk)
                        }
                    } else {
                        Text(location).foregroundStyle(palette.textSecondary)
                    }
                }
                .font(Typography.meta)
                .lineLimit(1)
                .padding(.leading, Spacing.md + CGFloat(entry.depth) * Spacing.md)
                .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Button { store.close(entry.id) } label: {
                Image(systemName: "xmark")
                    .font(Typography.meta)
                    .frame(width: 24, height: 32)
                    .contentShape(Rectangle())
                    .opacity(hovering ? 1 : 0)
            }
            .buttonStyle(.plain)
            .accessibilityLabel(parent == nil ? "Close \(entry.work.title)" : "Hand back \(entry.work.title)")
            .help(parent == nil ? "Close" : "Hand back to \(parent?.title ?? "")")
        }
        .padding(.trailing, Spacing.xs)
        .background(store.canvas == .page(.work(entry.id)) ? palette.selectionFill : hovering ? palette.surfaceElement : .clear)
        .onHover { hovering = $0 }
    }
}
