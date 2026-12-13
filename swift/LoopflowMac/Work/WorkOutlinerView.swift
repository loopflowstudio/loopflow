import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkOutlinerView: View {
    let store: WorkStore
    let filterFocused: FocusState<Bool>.Binding
    @State private var filter = WorkStatusFilter.all
    @State private var query = ""

    private var search: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let entries = store.projection.entries(filter, search: search)
        let rows = entries.map(WorkTable.Row.work) + unboundRows
        VStack(alignment: .leading, spacing: Spacing.md) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.md) {
                    filters.fixedSize()
                    searchField
                }
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    filters
                    searchField
                }
            }
            .padding(.horizontal, Spacing.paneInset)
            .padding(.top, Spacing.md)

            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.md) {
                    let limits = store.projection.providerLimits
                    ForEach(limits.indices, id: \.self) { index in
                        let report = limits[index]
                        InlineCallout(report.value.sentence, detail: workEvidence(report), tone: .warning)
                    }
                    if rows.isEmpty {
                        StateView(search.isEmpty ? "No Work in this view" : "No matching Work", compact: true)
                    } else {
                        WorkTable(store: store, rows: rows)
                    }
                }
                .padding(.horizontal, Spacing.paneInset)
                .padding(.bottom, Spacing.md)
            }
            .workVisitScroll(store, canvas: .allWork)
        }
    }

    private var filters: some View {
        HStack(spacing: Spacing.xs) {
            ForEach(WorkStatusFilter.allCases.filter { $0 != .done }, id: \.self) { status in
                FilterChip(status.title, selected: filter == status) { filter = status }
            }
        }
    }

    private var searchField: some View {
        InputField("Filter by title, ID, or Area", text: $query, leadingIcon: "magnifyingglass",
                   focus: filterFocused)
            .accessibilityIdentifier("work-tree-filter")
            .frame(maxWidth: 360)
    }

    private var unboundRows: [WorkTable.Row] {
        guard filter == .all else { return [] }
        let workspaces = store.projection.unboundWorkspaces.compactMap { report -> WorkTable.Row? in
            let workspace = report.value
            guard matches(workspace.branch, workspace.id.rawValue, workspace.path) else { return nil }
            let facts = ["Unbound Workspace", workEvidence(report), workspace.landing?.sentence]
                .compactMap { $0 }.joined(separator: " · ")
            return .unbound(.workspace(machineId: report.machine, id: workspace.id), workspace.branch, facts)
        }
        let sessions = store.projection.unboundSessions.compactMap { report -> WorkTable.Row? in
            let session = report.value
            guard matches(session.title, session.id) else { return nil }
            return .unbound(.session(machineId: report.machine, id: session.id), session.title,
                            "Unbound Session · \(workEvidence(report))")
        }
        return workspaces + sessions
    }

    private func matches(_ fields: String...) -> Bool {
        search.isEmpty || fields.contains { $0.localizedStandardContains(search) }
    }
}

struct WorkTable: View {
    enum Row: Identifiable {
        case work(WorkTreeProjection.Entry)
        case unbound(ViewAddress.Place, String, String)

        var id: ViewAddress.Place {
            switch self {
            case .work(let entry): .work(entry.id)
            case .unbound(let selection, _, _): selection
            }
        }
    }

    enum Field: String { case work = "Work", state = "State", flow = "Flow", checkpoints = "Checkpoints", attendance = "" }

    let store: WorkStore
    let rows: [Row]
    var compact = false
    @Environment(\.palette) private var palette

    var body: some View {
        DataTable(rows, columns: fields.map { field in
            .init(field, field.rawValue, width: field == .attendance ? HitTarget.minimum : nil)
        }, cell: cell)
    }

    private var fields: [Field] {
        var hasState = false
        var hasFlow = false
        var hasCheckpoints = false
        var hasWork = false
        for row in rows {
            switch row {
            case .work(let entry):
                hasWork = true
                for report in store.projection.states[entry.id] ?? [] {
                    hasState = true
                    hasFlow = hasFlow || report.value.primaryRun != nil
                    hasCheckpoints = hasCheckpoints || report.value.checkpoints.contains { $0.answer == nil }
                }
            case .unbound:
                hasState = true
            }
        }
        var fields: [Field] = [.work]
        if hasState { fields.append(.state) }
        if hasFlow && !compact { fields.append(.flow) }
        if hasCheckpoints && !compact { fields.append(.checkpoints) }
        if hasWork && !compact { fields.append(.attendance) }
        return fields
    }

    @ViewBuilder private func cell(_ row: Row, _ field: Field) -> some View {
        switch row {
        case .unbound(_, let title, let detail):
            switch field {
            case .work: link(row.id, title: title, subtitle: nil, depth: 0)
            case .state: Text(verbatim: detail).foregroundStyle(palette.textSecondary)
            default: Color.clear
            }
        case .work(let entry):
            let reports = store.projection.states[entry.id] ?? []
            switch field {
            case .work:
                link(row.id, title: entry.work.title, subtitle: entry.work.shortName, depth: entry.depth)
                    .contextMenu { attendance(entry.id) }
            case .state:
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    ForEach(reports, id: \.machine) { report in
                        let sentence = report.value.sentence
                        Text(verbatim: sentence.hasPrefix("Checked out at /") ? "Checked out" : sentence)
                            .lineLimit(2)
                            .help("\(sentence) · \(workEvidence(report))")
                        if report.cachedAt != nil || reports.count > 1 {
                            Text(workEvidence(report)).font(Typography.meta)
                        }
                        if compact {
                            if report.value.primaryRun != nil {
                                WorkRunRead(store: store, report: report) { run in
                                    if let run { Text(workFlowName(run)).help(workEvidence(report)) }
                                }
                            }
                            ForEach(report.value.checkpoints.filter { $0.answer == nil }, id: \.runStepId) { checkpoint in
                                Text(checkpoint.question).help(workEvidence(report))
                            }
                        }
                    }
                }
                .foregroundStyle(palette.textSecondary)
            case .flow:
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    ForEach(reports.filter { $0.value.primaryRun != nil }, id: \.machine) { report in
                        WorkRunRead(store: store, report: report) { run in
                            if let run { Text(workFlowName(run)).help(workEvidence(report)) }
                        }
                    }
                }
                .foregroundStyle(palette.textSecondary)
            case .checkpoints:
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    ForEach(reports, id: \.machine) { report in
                        ForEach(report.value.checkpoints.filter { $0.answer == nil }, id: \.runStepId) { checkpoint in
                            Text(checkpoint.question).help(workEvidence(report))
                        }
                    }
                }
                .foregroundStyle(palette.textSecondary)
            case .attendance:
                let attended = store.isAttended(entry.id)
                RexIconButton(attended ? "pin.slash" : "pin", attended ? "Unattend" : "Attend") {
                    setAttendance(entry.id, attended: attended)
                }
                .disabled(!store.canSetAttended(entry.id))
            }
        }
    }

    private func link(_ selection: ViewAddress.Place, title: String, subtitle: String?, depth: Int) -> some View {
        let indent = CGFloat(min(depth, 5)) * Spacing.sm
        return Button { store.navigate(to: .init(place: selection)) } label: {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text(verbatim: title).foregroundStyle(palette.text)
                if let subtitle, subtitle.caseInsensitiveCompare(title) != .orderedSame {
                    Text(verbatim: subtitle).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(title)
        .padding(.leading, indent)
    }

    private func attendance(_ id: WorkId) -> some View {
        let attended = store.isAttended(id)
        return Button(attended ? "Unattend" : "Attend") { setAttendance(id, attended: attended) }
            .disabled(!store.canSetAttended(id))
    }

    private func setAttendance(_ id: WorkId, attended: Bool) {
        if attended { store.unattend(id) } else { store.attend(id) }
    }
}
