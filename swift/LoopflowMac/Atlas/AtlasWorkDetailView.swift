import Loopflow
import SwiftUI

struct AtlasWorkDetailView: View {
    let store: AtlasStore
    let selection: AtlasSelection
    var layout: Binding<AtlasPageLayout>? = nil
    var focused = true
    /// Keyboard focus landed in the page, so the Stage follows it here.
    var didFocus: () -> Void = {}
    @FocusState private var detailFocused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var detail: WorkDetail?
    @State private var detailError: String?
    @State private var showBind = false

    private var work: Work? {
        if case .work(let id) = selection { return store.projection.work(id) }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: Spacing.sm) {
                HStack(spacing: Spacing.xs) {
                    Button("All Work") { store.show(.allWork) }
                        .buttonStyle(.plain)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
                    if let work {
                        let ancestors = store.projection.ancestors(of: work.id).reversed().filter {
                            $0.parentId != nil || $0.isRepository
                        }
                        ForEach(ancestors, id: \.id) { ancestor in
                            Text("/").foregroundStyle(palette.textTertiary)
                            Button(ancestor.title) { store.show(.page(.work(ancestor.id))) }
                                .buttonStyle(.plain)
                                .foregroundStyle(palette.textSecondary)
                                .lineLimit(1)
                        }
                    } else if let workId = store.projection.workID(for: selection),
                              let owner = store.projection.work(workId) {
                        Text("/").foregroundStyle(palette.textTertiary)
                        Button(owner.title) { store.show(.page(.work(workId))) }
                            .buttonStyle(.plain)
                            .foregroundStyle(palette.textSecondary)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: Spacing.sm)
                HStack(spacing: Spacing.xs) {
                    if let work {
                        if store.isOpen(work.id) {
                            let parent = store.openAncestor(of: work.id)
                            Button(parent == nil ? "Close" : "Hand back") { store.close(work.id) }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                                .fixedSize()
                                .disabled(!store.canSetOpen(work.id))
                        } else {
                            Button("Open") { store.open(work.id) }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                                .fixedSize()
                                .disabled(!store.canSetOpen(work.id))
                        }
                    }
                    if let layout {
                        Menu {
                            AtlasPageLayoutPicker(layout: layout)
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
                        heading(report.value.branch, atlasEvidence(report))
                        workspaceFacet(report)
                        if report.value.workId == nil { bindFacet }
                    } else if let report = store.projection.session(selection) {
                        heading(report.value.title, atlasEvidence(report))
                        AtlasFacet("Session") { sessionLine(report.value, evidence: atlasEvidence(report)) }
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
            .atlasVisitScroll(store, canvas: .page(selection))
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
        .task(id: work?.id) {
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
            AtlasBindSheet(store: store, selection: selection)
        }
    }

    @ViewBuilder private func workFacets(_ work: Work) -> some View {
        heading(work.title, work.shortName ?? work.repository?.remoteUrl)
        if let detailError {
            Text("Page details unavailable · \(detailError)").foregroundStyle(palette.textSecondary)
        }
        if let detail, !detail.brief.isEmpty {
            AtlasFacet("Brief") { Text(detail.brief).textSelection(.enabled) }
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
            report.value.sessions.map { (session: $0, evidence: atlasEvidence(report)) }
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
            AtlasFacet("Sessions") {
                ForEach(allSessions, id: \.session.id) { item in
                    sessionLine(item.session, evidence: item.evidence)
                }
            }
        }
        AtlasRoutingMatrixView(store: store, work: work.id)
        if !children.isEmpty {
            AtlasChildrenView(store: store, work: work.id, children: children)
        }
        if let detail { AtlasPlanningFacets(store: store, detail: detail) }
    }

    private struct ProofRevision: Equatable {
        let machine: String
        let isLive: Bool
        let execution: WorkExecution

        init(_ report: AtlasTreeProjection.Report<WorkExecution>) {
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

    private func runFacet(_ report: AtlasTreeProjection.Report<WorkExecution>) -> some View {
        AtlasFacet("Run") {
            Text(atlasEvidence(report)).font(Typography.meta).foregroundStyle(palette.textSecondary)
            AtlasRunRead(store: store, report: report) { run in
                Text(report.value.sentence)
                if let run {
                    Text(atlasFlowName(run)).contentStrongFont()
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

    private func workspaceFacet(_ report: AtlasTreeProjection.Report<Workspace>) -> some View {
        let workspace = report.value
        return AtlasFacet("Workspace") {
            Text(atlasEvidence(report)).font(Typography.meta).foregroundStyle(palette.textSecondary)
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
            AtlasWorkspaceActions(store: store, selection: .workspace(machineId: report.machine, id: workspace.id))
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
        AtlasFacet("Bind") {
            Text("Attach this to a Work Page.")
            Button("Bind to Work…") { showBind = true }
                .disabled(!store.canBind(selection))
                .help(store.canBind(selection) ? "Choose a Work Page" : "Binding requires a live Machine report")
        }
    }
}

struct AtlasFacet<Content: View>: View {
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

struct AtlasChildrenView: View {
    let store: AtlasStore
    let work: WorkId
    let children: [Work]
    @State private var showingAll = false
    @Environment(\.palette) private var palette

    var body: some View {
        let isOpen = store.isOpen(work)
        AtlasFacet("Children") {
            if isOpen {
                SegmentedSwitch(
                    items: [.init(false, "Reporting here"), .init(true, "All children")],
                    selection: showingAll,
                    compact: true
                ) { showingAll = $0 }
            }
            let visible = isOpen && !showingAll ? store.projection.reporting(to: work, open: store.openWork) : children
            if visible.isEmpty {
                Text("No Work reports here.").foregroundStyle(palette.textSecondary)
            } else {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(visible, id: \.id) { child in
                        AtlasWorkRow(store: store, entry: .init(work: child, depth: 0))
                    }
                }
            }
        }
    }
}

struct AtlasPlanningFacets: View {
    let store: AtlasStore
    let detail: WorkDetail
    @Environment(\.palette) private var palette

    var body: some View {
        if !detail.memory.isEmpty {
            AtlasFacet("Memory") {
                ForEach(detail.memory, id: \.id) { note in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(source(note.workId)).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        Text(note.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.comments.isEmpty {
            AtlasFacet("Comments") {
                ForEach(detail.comments, id: \.id) { comment in
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(author(comment.author)).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        Text(comment.body).textSelection(.enabled)
                    }
                }
            }
        }
        if !detail.spend.machines.isEmpty {
            AtlasFacet("Spend by Machine") {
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
        Text("\(machine) · \(atlasCost(cost))")
            .font(Typography.meta)
    }
}

struct AtlasBindSheet: View {
    let store: AtlasStore
    let selection: AtlasSelection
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
