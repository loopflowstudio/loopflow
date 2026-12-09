import AppKit
import Loopflow
import SwiftUI

struct AtlasSidebarView: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        @Bindable var store = store
        let entries = store.sidebarEntries
        let selection = entries.map(\.id).filter(store.isSelectedForTriage)
        VStack(alignment: .leading, spacing: 0) {
            nav(AtlasAction.search.title, icon: "magnifyingglass", hint: AtlasAction.search.key.display) {
                AtlasAction.search.perform(store)
            }
            nav(AtlasAction.allWork.title, icon: "list.bullet.indent", hint: AtlasAction.allWork.key.display,
                selected: store.canvas == .allWork) {
                AtlasAction.allWork.perform(store)
            }
            nav("Ready", icon: "flag", hint: store.readyCount > 0 ? String(store.readyCount) : nil,
                selected: store.canvas == .ready) {
                store.show(.ready)
            }
            HStack(spacing: Spacing.xs) {
                let needsMe = store.preferences.sidebarFilter.needsMe
                let waiting = store.projection.attention.count
                Button { store.preferences.sidebarFilter.needsMe.toggle() } label: {
                    HStack(spacing: Spacing.xs) {
                        Text("Needs me")
                        if waiting > 0 {
                            Text("\(waiting)").font(Typography.metaMono).foregroundStyle(palette.warning)
                        }
                    }
                }
                    .buttonStyle(.plain)
                    .padding(.horizontal, Spacing.xs)
                    .frame(height: density.slipHeight)
                    .tabSelection(needsMe, palette: palette)
                    .accessibilityAddTraits(needsMe ? .isSelected : [])
                let run = store.preferences.sidebarFilter.run.title
                Menu(run) {
                    Picker("Run state", selection: $store.preferences.sidebarFilter.run) {
                        ForEach(AtlasSidebarFilter.Run.allCases, id: \.self) { run in
                            Text(run.title).tag(run)
                        }
                    }
                    .pickerStyle(.inline)
                }
                .fixedSize()
                .accessibilityLabel("Run state")
                .accessibilityValue(run)
                if store.machines.count > 1 {
                    let machine = store.preferences.sidebarFilter.machine
                    let value = machine.map { $0 == store.localMachineId ? "This Mac" : store.machineName($0) } ?? "Machine"
                    Menu("Machine") {
                        Picker("Machine", selection: $store.preferences.sidebarFilter.machine) {
                            Text("All Machines").tag(nil as String?)
                            ForEach(store.machines.keys.sorted(), id: \.self) { machine in
                                Text(machine == store.localMachineId ? "This Mac" : store.machineName(machine))
                                    .tag(Optional(machine))
                            }
                        }
                        .pickerStyle(.inline)
                    }
                    .fixedSize()
                    .background(machine == nil ? .clear : palette.selectionFill,
                                in: RoundedRectangle(cornerRadius: CornerRadius.control))
                    .accessibilityValue(value)
                    .help(value)
                }
            }
            .menuStyle(.borderlessButton)
            .controlSize(.small)
            .font(Typography.meta)
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.sm)

            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(entries) { entry in
                        AtlasSidebarRow(store: store, entry: entry) {
                            let modifiers = NSApp.currentEvent?.modifierFlags ?? []
                            store.selectSidebarWork(entry.id, ordered: entries.map(\.id), extending: modifiers.contains(.shift),
                                                    toggling: modifiers.contains(.command))
                        }
                    }
                }
            }
            HStack(spacing: Spacing.sm) {
                footerLink("Recent", AtlasAction.recent)
                footerLink("Next waiting", AtlasAction.needsMe)
                Spacer(minLength: 0)
            }
            .font(Typography.meta)
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
            if !selection.isEmpty || store.triaging {
                Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
                HStack(spacing: Spacing.sm) {
                    ForEach(AtlasTriageAction.allCases, id: \.self) { action in
                        Button(action.rawValue) { Task { await store.triage(action) } }
                            .disabled(!store.canTriage(action, selection: selection))
                    }
                    Spacer(minLength: 0)
                    Button("Clear") { store.clearSidebarSelection() }.disabled(store.triaging)
                }
                .font(Typography.meta)
                .buttonStyle(.borderless)
                .padding(Spacing.sm)
                .accessibilityLabel("Batch triage, \(selection.count) selected")
            }
        }
        .padding(.top, Spacing.sm)
        .background(palette.desk)
    }

    private func footerLink(_ title: String, _ action: AtlasAction) -> some View {
        Button { action.perform(store) } label: {
            HStack(spacing: Spacing.xxs) {
                Text(title)
                Text(action.key.display).font(Typography.metaMono)
            }
            .foregroundStyle(palette.textTertiary)
        }
        .buttonStyle(.plain)
        .disabled(!action.enabled(store))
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
            .frame(height: density.rowHeight)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .background(selected ? palette.selectionFill : .clear)
    }
}

private struct AtlasSidebarRow: View {
    let store: AtlasStore
    let entry: AtlasTreeProjection.SidebarEntry
    let select: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hover = HoverFlag()
    @State private var dropTargeted = false

    private var parent: Work? { store.openAncestor(of: entry.id) }
    private var selected: Bool { store.canvas == .page(.work(entry.id)) }
    private var marked: Bool { store.isSelectedForTriage(entry.id) }
    private var leadingInset: CGFloat { Spacing.xs + CGFloat(min(entry.depth, 5)) * Spacing.xs }

    var body: some View {
        HStack(spacing: Spacing.xs) {
            disclosure
            status.frame(width: Spacing.sm)
            Button(action: select) {
                HStack(spacing: Spacing.xs) {
                    VStack(alignment: .leading, spacing: Spacing.xxs) {
                        Text(entry.work.shortName ?? entry.work.title).font(Typography.textStrong)
                        if entry.work.shortName != nil {
                            Text(entry.work.title).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        }
                    }
                    .lineLimit(1)
                    .frame(minWidth: 120, maxWidth: .infinity, alignment: .leading)
                    .layoutPriority(1)
                    if let machine = entry.machine, machine != store.localMachineId {
                        ViewThatFits(in: .horizontal) {
                            Text(store.machineName(machine))
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                                .lineLimit(1)
                                .frame(width: 48, alignment: .trailing)
                            Color.clear.frame(width: 0, height: 0)
                        }
                    }
                }
                .padding(.vertical, density == .compact ? Spacing.xs : Spacing.sm)
                .frame(minHeight: density.rowHeight)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected || marked ? .isSelected : [])
            .help(entry.work.title)
            if marked {
                Image(systemName: "checkmark").font(Typography.meta)
                    .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    .accessibilityHidden(true)
            } else if store.isOpen(entry.id) {
                HoverRevealed(flag: hover) {
                    Button { store.close(entry.id) } label: {
                        Image(systemName: "xmark").font(Typography.meta)
                            .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(store.triaging || !store.canSetOpen(entry.id))
                    .accessibilityLabel(parent == nil ? "Close \(entry.work.title)" : "Hand back \(entry.work.title)")
                    .help(parent == nil ? "Close" : "Hand back to \(parent?.title ?? "")")
                }
            } else {
                Color.clear.frame(width: HitTarget.minimum, height: 0)
            }
        }
        .padding(.leading, leadingInset)
        .padding(.trailing, Spacing.xs)
        .background {
            if selected || marked || dropTargeted || entry.hidesActive { palette.selectionFill }
            else { HoverRevealed(flag: hover) { palette.hoverFill } }
        }
        .overlay(alignment: .leading) {
            if selected || marked || dropTargeted || entry.hidesActive {
                Rectangle().fill(palette.selectionEdge.opacity(selected || marked || dropTargeted ? 1 : 0.45))
                    .frame(width: Mark.spine)
                    .accessibilityHidden(true)
            }
        }
        .contentShape(Rectangle())
        .onDrop(of: AtlasDrop.types, isTargeted: $dropTargeted) { providers in
            let drops = providers.compactMap(AtlasDrop.load)
            guard !drops.isEmpty else { return false }
            Task {
                var failure: (any Error)?
                var confirmation: Notice?
                for drop in drops {
                    do {
                        try await store.stageDrop(try await drop.value, onto: entry.id)
                        confirmation = store.notices.event
                    }
                    catch { failure = error }
                }
                if let failure {
                    let text = [confirmation?.text, failure.localizedDescription].compactMap { $0 }.joined(separator: " · ")
                    store.notices.post(Notice(text, action: confirmation?.action))
                }
            }
            return true
        }
        .hoverSource(hover)
    }

    @ViewBuilder private var disclosure: some View {
        if entry.hasChildren {
            Button { store.toggleSidebarBranch(entry.id) } label: {
                Image(systemName: entry.collapsed ? "chevron.right" : "chevron.down")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .frame(width: Spacing.lg, height: HitTarget.minimum)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(entry.collapsed ? "Expand" : "Collapse") \(entry.work.title)")
            .accessibilityHint(entry.hidesActive ? "Contains the current Work" : "")
        } else {
            Color.clear.frame(width: Spacing.lg, height: 0)
        }
    }

    @ViewBuilder private var status: some View {
        if let signal = entry.attention {
            let ink: Color = switch signal.value {
            case .stopped: palette.failure
            case .reply, .prompt: palette.warning
            }
            dot(ink, "\(signal.value.sentence) · \(atlasEvidence(signal))")
        } else if let running = entry.running {
            dot(palette.working.opacity(0.75), "\(running.value.sentence) · \(atlasEvidence(running))")
        } else {
            Color.clear.frame(width: 0, height: 0)
        }
    }

    private func dot(_ ink: Color, _ sentence: String) -> some View {
        Circle().fill(ink).frame(width: 6, height: 6)
            .help(sentence)
            .accessibilityLabel(sentence)
    }
}
