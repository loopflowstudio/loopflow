import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkOutlinerView: View {
    let store: WorkStore
    let ready: Bool
    let filterFocused: FocusState<Bool>.Binding
    @Environment(\.palette) private var palette
    @State private var filter = WorkFilter.all
    @State private var query = ""

    private var search: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Text(ready ? "Ready" : "All Work").serif(.display)
                if !ready {
                    HStack(spacing: Spacing.md) {
                        SegmentedSwitch(
                            items: [
                                .init(WorkFilter.all, "Whole tree"),
                                .init(WorkFilter.active, "Active only"),
                                .init(WorkFilter.notStarted, "Not started"),
                            ],
                            selection: filter,
                            compact: false
                        ) { filter = $0 }
                        SearchBox {
                            TextField("Filter by title, ID, or Area", text: $query)
                                .textFieldStyle(.plain)
                                .focused(filterFocused)
                                .accessibilityIdentifier("work-tree-filter")
                        }
                        .frame(maxWidth: 360)
                    }
                }
            }
            .padding(.horizontal, Spacing.xxl)
            .padding(.bottom, Spacing.md)
            Rectangle().fill(palette.border).frame(height: 1)

            if !ready && filter == .notStarted {
                message("Work history is unavailable. Missing Machine reports don’t show whether Work has started.")
            } else {
                let entries = store.projection.entries(ready ? .ready : filter, attended: store.attendedWork,
                                                       search: ready ? "" : search)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0, pinnedViews: [.sectionHeaders]) {
                        if ready {
                            let limits = store.projection.providerLimits
                            ForEach(limits.indices, id: \.self) { index in
                                providerNotice(limits[index])
                            }
                        }
                        if !entries.isEmpty {
                            Section {
                                ForEach(entries) { entry in
                                    WorkRow(store: store, entry: entry, ready: ready)
                                }
                            } header: {
                                WorkColumns {
                                    Text("Work")
                                } state: {
                                    Text("State")
                                } flow: {
                                    Text("Flow")
                                } checkpoints: {
                                    Text("Checkpoints")
                                } actions: {
                                    Color.clear
                                }
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                                .padding(.vertical, Spacing.sm)
                                .background(palette.stage)
                            }
                        }
                        if ready {
                            if entries.isEmpty {
                                message("No Ready items in the reports available.")
                            }
                        } else {
                            unboundRows
                            if entries.isEmpty { message(search.isEmpty ? "No Work reported in this scope." : "No matching Work.") }
                        }
                    }
                    .padding(.horizontal, Spacing.xxl)
                }
                .workVisitScroll(store, canvas: ready ? .ready : .allWork)
            }
        }
    }

    private func message(_ text: String) -> some View {
        Text(text)
            .foregroundStyle(palette.textSecondary)
            .padding(Spacing.xxl)
    }

    @ViewBuilder private var unboundRows: some View {
        if filter == .all || filter == .active {
            let workspaces = filter == .all ? store.projection.unboundWorkspaces :
                store.projection.unboundWorkspaces.filter { $0.cachedAt == nil && $0.value.endedAt == nil }
            let sessions = filter == .all ? store.projection.unboundSessions :
                store.projection.unboundSessions.filter { $0.cachedAt == nil && WorkTreeProjection.isAttachable($0.value) }
            ForEach(workspaces.indices, id: \.self) { index in
                let report = workspaces[index]
                if matches(report.value.branch, report.value.id.rawValue, report.value.path) {
                    let subtitle = ["Unbound Workspace · \(workEvidence(report))", report.value.landing?.sentence]
                        .compactMap { $0 }.joined(separator: " · ")
                    unboundRow(report.value.branch, subtitle,
                               .workspace(machineId: report.machine, id: report.value.id))
                }
            }
            ForEach(sessions.indices, id: \.self) { index in
                let report = sessions[index]
                if matches(report.value.title, report.value.id) {
                    unboundRow(report.value.title, "Unbound Session · \(workEvidence(report))",
                               .session(machineId: report.machine, id: report.value.id))
                }
            }
        }
    }

    private func matches(_ fields: String...) -> Bool {
        search.isEmpty || fields.contains { $0.localizedStandardContains(search) }
    }

    private func unboundRow(_ title: String, _ subtitle: String, _ selection: WorkPageSelection) -> some View {
        VStack(spacing: 0) {
            HStack {
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Button(title) { store.show(.page(selection)) }.buttonStyle(.plain)
                    Text(subtitle).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
                Spacer()
                Button("Page") { store.show(.page(selection)) }.buttonStyle(LoopflowButtonStyle(.quiet))
            }
            .padding(.vertical, Spacing.sm)
            Rectangle().fill(palette.border).frame(height: 1)
        }
    }

    private func providerNotice(_ limit: WorkTreeProjection.Report<ProviderLimit>) -> some View {
        WorkNoticeRow(sentence: limit.value.sentence, evidence: workEvidence(limit))
    }
}

/// One sentence from a Machine with its evidence trailing.
struct WorkNoticeRow: View {
    let sentence: String
    let evidence: String
    @Environment(\.palette) private var palette

    var body: some View {
        HStack(spacing: Spacing.md) {
            Text(sentence)
            Spacer(minLength: Spacing.sm)
            Text(evidence).foregroundStyle(palette.textSecondary)
        }
        .font(Typography.meta)
        .padding(.vertical, Spacing.xs)
    }
}

/// Shared column widths also let a Page show its children as a compact table.
private struct WorkColumns<Title: View, State: View, Flow: View, Checkpoints: View, Actions: View>: View {
    @ViewBuilder let title: () -> Title
    @ViewBuilder let state: () -> State
    @ViewBuilder let flow: () -> Flow
    @ViewBuilder let checkpoints: () -> Checkpoints
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        HStack(alignment: .top, spacing: Spacing.md) {
            title().frame(maxWidth: .infinity, alignment: .leading)
            state().frame(width: 120, alignment: .leading)
            flow().frame(width: 76, alignment: .leading)
            checkpoints().frame(width: 112, alignment: .leading)
            actions().frame(width: 124, alignment: .trailing)
        }
    }
}

struct WorkRow: View {
    let store: WorkStore
    let entry: WorkTreeProjection.Entry
    var ready = false
    @Environment(\.palette) private var palette

    private var reports: [WorkTreeProjection.Report<WorkExecution>] {
        let reports = store.projection.states[entry.id] ?? []
        guard ready else { return reports }
        let waitingMachines = Set(store.projection.waitingItems(for: entry.id).map(\.machine))
        return reports.filter { $0.cachedAt == nil && waitingMachines.contains($0.machine) }
    }
    private var isAttended: Bool { store.isAttended(entry.id) }

    var body: some View {
        VStack(spacing: 0) {
            WorkColumns {
                HStack(spacing: 0) {
                    ForEach(0..<entry.depth, id: \.self) { _ in
                        Rectangle().fill(palette.border).frame(width: 1, height: 23)
                            .frame(width: Spacing.md)
                            .accessibilityHidden(true)
                    }
                    Button { store.show(.page(.work(entry.id))) } label: {
                        VStack(alignment: .leading, spacing: Spacing.xxs) {
                            Text(entry.work.title).font(Typography.textStrong)
                            if let name = entry.work.shortName {
                                Text(name).font(Typography.meta).foregroundStyle(palette.textSecondary)
                            }
                        }
                        .lineLimit(1)
                    }
                    .buttonStyle(.plain)
                }
            } state: {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if reports.isEmpty { Text("—") }
                    ForEach(reports, id: \.machine) { report in
                        let summary = Self.compactSentence(report.value.sentence)
                        Text(summary)
                            .lineLimit(2)
                            .help("\(report.value.sentence) · \(workEvidence(report))")
                        if ready {
                            ForEach(report.value.workspaces, id: \.id) { workspace in
                                if workspace.endedAt == nil, let landing = workspace.landing, landing.state == .blocked {
                                    Text(landing.sentence).help(workEvidence(report))
                                }
                            }
                        }
                        if report.cachedAt != nil || reports.count > 1 {
                            Text(workEvidence(report))
                        }
                    }
                }
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            } flow: {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if reports.allSatisfy({ $0.value.primaryRun == nil }) { Text("—") }
                    ForEach(reports, id: \.machine) { report in
                        if report.value.primaryRun != nil {
                            WorkRunRead(store: store, report: report) { run in
                                Text(run.map(workFlowName) ?? "—").help(workEvidence(report))
                            }
                        }
                    }
                }
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            } checkpoints: {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    let checkpoints = reports.flatMap { report in
                        report.value.checkpoints.filter { $0.answer == nil && (!ready || $0.addressee == .person) }.map(report.withValue)
                    }
                    if checkpoints.isEmpty { Text("—") }
                    ForEach(checkpoints.indices, id: \.self) { index in
                        Text(checkpoints[index].value.question).help(workEvidence(checkpoints[index]))
                    }
                }
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            } actions: {
                HStack(spacing: Spacing.xs) {
                    Button("Page") { store.show(.page(.work(entry.id))) }
                        .fixedSize()
                    Button(isAttended ? "Unattend" : "Attend") {
                        if isAttended { store.unattend(entry.id) } else { store.attend(entry.id) }
                    }
                    .fixedSize()
                    .disabled(!store.canSetAttended(entry.id))
                }
                .buttonStyle(LoopflowButtonStyle(.quiet))
            }
            .padding(.vertical, Spacing.xs)
            Rectangle().fill(palette.border).frame(height: Mark.hairline)
        }
    }

    private static func compactSentence(_ sentence: String) -> String {
        if sentence.hasPrefix("Checked out at /") { return "Checked out" }
        return sentence
    }
}
