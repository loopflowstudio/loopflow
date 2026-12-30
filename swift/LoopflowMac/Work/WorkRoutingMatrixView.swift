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
    @State private var routes: [ConfigExplain] = []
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
                InlineCallout("Routing unavailable", detail: routingError.sentence, machine: routingError.machine, tone: .failure) {
                    Button("Retry") { routingAttempt += 1 }
                }
            }
            if let usageError {
                InlineCallout("Spend unavailable", detail: usageError.sentence, machine: usageError.machine, tone: .failure) {
                    Button("Retry") { usageAttempt += 1 }
                }
            }
        }
        .task(id: routingAttempt) {
            routingError = nil
            do { routes = try await window.store.transport.routing(for: scope) }
            catch { if !Task.isCancelled { routingError = FailureText(error) } }
        }
        .task(id: usageAttempt) {
            usageError = nil
            do { usage = try await window.store.transport.usage(for: scope) }
            catch { if !Task.isCancelled { usageError = FailureText(error) } }
        }
        .sheet(isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
            if let route = routes.first(where: { $0.key == editing }) {
                WorkRoutingEditSheet(window: window, scope: scope, route: route) { updated in
                    if let index = routes.firstIndex(where: { $0.key == updated.key }) {
                        routes[index] = updated
                    }
                }
            }
        }
    }
}

struct WorkRoutingTable: View {
    let window: WorkWindow
    let routes: [ConfigExplain]
    let usage: UsageReport?
    let edit: (String) -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        let bySkill = Dictionary((usage?.skills ?? []).map { ($0.skill, $0) }, uniquingKeysWith: { first, _ in first })
        let byKey = Dictionary(routes.map { ($0.key, $0) }, uniquingKeysWith: { first, _ in first })
        let keys = Set(byKey.keys).union(bySkill.keys.map { "agents.\($0)" }).sorted()
        if !keys.isEmpty {
            ScrollView(.horizontal) {
                Grid(alignment: .leading, horizontalSpacing: Spacing.md, verticalSpacing: Spacing.sm) {
                    GridRow {
                        Text("Skill")
                        Text("Agent")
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
                    ForEach(keys, id: \.self) { key in
                        let skill = workSkillName(key)
                        let route = byKey[key]
                        let stats = bySkill[skill]
                        let tokens = stats.flatMap { stats -> UInt64? in
                            guard let input = stats.usage.inputTokens, let output = stats.usage.outputTokens else { return nil }
                            return input + output
                        }
                        let spend = workCost(stats?.usage.costUsd)
                        let share = stats?.costShare.map { $0.formatted(.percent.precision(.fractionLength(0...1))) } ?? "—"
                        GridRow {
                            Text(skill).font(Typography.textStrong)
                            Text(workAgent(route?.value)).font(Typography.mono)
                            Text(route?.winningLayer
                                .map { "Set by \(window.store.routingSource($0.source))" } ?? "—")
                            Text(stats?.turns.formatted() ?? "—")
                            Text(tokens?.formatted() ?? "—")
                            Text(spend).accessibilityLabel("Spend: \(spend)")
                            Text(share).accessibilityLabel("Share of spend: \(share)")
                            Text(stats?.fallbacks?.formatted() ?? "—")
                                .accessibilityLabel("\(stats?.fallbacks?.formatted() ?? "—") fallbacks")
                            if route != nil {
                                Button("Edit…") { edit(key) }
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
                    case .set(let token): Text(workAgent(token))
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

private struct WorkRoutingEditSheet: View {
    let window: WorkWindow
    let scope: WorkId
    let route: ConfigExplain
    let updated: (ConfigExplain) -> Void
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette
    @State private var draft = ""
    @State private var saving = false
    @State private var error: String?

    private var agent: String { draft.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        let title = window.store.projection.work(scope)?.title ?? scope.rawValue
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Route \(workSkillName(route.key))").font(Typography.lede)
            Text("Change the personal setting at \(title). It applies to future launches.")
                .foregroundStyle(palette.textSecondary)
            WorkRoutingLayers(window: window, route: route)
            InputField("Agent (for example codex:sol)", text: $draft)
                .disabled(saving)
            if let error { Text(error).foregroundStyle(palette.failure) }
            HStack {
                Button("Inherit") { save(nil) }.buttonStyle(LoopflowButtonStyle())
                    .disabled(saving)
                Spacer()
                Button("Cancel") { dismiss() }.buttonStyle(LoopflowButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(saving)
                Button(saving ? "Saving…" : "Save Agent") { save(agent) }.buttonStyle(LoopflowButtonStyle(.accent))
                    .keyboardShortcut(.defaultAction)
                    .disabled(agent.isEmpty || saving)
            }
        }
        .padding(Spacing.xl)
        .frame(minWidth: 460)
        .interactiveDismissDisabled(saving)
    }

    private func save(_ agent: String?) {
        error = nil
        saving = true
        Task {
            defer { saving = false }
            do {
                updated(try await window.store.transport.setSetting(agent, for: route.key, in: scope))
                dismiss()
            } catch {
                self.error = error.localizedDescription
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
        .frame(width: 480, height: 420)
    }
}

extension ConfigExplain {
    var winningLayer: ConfigLayer? {
        layers.first { if case .set = $0.value { true } else { false } }
    }
}

private extension WorkStore {
    func routingSource(_ source: ConfigLayerSource) -> String {
        switch source {
        case .invocation: "Invocation"
        case .workSetting(let id), .localWorkSetting(let id):
            projection.work(id).map { $0.isRepository ? "\($0.title) personal" : $0.title } ?? id.rawValue
        case .personalRoot: "My Work"
        case .repoFile: ".lf/config.yaml"
        case .builtin: "Built-in"
        }
    }
}

private func workSkillName(_ key: String) -> String {
    String(key.dropFirst("agents.".count))
}

private func workAgent(_ value: JSONValue?) -> String {
    switch value {
    case .string(let text): return text
    case .array(let agents): return agents.map(workAgent).joined(separator: " → ")
    default: return "—"
    }
}

func workCost(_ cost: Double?) -> String {
    cost.map { $0.formatted(.currency(code: "USD")) } ?? "—"
}
