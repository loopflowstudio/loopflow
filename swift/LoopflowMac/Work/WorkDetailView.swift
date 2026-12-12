import Loopflow
import SwiftUI

struct WorkDetailView: View {
    let store: WorkStore
    let selection: WorkPageSelection
    var layout: Binding<WorkPageLayout>? = nil
    var focused = true
    /// Keyboard focus landed in the page, so the Stage follows it here.
    var didFocus: () -> Void = {}
    var query: RegistryQuery = RegistryQueryLocal.shared
    @State private var memoryRevision = 0
    @FocusState private var detailFocused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var detail: WorkDetail?
    @State private var detailError: String?
    @State private var showBind = false
    @State private var checkoutSheet: CheckoutSheet?

    private struct CheckoutSheet: Identifiable {
        let id: WorkCheckout
        let branch: String
        let machineLabel: String
        let companion: WorkCompanion
    }

    private var work: Work? {
        if case .work(let id) = selection { return store.projection.work(id) }
        return nil
    }

    /// All Work, then the Work above this page, outermost first.
    private var crumbs: [Work] {
        if let work {
            return store.projection.ancestors(of: work.id).reversed().filter { $0.parentId != nil || $0.isRepository }
        }
        return store.projection.workID(for: selection).flatMap(store.projection.work).map { [$0] } ?? []
    }

    private func trail(_ works: some RandomAccessCollection<Work>) -> some View {
        HStack(spacing: Spacing.xs) {
            if works.count == crumbs.count {
                Button("All Work") { store.show(.allWork) }
                    .buttonStyle(.plain)
                    .foregroundStyle(palette.textSecondary)
                    .lineLimit(1)
            }
            ForEach(Array(works), id: \.id) { work in
                if works.count > 1 || crumbs.count == 1 {
                    Text("/").foregroundStyle(palette.textTertiary)
                }
                Button(work.title) { store.show(.page(.work(work.id))) }
                    .buttonStyle(.plain)
                    .foregroundStyle(palette.textSecondary)
                    .lineLimit(1)
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Spacing.sm) {
                // A narrow page keeps the nearest crumb readable instead of squeezing them all.
                ViewThatFits(in: .horizontal) {
                    trail(crumbs)
                    trail(crumbs.suffix(1))
                }
                Spacer(minLength: Spacing.sm)
                HStack(spacing: Spacing.xs) {
                    if let work {
                        let attended = store.isAttended(work.id)
                        Button(attended ? "Unattend" : "Attend") {
                            if attended { store.unattend(work.id) } else { store.attend(work.id) }
                        }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .fixedSize()
                        .disabled(!store.canSetAttended(work.id))
                        .help(attended ? store.unattendHelp(work.id) : "Attend")
                        if let repository = work.isRepository
                            ? work : store.projection.ancestors(of: work.id).first(where: \.isRepository) {
                            WorkMemoryButton(work: work, repository: repository.id, query: query) {
                                memoryRevision += 1
                            }
                        }
                    }
                    if let layout {
                        Menu {
                            WorkPageLayoutPicker(layout: layout)
                        } label: {
                            Image(systemName: "ellipsis")
                                .font(Typography.meta)
                                .foregroundStyle(palette.textSecondary)
                                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                        }
                        .menuStyle(.button)
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                        .menuIndicator(.hidden)
                        .fixedSize()
                        .accessibilityLabel("Page layout")
                    }
                }
                .layoutPriority(1)
            }
            .font(Typography.meta)
            .padding(.horizontal, Spacing.lg)
            .frame(height: density.stripHeight)
            Rectangle().fill(focused ? palette.stageEdge : .clear).frame(height: Mark.hairline)

            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.xl) {
                    if let work {
                        workFacets(work)
                    } else if let report = store.projection.workspace(selection) {
                        heading(report.value.branch, workEvidence(report))
                        workspaceFacet(report)
                        if report.value.workId == nil { bindFacet }
                    } else if let report = store.projection.session(selection) {
                        heading(report.value.title, workEvidence(report))
                        WorkFacet("Session") { sessionLine(report.value, evidence: workEvidence(report)) }
                        if store.projection.workID(for: selection) == nil { bindFacet }
                    } else {
                        Text("This Page isn’t in the reports available.")
                            .foregroundStyle(palette.textSecondary)
                    }
                }
                .padding(Spacing.lg)
                .frame(maxWidth: 1024, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .workVisitScroll(store, canvas: .page(selection))
            .focusable()
            .focusEffectDisabled()
            .focused($detailFocused)
            .onChange(of: store.navigationGeneration, initial: true) { _, _ in
                if store.canvas.selection == selection, store.restoringVisit.focus == .page {
                    detailFocused = true
                }
            }
            .onChange(of: detailFocused) { _, focused in
                if focused {
                    store.noteFocus(.page, on: .page(selection))
                    didFocus()
                }
            }
        }
        .task(id: DetailRead(work: work?.id, memoryRevision: memoryRevision)) {
            guard let id = work?.id else { return }
            do {
                let value = try await store.detail(for: id)
                guard !Task.isCancelled else { return }
                detail = value
                detailError = nil
            } catch {
                guard !Task.isCancelled else { return }
                detailError = error.localizedDescription
            }
        }
        .sheet(isPresented: $showBind) {
            WorkBindSheet(store: store, selection: selection)
        }
        .sheet(item: $checkoutSheet) { sheet in
            let selection = WorkPageSelection.workspace(machineId: sheet.id.machine, id: sheet.id.workspace)
            WorkCheckoutBrowserView(companion: sheet.companion, branch: sheet.branch, machineLabel: sheet.machineLabel)
                .onChange(of: store.projection.checkout(for: selection), initial: true) { _, checkout in
                    if checkout != sheet.id {
                        sheet.companion.follow(nil)
                        checkoutSheet = nil
                    }
                }
        }
    }

    private struct DetailRead: Hashable {
        let work: WorkId?
        let memoryRevision: Int
    }

    @ViewBuilder private func workFacets(_ work: Work) -> some View {
        heading(work.title, work.shortName ?? work.repository?.remoteUrl)
        if let detailError {
            Text("Page details unavailable · \(detailError)").foregroundStyle(palette.textSecondary)
        }
        if let detail, !detail.brief.isEmpty {
            WorkFacet("Brief") { Text(detail.brief).textSelection(.enabled) }
        }
        let reports = store.projection.states[work.id] ?? []
        let children = store.projection.children(of: work.id)
        let hasExecution = reports.contains {
            $0.value.primaryRun != nil || !$0.value.workspaces.isEmpty || !$0.value.sessions.isEmpty
        }
        if !work.isRepository, work.parentId != nil, hasExecution || children.isEmpty || work.owner != nil {
            ProofOfWorkStrip(revision: reports.map(ProofRevision.init)) {
                try await store.proof(for: work.id)
            }
            .id(work.id)
        }
        let allSessions = reports.flatMap { report in
            report.value.sessions.map { (session: $0, evidence: workEvidence(report)) }
        }
        ForEach(reports, id: \.machine) { report in
            if report.value.primaryRun != nil || !report.value.checkpoints.isEmpty {
                runFacet(report)
            }
            ForEach(report.value.workspaces, id: \.id) { workspace in
                workspaceFacet(report.withValue(workspace))
            }
        }
        if !allSessions.isEmpty {
            WorkFacet("Sessions") {
                ForEach(allSessions, id: \.session.id) { item in
                    sessionLine(item.session, evidence: item.evidence)
                }
            }
        }
        WorkRoutingMatrixView(store: store, work: work.id)
        if !children.isEmpty {
            WorkChildrenView(store: store, work: work.id, children: children)
        }
        if let detail { WorkPlanningFacets(store: store, detail: detail) }
    }

    private struct ProofRevision: Equatable {
        let machine: String
        let isLive: Bool
        let execution: WorkExecution

        init(_ report: WorkTreeProjection.Report<WorkExecution>) {
            machine = report.machine
            isLive = report.cachedAt == nil
            execution = report.value
        }
    }

    private func heading(_ title: String, _ subtitle: String?) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(title).serif(.title)
            if let subtitle, subtitle.caseInsensitiveCompare(title) != .orderedSame {
                Text(subtitle).codeFont().foregroundStyle(palette.textSecondary)
            }
        }
    }

    private func runFacet(_ report: WorkTreeProjection.Report<WorkExecution>) -> some View {
        WorkFacet("Run") {
            Text(workEvidence(report)).font(Typography.meta).foregroundStyle(palette.textSecondary)
            WorkRunRead(store: store, report: report) { run in
                Text(report.value.sentence)
                if let run {
                    Text(workFlowName(run)).contentStrongFont()
                    ScrollView(.horizontal) {
                        HStack(spacing: Spacing.xs) {
                            ForEach(run.steps, id: \.id) { step in
                                Text(step.name)
                                    .contentFont().fontWeight(step.id == run.status.currentStepId ? .semibold : .regular)
                                    .padding(.horizontal, Spacing.sm)
                                    .padding(.vertical, Spacing.xs)
                                    .background(step.id == run.status.currentStepId ? palette.selectionFill : palette.surfaceMuted)
                                    .help(step.state.rawValue)
                            }
                        }
                    }
                }
            }
            ForEach(report.value.checkpoints, id: \.stopId) { checkpoint in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    Text("Checkpoint").font(Typography.meta).foregroundStyle(palette.accentInk)
                    Text(checkpoint.question).contentStrongFont()
                    if !checkpoint.options.isEmpty {
                        Text(checkpoint.options.map(\.label).joined(separator: " · "))
                            .font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                    if let answer = checkpoint.answer {
                        Text("Answered \(answer.answeredValue) · by \(answer.answeredBy.answerer) · \(answer.answeredFrom)")
                            .font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                }
                .padding(.leading, Spacing.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .overlay(alignment: .leading) {
                    Rectangle().fill(palette.warning).frame(width: Mark.spine)
                }
            }
        }
    }

    private func showCheckout(_ checkout: WorkCheckout, report: WorkTreeProjection.Report<Workspace>,
                              view: WorkCompanionView) {
        let companion = WorkCompanion(query: query)
        companion.follow(checkout)
        companion.show(view)
        checkoutSheet = CheckoutSheet(id: checkout, branch: report.value.branch, machineLabel: report.label,
                                      companion: companion)
    }

    private func workspaceFacet(_ report: WorkTreeProjection.Report<Workspace>) -> some View {
        let workspace = report.value
        return WorkFacet("Workspace") {
            Text(workEvidence(report)).font(Typography.meta).foregroundStyle(palette.textSecondary)
            if case .work = selection {
                Button { store.show(.page(.workspace(machineId: report.machine, id: workspace.id))) } label: {
                    HStack(spacing: Spacing.xs) {
                        Text(workspace.branch).contentStrongFont()
                        Image(systemName: "chevron.right")
                            .font(Typography.meta)
                            .foregroundStyle(palette.textTertiary)
                    }
                }
                .buttonStyle(.plain)
            } else {
                Text(workspace.branch).contentStrongFont()
            }
            Text(workspace.path).codeFont().textSelection(.enabled)
            let workspaceSelection = WorkPageSelection.workspace(machineId: report.machine, id: workspace.id)
            if let checkout = store.projection.checkout(for: workspaceSelection) {
                HStack(spacing: Spacing.xs) {
                    Button("Files") { showCheckout(checkout, report: report, view: .files) }
                    Button("Changes") { showCheckout(checkout, report: report, view: .changes(.branch)) }
                }
                .buttonStyle(LoopflowButtonStyle(.neutral))
            }
            if let branch = workspace.stackParentBranch { Text("Stacked on \(branch)") }
            if let pr = workspace.pullRequest {
                let title = pr.number.map { "PR #\($0)" } ?? "Pull request"
                if let address = pr.url, let url = URL(string: address), ["http", "https"].contains(url.scheme ?? "") {
                    Link("\(title) · \(pr.phase.rawValue)", destination: url)
                } else {
                    Text("\(title) · \(pr.phase.rawValue)")
                }
            }
            if let landing = workspace.landing { Text(landing.sentence) }
            if let ci = workspace.ciIncident, !ci.failingChecks.isEmpty {
                Text("Failing checks · \(ci.failingChecks.joined(separator: ", "))")
                    .foregroundStyle(palette.textSecondary)
            }
            WorkspaceActionsView(store: store, selection: .workspace(machineId: report.machine, id: workspace.id))
        }
    }

    private func sessionLine(_ session: SessionStatus, evidence: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(session.title)
            Text("\(evidence) · \(session.state.rawValue)")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
        }
    }

    private var bindFacet: some View {
        WorkFacet("Bind") {
            Text("Attach this to a Work Page.")
            Button("Bind to Work…") { showBind = true }
                .disabled(!store.canBind(selection))
                .help(store.canBind(selection) ? "Choose a Work Page" : "Binding requires a live Machine report")
        }
    }
}

struct WorkFacet<Content: View>: View {
    let title: String
    @ViewBuilder let content: () -> Content
    @Environment(\.palette) private var palette

    init(_ title: String, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            Rectangle().fill(palette.border).frame(height: Mark.hairline)
            SectionHeading(title)
            content().contentFont()
        }
    }
}

struct WorkChildrenView: View {
    let store: WorkStore
    let work: WorkId
    let children: [Work]
    @State private var showingAll = false
    @Environment(\.palette) private var palette

    var body: some View {
        let isAttended = store.isAttended(work)
        WorkFacet("Children") {
            if isAttended {
                SegmentedSwitch(
                    items: [.init(false, "Reporting here"), .init(true, "All children")],
                    selection: showingAll,
                    compact: true
                ) { showingAll = $0 }
            }
            let visible = isAttended && !showingAll ? store.projection.reporting(to: work, attended: store.attendedWork) : children
            if visible.isEmpty {
                Text("No Work reports here.").foregroundStyle(palette.textSecondary)
            } else {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(visible, id: \.id) { child in
                        WorkRow(store: store, entry: .init(work: child, depth: 0))
                    }
                }
            }
        }
    }
}

struct WorkPlanningFacets: View {
    let store: WorkStore
    let detail: WorkDetail
    @Environment(\.palette) private var palette

    var body: some View {
        if !detail.memory.isEmpty {
            WorkFacet("Memory") {
                ForEach(detail.memory, id: \.id) { note in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(source(note.workId)).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        Text(note.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.comments.isEmpty {
            WorkFacet("Comments") {
                ForEach(detail.comments, id: \.id) { comment in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(author(comment.author)).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        Text(comment.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.spend.machines.isEmpty {
            WorkFacet("Spend by Machine") {
                ForEach(detail.spend.machines, id: \.machineId) { spend in
                    let machine = spend.machineId == store.localMachineId ? "This Mac" : store.machineName(spend.machineId)
                    let source = [machine, spend.syncedAt.map(MachineReport.asOf)]
                        .compactMap { $0 }.joined(separator: " · ")
                    spendLine(source, spend.usage.costUsd)
                }
            }
        }
    }

    private func source(_ id: WorkId) -> String {
        detail.lineage.first { $0.id == id }?.title ?? id.rawValue
    }

    private func author(_ author: TaskCommentAuthor) -> String {
        switch author {
        case .person(let name): name ?? "Unknown person"
        case .integration: "Integration"
        case .session(let id, let requester): requester.map { "\($0) · \(id)" } ?? id
        }
    }

    private func spendLine(_ machine: String, _ cost: Double?) -> some View {
        Text("\(machine) · \(workCost(cost))")
            .font(Typography.meta)
    }
}

struct WorkBindSheet: View {
    let store: WorkStore
    let selection: WorkPageSelection
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var query = ""
    @State private var target: WorkId?
    @State private var binding = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Bind to Work").serif(.title)
            SearchBox { TextField("Filter by title, ID, or Area", text: $query).textFieldStyle(.plain) }
            List(store.projection.entries(.all, search: query.trimmingCharacters(in: .whitespacesAndNewlines)),
                 selection: $target) { entry in
                Text(entry.work.title)
                    .padding(.leading, CGFloat(entry.depth) * Spacing.md)
                    .tag(entry.id)
            }
            if let error { Text(error).foregroundStyle(palette.failure) }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction).disabled(binding)
                Button("Bind") {
                    guard let target else { return }
                    binding = true
                    Task {
                        defer { binding = false }
                        do {
                            try await store.bind(selection, to: target)
                            dismiss()
                        } catch {
                            self.error = error.localizedDescription
                        }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(target == nil || binding || !store.canBind(selection))
            }
        }
        .padding(Spacing.lg)
        .frame(width: 480, height: 420)
    }
}
