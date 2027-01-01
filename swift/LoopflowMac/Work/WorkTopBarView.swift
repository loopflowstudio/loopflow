import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkTopBarView: View {
    let window: WorkWindow

    var body: some View {
        WindowHeader(location: location, navigation: .init(sidebarCollapsed: window.state.sidebarCollapsed,
            canGoBack: window.canStep(.back), canGoForward: window.canStep(.forward)),
            perform: perform, openCrumb: openCrumb) {
                HStack(spacing: Spacing.xs) {
                    if !window.store.projection.waiting.isEmpty {
                        WaitingPopover(window: window)
                    }
                    if !window.store.projection.health.rows.isEmpty {
                        MachineHealthPopover(window: window)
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
        if let message = Self.alert(workList: window.store.workListError?.line, fleet: window.store.fleetError?.line) {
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
            .ground(.surface)
        }
    }

    private func rows(_ waiting: [WaitingItem]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(waiting) { item in
                let machine = window.store.machineName(item.machine)
                let detail = switch item {
                case .stop(let stop): "\(machine) · \(stop.checkpoint.runStepId.rawValue)"
                case .landing, .completion: machine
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
    enum Kind: Hashable { case diskLow, diskUnknown, cached, unreachable, cleanup(WorkspaceId) }

    struct Row: Equatable, Identifiable {
        struct ID: Hashable {
            let machine: String
            let kind: Kind
        }

        let id: ID
        let title: String
        let sentence: String
        let evidence: String?

        var destination: ViewAddress.Place? {
            guard case .cleanup(let workspace) = id.kind else { return nil }
            return .workspace(machineId: id.machine, id: workspace)
        }
    }

    var rows: [Row] = []

    mutating func record(_ machine: MachineReport, id: String) {
        if let state = machine.state, let disk = state.disk {
            let kind: Kind = disk.condition == .warning ? .diskLow : .diskUnknown
            rows.append(Row(id: .init(machine: id, kind: kind), title: machine.displayName,
                            sentence: disk.sentence, evidence: MachineReport.asOf(state.observedAt)))
        }
        let kind: Kind
        switch machine.stateReach {
        case .live: return
        case .cached: kind = .cached
        case .unreachable: kind = .unreachable
        }
        rows.append(Row(id: .init(machine: id, kind: kind), title: machine.displayName,
                        sentence: machine.freshness, evidence: nil))
    }

    var machineCount: Int { Set(rows.map(\.id.machine)).count }

    var tone: WorkTone? {
        rows.contains {
            switch $0.id.kind {
            case .cleanup, .diskLow, .unreachable: true
            case .cached, .diskUnknown: false
            }
        } ? .warning : nil
    }
}

struct MachineHealthPopover: View {
    let window: WorkWindow
    @State private var presented = false
    @Environment(\.palette) private var palette

    var body: some View {
        let summary = window.store.projection.health
        let machineCount = summary.machineCount
        Button { presented.toggle() } label: {
            HStack(spacing: Spacing.xs) {
                Image(systemName: "exclamationmark.triangle")
                    .font(Typography.text)
                    .foregroundStyle(summary.tone?.ink(in: palette) ?? palette.textTertiary)
                Text(machineCount.formatted())
                    .font(Typography.meta.monospacedDigit())
                    .foregroundStyle(palette.text)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .accessibilityLabel("Machine health, \(machineCount) affected")
        .accessibilityIdentifier("work-machine-health")
        .help("Show Machine Health")
        .popover(isPresented: $presented) {
            MachineHealthContent(window: window) { presented = false }
        }
    }
}

struct MachineHealthContent: View {
    let window: WorkWindow
    let close: () -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            ViewThatFits(in: .vertical) {
                rows
                ScrollView { rows }
            }
            if window.store.projection.health.rows.contains(where: { $0.destination == nil }) {
                Button("Retry", action: window.store.retryFleet)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .help("Retry Machine reports")
            }
        }
        .padding(Spacing.lg)
        .frame(width: 340)
        .frame(maxHeight: 340)
        .ground(.surface)
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            ForEach(window.store.projection.health.rows) { row in
                if let destination = row.destination {
                    RowChrome(select: {
                        close()
                        window.navigate(to: .init(place: destination, target: .brief))
                    }) {
                        label(row).accessibilityHint("Open Workspace")
                    }
                } else {
                    label(row).padding(.horizontal, Spacing.xs).textSelection(.enabled)
                }
            }
        }
        .foregroundStyle(palette.text)
    }

    private func label(_ row: WorkHealthSummary.Row) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text(verbatim: row.title).font(Typography.textStrong)
            Text(verbatim: row.sentence).font(Typography.meta)
            if let evidence = row.evidence {
                MetaText(evidence)
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
