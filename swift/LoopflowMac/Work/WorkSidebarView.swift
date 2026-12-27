import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

struct WorkSidebarView: View {
    let window: WorkWindow
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.openSettings) private var openSettings
    @FocusState private var treeFocused: Bool
    @State private var cursor: WorkId?
    @State private var typeAhead = ""
    @State private var lastType: ContinuousClock.Instant?

    var body: some View {
        @Bindable var window = window
        let entries = window.sidebarEntries
        let activity = window.store.projection.activity(for: window.sidebarQuery)
        let ids = entries.map(\.id)
        let selection = ids.filter(window.isSelectedForTriage)
        VStack(alignment: .leading, spacing: 0) {
            scopeHeader
                .frameAnchor(.sidebarFirstControl)
                .padding(.horizontal, Spacing.xs)
                .padding(.bottom, Spacing.xs)

            InputField.trigger("Search", leadingIcon: "magnifyingglass", shortcut: WorkAction.search.key.display) {
                WorkAction.search.perform(window)
            }
                .padding(.horizontal, Spacing.sm)
                .padding(.bottom, Spacing.xs)

            SidebarRow(title: WorkAction.portfolio.title, selected: window.canvas == .portfolio) {
                WorkAction.portfolio.perform(window)
            } trailing: {
                Keycap(WorkAction.portfolio.key.display)
            }
            .padding(.horizontal, Spacing.xs)
            .padding(.bottom, Spacing.xs)

            VStack(alignment: .leading, spacing: Spacing.xs) {
                let filter = window.state.sidebarFilter
                let statuses = HStack(spacing: Spacing.xs) {
                    FilterChip("Waiting", count: activity.waiting, selected: filter.run == .waiting) {
                        window.state.sidebarFilter.run = filter.run == .waiting ? .all : .waiting
                    }
                    FilterChip("Working", count: activity.working, selected: filter.run == .working) {
                        window.state.sidebarFilter.run = filter.run == .working ? .all : .working
                    }
                }
                let attended = FilterChip("Attended", selected: filter.attendedOnly) {
                    window.state.sidebarFilter.attendedOnly.toggle()
                }
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Spacing.xs) { statuses; attended }
                    VStack(alignment: .leading, spacing: Spacing.xxs) { statuses; attended }
                }
                if window.store.machines.count > 1 {
                    let machine = window.state.sidebarFilter.machine
                    let label = machine.map { $0 == window.store.localMachineId ? "This Mac" : window.store.machineName($0) } ?? "All Machines"
                    DropdownMenu(label, active: machine != nil) {
                        Picker("Machine", selection: $window.state.sidebarFilter.machine) {
                            Text("All Machines").tag(nil as String?)
                            ForEach(window.store.machines.keys.sorted(), id: \.self) { id in
                                Text(id == window.store.localMachineId ? "This Mac" : window.store.machineName(id))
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

            tree(entries, ids: ids)

            if !selection.isEmpty || window.triaging {
                Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
                HStack(spacing: Spacing.xxs) {
                    ForEach(WorkTriageAction.allCases, id: \.self) { action in
                        Button(action.rawValue) { Task { await window.triage(action) } }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .disabled(!window.canTriage(action, selection: selection))
                    }
                    Spacer(minLength: 0)
                    Button("Clear") { window.clearSidebarSelection() }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .disabled(window.triaging)
                }
                .padding(.horizontal, Spacing.sm)
                .padding(.vertical, Spacing.xs)
                .accessibilityLabel("Batch triage, \(selection.count) selected")
            }

            HStack {
                RexIconButton("gearshape", "Settings (⌘,)") { openSettings() }
                Spacer(minLength: 0)
                if window.scope == nil {
                    let missing = window.store.projection.unreportedDetail
                    let count = window.store.projection.setAsideIDs(attended: window.store.attendedWork).count
                    if let detail = missing {
                        VStack(alignment: .trailing, spacing: 0) {
                            Text("Nothing set aside")
                            Text(detail).lineLimit(1)
                        }
                        .metadataStyle(palette)
                        .help(detail)
                    } else if count > 0 {
                        Button("\(count) set aside") {
                            window.store.showAllRecords(from: window)
                        }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .help("Show all records in Portfolio")
                    }
                }
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
        }
        .background(palette.desk)
        .task(id: window.scope == nil) {
            if window.scope == nil { await window.store.observeRepositoryUsage() }
        }
    }

    private var scopeHeader: some View {
        let tree = window.store.projection
        let scope = window.scope
        let work = scope.flatMap(tree.work)
        let title = work?.displayName ?? "All repositories"
        let selected = scope.map { window.canvas == .work($0) } ?? false
        return ScopeHeader(title, monogram: work?.isRepository == true ? title.prefix(1).uppercased() : nil,
                           selected: selected) {
            if let scope { sidebarStatus(tree.execution(for: scope)) }
        } menu: {
            if let scope, !selected {
                Button("Open “\(title)”") { window.navigate(to: .init(place: .work(scope))) }
                Divider()
            }
            Picker("Scope", selection: Binding(get: { window.scope }, set: { window.setScope($0) })) {
                Text("All repositories").tag(nil as WorkId?)
                ForEach(tree.scopeChoices(attended: window.store.attendedWork, including: scope), id: \.id) { choice in
                    Text(verbatim: String(repeating: " ", count: choice.depth) + choice.label)
                        .tag(Optional(choice.id))
                }
            }
            .pickerStyle(.inline)
            Divider()
            Button("Open in New Window") { WorkAction.newWindow.perform(window) }
        }
        .accessibilityIdentifier("work-scope")
    }

    private func tree(_ entries: [WorkTreeProjection.PortfolioRow], ids: [WorkId]) -> some View {
        ScrollViewReader { scroll in
            ScrollView {
                if entries.isEmpty {
                    let filter = window.state.sidebarFilter.run
                    let title = switch filter {
                    case .waiting: "Nothing waiting."
                    case .working: "Nothing working."
                    case .all where !window.sidebarQuery.filtered:
                        window.scope.flatMap(window.store.projection.work).map { "No Work in \($0.displayName)." } ?? "No Work."
                    default: "No matching Work."
                    }
                    Text(title).metadataStyle(palette)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, Spacing.sm)
                        .padding(.vertical, Spacing.md)
                } else {
                    LazyVStack(spacing: density == .compact ? 0 : Spacing.xxs) {
                        ForEach(entries.enumerated(), id: \.element.id) { index, entry in
                            let tree = window.store.projection
                            let container = tree.isScope(entry.work)
                            VStack(spacing: 0) {
                                if !entry.work.isRepository, index > 0,
                                   !entries[index - 1].work.isRepository, tree.isScope(entries[index - 1].work) {
                                    SidebarSeparator(inset: container)
                                }
                                WorkSidebarRow(window: window, entry: entry, container: container,
                                               keyboardCursor: treeFocused && cursor == entry.id) {
                                    select(entry, ordered: ids)
                                }
                            }
                            .padding(.top, index > 0 && entry.work.isRepository ? Spacing.xs : 0)
                        }
                    }
                    .padding(.horizontal, Spacing.xs)
                }
            }
            .focusable(!entries.isEmpty)
            .focusEffectDisabled()
            .focused($treeFocused)
            .accessibilityLabel("Work tree")
            .onChange(of: window.canvas, initial: true) { _, place in
                let active = window.store.projection.workID(for: place)
                if let id = entries.first(where: { $0.id == active || $0.hidesActive })?.id {
                    if cursor == id { scroll.scrollTo(id) }
                    else { cursor = id }
                }
            }
            .onChange(of: ids) { _, visible in
                if let cursor, !visible.contains(cursor) {
                    self.cursor = visible.first { window.canvas == .work($0) } ?? visible.first
                }
            }
            .onChange(of: treeFocused) { _, focused in
                if focused, cursor.map(ids.contains) != true {
                    cursor = ids.first { window.canvas == .work($0) } ?? ids.first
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

    private func select(_ entry: WorkTreeProjection.PortfolioRow, ordered ids: [WorkId]) {
        let event = NSApplication.shared.currentEvent
        let modifiers = event?.modifierFlags ?? []
        cursor = entry.id
        treeFocused = true
        if event?.type == .leftMouseUp, event?.clickCount == 2, modifiers.intersection([.shift, .command]).isEmpty,
           window.store.projection.isScope(entry.work) {
            window.setScope(entry.id)
        } else {
            window.selectSidebarWork(entry.id, ordered: ids, extending: modifiers.contains(.shift),
                                     toggling: modifiers.contains(.command))
        }
    }

    private func navigate(_ press: KeyPress, entries: [WorkTreeProjection.PortfolioRow], ids: [WorkId]) -> KeyPress.Result {
        guard !entries.isEmpty,
              press.modifiers.intersection([.command, .control, .option]).isEmpty else { return .ignored }
        let index = cursor.flatMap(ids.firstIndex) ?? 0
        let entry = entries[index]
        switch press.key {
        case .upArrow: cursor = ids[max(0, index - 1)]
        case .downArrow: cursor = ids[min(ids.count - 1, index + 1)]
        case .leftArrow, .rightArrow:
            let tree = window.store.projection
            if press.key == .rightArrow, tree.isScope(entry.work) {
                window.setScope(entry.id)
            } else if press.key == .leftArrow, entry.depth == 0, entry.expanded != true, let scope = window.scope {
                window.setScope(tree.scopeParent(of: scope))
                cursor = scope
            } else if let next = window.moveHorizontally(in: entries, from: index, right: press.key == .rightArrow) {
                cursor = ids[next]
            }
        case .return, .space:
            window.selectSidebarWork(entry.id, ordered: ids, extending: press.modifiers.contains(.shift),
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
    let window: WorkWindow
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        HStack {
            RexIconButton("sidebar.left", "Hide Sidebar (\(WorkAction.sidebar.key.display))") {
                WorkAction.sidebar.perform(window)
            }
            .frameAnchor(.sidebarToggle)
            if let scope = window.scope {
                let parent = window.store.projection.scopeParent(of: scope)
                let name = parent.flatMap(window.store.projection.work)?.displayName ?? "All repositories"
                Button { window.setScope(parent) } label: {
                    HStack(spacing: Spacing.xxs) {
                        Image(systemName: "chevron.left")
                        Text(verbatim: name).truncationMode(.tail)
                    }
                }
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .help(name)
            }
            Spacer(minLength: 0)
        }
        .padding(.leading, metrics.leadingControlsMaxX + Spacing.sm)
        .frame(width: density == .compact ? 244 : 268)
    }
}

private struct WorkSidebarRow: View {
    let window: WorkWindow
    let entry: WorkTreeProjection.PortfolioRow
    let container: Bool
    let keyboardCursor: Bool
    let select: () -> Void
    @Environment(\.palette) private var palette
    @State private var dropTargeted = false

    private var selected: Bool { window.canvas == .work(entry.id) }
    private var marked: Bool { window.isSelectedForTriage(entry.id) }
    private var remote: String? {
        guard let machine = entry.machine, machine != window.store.localMachineId else { return nil }
        return window.store.machineName(machine)
    }

    private var initiativeFacts: [MetaLine.Fact] {
        let activity = entry.activity
        var facts = activity.statusFacts
        if activity.open > 0 { facts.append(.init("\(activity.open) open")) }
        if let remote { facts.append(.init(remote)) }
        return facts
    }

    @ViewBuilder private var row: some View {
        if container {
            RowChrome(raised: entry.work.isRepository, selected: selected || marked,
                      highlighted: dropTargeted || entry.hidesActive, keyboardCursor: keyboardCursor, select: select) {
                if entry.work.isRepository {
                    let usage = window.store.usageByRepository[entry.id]
                    PlaceRow(entry.title, facts: entry.activity.repositoryStatus(usage: usage),
                             bars: usage?.series.hours24.bars ?? [])
                        .help(entry.title)
                } else {
                    InitiativeRow(entry.title, facts: initiativeFacts) { sidebarStatus(entry.execution) }
                        .help(entry.work.displayHelp)
                }
            } actions: { hover in
                actions(hover)
                if hover.isHovered || keyboardCursor {
                    RexIconButton("chevron.right", "Scope to \(entry.title) (→)") { window.setScope(entry.id) }
                }
            }
        } else {
            TreeRow(entry.title, titleHelp: entry.work.displayHelp, depth: entry.depth, expanded: entry.expanded,
                    selected: selected || marked, emphasized: dropTargeted, containsSelection: entry.hidesActive,
                    keyboardCursor: keyboardCursor, select: select, disclose: { window.toggleBranch(entry.id) }) {
                sidebarStatus(entry.execution)
            } facts: {
                if let remote {
                    ViewThatFits(in: .horizontal) {
                        Text(remote).metadataStyle(palette).lineLimit(1).fixedSize()
                        Color.clear.frame(width: 0, height: 0)
                    }
                }
            } actions: { hover in
                actions(hover)
            }
        }
    }

    var body: some View {
        row
            .contextMenu {
                ForEach(window.windowActions(for: .work(entry.id)), id: \.title) { action in
                    Button(action.title, action: action.perform)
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
                            try await window.stageDrop(try await drop.value, onto: entry.id)
                            confirmation = window.notices.event
                        }
                        catch { failure = error }
                    }
                    if let failure {
                        let text = [confirmation?.text, failure.localizedDescription].compactMap { $0 }.joined(separator: " · ")
                        window.notices.post(Notice(text, action: confirmation?.action))
                    }
                }
                return true
            }
    }

    @ViewBuilder private func actions(_ hover: HoverFlag) -> some View {
        if marked {
            Image(systemName: "checkmark").font(Typography.meta)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .accessibilityHidden(true)
        } else {
            attendance(hover)
        }
    }

    @ViewBuilder private func attendance(_ hover: HoverFlag) -> some View {
        let attended = window.store.isAttended(entry.id)
        if hover.isHovered || keyboardCursor {
            RexIconButton(attended ? "bell.slash" : "bell", window.store.attendanceHelp(entry.id)) {
                window.store.setAttended(!attended, for: entry.id, notices: window.notices)
            }
            .disabled(window.triaging || !window.store.canSetAttended(entry.id))
        } else if attended {
            Image(systemName: "bell.fill")
                .font(Typography.meta)
                .foregroundStyle(palette.textTertiary)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .accessibilityLabel("Attended")
        } else {
            Color.clear.frame(width: HitTarget.minimum, height: 0)
        }
    }
}

@MainActor @ViewBuilder private func sidebarStatus(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
    if let report, report.value.status != .idle {
        let sentence = "\(report.value.status.rawValue.capitalized) · \(report.value.sentence) · \(workEvidence(report))"
        StatusDot(report.value.statusMark)
            .help(sentence)
            .accessibilityLabel(sentence)
    } else {
        StatusDot(.none).accessibilityHidden(true)
    }
}
