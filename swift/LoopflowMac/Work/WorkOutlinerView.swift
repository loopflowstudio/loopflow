import Loopflow
import LoopflowDesign
import SwiftUI

extension Work {
    var displayHelp: String {
        [title, tracker?.identifier].compactMap { $0 }.joined(separator: " · ")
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
        let missing = store.projection.unreportedMachines
        let limits = Dictionary(grouping: store.projection.providerLimits, by: \.value.sentence)
        let empty = rows.isEmpty && unbound.isEmpty

        VStack(alignment: .leading, spacing: Spacing.md) {
            controls
                .padding(.horizontal, Spacing.paneInset)
                .padding(.top, Spacing.md)

            if !missing.isEmpty {
                InlineCallout("Nothing set aside", detail: "No reading from " + missing.joined(separator: ", "))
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
                        let hits = store.projection.setAsideMatchCount(query)
                        if hits > 0 {
                            Button(hits == 1 ? "1 match in set-aside records" : "\(hits) matches in set-aside records") {
                                store.preferences.portfolioScope = .allRecords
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
        let statuses = WorkStatusFilter.allCases.filter { $0 != .done }
        let filter = Binding(get: { store.portfolioFilter }, set: {
            store.portfolioFocus = nil
            store.portfolioFilter = $0
        })
        let search = Binding(get: { store.portfolioSearch }, set: {
            store.portfolioFocus = nil
            store.portfolioSearch = $0
        })
        return HStack(spacing: Spacing.sm) {
            SegmentedSwitch(items: [.init(.projects, "Projects"), .init(.allRecords, "All records")],
                            selection: store.preferences.portfolioScope, compact: true) {
                store.portfolioFocus = nil
                store.preferences.portfolioScope = $0
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: Spacing.xxs) {
                    ForEach(statuses, id: \.self) { status in
                        let count: Int? = switch status {
                        case .waiting: store.projection.waitingWorkCount
                        case .working: store.projection.workingOrder.count
                        default: nil
                        }
                        FilterChip(status.title, count: count, selected: filter.wrappedValue == status) {
                            filter.wrappedValue = status
                        }
                    }
                }
                .fixedSize()
                DropdownMenu(filter.wrappedValue.title, active: filter.wrappedValue != .all) {
                    Picker("State", selection: filter) {
                        ForEach(statuses, id: \.self) { status in Text(status.title).tag(status) }
                    }
                    .pickerStyle(.inline)
                }
            }
            .layoutPriority(1)
            Spacer(minLength: 0)
            InputField("Filter by title, ID, or Area", text: search, leadingIcon: "magnifyingglass")
                .accessibilityIdentifier("work-tree-filter")
                .frame(minWidth: 124, maxWidth: 320)
        }
    }

    private func unboundRows(search: String) -> [UnboundRow] {
        guard store.portfolioFilter == .all else { return [] }
        let prepared = search.isEmpty ? nil : PreparedQuery(search)
        let workspaces = store.projection.unboundWorkspaces.compactMap { report -> UnboundRow? in
            let workspace = report.value
            guard matches(prepared, workspace.branch, workspace.id.rawValue, workspace.path) else { return nil }
            let facts = ["Unbound Workspace", workEvidence(report), workspace.landing?.sentence]
                .compactMap { $0 }.joined(separator: " · ")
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
