import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

struct WorkSidebarView: View {
    let store: WorkStore
    var keyboardFocusChanged: (Bool) -> Void = { _ in }
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.openSettings) private var openSettings
    @FocusState private var treeFocused: Bool
    @State private var cursor: WorkId?
    @State private var typeAhead = ""
    @State private var lastType: ContinuousClock.Instant?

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
            InputField.trigger("Search", leadingIcon: "magnifyingglass", shortcut: WorkAction.search.key.display) {
                WorkAction.search.perform(store)
            }
                .frameAnchor(.sidebarFirstControl)
                .padding(.horizontal, Spacing.sm)
                .padding(.bottom, Spacing.xs)

            VStack(alignment: .leading, spacing: Spacing.xs) {
                HStack(spacing: Spacing.xs) {
                    let runFilter = store.preferences.sidebarFilter.run
                    let waiting = store.projection.waiting.count
                    let working = store.projection.workingOrder.count
                    FilterChip("Waiting", count: waiting, selected: runFilter == .waiting) {
                        store.preferences.sidebarFilter.run = runFilter == .waiting ? .all : .waiting
                    }
                    FilterChip("Working", count: working, selected: runFilter == .working) {
                        store.preferences.sidebarFilter.run = runFilter == .working ? .all : .working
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

            tree(entries, depthOffset: depthOffset)

            if !selection.isEmpty || store.triaging {
                Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
                HStack(spacing: Spacing.xxs) {
                    ForEach(WorkTriageAction.allCases, id: \.self) { action in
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

            HStack {
                RexIconButton("gearshape", "Settings (⌘,)") { openSettings() }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
        }
        .background(palette.desk)
        .onChange(of: treeFocused) { _, focused in keyboardFocusChanged(focused) }
        .onDisappear { keyboardFocusChanged(false) }
    }

    private func tree(_ entries: [WorkTreeProjection.SidebarEntry], depthOffset: Int) -> some View {
        let ids = entries.map(\.id)
        return ScrollViewReader { scroll in
            ScrollView {
                if entries.isEmpty {
                    let filter = store.preferences.sidebarFilter.run
                    let title = switch filter {
                    case .waiting: "Nothing waiting."
                    case .working: "Nothing working."
                    case .all: "Nothing attended."
                    default: "No matching Work."
                    }
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(title).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        if filter == .all {
                            Button("Browse Portfolio") { store.navigate(to: .init(place: .portfolio)) }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, Spacing.sm)
                    .padding(.vertical, Spacing.md)
                } else {
                    LazyVStack(spacing: density == .compact ? 0 : Spacing.xxs) {
                        ForEach(entries) { entry in
                            WorkSidebarRow(store: store, entry: entry, depthOffset: depthOffset,
                                           keyboardCursor: treeFocused && cursor == entry.id) {
                                let modifiers = NSApp.currentEvent?.modifierFlags ?? []
                                cursor = entry.id
                                treeFocused = true
                                store.selectSidebarWork(entry.id, ordered: ids, extending: modifiers.contains(.shift),
                                                        toggling: modifiers.contains(.command))
                            }
                        }
                    }
                    .padding(.horizontal, Spacing.xs)
                }
            }
            .focusable(!entries.isEmpty)
            .focusEffectDisabled()
            .focused($treeFocused)
            .accessibilityLabel("Work tree")
            .onChange(of: treeFocused) { _, focused in
                if focused, cursor.map(ids.contains) != true {
                    cursor = ids.first { store.canvas == .work($0) } ?? ids.first
                }
            }
            .onChange(of: cursor) { _, id in
                if let id { scroll.scrollTo(id) }
            }
            .onKeyPress(phases: [.down, .repeat]) { press in
                guard treeFocused else { return .ignored }
                return navigate(press, entries: entries, ids: ids)
            }
        }
    }

    private func navigate(_ press: KeyPress, entries: [WorkTreeProjection.SidebarEntry], ids: [WorkId]) -> KeyPress.Result {
        guard !entries.isEmpty,
              press.modifiers.intersection([.command, .control, .option]).isEmpty else { return .ignored }
        let index = cursor.flatMap(ids.firstIndex) ?? 0
        let entry = entries[index]
        switch press.key {
        case .upArrow: cursor = ids[max(0, index - 1)]
        case .downArrow: cursor = ids[min(ids.count - 1, index + 1)]
        case .leftArrow:
            if entry.hasChildren && !entry.collapsed { store.toggleSidebarBranch(entry.id) }
            else if let parent = entries[..<index].last(where: { $0.depth < entry.depth }) { cursor = parent.id }
        case .rightArrow:
            if entry.collapsed && entry.hasChildren { store.toggleSidebarBranch(entry.id) }
            else if entries.indices.contains(index + 1), entries[index + 1].depth > entry.depth {
                cursor = ids[index + 1]
            }
        case .return, .space:
            store.selectSidebarWork(entry.id, ordered: ids, extending: press.modifiers.contains(.shift),
                                    toggling: press.key == .space)
        default:
            guard press.characters.count == 1, press.characters.allSatisfy({ $0.isLetter || $0.isNumber }) else {
                return .ignored
            }
            let now = ContinuousClock.now
            if let lastType, lastType.duration(to: now) > .milliseconds(800) { typeAhead = "" }
            let start = typeAhead.isEmpty ? index + 1 : index
            lastType = now
            typeAhead += press.characters
            let prefix = typeAhead.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            let matches = (entries.dropFirst(start) + entries.prefix(start)).first { row in
                [row.work.shortName, row.work.title].compactMap { $0 }.contains {
                    $0.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current).hasPrefix(prefix)
                }
            }
            if let matches { cursor = matches.id }
        }
        return .handled
    }
}

struct WorkSidebarHeader: View {
    let store: WorkStore
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        HStack {
            RexIconButton("sidebar.left", "Hide Sidebar (\(WorkAction.sidebar.key.display))") {
                WorkAction.sidebar.perform(store)
            }
            .frameAnchor(.sidebarToggle)
            Spacer(minLength: 0)
        }
        .padding(.leading, metrics.leadingControlsMaxX + Spacing.sm)
        .frame(width: density == .compact ? 244 : 268)
    }
}

private struct WorkSidebarRow: View {
    let store: WorkStore
    let entry: WorkTreeProjection.SidebarEntry
    var depthOffset = 0
    let keyboardCursor: Bool
    let select: () -> Void
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette
    @State private var dropTargeted = false

    private var selected: Bool { store.canvas == .work(entry.id) }
    private var marked: Bool { store.isSelectedForTriage(entry.id) }
    private var shortTitle: String? {
        guard let short = entry.work.shortName,
              short.caseInsensitiveCompare(entry.work.title) != .orderedSame else { return nil }
        return short
    }

    var body: some View {
        TreeRow(shortTitle ?? entry.work.title,
                subtitle: density == .comfortable && shortTitle != nil ? entry.work.title : nil,
                depth: max(0, entry.depth - depthOffset), expanded: entry.hasChildren ? !entry.collapsed : nil,
                selected: selected || marked, emphasized: dropTargeted, containsSelection: entry.hidesActive,
                keyboardCursor: keyboardCursor, select: select, disclose: { store.toggleSidebarBranch(entry.id) }) {
            status
        } facts: {
            if let machine = entry.machine, machine != store.localMachineId {
                ViewThatFits(in: .horizontal) {
                    Text(store.machineName(machine))
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
                        .fixedSize()
                    Color.clear.frame(width: 0, height: 0)
                }
            }
        } actions: { hover in
            if marked {
                Image(systemName: "checkmark").font(Typography.meta)
                    .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                    .accessibilityHidden(true)
            } else if store.isAttended(entry.id) {
                HoverRevealed(when: { hover.isHovered || keyboardCursor }) {
                    RexIconButton("xmark", "Unattend \(entry.work.title)") { store.unattend(entry.id) }
                        .disabled(store.triaging || !store.canSetAttended(entry.id))
                        .help(store.unattendHelp(entry.id))
                }
            } else {
                Color.clear.frame(width: HitTarget.minimum, height: 0)
            }
        }
        .onDrop(of: WorkDrop.types, isTargeted: $dropTargeted) { providers in
            let drops = providers.compactMap(WorkDrop.load)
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
    }

    @ViewBuilder private var status: some View {
        if let report = entry.execution, report.value.status != .idle {
            let mark: StatusDot.Mark = switch report.value.status {
            case .waiting: .filled(.warning)
            case .working: .hollow
            case .stopped: report.value.failed ? .filled(.failure) : .muted
            case .idle: .none
            }
            let sentence = "\(report.value.status.rawValue.capitalized) · \(report.value.sentence) · \(workEvidence(report))"
            StatusDot(mark)
                .help(sentence)
                .accessibilityLabel(sentence)
        }
    }
}
