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

            InputField.trigger("Search", shortcut: WorkAction.search.key.display) {
                WorkAction.search.perform(window)
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.bottom, Spacing.xs)

            if window.scope != nil {
                RowChrome(selected: window.canvas == .portfolio, select: { WorkAction.portfolio.perform(window) }) {
                    RowLabel(WorkAction.portfolio.title, trailing: { Keycap(WorkAction.portfolio.key.display) })
                }
                .padding(.horizontal, Spacing.xs)
                .padding(.bottom, Spacing.xs)
            }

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

            if !selection.isEmpty {
                Rectangle().fill(palette.stageEdge).frame(height: Mark.hairline)
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    HStack(spacing: Spacing.xxs) {
                        triageButton("Unattend", .unattend, selection)
                        triageButton("Pause", .pause, selection)
                        triageButton("Complete", .complete, selection)
                    }
                    HStack(spacing: Spacing.xxs) {
                        triageButton("Abandon…", .abandon, selection)
                        Spacer(minLength: 0)
                        Button("Clear") { window.clearSidebarSelection() }
                            .fixedSize()
                            .disabled(!window.canStartTriage)
                    }
                }
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .padding(.horizontal, Spacing.sm)
                .padding(.vertical, Spacing.xs)
                .accessibilityElement(children: .contain)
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
                        .help("Show all records")
                    }
                }
            }
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
        }
        .ground(.desk)
        .task(id: window.scope == nil) {
            if window.scope == nil { await window.store.observeRepositoryUsage() }
        }
    }

    private func triageButton(_ title: String, _ action: WorkTriageAction, _ selection: [WorkId]) -> some View {
        Button(title) { Task { await window.triage(action, works: selection) } }
            .fixedSize()
            .disabled(!window.canTriage(action, selection: selection))
    }

    private var scopeHeader: some View {
        let tree = window.store.projection
        let scope = window.scope
        let work = scope.flatMap(tree.work)
        let place = scope.map(ViewAddress.Place.work) ?? .portfolio
        let title = tree.title(for: place)
        let selected = window.canvas == place
        return ScopeHeader(title, isRepository: work?.isRepository == true, selected: selected) {
            if let scope { sidebarStatus(tree.execution(for: scope)) }
        } menu: {
            if !selected {
                Button("Open “\(title)”") { window.navigate(to: .init(place: place)) }
                Divider()
            }
            Picker("Scope", selection: Binding(get: { window.scope }, set: { window.setScope($0) })) {
                Text(tree.title(for: .portfolio)).tag(nil as WorkId?)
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
        let ancestor = window.sidebarAncestor
        let atRoot = window.scope == nil
        return ScrollViewReader { scroll in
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
                            VStack(spacing: 0) {
                                if atRoot, entry.depth == 1, index > 0, entries[index - 1].depth == 1 {
                                    SidebarSeparator()
                                }
                                WorkSidebarRow(window: window, entry: entry, atRoot: atRoot,
                                               containsSelection: entry.id == ancestor,
                                               keyboardCursor: treeFocused && window.sidebarCursor == entry.id) {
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
                if let id = ancestor ?? active, ids.contains(id) {
                    if window.sidebarCursor == id { scroll.scrollTo(id) }
                    else { window.sidebarCursor = id }
                }
            }
            .onChange(of: ids) { _, visible in
                if let current = window.sidebarCursor, !visible.contains(current) {
                    window.sidebarCursor = visible.first { window.canvas == .work($0) } ?? visible.first
                }
            }
            .onChange(of: treeFocused) { _, focused in
                if focused, window.sidebarCursor.map(ids.contains) != true {
                    window.sidebarCursor = ids.first { window.canvas == .work($0) } ?? ids.first
                }
            }
            .onChange(of: window.sidebarCursor) { _, id in
                if let id { scroll.scrollTo(id) }
            }
            .onKeyPress(phases: [.down, .repeat]) { press in
                guard treeFocused else { return .ignored }
                return navigate(press.key, modifiers: press.modifiers, characters: press.characters)
            }
        }
    }

    private func select(_ entry: WorkTreeProjection.PortfolioRow, ordered ids: [WorkId]) {
        let event = NSApplication.shared.currentEvent
        let modifiers = event?.modifierFlags ?? []
        window.sidebarCursor = entry.id
        treeFocused = true
        if event?.type == .leftMouseUp, event?.clickCount == 2, modifiers.intersection([.shift, .command]).isEmpty,
           window.store.projection.canScope(entry.id) {
            window.setScope(entry.id)
        } else {
            window.selectSidebarWork(entry.id, ordered: ids, extending: modifiers.contains(.shift),
                                     toggling: modifiers.contains(.command))
        }
    }

    func navigate(_ key: KeyEquivalent, modifiers: EventModifiers, characters: String) -> KeyPress.Result {
        let entries = window.sidebarEntries
        guard !entries.isEmpty else { return .ignored }
        let index = window.sidebarCursor.flatMap { cursor in entries.firstIndex { $0.id == cursor } } ?? 0
        let entry = entries[index]
        let chord = modifiers.intersection([.command, .control, .option, .shift])
        if chord == .command, key == .downArrow, window.store.projection.canScope(entry.id) {
            window.setScope(entry.id)
            return .handled
        }
        guard chord.subtracting(.shift).isEmpty else { return .ignored }
        switch key {
        case .upArrow: window.sidebarCursor = entries[max(0, index - 1)].id
        case .downArrow: window.sidebarCursor = entries[min(entries.count - 1, index + 1)].id
        case .leftArrow, .rightArrow:
            if key == .rightArrow, window.scope == nil {
                window.setScope(entry.id)
            } else if key == .leftArrow, entry.depth == 0, entry.expanded != true, window.scope != nil {
                WorkAction.scopeUp.perform(window)
            } else if let next = window.moveHorizontally(in: entries, from: index, right: key == .rightArrow) {
                window.sidebarCursor = entries[next].id
            }
        case .return, .space:
            window.selectSidebarWork(entry.id, ordered: entries.map(\.id), extending: modifiers.contains(.shift),
                                     toggling: key == .space)
        default:
            guard characters.count == 1, characters.allSatisfy({ $0.isLetter || $0.isNumber }) else {
                return .ignored
            }
            let now = ContinuousClock.now
            if let lastType, lastType.duration(to: now) > .milliseconds(800) { typeAhead = "" }
            let start = typeAhead.isEmpty ? index + 1 : index
            lastType = now
            typeAhead += characters
            let prefix = typeAhead.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current)
            let matches = (entries.dropFirst(start) + entries.prefix(start)).first { row in
                [row.work.shortName, row.work.title].compactMap { $0 }.contains {
                    $0.folding(options: [.caseInsensitive, .diacriticInsensitive], locale: .current).hasPrefix(prefix)
                }
            }
            if let matches { window.sidebarCursor = matches.id }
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
                let tree = window.store.projection
                let parent = tree.scopeParent(of: scope)
                let name = tree.title(for: parent.map(ViewAddress.Place.work) ?? .portfolio)
                Button { WorkAction.scopeUp.perform(window) } label: {
                    HStack(spacing: Spacing.xxs) {
                        Image(systemName: "chevron.left")
                        Text(verbatim: name).truncationMode(.tail)
                    }
                }
                .buttonStyle(LoopflowButtonStyle(.quiet))
                .help("\(name) (\(WorkAction.scopeUp.key.display))")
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
    let atRoot: Bool
    let containsSelection: Bool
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

    private var summaryFacts: [MetaLine.Fact] {
        let activity = entry.activity
        var facts = activity.statusFacts
        if activity.open > 0 { facts.append(.init("\(activity.open) open")) }
        if let completion = entry.ownExecution?.value.completion { facts.append(completion.fact) }
        if let remote { facts.append(.init(remote)) }
        return facts
    }

    @ViewBuilder private var row: some View {
        if atRoot {
            RowChrome(raised: entry.work.isRepository, selected: selected || marked,
                      highlighted: dropTargeted || containsSelection, keyboardCursor: keyboardCursor, select: select) {
                if entry.work.isRepository {
                    let usage = window.store.usageByRepository[entry.id]
                    RepositoryRow(entry.title, facts: entry.activity.repositoryStatus(usage: usage),
                                  bars: usage?.series.hours24.bars ?? [])
                        .help(entry.title)
                } else {
                    WorkSummaryRow(entry.title, facts: summaryFacts) { sidebarStatus(entry.execution) }
                        .help(entry.ownExecution?.completionHelp ?? entry.work.displayHelp)
                }
            } actions: { actions($0) }
        } else {
            WorkRow(entry.title, titleHelp: entry.ownExecution?.completionHelp ?? entry.work.displayHelp, depth: entry.depth,
                    parent: window.store.projection.hasOpenChildren(entry.id), expanded: entry.expanded,
                    selected: selected || marked, emphasized: dropTargeted, containsSelection: containsSelection,
                    keyboardCursor: keyboardCursor, select: select, disclose: { window.toggleBranch(entry.id) }) {
                sidebarStatus(entry.execution)
            } facts: {
                let completion = entry.ownExecution?.value.completion
                if completion != nil || remote != nil {
                    ViewThatFits(in: .horizontal) {
                        if let completion, let remote {
                            MetaLine([completion.fact, .init(remote)]).fixedSize()
                        }
                        if let completion {
                            MetaLine([completion.fact]).fixedSize()
                        } else if let remote {
                            MetaLine([.init(remote)]).fixedSize()
                        }
                        Color.clear.frame(width: 0, height: 0)
                    }
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(MetaLine.plainText([completion?.word, remote]))
                }
            } actions: { actions($0) }
        }
    }

    var body: some View {
        row
            .contextMenu {
                let sections = window.rowMenu(for: .work(entry.id))
                ForEach(sections.indices, id: \.self) { index in
                    if index > 0 { Divider() }
                    ForEach(sections[index], id: \.title) { action in
                        let button = Button(action.title) { action.perform(window) }
                            .disabled(!action.enabled)
                        if let help = action.help { button.help(help) }
                        else { button }
                    }
                }
            }
            .onDrop(of: WorkDrop.types, isTargeted: $dropTargeted) { providers in
                let drops = providers.compactMap(WorkDrop.load)
                guard !drops.isEmpty else { return false }
                Task { await window.stageDrops(drops, onto: entry.id) }
                return true
            }
    }

    @ViewBuilder private func actions(_ hover: HoverFlag) -> some View {
        if marked {
            Image(systemName: "checkmark").font(Typography.meta)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .accessibilityHidden(true)
        } else if hover.isHovered || keyboardCursor {
            let attended = window.store.isAttended(entry.id)
            RexIconButton(attended ? "bell.slash" : "bell", window.store.attendanceHelp(entry.id)) {
                window.store.setAttended(!attended, for: entry.id, notices: window.notices)
            }
            .disabled(!window.canChangeAttendance(entry.id))
        } else if window.store.isAttended(entry.id) {
            Image(systemName: "bell.fill")
                .font(Typography.meta)
                .foregroundStyle(palette.textTertiary)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .accessibilityLabel("Attended")
        } else {
            Color.clear.frame(width: HitTarget.minimum, height: 0)
        }
        if hover.isHovered || keyboardCursor, window.store.projection.canScope(entry.id) {
            let shortcut = atRoot ? "→" : "⌘↓"
            RexIconButton("chevron.right", "Scope to \(entry.title) (\(shortcut))") { window.setScope(entry.id) }
        }
    }
}

@MainActor @ViewBuilder func sidebarStatus(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
    if let report, let word = report.value.statusWord {
        let sentence = "\(word) · \(report.value.sentence) · \(workEvidence(report))"
        StatusDot(report.value.statusMark)
            .help(sentence)
            .accessibilityLabel(sentence)
    } else {
        StatusDot(.none).accessibilityHidden(true)
    }
}
