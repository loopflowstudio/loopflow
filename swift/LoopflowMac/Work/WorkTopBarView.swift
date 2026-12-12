import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkTopBarView: View {
    let store: WorkStore
    @Environment(\.palette) private var palette

    static let height: CGFloat = 28
    private static let trafficLights: CGFloat = 76

    var body: some View {
        HStack(spacing: Spacing.sm) {
            if store.windowTitleBarMerged {
                Color.clear.frame(width: Self.trafficLights, height: 1)
            }
            if store.preferences.sidebarCollapsed {
                Button {
                    WorkAction.sidebar.perform(store)
                } label: {
                    Image(systemName: "sidebar.left")
                        .foregroundStyle(palette.textSecondary)
                        .frame(width: 24, height: 24)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(WorkAction.sidebar.title)
                .help("\(WorkAction.sidebar.title) (\(WorkAction.sidebar.key.display))")
            }
            Spacer(minLength: 0)
            telemetry
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
        .padding(.horizontal, Spacing.sm)
        .frame(height: Self.height)
        .background(palette.desk)
        .accessibilityIdentifier("work-top-bar")
    }

    private var telemetry: some View {
        let waiting = store.projection.attention.count
        let moving = store.projection.movingOrder.count
        return HStack(spacing: Spacing.xs) {
            if waiting > 0 {
                Button {
                    WorkAction.nextWaiting.perform(store)
                } label: {
                    count(waiting, "waiting").foregroundStyle(palette.warning)
                }
                .help("\(WorkAction.nextWaiting.title) (\(WorkAction.nextWaiting.key.display))")
                dot
            }
            if moving > 0 {
                count(moving, "moving").foregroundStyle(palette.textSecondary)
                dot
            }
            Text(machineLabel).foregroundStyle(palette.textTertiary)
        }
        .lineLimit(1)
        .accessibilityIdentifier("work-telemetry")
    }

    private var dot: some View { Text("·").foregroundStyle(palette.textTertiary) }

    private func count(_ number: Int, _ word: String) -> some View {
        HStack(spacing: Spacing.xxs) {
            Text("\(number)").font(Typography.metaMono)
            Text(word)
        }
    }

    private var machineLabel: String {
        let id = store.canvas.selection.flatMap(store.projection.machine(for:))
            ?? store.preferences.sidebarFilter.machine ?? store.localMachineId
        return id.map { $0 == store.localMachineId ? "This Mac" : store.machineName($0) } ?? "This Mac"
    }
}

struct MRUSwitcherHUD: View {
    let store: WorkStore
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
        .shadow(color: .black.opacity(0.22), radius: 8, y: 2)
        .accessibilityIdentifier("work-recent-switcher")
    }
}

private extension WorkPageSelection {
    var icon: String {
        switch self {
        case .work: "doc.text"
        case .workspace: "folder"
        case .session: "terminal"
        }
    }
}

private extension WorkStore {
    func navigationLabel(for selection: WorkPageSelection) -> String {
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
