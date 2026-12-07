import Loopflow
import SwiftUI

struct AtlasView: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette
    @FocusState private var filterFocused: Bool
    @State private var deck = AtlasTerminalDeckStore()

    var body: some View {
        HStack(spacing: 0) {
            AtlasSidebarView(store: store, search: search)
                .frame(width: 224)
            Rectangle().fill(palette.border).frame(width: 1)
            VStack(alignment: .leading, spacing: 0) {
                AtlasFreshnessStrip(store: store)
                switch store.canvas {
                case .allWork:
                    AtlasOutlinerView(store: store, ready: false, filterFocused: $filterFocused)
                case .ready:
                    AtlasOutlinerView(store: store, ready: true, filterFocused: $filterFocused)
                case .page(let selection):
                    AtlasPage(store: store, selection: selection, deck: deck)
                        .id(selection)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(palette.background)
        }
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .frame(minWidth: 840, minHeight: 480)
        .overlay(alignment: .bottom) { NoticeView(center: store.notices) }
        .task { await store.observe() }
        .onChange(of: store.projection.retainedSessions) { _, sessions in deck.retain(sessions) }
    }

    private func search() {
        store.show(.allWork)
        filterFocused = true
    }
}

struct AtlasFixtureView: View {
    static var directory: URL {
        WorkCache.homeDirectory.appendingPathComponent("atlas-fixture", isDirectory: true)
    }

    @State private var store: AtlasStore?
    @State private var error: String?

    var body: some View {
        Group {
            if let store { AtlasView(store: store) }
            else if let error { EmptyState(title: "Could not open Atlas fixtures", machine: error) }
            else { ProgressView() }
        }
        .task {
            guard store == nil, error == nil else { return }
            do {
                let transport = try AtlasFixtureTransport()
                store = AtlasStore(transport: transport, directory: Self.directory)
            } catch {
                self.error = error.localizedDescription
            }
        }
    }
}

struct AtlasFreshnessStrip: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette

    var body: some View {
        let reports = store.machines.filter { !$0.value.stateReach.isLive || !$0.value.readyReach.isLive }
        if !reports.isEmpty || store.workListError != nil || store.fleetError != nil {
            ScrollView(.horizontal) {
                HStack(spacing: Spacing.lg) {
                    ForEach(reports.keys.sorted(), id: \.self) { id in
                        if let machine = reports[id] {
                            let state = machine.stateReach.freshness(observedAt: machine.state?.observedAt)
                            let ready = machine.readyReach.freshness(observedAt: machine.ready?.observedAt)
                            let status = state == ready ? state : "State \(state) · Ready \(ready)"
                            Text("\(store.machineName(id)) · \(status)")
                        }
                    }
                    if let error = store.workListError { Text("Work list unavailable · \(error)") }
                    if let error = store.fleetError { Text("Machine reports unavailable · \(error)") }
                }
            }
            .scrollIndicators(.hidden)
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .padding(.horizontal, Spacing.xxl)
            .padding(.vertical, Spacing.sm)
        }
    }
}

func atlasMachineName(_ machine: MachineRef) -> String {
    machine.label ?? machine.id ?? "Unknown Machine"
}

func atlasAsOf(_ at: Int64) -> String {
    "as of " + Date(timeIntervalSince1970: TimeInterval(at)).formatted(.dateTime.hour().minute())
}

func atlasEvidence<Value: Sendable>(_ report: AtlasTreeProjection.Report<Value>) -> String {
    [atlasMachineName(report.machine), report.cachedAt.map(atlasAsOf)].compactMap { $0 }.joined(separator: " · ")
}

func atlasFlowName(_ run: Run) -> String {
    switch run.flow {
    case .named(let name): name
    case .ephemeral: "One-off Flow"
    }
}

/// Read full steps only for mounted, live Run summaries. Cached state never
/// triggers a Run request, and a new position cancels the old request.
struct AtlasRunRead<Content: View>: View {
    let store: AtlasStore
    let report: AtlasTreeProjection.Report<WorkState>
    @ViewBuilder let content: (Run?) -> Content
    @State private var run: Run?

    var body: some View {
        if let machine = report.machine.id, report.cachedAt == nil, let position = report.value.primaryRun {
            content(run?.position == position ? run : nil)
                .task(id: position) {
                    let value = try? await store.run(position.id, on: machine)
                    guard !Task.isCancelled else { return }
                    run = value
                }
        } else {
            content(nil)
        }
    }
}
