import Loopflow
import SwiftUI

struct AtlasRoutingMatrixView: View {
    let store: AtlasStore
    @State private var scope: WorkId
    @State private var selectScope = false
    @State private var expanded = false

    init(store: AtlasStore, work: WorkId) {
        self.store = store
        _scope = State(initialValue: work)
    }

    var body: some View {
        DisclosureGroup("Settings & Routing", isExpanded: $expanded) {
            if expanded {
                Button("Scope · \(store.projection.work(scope)?.title ?? scope.rawValue)") { selectScope = true }
                    .buttonStyle(LoopflowButtonStyle())
                AtlasRoutingScopeView(store: store, scope: scope)
                    .id(scope)
            }
        }
        .sheet(isPresented: $selectScope) {
            AtlasRoutingScopeSheet(store: store, scope: $scope)
        }
    }
}

private struct AtlasRoutingScopeView: View {
    let store: AtlasStore
    let scope: WorkId
    @State private var routes: [ConfigExplain] = []
    @State private var usage: UsageReport?
    @State private var routingError: String?
    @State private var usageError: String?
    @State private var editing: String?

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            AtlasRoutingTable(store: store, routes: routes, usage: usage) { editing = $0 }
            if let routingError { Text("Routing unavailable · \(routingError)") }
            if let usageError { Text("Spend unavailable · \(usageError)") }
        }
        .task {
            do { routes = try await store.routing(for: scope) }
            catch { if !Task.isCancelled { routingError = error.localizedDescription } }
        }
        .task {
            do { usage = try await store.usage(for: scope) }
            catch { if !Task.isCancelled { usageError = error.localizedDescription } }
        }
        .sheet(isPresented: Binding(get: { editing != nil }, set: { if !$0 { editing = nil } })) {
            if let route = routes.first(where: { $0.key == editing }) {
                AtlasRoutingEditSheet(store: store, scope: scope, route: route) { updated in
                    if let index = routes.firstIndex(where: { $0.key == updated.key }) {
                        routes[index] = updated
                    }
                }
            }
        }
    }
}

struct AtlasRoutingTable: View {
    let store: AtlasStore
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
                        let skill = atlasSkillName(key)
                        let route = byKey[key]
                        let stats = bySkill[skill]
                        let tokens = stats.flatMap { stats -> UInt64? in
                            guard let input = stats.usage.inputTokens, let output = stats.usage.outputTokens else { return nil }
                            return input + output
                        }
                        let spend = atlasCost(stats?.usage.costUsd)
                        let share = stats?.costShare.map { $0.formatted(.percent.precision(.fractionLength(0...1))) } ?? "—"
                        GridRow {
                            Text(skill).font(Typography.textStrong)
                            Text(atlasAgent(route?.value)).font(Typography.mono)
                            Text(route?.layers.first(where: { if case .set = $0.value { true } else { false } })
                                .map { "Set by \(store.routingSource($0.source))" } ?? "—")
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
            Text("Total spend · \(atlasCost(usage?.totalCostUsd))")
            if let usage {
                Text("Average per Work · \(atlasCost(usage.averageWorkCostUsd)) · \(usage.pricedWorkCount) of \(usage.workCount) priced")
                if !usage.topWorks.isEmpty {
                    Text("Top 10 Work items by spend").font(Typography.textStrong)
                    ForEach(usage.topWorks, id: \.workId) { task in
                        HStack(spacing: Spacing.sm) {
                            if let work = store.projection.work(task.workId) {
                                Button(work.title) { store.show(.page(.work(work.id))) }.buttonStyle(.borderless)
                            } else {
                                Text(task.workId.rawValue)
                            }
                            Text(atlasCost(task.usage.costUsd))
                        }
                    }
                }
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }
}

struct AtlasRoutingLayers: View {
    let store: AtlasStore
    let route: ConfigExplain
    @Environment(\.palette) private var palette

    var body: some View {
        Grid(alignment: .leading, horizontalSpacing: Spacing.lg, verticalSpacing: Spacing.xs) {
            ForEach(route.layers.indices, id: \.self) { index in
                let layer = route.layers[index]
                GridRow {
                    Text(store.routingSource(layer.source))
                    switch layer.value {
                    case .inherited: Text("Inherited")
                    case .cleared: Text("Cleared · inherits")
                    case .set(let token): Text(atlasAgent(token))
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

private struct AtlasRoutingEditSheet: View {
    let store: AtlasStore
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
        let title = store.projection.work(scope)?.title ?? scope.rawValue
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Route \(atlasSkillName(route.key))").serif(.title)
            Text("Change the personal setting at \(title). It applies to future launches.")
                .foregroundStyle(palette.textSecondary)
            AtlasRoutingLayers(store: store, route: route)
            TextField("Agent (for example codex:sol)", text: $draft)
                .textFieldStyle(.roundedBorder)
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
                updated(try await store.setAgent(agent, for: route.key, in: scope))
                dismiss()
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

private struct AtlasRoutingScopeSheet: View {
    let store: AtlasStore
    @Binding var scope: WorkId
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Routing scope").serif(.title)
            SearchBox { TextField("Filter by title, ID, or Area", text: $query).textFieldStyle(.plain) }
            List(store.projection.entries(.all, search: query.trimmingCharacters(in: .whitespacesAndNewlines))) { entry in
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

private extension AtlasStore {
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

private func atlasSkillName(_ key: String) -> String {
    String(key.dropFirst("agents.".count))
}

private func atlasAgent(_ value: JSONValue?) -> String {
    switch value {
    case .string(let text): return text
    case .array(let agents): return agents.map(atlasAgent).joined(separator: " → ")
    default: return "—"
    }
}

func atlasCost(_ cost: Double?) -> String {
    cost.map { $0.formatted(.currency(code: "USD")) } ?? "—"
}
