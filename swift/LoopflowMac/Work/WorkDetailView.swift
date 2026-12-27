import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkDetailView: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    var zoomed = false
    var toggleZoom: (() -> Void)?
    var focused = true
    var destinationSwitcher: AnyView?
    var sessionNotices: [String] = []
    /// Keyboard focus landed in Companion, so the Stage follows it here.
    var didFocus: () -> Void = {}
    private var deck: WorkSessionDeckStore { window.deck }
    private var query: RegistryQuery { deck.query }
    private var companion: WorkCompanionStore { window.companion(for: selection) }
    @State private var memoryRevision = 0
    @FocusState private var detailFocused: Bool
    @Environment(\.palette) private var palette
    @State private var detail: WorkDetail?
    @State private var detailError: String?
    @State private var showBind = false

    private var work: Work? {
        if case .work(let id) = selection { return window.store.projection.work(id) }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PaneHeader(label: companion.mode.rawValue, focused: focused, titleControl: AnyView(
                HStack(spacing: Spacing.sm) {
                    destinationSwitcher
                    ModeStrip(items: CompanionMode.items, selection: companion.mode, select: window.showCompanion)
                }
            )) {
                if let work, companion.mode == .brief {
                    Group {
                        if window.store.isAttended(work.id) {
                            Button { window.store.setAttended(false, for: work.id, notices: window.notices) } label: {
                                Label("Attended", systemImage: "bell.fill")
                            }
                            .buttonStyle(LoopflowButtonStyle(.quiet))
                            .accessibilityLabel("Unattend \(work.displayName)")
                            .help(window.store.attendanceHelp(work.id))
                        } else {
                            RexIconButton("bell", window.store.attendanceHelp(work.id)) { window.store.setAttended(true, for: work.id, notices: window.notices) }
                        }
                    }
                    .disabled(window.triaging || !window.store.canSetAttended(work.id))
                    if let repository = work.isRepository
                        ? work : window.store.projection.ancestors(of: work.id).first(where: \.isRepository) {
                        WorkMemoryButton(work: work, repository: repository.id, query: query) {
                            memoryRevision += 1
                        }
                    }
                }
                if let toggleZoom {
                    RexIconButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                  zoomed ? "Restore panes (⇧⌘↩)" : "Zoom Companion (⇧⌘↩)", action: toggleZoom)
                }
            }

            let generation = window.navigationGeneration
            Group {
                switch companion.target {
                case .brief: brief
                case .workflow(let machine):
                    if let id = window.store.projection.workID(for: selection) {
                        WorkWorkflowView(window: window, query: query, work: id, machine: machine)
                    } else { StateView("Workflow requires a bound Work") }
                case .changes(let machine, let turn):
                    if let id = window.store.projection.workID(for: selection) {
                        changes(id, machine: machine, turn: turn)
                    } else { StateView("Changes requires a bound Work") }
                default: checkoutMode
                }
            }
            .simultaneousGesture(TapGesture().onEnded {
                if window.navigationGeneration == generation { didFocus() }
            })
        }
    }

    @ViewBuilder private func changes(_ work: WorkId, machine: String?, turn: ViewAddress.Turn?) -> some View {
        let choices = window.store.projection.checkouts(for: .work(work))
        let workspace = window.store.projection.workspace(selection)
        let scope = ChangesScope(choices, requested: machine ?? workspace?.machine)
        if choices.isEmpty {
            StateView("No Workspace yet")
        } else {
            if scope.machines.count > 1 || scope.machine == nil {
                DropdownMenu(scope.machine.map(window.store.machineName) ?? "Choose a Machine", truncates: true) {
                    ForEach(scope.machines, id: \.self) { id in
                        Button(window.store.machineName(id)) {
                            if id != scope.machine {
                                window.navigate(to: .init(place: selection, target: .changes(machineId: id)))
                            }
                        }
                    }
                }
                .padding(Spacing.sm)
            }
            switch scope.destination {
            case .chooseMachine: StateView("Select a Machine")
            case .ambiguous: StateView("Changes cannot distinguish multiple Workspaces on this Machine")
            case .checkout(let files):
                WorkChangesView(window: window, companion: companion, files: files, work: work, turn: turn,
                                query: query, comments: deck.reviewComments(for: work), focused: focused)
                    .id(turn).id(files)
            }
        }
    }

    @ViewBuilder private var checkoutMode: some View {
        let choices = window.store.projection.checkouts(for: selection).filter { files in
            if case .page(let machine, nil, _) = companion.target { return files.machine == machine }
            return true
        }
        let chosen = companion.resolve(choices)
        let work = window.store.projection.workID(for: selection)
        if choices.isEmpty {
            StateView("No Workspace yet")
        } else {
            if choices.count > 1 || chosen == nil {
                DropdownMenu(chosen.map(window.store.checkoutLabel) ?? "Choose a Workspace", truncates: true) {
                    ForEach(choices, id: \.self) { files in
                        Button(window.store.checkoutLabel(files)) {
                            window.navigate(to: .init(place: selection, target: companion.choose(files)))
                        }
                    }
                }
                .padding(Spacing.sm)
            }
            if let files = chosen {
                if companion.mode == .files {
                    WorkFilesView(window: window, companion: companion, files: files, query: query, bound: work != nil)
                        .id(files)
                } else if let work {
                    WorkPagesView(window: window, files: files, work: work, query: query,
                                  comments: deck.reviewComments(for: work), target: companion.target)
                        .id(files)
                } else { StateView("Review pages require a bound Work") }
            } else {
                StateView("Select an active Workspace")
            }
        }
    }

    private var brief: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.xl) {
                ForEach(sessionNotices, id: \.self) { sentence in
                    InlineCallout(sentence, tone: .available)
                }
                if let work {
                    workFacets(work)
                } else if let report = window.store.projection.workspace(selection) {
                    Text(workEvidence(report)).foregroundStyle(palette.textSecondary)
                    workspaceFacet(report)
                } else if let report = window.store.projection.session(selection) {
                    Text(workEvidence(report)).foregroundStyle(palette.textSecondary)
                    WorkFacet("Session") { sessionLine(report.value, evidence: workEvidence(report)) }
                    if report.machine == window.store.localMachineId, window.store.projection.workID(for: selection) == nil { bindFacet }
                } else {
                    Text("No Machine reports this selection.")
                        .foregroundStyle(palette.textSecondary)
                }
            }
            .font(Typography.text)
            .padding(Spacing.lg)
            .frame(maxWidth: 1024, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .workVisitScroll(window, canvas: selection)
        .background {
            Color.clear
                .focusable()
                .focusEffectDisabled()
                .focused($detailFocused)
        }
        .onChange(of: window.navigationGeneration, initial: true) { _, _ in
            if window.canvas.selection == selection, window.visitFocus == .companion {
                detailFocused = true
            }
        }
        .onChange(of: detailFocused) { _, focused in
            if focused {
                didFocus()
            }
        }
        .task(id: DetailRead(work: work?.id, memoryRevision: memoryRevision)) {
            guard let id = work?.id else { return }
            do {
                let value = try await window.store.detail(for: id)
                guard !Task.isCancelled else { return }
                detail = value
                detailError = nil
            } catch {
                guard !Task.isCancelled else { return }
                detailError = error.localizedDescription
            }
        }
        .sheet(isPresented: $showBind) {
            WorkBindSheet(window: window, selection: selection)
        }
    }

    private struct DetailRead: Hashable {
        let work: WorkId?
        let memoryRevision: Int
    }

    @ViewBuilder private func workFacets(_ work: Work) -> some View {
        if let reference = work.shortName ?? work.repository?.remoteUrl, reference != work.title {
            MetaLine([.init(reference)])
        }
        if let detailError {
            InlineCallout("Work details unavailable", machine: detailError)
        }
        if let detail, !detail.brief.isEmpty {
            WorkFacet("Brief") { Text(detail.brief).textSelection(.enabled) }
        }
        let reports = window.store.projection.states[work.id] ?? []
        let children = window.store.projection.children(of: work.id)
        let hasExecution = reports.contains {
            $0.value.primaryRun != nil || !$0.value.workspaces.isEmpty || !$0.value.sessions.isEmpty
        }
        if !work.isRepository, work.parentId != nil, hasExecution || children.isEmpty || work.owner != nil {
            ProofOfWorkStrip(revision: reports.map(ProofRevision.init)) {
                try await window.store.proof(for: work.id)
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
            WorkFacet("Conversations") {
                ForEach(allSessions, id: \.session.id) { item in
                    sessionLine(item.session, evidence: item.evidence)
                }
            }
        }
        WorkRoutingMatrixView(window: window, work: work.id)
        if !children.isEmpty {
            WorkChildrenView(window: window, work: work.id, children: children)
        }
        if let detail { WorkPlanningFacets(window: window, detail: detail) }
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

    private func runFacet(_ report: WorkTreeProjection.Report<WorkExecution>) -> some View {
        WorkFacet("Workflow") {
            Text(workEvidence(report)).metadataStyle(palette)
            Text(report.value.sentence)
            Button("View Workflow") {
                window.navigate(to: .init(place: selection, target: .workflow(machineId: report.machine)))
            }
            .buttonStyle(LoopflowButtonStyle(.quiet))
            ForEach(report.value.checkpoints, id: \.stopId) { checkpoint in
                let stop = WaitingStop(machine: report.machine, work: report.value.workId, checkpoint: checkpoint)
                if let path = checkpoint.pagePath, checkpoint.answer == nil {
                    Button("Open full page") {
                        let active = report.value.workspaces.filter { $0.endedAt == nil }
                        window.navigate(to: .init(place: selection, target: .page(machineId: report.machine,
                            workspace: active.count == 1 ? active.first?.id : nil, path: path)))
                    }.buttonStyle(LoopflowButtonStyle(.quiet))
                }
                if let answer = checkpoint.answer {
                    Text("Answered \(answer.answeredValue) · by \(answer.answeredBy.answerer) · \(answer.answeredFrom)")
                        .foregroundStyle(palette.textSecondary)
                } else if window.store.projection.answeringCheckpoint(for: stop.work, selected: stop.id) != nil {
                    CheckpointCard(title: "", question: checkpoint.question, detail: workEvidence(report)) {
                        window.focusCheckpoint(stop)
                    }
                } else {
                    Text(checkpoint.question).foregroundStyle(palette.textSecondary)
                }
            }
        }
    }

    private func workspaceFacet(_ report: WorkTreeProjection.Report<Workspace>) -> some View {
        let workspace = report.value
        return WorkFacet("Workspace") {
            Text(workEvidence(report)).metadataStyle(palette)
            if case .work = selection {
                Button { window.navigate(to: .init(place: .workspace(machineId: report.machine, id: workspace.id))) } label: {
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
            WorkspaceActionsView(window: window, selection: .workspace(machineId: report.machine, id: workspace.id))
        }
    }

    private func sessionLine(_ session: SessionStatus, evidence: String) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(session.title)
            Text("\(evidence) · \(session.state.rawValue)")
                .metadataStyle(palette)
        }
    }

    private var bindFacet: some View {
        WorkFacet("Bind") {
            Button("Bind to Work…") { showBind = true }
                .disabled(!window.store.canBind(selection))
                .help(window.store.canBind(selection) ? "Choose Work for this conversation" : "Binding requires a live Machine report")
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
    let window: WorkWindow
    let work: WorkId
    let children: [Work]
    @State private var showingAll = true
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        let isAttended = window.store.isAttended(work)
        WorkFacet("Children") {
            if isAttended {
                SegmentedSwitch(
                    items: [.init(false, "Reporting here"), .init(true, "All children")],
                    selection: showingAll,
                    compact: true
                ) { showingAll = $0 }
            }
            let visible = isAttended && !showingAll ? window.store.projection.reporting(to: work, attended: window.store.attendedWork) : children
            if visible.isEmpty {
                Text("No Work reports here.").foregroundStyle(palette.textSecondary)
            } else {
                LazyVStack(spacing: 0) {
                    ForEach(visible, id: \.id) { child in
                        let execution = window.store.projection.status(for: child.id)
                        Button { window.navigate(to: .init(place: .work(child.id))) } label: {
                            HStack(spacing: Spacing.sm) {
                                StatusDot(execution?.statusMark ?? .none)
                                Text(verbatim: child.displayName)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                if let state = execution?.statusWord {
                                    Text(state).metadataStyle(palette)
                                }
                                if let count = window.store.projection.rollups[child.id]?.open, count > 0 {
                                    Text("\(count)").monospacedDigit().accessibilityLabel("\(count) open")
                                }
                            }
                            .lineLimit(1)
                            .frame(minHeight: density.rowHeight)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .help(child.displayHelp)
                    }
                }
            }
        }
    }
}

struct WorkPlanningFacets: View {
    let window: WorkWindow
    let detail: WorkDetail
    @Environment(\.palette) private var palette

    var body: some View {
        if !detail.memory.isEmpty {
            WorkFacet("Memory") {
                ForEach(detail.memory, id: \.id) { note in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(source(note.workId)).metadataStyle(palette)
                        Text(note.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.comments.isEmpty {
            WorkFacet("Comments") {
                ForEach(detail.comments, id: \.id) { comment in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(author(comment.author)).metadataStyle(palette)
                        Text(comment.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.spend.machines.isEmpty {
            WorkFacet("Spend by Machine") {
                ForEach(detail.spend.machines, id: \.machineId) { spend in
                    let machine = spend.machineId == window.store.localMachineId ? "This Mac" : window.store.machineName(spend.machineId)
                    let source = MetaLine.plainText([machine, spend.syncedAt.map(MachineReport.asOf)])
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
    let window: WorkWindow
    let selection: ViewAddress.Place
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var query = ""
    @State private var target: WorkId?
    @State private var binding = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Bind to Work").font(Typography.lede)
            InputField("Filter by title, ID, or Area", text: $query, leadingIcon: "magnifyingglass")
            List(window.store.projection.catalog(matching: query.trimmingCharacters(in: .whitespacesAndNewlines)),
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
                            try await window.bind(selection, to: target)
                            dismiss()
                        } catch {
                            self.error = error.localizedDescription
                        }
                    }
                }
                .keyboardShortcut(.defaultAction)
                .disabled(target == nil || binding || !window.store.canBind(selection))
            }
        }
        .padding(Spacing.lg)
        .frame(width: 480, height: 420)
    }
}
