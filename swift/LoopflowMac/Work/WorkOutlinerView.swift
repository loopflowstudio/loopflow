import Loopflow
import LoopflowDesign
import SwiftUI

extension Work {
    var displayHelp: String {
        MetaLine.plainText([title, tracker?.identifier])
    }
}

extension WorkExecution {
    var statusMark: StatusDot.Mark {
        switch status {
        case .waiting: .filled(.warning)
        case .working: .hollow
        case .stopped: failed ? .filled(.failure) : .muted
        case .idle: .none
        }
    }

    var statusWord: String? {
        switch status {
        case .waiting: "Waiting"
        case .working: "Working"
        case .stopped: failed ? "Failed" : "Stopped"
        case .idle: nil
        }
    }
}

struct UnboundRow {
    let place: ViewAddress.Place
    let title: String
    let detail: String
}

struct WorkOutlinerView: View {
    let store: WorkStore
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let query = store.portfolioQuery
        let rows = store.projection.portfolioRows(query)
        let unbound = unboundRows(search: query.search)
        let missing = store.projection.unreportedDetail
        let limits = Dictionary(grouping: store.projection.providerLimits, by: \.value.sentence)
        let empty = rows.isEmpty && unbound.isEmpty

        VStack(alignment: .leading, spacing: Spacing.md) {
            controls
                .padding(.horizontal, Spacing.paneInset)
                .padding(.top, Spacing.md)

            if query.root == nil, let missing {
                InlineCallout("Nothing set aside", detail: missing)
                    .padding(.horizontal, Spacing.paneInset)
            }
            ForEach(limits.keys.sorted(), id: \.self) { sentence in
                let sources = limits[sentence, default: []].map(workEvidence).joined(separator: ", ")
                InlineCallout(sentence, detail: sources, tone: .warning)
                    .padding(.horizontal, Spacing.paneInset)
            }

            GeometryReader { proxy in
                let layout = OutlinerColumnLayout(width: proxy.size.width)
                VStack(alignment: .leading, spacing: 0) {
                    DataTableHeader(columns: layout.columns)
                        .padding(.horizontal, Spacing.paneInset)
                    WorkOutlinerTable(store: store, rows: rows, unbound: unbound, layout: layout,
                                      rowHeight: density.rowHeight, palette: OutlinerTablePalette.cached(palette))
                        .id(store.restoringVisit.id)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                .opacity(empty ? 0 : 1)
                .allowsHitTesting(!empty)
                .accessibilityHidden(empty)
            }
            .overlay(alignment: .topLeading) {
                if empty {
                    VStack(alignment: .leading, spacing: Spacing.sm) {
                        StateView(query.search.isEmpty ? "No Work in this view" : "No matching Work", compact: true)
                        if let label = store.projection.setAsideMatchLabel(query) {
                            Button(label) {
                                store.showAllRecords(search: store.portfolioSearch, filter: store.portfolioFilter)
                            }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                        }
                    }
                    .padding(.horizontal, Spacing.paneInset)
                }
            }
        }
    }

    private var controls: some View {
        let activity = store.projection.activity(for: store.portfolioQuery)
        let statuses = WorkStatusFilter.allCases.filter { $0 != .done }
        @Bindable var store = store
        return HStack(spacing: Spacing.sm) {
            if store.scope == nil {
                SegmentedSwitch(items: [.init(.repositories, "Repositories"), .init(.allRecords, "All records")],
                                selection: store.preferences.portfolioRecords, compact: true) {
                    store.portfolioFocus = nil
                    store.preferences.portfolioRecords = $0
                }
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.xxs) {
                    ForEach(statuses, id: \.self) { status in
                        let count: Int? = switch status {
                        case .waiting: activity.waiting
                        case .working: activity.working
                        default: nil
                        }
                        FilterChip(status.title, count: count, selected: store.portfolioFilter == status) {
                            store.portfolioFilter = status
                        }
                    }
                }
                .fixedSize()
                DropdownMenu(store.portfolioFilter.title, active: store.portfolioFilter != .all) {
                    Picker("State", selection: $store.portfolioFilter) {
                        ForEach(statuses, id: \.self) { status in Text(status.title).tag(status) }
                    }
                    .pickerStyle(.inline)
                }
            }
            .layoutPriority(1)
            Spacer(minLength: 0)
            InputField("Filter by title, ID, or Area", text: $store.portfolioSearch, leadingIcon: "magnifyingglass")
                .accessibilityIdentifier("work-tree-filter")
                .frame(minWidth: 124, maxWidth: 320)
        }
    }

    private func unboundRows(search: String) -> [UnboundRow] {
        guard store.scope == nil, store.portfolioFilter == .all else { return [] }
        let prepared = search.isEmpty ? nil : PreparedQuery(search)
        let workspaces = store.projection.unboundWorkspaces.compactMap { report -> UnboundRow? in
            let workspace = report.value
            guard matches(prepared, workspace.branch, workspace.id.rawValue, workspace.path) else { return nil }
            let facts = MetaLine.plainText(["Unbound Workspace", workEvidence(report), workspace.landing?.sentence])
            return .init(place: .workspace(machineId: report.machine, id: workspace.id), title: workspace.branch, detail: facts)
        }
        let sessions = store.projection.unboundSessions.compactMap { report -> UnboundRow? in
            let session = report.value
            guard matches(prepared, session.title, session.id) else { return nil }
            return .init(place: .session(machineId: report.machine, id: session.id), title: session.title,
                         detail: "Unbound Session · \(workEvidence(report))")
        }
        return workspaces + sessions
    }

    private func matches(_ query: PreparedQuery?, _ fields: String...) -> Bool {
        guard let query else { return true }
        return fields.contains { query.matches($0) }
    }
}
