import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkRoutingMatrixView: View {
    let window: WorkWindow
    @State private var scope: WorkId
    @State private var selectScope = false
    @State private var expanded = false

    init(window: WorkWindow, work: WorkId) {
        self.window = window
        _scope = State(initialValue: work)
    }

    var body: some View {
        DisclosureGroup("Settings & Routing", isExpanded: $expanded) {
            if expanded {
                Button("Scope · \(window.store.projection.work(scope)?.title ?? scope.rawValue)") { selectScope = true }
                    .buttonStyle(LoopflowButtonStyle())
                WorkRoutingScopeView(window: window, scope: scope)
                    .id(scope)
            }
        }
        .sheet(isPresented: $selectScope) {
            WorkRoutingScopeSheet(window: window, scope: $scope)
        }
    }
}

private struct WorkRoutingScopeView: View {
    let window: WorkWindow
    let scope: WorkId
    @State private var routes: [String: SkillRoute] = [:]
    @State private var usage: UsageReport?
    @State private var routingError: FailureText?
    @State private var usageError: FailureText?
    @State private var routingAttempt = 0
    @State private var usageAttempt = 0
    @State private var editing: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            WorkRoutingTable(window: window, routes: routes, usage: usage) { editing = $0 }
            if let routingError {
                InlineCallout("Routing unavailable", failure: routingError) {
                    Button("Retry") { routingAttempt += 1 }
                }
            }
            if let usageError {
                InlineCallout("Spend unavailable", failure: usageError) {
                    Button("Retry") { usageAttempt += 1 }
                }
            }
        }
        .task(id: routingAttempt) {
            routingError = nil
            do { routes = try await window.store.transport.routing(for: scope) }
            catch {
                guard !Task.isCancelled else { return }
                routes = [:]
                routingError = FailureText(error)
            }
        }
        .task(id: usageAttempt) {
            usageError = nil
            do { usage = try await window.store.transport.usage(for: scope) }
            catch { if !Task.isCancelled { usageError = FailureText(error) } }
        }
        .sheet(isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
            if let skill = editing, let route = routes[skill] {
                WorkRoutingEditSheet(window: window, scope: scope, skill: skill, route: route) {
                    routingAttempt += 1
                }
            }
        }
    }
}

struct WorkRoutingTable: View {
    let window: WorkWindow
    let routes: [String: SkillRoute]
    let usage: UsageReport?
    let edit: (String) -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        let bySkill = Dictionary((usage?.skills ?? []).map { ($0.skill, $0) }, uniquingKeysWith: { first, _ in first })
        let skills = Set(routes.keys).union(bySkill.keys).sorted()
        if !skills.isEmpty {
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: Spacing.md, verticalSpacing: Spacing.sm) {
                    GridRow {
                        Text("Skill")
                        Text("Agent")
                        Text("Then")
                        Text("Set by")
                        Text("Turns")
                        Text("Tokens")
                        Text("Spend")
                        Text("Share")
                        Text("Fallbacks")
                        Text("")
                    }
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    ForEach(skills, id: \.self) { skill in
                        let route = routes[skill]
                        let cells = route.map { window.store.routingCells($0) }
                        let stats = bySkill[skill]
                        let tokens = stats.flatMap { stats -> UInt64? in
                            guard let input = stats.usage.inputTokens, let output = stats.usage.outputTokens else { return nil }
                            return input + output
                        }
                        let spend = workCost(stats?.usage.costUsd)
                        let share = stats?.costShare.map { $0.formatted(.percent.precision(.fractionLength(0...1))) } ?? "—"
                        GridRow {
                            Text(skill).font(Typography.textStrong)
                            Text(cells?.agent ?? "").font(Typography.mono)
                            MetaText(cells?.then)
                            MetaText(cells?.source)
                            Text(stats?.turns.formatted() ?? "—")
                            Text(tokens?.formatted() ?? "—")
                            Text(spend).accessibilityLabel("Spend: \(spend)")
                            Text(share).accessibilityLabel("Share of spend: \(share)")
                            Text(stats?.fallbacks?.formatted() ?? "—")
                                .accessibilityLabel("\(stats?.fallbacks?.formatted() ?? "—") fallbacks")
                            if route != nil {
                                Button("Edit…") { edit(skill) }
                                    .buttonStyle(LoopflowButtonStyle())
                                    .accessibilityLabel("Edit \(skill) routing")
                            } else {
                                Color.clear.frame(width: 0, height: 0)
                            }
                        }
                    }
                }
                .padding(.vertical, Spacing.xs)
            }
        }

        Group {
            Text("Total spend · \(workCost(usage?.totalCostUsd))")
            if let usage {
                Text("Average per Work · \(workCost(usage.averageWorkCostUsd)) · \(usage.pricedWorkCount) of \(usage.workCount) priced")
                if !usage.topWorks.isEmpty {
                    Text("Top 10 Work items by spend").font(Typography.textStrong)
                    ForEach(usage.topWorks, id: \.workId) { task in
                        HStack(spacing: Spacing.sm) {
                            if let work = window.store.projection.work(task.workId) {
                                Button(work.title) { window.navigate(to: .init(place: .work(work.id))) }.buttonStyle(LoopflowButtonStyle(.quiet))
                            } else {
                                Text(task.workId.rawValue)
                            }
                            Text(workCost(task.usage.costUsd))
                        }
                    }
                }
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }
}

struct WorkRoutingLayers: View {
    let window: WorkWindow
    let route: ConfigExplain
    @Environment(\.palette) private var palette

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: Spacing.lg, verticalSpacing: Spacing.xs) {
            ForEach(route.layers.indices, id: \.self) { index in
                let layer = route.layers[index]
                GridRow {
                    Text(window.store.routingSource(layer.source))
                    switch layer.value {
                    case .inherited: Text("Inherited")
                    case .cleared: Text("Cleared · inherits")
                    case .set(let token): Text(token.settingsText)
                    }
                    if case .repoFile = layer.source {
                        Text("Read-only").foregroundStyle(palette.textSecondary)
                    }
                }
            }
        }
        .font(Typography.meta)
    }
}

struct WorkRoutingEditSheet: View {
    let window: WorkWindow
    let scope: WorkId
    let skill: String
    let route: SkillRoute
    let updated: () -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var draft = ""
    @State private var saving = false
    @State private var layers: ConfigExplain?
    @State private var layerError: FailureText?
    @State private var saveError: FailureText?

    private var agent: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let title = window.store.projection.work(scope)?.title ?? scope.rawValue
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Route \(skill)").font(Typography.lede)
            switch route {
            case let .resolved(agents, source):
                let order = agents.order.joined(separator: ", then ")
                let pin = switch (agents.pinned, source) {
                case (false, _): ""
                case (true, nil): " Pinned."
                case (true, let layer?): " Pinned by \(window.store.routingSource(layer))."
                }
                Text("Runs \(order).\(pin)")
                    .fixedSize(horizontal: false, vertical: true)
                if agents.pinned {
                    let here = source == .workSetting(workId: scope)
                        || (source == .personalRoot && window.store.projection.work(scope)?.kind == .personalRoot)
                    Text(here ? "Saving replaces the pin here with a preference." : "A preference here waits behind that pin.")
                        .foregroundStyle(palette.textSecondary)
                }
            case .unselected: Text("Not selected")
            case .invalid(let error): Text(error).textSelection(.enabled)
            }
            Text("Change the personal setting at \(title). It applies to future launches.")
                .foregroundStyle(palette.textSecondary)
            if let layers {
                WorkRoutingLayers(window: window, route: layers)
            } else if let layerError {
                InlineCallout("Layers unavailable", failure: layerError)
            }
            InputField("Preferred agent (for example codex:sol)", text: $draft)
                .disabled(saving)
            if let saveError { InlineCallout("Couldn’t save preference", failure: saveError) }
            HStack {
                Button("Inherit") { save(nil) }.buttonStyle(LoopflowButtonStyle())
                    .disabled(saving)
                Spacer()
                Button("Cancel") { dismiss() }.buttonStyle(LoopflowButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(saving)
                Button(saving ? "Saving…" : "Save Preference") { save(agent) }.buttonStyle(LoopflowButtonStyle(.accent))
                    .keyboardShortcut(.defaultAction)
                    .disabled(agent.isEmpty || saving)
            }
        }
        .padding(Spacing.xl)
        .frame(minWidth: 460)
        .interactiveDismissDisabled(saving)
        .task {
            do { layers = try await window.store.transport.setting("skill.\(skill).agent", in: scope) }
            catch { if !Task.isCancelled { layerError = FailureText(error) } }
        }
    }

    private func save(_ agent: String?) {
        saveError = nil
        saving = true
        Task {
            defer { saving = false }
            do {
                try await window.store.transport.preferAgent(agent, for: skill, in: scope)
                updated()
                dismiss()
            } catch {
                saveError = FailureText(error)
            }
        }
    }
}

private struct WorkRoutingScopeSheet: View {
    let window: WorkWindow
    @Binding var scope: WorkId
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Routing scope").font(Typography.lede)
            InputField.search(WorkSearchIndex.placeholder, text: $query)
            List(window.store.projection.catalog(matching: query.trimmingCharacters(in: .whitespacesAndNewlines))) { entry in
                Button {
                    scope = entry.id
                    dismiss()
                } label: {
                    HStack {
                        Text(entry.work.title)
                        Spacer()
                        if entry.id == scope { Image(systemName: "checkmark") }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .padding(.leading, CGFloat(entry.depth) * Spacing.md)
            }
            Button("Cancel") { dismiss() }.buttonStyle(LoopflowButtonStyle())
                .keyboardShortcut(.cancelAction)
        }
        .padding(Spacing.lg)
        .frame(width: SheetSurface.formWidth, height: 420)
    }
}

private extension WorkStore {
    func routingCells(_ route: SkillRoute) -> (agent: String, then: String, source: String) {
        switch route {
        case let .resolved(agents, source):
            (agents.order[0], agents.order.dropFirst().joined(separator: ", "), source.map(routingSource) ?? "")
        case .unselected: ("Not selected", "", "")
        case .invalid(let error): ("Invalid", error, "")
        }
    }

    func routingSource(_ source: ConfigLayerSource) -> String {
        switch source {
        case .invocation: "Invocation"
        case .localWorkSetting(let id): "\(projection.work(id)?.title ?? id.rawValue) (local)"
        case .workSetting(let id):
            projection.work(id).map { $0.isRepository ? "\($0.title) personal" : $0.title } ?? id.rawValue
        case .personalRoot: "My Work"
        case .repoFile: ".lf/config.yaml"
        case .builtin: "Built-in"
        }
    }
}

func workCost(_ cost: Double?) -> String {
    cost.map { $0.formatted(.currency(code: "USD")) } ?? "—"
}
