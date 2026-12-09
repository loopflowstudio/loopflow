import AppKit
import Loopflow
import SwiftUI

struct AtlasSidebarView: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        @Bindable var store = store
        let allEntries = store.sidebarEntries
        let hidePersonalRoot = allEntries.first.map {
            $0.depth == 0 && $0.work.parentId == nil && !$0.collapsed && $0.hasChildren
        } == true
        let entries = hidePersonalRoot ? Array(allEntries.dropFirst()) : allEntries
        let depthOffset = hidePersonalRoot ? 1 : 0
        let selection = entries.map(\.id).filter(store.isSelectedForTriage)
        VStack(alignment: .leading, spacing: 0) {
            searchTrigger
                .padding(.horizontal, Spacing.sm)
                .padding(.bottom, Spacing.xs)

            VStack(alignment: .leading, spacing: Spacing.xs) {
                HStack(spacing: Spacing.xs) {
                    let runFilter = store.preferences.sidebarFilter.run
                    let waiting = store.projection.attention.count
                    let working = store.projection.movingOrder.count
                    FilterChip("Waiting", count: waiting, countColor: palette.warning, selected: runFilter == .waiting) {
                        store.preferences.sidebarFilter.run = runFilter == .waiting ? .any : .waiting
                    }
                    FilterChip("Working", count: working, selected: runFilter == .running) {
                        store.preferences.sidebarFilter.run = runFilter == .running ? .any : .running
                    }
                    Spacer(minLength: 0)
                }
                if store.machines.count > 1 {
                    let machine = store.preferences.sidebarFilter.machine
                    let label = machine.map { $0 == store.localMachineId ? "This Mac" : store.machineName($0) } ?? "All Machines"
                    DropdownMenu(label, active: machine != nil) {
                        Picker("Machine", selection: $store.preferences.sidebarFilter.machine) {
                            Text("All Machines").tag(nil as String?)
                            ForEach(store.machines.keys.sorted(), id: \.self) { id in
                                Text(id == store.localMachineId ? "This Mac" : store.machineName(id))
                                    .tag(Optional(id))
                            }
                        }
                        .pickerStyle(.inline)
                    }
                    .accessibilityLabel("Machine")
                    .accessibilityValue(label)
                }
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.bottom, Spacing.sm)

            ScrollView {
                if entries.isEmpty {
                    let runFilter = store.preferences.sidebarFilter.run
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(runFilter == .waiting ? "Nothing waiting." : (runFilter == .running ? "Nothing working." : "No open Work."))
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                        if runFilter == .any {
                            Button("Browse All Work") { store.show(.allWork) }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Spacing.sm)
                    .padding(.vertical, Spacing.md)
                } else {
                    LazyVStack(spacing: density == .compact ? 0 : Spacing.xxs) {
                        ForEach(entries) { entry in
                            AtlasSidebarRow(store: store, entry: entry, depthOffset: depthOffset) {
                                let modifiers = NSApp.currentEvent?.modifierFlags ?? []
                                store.selectSidebarWork(entry.id, ordered: entries.map(\.id), extending: modifiers.contains(.shift),
                                                        toggling: modifiers.contains(.command))
                            }
                        }
                    }
                    .padding(.horizontal, Spacing.xs)
                }
            }

            if !selection.isEmpty || store.triaging {
                Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
                HStack(spacing: Spacing.xs) {
                    ForEach(AtlasTriageAction.allCases, id: \.self) { action in
                        Button(action.rawValue) { Task { await store.triage(action) } }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .disabled(!store.canTriage(action, selection: selection))
                    }
                    Spacer(minLength: 0)
                    Button("Clear") { store.clearSidebarSelection() }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .disabled(store.triaging)
                }
                .padding(.horizontal, Spacing.sm)
                .padding(.vertical, Spacing.xs)
                .accessibilityLabel("Batch triage, \(selection.count) selected")
            }

            Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
            HStack(spacing: Spacing.sm) {
                footerLink("Recent", AtlasAction.recent)
                footerLink("Next waiting", AtlasAction.nextWaiting)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
        }
        .background(palette.desk)
    }

    private var searchTrigger: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        return Button {
            AtlasAction.search.perform(store)
        } label: {
            HStack(spacing: Spacing.xs) {
                Image(systemName: "magnifyingglass")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textTertiary)
                Text("Search")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textTertiary)
                Spacer(minLength: 0)
                Keycap(AtlasAction.search.key.display)
            }
            .padding(.horizontal, Spacing.sm)
            .frame(height: density.controlHeight)
            .background(palette.codeWell, in: shape)
            .overlay(shape.strokeBorder(palette.border, lineWidth: Mark.hairline))
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(AtlasAction.search.title)
        .help("\(AtlasAction.search.title) (\(AtlasAction.search.key.display))")
    }

    private func footerLink(_ title: String, _ action: AtlasAction) -> some View {
        Button { action.perform(store) } label: {
            HStack(spacing: Spacing.xs) {
                Text(verbatim: title)
                Keycap(action.key.display)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .disabled(!action.enabled(store))
    }
}

private struct AtlasSidebarRow: View {
    let store: AtlasStore
    let entry: AtlasTreeProjection.SidebarEntry
    var depthOffset = 0
    let select: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hover = HoverFlag()
    @State private var dropTargeted = false

    private var parent: Work? { store.openAncestor(of: entry.id) }
    private var selected: Bool { store.canvas == .page(.work(entry.id)) }
    private var marked: Bool { store.isSelectedForTriage(entry.id) }
    private var effectiveDepth: Int { max(0, entry.depth - depthOffset) }
    private var leadingInset: CGFloat { Spacing.xs + CGFloat(min(effectiveDepth, 5)) * Spacing.sm }
    private var primaryTitle: String { entry.work.title }
    private var secondaryLine: String? {
        guard density == .comfortable, let short = entry.work.shortName,
              short.caseInsensitiveCompare(entry.work.title) != .orderedSame else { return nil }
        return short
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
        HStack(spacing: Spacing.xs) {
            disclosure
            status.frame(width: Spacing.sm)
            Button(action: select) {
                HStack(spacing: Spacing.xs) {
                    VStack(alignment: .leading, spacing: Spacing.xxs) {
                        Text(primaryTitle)
                            .font(selected || entry.hasChildren ? Typography.textStrong : Typography.text)
                            .foregroundStyle(entry.hasChildren && !selected ? palette.textSecondary : palette.text)
                        if let secondaryLine {
                            Text(secondaryLine).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        }
                    }
                    .lineLimit(1)
                    .frame(minWidth: 100, maxWidth: .infinity, alignment: .leading)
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
                .padding(.vertical, secondaryLine == nil ? 0 : Spacing.xs)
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
        .clipShape(shape)
        .contentShape(shape)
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
