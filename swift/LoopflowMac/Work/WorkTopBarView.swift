import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkTopBarView: View {
    let store: WorkStore

    var body: some View {
        let health = WorkHealthSummary(machines: store.machines)
        WindowHeader(location: location, navigation: .init(sidebarCollapsed: store.preferences.sidebarCollapsed,
            canGoBack: store.canStep(.back), canGoForward: store.canStep(.forward)),
            perform: perform, openCrumb: { store.show($0) }) {
                HStack(spacing: Spacing.xs) {
                    if !store.projection.waiting.isEmpty {
                        WaitingPopover(store: store)
                    }
                    if health.machineCount > 0 {
                        MachineHealthPopover(summary: health, retry: store.retryFleet)
                    }
                }
            }
            .accessibilityIdentifier("work-top-bar")
    }

    var location: WindowHeaderLocation<WorkCanvas> {
        if let message = Self.alert(workList: store.workListError, fleet: store.fleetError) {
            return .alert(message)
        }
        if store.canvas == .ready { return .runningHead([.init(.allWork, "All Work")], title: "Waiting") }
        guard let selection = store.canvas.selection else { return .runningHead([], title: "All Work") }
        let ancestors: [Work]
        if case .work(let id) = selection, store.projection.work(id) != nil {
            ancestors = store.projection.ancestors(of: id).reversed().filter { $0.parentId != nil || $0.isRepository }
        } else {
            ancestors = store.projection.workID(for: selection).flatMap(store.projection.work).map { [$0] } ?? []
        }
        let crumbs = [.init(.allWork, "All Work")] + ancestors.map {
            WindowHeaderLocation<WorkCanvas>.Crumb(.page(.work($0.id)), $0.title)
        }
        let title: String
        if case .work(let id) = selection, let work = store.projection.work(id) { title = work.title }
        else { title = store.projection.title(for: selection) }
        return .runningHead(crumbs, title: title)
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
        case .retry: store.retryFleet()
        }
    }
}

private struct WaitingPopover: View {
    let store: WorkStore
    @State private var presented = false
    @Environment(\.palette) private var palette

    var body: some View {
        let waiting = store.projection.waiting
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
                let machine = store.machineName(item.machine)
                let detail = switch item {
                case .stop(let stop): "\(machine) · \(stop.checkpoint.runStepId.rawValue)"
                case .landing: machine
                }
                CheckpointCard(title: store.projection.title(for: .work(item.work)),
                               question: item.sentence, detail: detail) {
                    presented = false
                    switch item {
                    case .stop(let stop): store.openCheckpoint(stop)
                    case .landing: store.openWaiting(item)
                    }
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
