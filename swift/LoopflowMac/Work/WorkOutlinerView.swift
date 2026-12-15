import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkRowPresentation: Equatable {
    struct StateItem: Equatable {
        let id: String
        let text: String
        let maxLines: Int?
        let tooltip: String?
        let evidence: String?

        static func from(
            _ report: WorkTreeProjection.Report<WorkExecution>,
            evidence: String? = nil,
            showEvidence: Bool
        ) -> Self {
            let sentence = report.value.sentence
            let evidenceText = evidence ?? workEvidence(report)
            return Self(
                id: report.machine,
                text: sentence.hasPrefix("Checked out at /") ? "Checked out" : sentence,
                maxLines: 2,
                tooltip: "\(sentence) · \(evidenceText)",
                evidence: showEvidence ? evidenceText : nil
            )
        }
    }

    struct FlowItem: Equatable {
        let machine: String
        let position: WorkTreeProjection.RunPosition?
        let name: String?
        let tooltip: String
    }

    struct CheckpointItem: Equatable {
        let id: String
        let question: String
        let tooltip: String
    }

    struct Attendance: Equatable {
        let workId: WorkId
        let isAttended: Bool
        let isEnabled: Bool

        var symbol: String { isAttended ? "pin.slash" : "pin" }
        var title: String { isAttended ? "Unattend" : "Attend" }
    }

    let id: ViewAddress.Place
    let workId: WorkId?
    let title: String
    let subtitle: String?
    let clampedDepth: Int
    let states: [StateItem]
    let flows: [FlowItem]
    let checkpoints: [CheckpointItem]
    let attendance: Attendance?

    @MainActor
    init(
        entry: WorkTreeProjection.Entry,
        store: WorkStore,
        flowName: (WorkTreeProjection.RunPosition) -> String?
    ) {
        let reports = store.projection.states[entry.id] ?? []
        let title = entry.work.title
        let subtitle = entry.work.shortName.flatMap {
            $0.caseInsensitiveCompare(title) != .orderedSame ? $0 : nil
        }
        var states: [StateItem] = []
        var flows: [FlowItem] = []
        var checkpoints: [CheckpointItem] = []
        for report in reports {
            let evidence = workEvidence(report)
            states.append(.from(report, evidence: evidence, showEvidence: report.cachedAt != nil || reports.count > 1))
            if let status = report.value.primaryRun {
                let position = report.cachedAt == nil
                    ? WorkTreeProjection.RunPosition(machine: report.machine, status: status)
                    : nil
                let name = position.flatMap(flowName)
                flows.append(FlowItem(machine: report.machine, position: position, name: name, tooltip: evidence))
            }
            for checkpoint in report.value.checkpoints where checkpoint.answer == nil {
                checkpoints.append(CheckpointItem(
                    id: "\(report.machine):\(checkpoint.runStepId)",
                    question: checkpoint.question,
                    tooltip: evidence
                ))
            }
        }
        self.id = .work(entry.id)
        self.workId = entry.id
        self.title = title
        self.subtitle = subtitle
        self.clampedDepth = min(entry.depth, 5)
        self.states = states
        self.flows = flows
        self.checkpoints = checkpoints
        self.attendance = Attendance(
            workId: entry.id,
            isAttended: store.isAttended(entry.id),
            isEnabled: store.canSetAttended(entry.id)
        )
    }

    init(unbound place: ViewAddress.Place, title: String, detail: String) {
        self.id = place
        self.workId = nil
        self.title = title
        self.subtitle = nil
        self.clampedDepth = 0
        self.states = [StateItem(id: "unbound", text: detail, maxLines: nil, tooltip: nil, evidence: nil)]
        self.flows = []
        self.checkpoints = []
        self.attendance = nil
    }

    @MainActor
    init(
        row: WorkTable.Row,
        store: WorkStore,
        flowName: (WorkTreeProjection.RunPosition) -> String?
    ) {
        switch row {
        case .work(let entry):
            self.init(entry: entry, store: store, flowName: flowName)
        case .unbound(let place, let title, let detail):
            self.init(unbound: place, title: title, detail: detail)
        }
    }
}

struct WorkOutlinerView: View {
    let store: WorkStore
    @State private var filter = WorkStatusFilter.all
    @State private var query = ""
    @Environment(\.palette) private var palette

    private var search: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let _ = store.attendedWork
        let _ = store.machines
        let search = self.search
        let entries = store.projection.entries(filter, search: search)
        let unbound = unboundRows(search: search)
        let isEmpty = entries.isEmpty && unbound.isEmpty
        let fields = WorkTable.fields(
            entries: entries,
            unboundCount: unbound.count,
            projection: store.projection,
            unfiltered: filter == .all && search.isEmpty
        )
        let columns = WorkTable.columns(for: fields)
        let limits = store.projection.providerLimits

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

            if !limits.isEmpty {
                VStack(alignment: .leading, spacing: Spacing.md) {
                    ForEach(limits.indices, id: \.self) { index in
                        let report = limits[index]
                        InlineCallout(report.value.sentence, detail: workEvidence(report), tone: .warning)
                    }
                }
                .padding(.horizontal, Spacing.paneInset)
            }

            VStack(alignment: .leading, spacing: 0) {
                if !isEmpty {
                    DataTableHeader(columns: columns)
                        .padding(.horizontal, Spacing.paneInset)
                }
                ZStack(alignment: .topLeading) {
                    WorkOutlinerTable(
                        store: store,
                        entries: entries,
                        unboundRows: unbound,
                        fields: fields,
                        tablePalette: OutlinerTablePalette.cached(palette)
                    )
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .opacity(isEmpty ? 0 : 1)
                    .allowsHitTesting(!isEmpty)
                    .accessibilityHidden(isEmpty)

                    if isEmpty {
                        StateView(search.isEmpty ? "No Work in this view" : "No matching Work", compact: true)
                            .padding(.horizontal, Spacing.paneInset)
                    }
                }
            }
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
        InputField("Filter by title, ID, or Area", text: $query, leadingIcon: "magnifyingglass")
            .accessibilityIdentifier("work-tree-filter")
            .frame(maxWidth: 360)
    }

    private func unboundRows(search: String) -> [WorkTable.Row] {
        guard filter == .all else { return [] }
        let prepared = search.isEmpty ? nil : PreparedQuery(search)
        let workspaces = store.projection.unboundWorkspaces.compactMap { report -> WorkTable.Row? in
            let workspace = report.value
            guard matches(prepared, workspace.branch, workspace.id.rawValue, workspace.path) else { return nil }
            let facts = ["Unbound Workspace", workEvidence(report), workspace.landing?.sentence]
                .compactMap { $0 }.joined(separator: " · ")
            return .unbound(.workspace(machineId: report.machine, id: workspace.id), workspace.branch, facts)
        }
        let sessions = store.projection.unboundSessions.compactMap { report -> WorkTable.Row? in
            let session = report.value
            guard matches(prepared, session.title, session.id) else { return nil }
            return .unbound(.session(machineId: report.machine, id: session.id), session.title,
                            "Unbound Session · \(workEvidence(report))")
        }
        return workspaces + sessions
    }

    private func matches(_ query: PreparedQuery?, _ fields: String...) -> Bool {
        guard let query else { return true }
        return fields.contains { query.matches($0) }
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

    enum Field: String {
        case work = "Work"
        case state = "State"
        case flow = "Flow"
        case checkpoints = "Checkpoints"
        case attendance = ""

        var fixedWidth: CGFloat? { self == .attendance ? HitTarget.minimum : nil }
    }

    let store: WorkStore
    let rows: [Row]
    var compact = false
    @Environment(\.palette) private var palette

    static func columns(for fields: [Field]) -> [DataTableColumn<Field>] {
        fields.map { .init($0, $0.rawValue, width: $0.fixedWidth) }
    }

    static func fields(
        entries: [WorkTreeProjection.Entry],
        unboundCount: Int,
        projection: WorkTreeProjection,
        unfiltered: Bool = false,
        compact: Bool = false
    ) -> [Field] {
        let hasWork = !entries.isEmpty
        if unfiltered {
            return assembleFields(
                hasState: unboundCount > 0 || projection.hasAnyState,
                hasFlow: !compact && projection.hasAnyFlow,
                hasCheckpoints: !compact && projection.hasAnyOpenCheckpoint,
                hasWork: hasWork,
                compact: compact
            )
        }
        var hasState = unboundCount > 0
        var hasFlow = false
        var hasCheckpoints = false
        let wantState = !hasState && projection.hasAnyState
        let wantFlow = !compact && projection.hasAnyFlow
        let wantCheckpoints = !compact && projection.hasAnyOpenCheckpoint
        if wantState || wantFlow || wantCheckpoints {
            for entry in entries {
                guard let reports = projection.states[entry.id], !reports.isEmpty else { continue }
                hasState = true
                if wantFlow || wantCheckpoints {
                    scanReports(reports, wantFlow: wantFlow, wantCheckpoints: wantCheckpoints,
                                hasFlow: &hasFlow, hasCheckpoints: &hasCheckpoints)
                }
                if (!wantState || hasState) && (!wantFlow || hasFlow) && (!wantCheckpoints || hasCheckpoints) { break }
            }
        }
        return assembleFields(hasState: hasState, hasFlow: hasFlow, hasCheckpoints: hasCheckpoints,
                              hasWork: hasWork, compact: compact)
    }

    static func fields(rows: [Row], projection: WorkTreeProjection, compact: Bool = false) -> [Field] {
        var hasState = false
        var hasFlow = false
        var hasCheckpoints = false
        var hasWork = false
        for row in rows {
            switch row {
            case .work(let entry):
                hasWork = true
                if let reports = projection.states[entry.id], !reports.isEmpty {
                    hasState = true
                    if !compact {
                        scanReports(reports, wantFlow: true, wantCheckpoints: true,
                                    hasFlow: &hasFlow, hasCheckpoints: &hasCheckpoints)
                    }
                }
            case .unbound:
                hasState = true
            }
            if hasWork && hasState && (compact || (hasFlow && hasCheckpoints)) { break }
        }
        return assembleFields(hasState: hasState, hasFlow: hasFlow, hasCheckpoints: hasCheckpoints,
                              hasWork: hasWork, compact: compact)
    }

    private static func scanReports(
        _ reports: [WorkTreeProjection.Report<WorkExecution>],
        wantFlow: Bool,
        wantCheckpoints: Bool,
        hasFlow: inout Bool,
        hasCheckpoints: inout Bool
    ) {
        for report in reports {
            if wantFlow && !hasFlow && report.value.primaryRun != nil { hasFlow = true }
            if wantCheckpoints && !hasCheckpoints && report.value.checkpoints.contains(where: { $0.answer == nil }) {
                hasCheckpoints = true
            }
            if (!wantFlow || hasFlow) && (!wantCheckpoints || hasCheckpoints) { return }
        }
    }

    private static func assembleFields(
        hasState: Bool,
        hasFlow: Bool,
        hasCheckpoints: Bool,
        hasWork: Bool,
        compact: Bool
    ) -> [Field] {
        var fields: [Field] = [.work]
        if hasState { fields.append(.state) }
        if hasFlow && !compact { fields.append(.flow) }
        if hasCheckpoints && !compact { fields.append(.checkpoints) }
        if hasWork && !compact { fields.append(.attendance) }
        return fields
    }

    var body: some View {
        DataTable(rows, columns: Self.columns(for: Self.fields(rows: rows, projection: store.projection, compact: compact)),
                  cell: cell)
    }

    @ViewBuilder private func cell(_ row: Row, _ field: Field) -> some View {
        let presentation = WorkRowPresentation(row: row, store: store, flowName: { _ in nil })
        switch row {
        case .unbound(_, _, let detail):
            switch field {
            case .work: link(presentation)
            case .state: Text(verbatim: detail).foregroundStyle(palette.textSecondary)
            default: Color.clear
            }
        case .work(let entry):
            let reports = store.projection.states[entry.id] ?? []
            switch field {
            case .work:
                link(presentation)
                    .contextMenu { attendance(entry.id) }
            case .state:
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    ForEach(reports, id: \.machine) { report in
                        let item = WorkRowPresentation.StateItem.from(
                            report, showEvidence: report.cachedAt != nil || reports.count > 1
                        )
                        Text(verbatim: item.text)
                            .lineLimit(item.maxLines)
                            .help(item.tooltip ?? "")
                        if let evidence = item.evidence {
                            Text(evidence).font(Typography.meta)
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
                    ForEach(presentation.checkpoints, id: \.id) { checkpoint in
                        Text(checkpoint.question).help(checkpoint.tooltip)
                    }
                }
                .foregroundStyle(palette.textSecondary)
            case .attendance:
                if let attendance = presentation.attendance {
                    RexIconButton(attendance.symbol, attendance.title) {
                        setAttendance(attendance.workId, attended: attendance.isAttended)
                    }
                    .disabled(!attendance.isEnabled)
                }
            }
        }
    }

    private func link(_ presentation: WorkRowPresentation) -> some View {
        let indent = CGFloat(presentation.clampedDepth) * Spacing.sm
        return Button { store.navigate(to: .init(place: presentation.id)) } label: {
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text(verbatim: presentation.title).foregroundStyle(palette.text)
                if let subtitle = presentation.subtitle {
                    Text(verbatim: subtitle).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help(presentation.title)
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
