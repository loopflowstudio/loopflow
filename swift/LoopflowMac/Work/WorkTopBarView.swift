import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkTopBarView: View {
    let store: WorkStore

    var body: some View {
        let health = WorkHealthSummary(machines: store.machines)
        WindowHeader(location: location, navigation: .init(sidebarCollapsed: store.preferences.sidebarCollapsed,
            canGoBack: store.canStep(.back), canGoForward: store.canStep(.forward)),
            waiting: store.projection.attention.count, working: store.projection.workingOrder.count,
            machineLabel: machineLabel, perform: perform, openCrumb: { store.show($0) }) {
                if let label = health.label {
                    WorkHealthChip(label: label, summary: health)
                }
            }
            .accessibilityIdentifier("work-top-bar")
    }

    var location: WindowHeaderLocation<WorkCanvas> {
        if let message = Self.alert(workList: store.workListError, fleet: store.fleetError) {
            return .alert(message)
        }
        if store.canvas == .ready { return .runningHead([.init(.allWork, "All Work")]) }
        guard let selection = store.canvas.selection else { return .runningHead([]) }
        let ancestors: [Work]
        if case .work(let id) = selection, store.projection.work(id) != nil {
            ancestors = store.projection.ancestors(of: id).reversed().filter { $0.parentId != nil || $0.isRepository }
        } else {
            ancestors = store.projection.workID(for: selection).flatMap(store.projection.work).map { [$0] } ?? []
        }
        return .runningHead([.init(.allWork, "All Work")] + ancestors.map { .init(.page(.work($0.id)), $0.title) })
    }

    static func alert(workList: String?, fleet: String?) -> String? {
        let messages = [workList.map { "Work list unavailable · \($0)" },
                        fleet.map { "Machine reports unavailable · \($0)" }].compactMap { $0 }
        return messages.isEmpty ? nil : messages.joined(separator: " · ")
    }

    private func perform(_ command: WindowHeaderCommand) {
        switch command {
        case .showSidebar: WorkAction.sidebar.perform(store)
        case .back: WorkAction.back.perform(store)
        case .forward: WorkAction.forward.perform(store)
        case .nextWaiting: WorkAction.nextWaiting.perform(store)
        }
    }

    private var machineLabel: String {
        let id = store.canvas.selection.flatMap(store.projection.machine(for:))
            ?? store.preferences.sidebarFilter.machine ?? store.localMachineId
        return id.map { $0 == store.localMachineId ? "This Mac" : store.machineName($0) } ?? "This Mac"
    }
}

struct WorkHealthSummary: Equatable {
    enum Kind: String, CaseIterable {
        case diskLow = "Disk low"
        case diskUnknown = "Disk unknown"
        case cached = "Cached"
        case unreachable = "Unreachable"
    }

    struct Row: Equatable, Identifiable {
        struct ID: Hashable {
            let machine: String
            let kind: Kind
        }

        let id: ID
        let machineName: String
        let sentence: String
        let evidence: String?
    }

    let rows: [Row]

    init(machines: [String: MachineReport]) {
        rows = machines.sorted { $0.key < $1.key }.flatMap { id, machine -> [Row] in
            var rows: [Row] = []
            if let state = machine.state, let disk = state.disk {
                let kind: Kind = disk.condition == .warning ? .diskLow : .diskUnknown
                rows.append(Row(id: .init(machine: id, kind: kind), machineName: machine.label,
                                sentence: disk.sentence, evidence: MachineReport.asOf(
                                    machine.stateReach.cachedAt(observedAt: state.observedAt) ?? state.observedAt)))
            }
            let kind: Kind
            switch machine.stateReach {
            case .live: return rows
            case .cached: kind = .cached
            case .unreachable: kind = .unreachable
            }
            rows.append(Row(id: .init(machine: id, kind: kind), machineName: machine.label,
                            sentence: machine.stateReach.freshness(observedAt: machine.state?.observedAt),
                            evidence: nil))
            return rows
        }
    }

    var label: String? {
        let counts = Dictionary(grouping: rows, by: \.id.kind).mapValues(\.count)
        let labels = Kind.allCases.compactMap { kind in counts[kind].map { "\(kind.rawValue) · \($0)" } }
        return labels.isEmpty ? nil : labels.joined(separator: "  /  ")
    }

    var tone: WorkTone { rows.contains { $0.id.kind == .diskLow } ? .warning : .neutral }
}

private struct WorkHealthChip: View {
    let label: String
    let summary: WorkHealthSummary
    @State private var presented = false

    var body: some View {
        Chip(label, tone: summary.tone) { presented.toggle() }
            .accessibilityIdentifier("work-machine-health")
            .popover(isPresented: $presented) { WorkHealthDetails(summary: summary) }
    }
}

private struct WorkHealthDetails: View {
    let summary: WorkHealthSummary
    @Environment(\.palette) private var palette

    var body: some View {
        ViewThatFits(in: .vertical) {
            rows
            ScrollView { rows }
        }
        .padding(Spacing.lg)
        .frame(width: 340)
        .frame(maxHeight: 340)
        .background(palette.surface)
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(summary.rows) { row in
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Text(verbatim: row.machineName).font(Typography.textStrong)
                    Text(verbatim: row.sentence).font(Typography.meta)
                    if let evidence = row.evidence {
                        Text(verbatim: evidence).font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .foregroundStyle(palette.text)
        .textSelection(.enabled)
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
