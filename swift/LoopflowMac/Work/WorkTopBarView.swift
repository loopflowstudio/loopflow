import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkTopBarView: View {
    let window: WorkWindow

    var body: some View {
        let health = WorkHealthSummary(machines: window.store.machines)
        WindowHeader(location: location, navigation: .init(sidebarCollapsed: window.state.sidebarCollapsed,
            canGoBack: window.canStep(.back), canGoForward: window.canStep(.forward)),
            perform: perform, openCrumb: openCrumb) {
                HStack(spacing: Spacing.xs) {
                    if !window.store.projection.waiting.isEmpty {
                        WaitingPopover(window: window)
                    }
                    if health.machineCount > 0 {
                        MachineHealthPopover(summary: health, retry: window.store.retryFleet)
                    }
                }
            }
            .accessibilityIdentifier("work-top-bar")
    }

    private func openCrumb(_ place: ViewAddress.Place) {
        if place == .portfolio { window.visit(.init(place: place), in: nil) }
        else { window.navigate(to: .init(place: place)) }
    }

    var location: WindowHeaderLocation<ViewAddress.Place> {
        if let message = Self.alert(workList: window.store.workListError, fleet: window.store.fleetError) {
            return .alert(message)
        }
        let selection = window.canvas
        let tree = window.store.projection
        let visibleScope = window.state.sidebarCollapsed ? nil : window.scope
        var crumbs: [WindowHeaderLocation<ViewAddress.Place>.Crumb] = []
        if selection != .portfolio, visibleScope == nil {
            crumbs.append(.init(.portfolio, tree.title(for: .portfolio)))
        }
        if let id = tree.workID(for: selection) ?? window.scope {
            var path = Array(tree.branchPath(to: id, inside: visibleScope).reversed())
            if selection != .work(id), id != visibleScope { path.append(id) }
            crumbs += path.compactMap(tree.work).map { .init(.work($0.id), $0.displayName) }
        }
        let title: String
        if case .work(let id) = selection, let work = window.store.projection.work(id) { title = work.title }
        else { title = tree.title(for: selection, in: window.scope) }
        return .runningHead(crumbs, title: title)
    }

    static func alert(workList: String?, fleet: String?) -> String? {
        let messages = [workList.map { "Work list unavailable · \($0)" },
                        fleet.map { "Machine reports unavailable · \($0)" }].compactMap { $0 }
        return messages.isEmpty ? nil : messages.joined(separator: " · ")
    }

    private func perform(_ command: WindowHeaderCommand) {
        switch command {
        case .showSidebar: WorkAction.sidebar.perform(window)
        case .back: WorkAction.back.perform(window)
        case .forward: WorkAction.forward.perform(window)
        case .retry: window.store.retryFleet()
        }
    }
}

private struct WaitingPopover: View {
    let window: WorkWindow
    @State private var presented = false
    @Environment(\.palette) private var palette

    var body: some View {
        let waiting = window.store.projection.waiting
        Button { presented.toggle() } label: {
            HStack(spacing: Spacing.xs) {
                StatusDot(.filled(.warning)).accessibilityHidden(true)
                Text(waiting.count.formatted())
                    .font(Typography.meta.monospacedDigit())
                    .foregroundStyle(palette.text)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .accessibilityLabel("\(waiting.count) waiting")
        .accessibilityIdentifier("work-waiting")
        .help("Show Waiting")
        .popover(isPresented: $presented) {
            ViewThatFits(in: .vertical) {
                rows(waiting)
                ScrollView { rows(waiting) }
            }
            .padding(Spacing.sm)
            .frame(width: 340)
            .frame(maxHeight: 340)
            .background(palette.surface)
        }
    }

    private func rows(_ waiting: [WaitingItem]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(waiting) { item in
                let machine = window.store.machineName(item.machine)
                let detail = switch item {
                case .stop(let stop): "\(machine) · \(stop.checkpoint.runStepId.rawValue)"
                case .landing: machine
                }
                CheckpointCard(title: window.store.projection.title(for: .work(item.work)),
                               question: item.sentence, detail: detail) {
                    presented = false
                    window.openWaiting(item)
                }
            }
        }
    }
}

struct WorkHealthSummary: Equatable {
    enum Kind: Hashable { case diskLow, diskUnknown, cached, unreachable }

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

    var machineCount: Int { Set(rows.map(\.id.machine)).count }

    var tone: WorkTone {
        rows.contains { $0.id.kind == .diskLow || $0.id.kind == .unreachable } ? .warning : .neutral
    }
}

struct MachineHealthPopover: View {
    let summary: WorkHealthSummary
    let retry: () -> Void
    @State private var presented = false
    @Environment(\.palette) private var palette

    var body: some View {
        Button { presented.toggle() } label: {
            HStack(spacing: Spacing.xs) {
                Image(systemName: "exclamationmark.triangle")
                    .font(Typography.text)
                    .foregroundStyle(summary.tone.ink(in: palette))
                Text(summary.machineCount.formatted())
                    .font(Typography.meta.monospacedDigit())
                    .foregroundStyle(palette.text)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .accessibilityLabel("Machine health, \(summary.machineCount) affected")
        .accessibilityIdentifier("work-machine-health")
        .help("Show Machine Health")
        .popover(isPresented: $presented) {
            VStack(alignment: .leading, spacing: Spacing.md) {
                ViewThatFits(in: .vertical) {
                    rows
                    ScrollView { rows }
                }
                Button("Retry", action: retry).buttonStyle(LoopflowButtonStyle(.quiet))
            }
            .padding(Spacing.lg)
            .frame(width: 340)
            .frame(maxHeight: 340)
            .background(palette.surface)
        }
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
