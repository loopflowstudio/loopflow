import Loopflow
import SwiftUI

struct AtlasTopBarView: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette

    var body: some View {
        HStack(spacing: Spacing.xs) {
            icon(AtlasAction.sidebar, systemName: "sidebar.left")
            icon(AtlasAction.back, systemName: "chevron.left")
            icon(AtlasAction.forward, systemName: "chevron.right")
            Divider().frame(height: Spacing.lg).padding(.horizontal, Spacing.xs)
            let recent = Array(store.recent.prefix(4))
            ViewThatFits(in: .horizontal) {
                tabs(recent, text: true)
                tabs(recent, text: false)
            }
            Button("All") { store.openRecentPicker() }
                .padding(.horizontal, Spacing.sm)
                .frame(height: HitTarget.minimum)
                .disabled(store.recent.isEmpty)
                .help("\(AtlasAction.recent.title) (\(AtlasAction.recent.key.display))")
            Spacer(minLength: 0)
            let count = store.projection.attention.count
            if count > 0 {
                Button {
                    AtlasAction.needsMe.perform(store)
                } label: {
                    Text("\(count) need me")
                        .font(Typography.textStrong)
                        .foregroundStyle(palette.warning)
                        .padding(.horizontal, Spacing.sm)
                        .frame(height: HitTarget.minimum)
                        .background(palette.warning.opacity(0.12), in: Capsule())
                }
                .help("\(AtlasAction.needsMe.title) (\(AtlasAction.needsMe.key.display))")
                .fixedSize()
            }
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
        .padding(.horizontal, Spacing.sm)
        .frame(height: 36)
        .background(palette.desk)
        .overlay(alignment: .bottom) {
            Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
        }
        .accessibilityIdentifier("atlas-top-bar")
    }

    private func icon(_ action: AtlasAction, systemName: String) -> some View {
        Button {
            action.perform(store)
        } label: {
            Image(systemName: systemName)
                .foregroundStyle(palette.textSecondary)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .contentShape(Rectangle())
        }
        .disabled(!action.enabled(store))
        .accessibilityLabel(action.title)
        .help("\(action.title) (\(action.key.display))")
    }

    private func tabs(_ recent: [AtlasSelection], text: Bool) -> some View {
        HStack(spacing: Spacing.xs) {
            ForEach(recent, id: \.self) { target in
                let title = store.projection.title(for: target)
                let selected = store.canvas.selection == target
                Button {
                    store.show(.page(target))
                } label: {
                    HStack(spacing: Spacing.xs) {
                        Image(systemName: target.icon)
                        if text {
                            Text(title).lineLimit(1)
                                .frame(minWidth: 120, maxWidth: 148, alignment: .leading)
                        }
                    }
                    .padding(.horizontal, Spacing.sm)
                    .frame(height: HitTarget.minimum)
                    .tabSelection(selected, palette: palette)
                }
                .accessibilityLabel(title)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help(store.navigationLabel(for: target))
            }
        }
        .fixedSize(horizontal: true, vertical: false)
    }
}

struct MRUSwitcherHUD: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: Spacing.xxs) {
                    ForEach(store.switcher.targets, id: \.self) { target in
                        let highlighted = store.switcher.highlighted == target
                        Button {
                            store.switcher.cancel()
                            store.show(.page(target))
                        } label: {
                            Label(store.navigationLabel(for: target), systemImage: target.icon)
                                .lineLimit(1)
                                .padding(.horizontal, Spacing.sm)
                                .frame(maxWidth: .infinity, minHeight: HitTarget.comfortable, alignment: .leading)
                                .background(highlighted ? palette.selectionFill : .clear)
                                .overlay(alignment: .leading) {
                                    if highlighted { Rectangle().fill(palette.selectionEdge).frame(width: Mark.spine) }
                                }
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityAddTraits(highlighted ? .isSelected : [])
                    }
                }
            }
            .onChange(of: store.switcher.highlighted, initial: true) { _, selected in
                if let selected { proxy.scrollTo(selected) }
            }
        }
        .font(Typography.text)
        .padding(Spacing.sm)
        .frame(width: 380, height: min(CGFloat(store.switcher.targets.count) * 34 + 16, 280))
        .background(palette.stage, in: RoundedRectangle(cornerRadius: CornerRadius.floating))
        .overlay {
            RoundedRectangle(cornerRadius: CornerRadius.floating)
                .strokeBorder(palette.borderStrong, lineWidth: Mark.hairline)
                .allowsHitTesting(false)
        }
        .shadow(color: .black.opacity(0.25), radius: 10, y: 4)
        .accessibilityIdentifier("atlas-recent-switcher")
    }
}

private extension AtlasSelection {
    var icon: String {
        switch self {
        case .work: "doc.text"
        case .workspace: "folder"
        case .session: "terminal"
        }
    }
}

private extension AtlasStore {
    func navigationLabel(for selection: AtlasSelection) -> String {
        let title = projection.title(for: selection)
        switch selection {
        case .work(let id):
            if let repo = projection.work(id)?.repository?.remoteUrl {
                return "\(title) · \(URL(string: repo)?.deletingPathExtension().lastPathComponent ?? repo)"
            }
            return title
        case .workspace(let machine, _), .session(let machine, _):
            return "\(title) · \(machineName(machine))"
        }
    }
}
