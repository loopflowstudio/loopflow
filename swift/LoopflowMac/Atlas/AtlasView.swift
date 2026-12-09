import Loopflow
import SwiftUI

struct AtlasView: View {
    let store: AtlasStore
    let deck: AtlasTerminalDeckStore
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @FocusState private var filterFocused: Bool

    var body: some View {
        VStack(spacing: 0) {
            AtlasTopBarView(store: store)
            HStack(spacing: 0) {
                if !store.preferences.sidebarCollapsed {
                    AtlasSidebarView(store: store)
                        .frame(width: density == .compact ? 244 : 268)
                    DeskSeamTicks(vertical: true).frame(width: PaneGeometry.spacing)
                }
                canvas
                    .padding(.leading, store.preferences.sidebarCollapsed ? PaneGeometry.spacing : 0)
                    .padding([.trailing, .bottom], PaneGeometry.spacing)
            }
            .background(palette.desk)
        }
        .background(palette.desk)
        .ignoresSafeArea(.container, edges: .top)
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .frame(minWidth: 840, minHeight: 480)
        .background { AtlasKeyMonitor(store: store).frame(width: 0, height: 0) }
        .overlay {
            if store.switcher.mode != nil {
                Rectangle().fill(.black.opacity(0.12))
                    .onTapGesture { store.switcher.cancel() }
                MRUSwitcherHUD(store: store)
            }
        }
        .overlay(alignment: .bottom) { NoticeView(center: store.notices) }
        .focusedSceneValue(\.atlasStore, store)
        .task(id: deck.programStatuses) { await store.observeProgramStatuses(deck.programStatuses) }
        .onChange(of: store.searchRequest) { _, _ in filterFocused = true }
        .onChange(of: store.projection.retainedSessions, initial: true) { _, sessions in
            deck.pruneStatuses(keeping: sessions)
        }
        .onChange(of: store.canvas) { _, canvas in
            if canvas.selection == nil { deck.retain([]) }
        }
        .onDisappear { deck.retain([]) }
    }

    @ViewBuilder
    private var canvas: some View {
        let content = VStack(alignment: .leading, spacing: 0) {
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
        // A Page's panes each carry their own stage; the lists are one lit sheet.
        if case .page = store.canvas {
            content
        } else {
            content.paneStage(focused: true)
        }
    }
}

private struct AtlasStoreKey: FocusedValueKey { typealias Value = AtlasStore }

extension FocusedValues {
    var atlasStore: AtlasStore? {
        get { self[AtlasStoreKey.self] }
        set { self[AtlasStoreKey.self] = newValue }
    }
}

struct AtlasFreshnessStrip: View {
    let store: AtlasStore
    @Environment(\.palette) private var palette

    var body: some View {
        let reports = store.machines.filter { !$0.value.stateReach.isLive }
        let disks = store.projection.diskNotices
        if !disks.isEmpty {
            VStack(spacing: 0) {
                ForEach(disks.indices, id: \.self) { index in
                    AtlasNoticeRow(sentence: disks[index].value.sentence, evidence: atlasEvidence(disks[index]),
                                   warning: disks[index].value.condition == .warning)
                }
            }
            .padding(.horizontal, Spacing.xxl)
        }
        if !reports.isEmpty || store.workListError != nil || store.fleetError != nil {
            ScrollView(.horizontal) {
                HStack(spacing: Spacing.lg) {
                    ForEach(reports.keys.sorted(), id: \.self) { id in
                        if let machine = reports[id] {
                            let state = machine.stateReach.freshness(observedAt: machine.state?.observedAt)
                            Text("\(store.machineName(id)) · \(state)")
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

func atlasEvidence<Value: Sendable>(_ report: AtlasTreeProjection.Report<Value>) -> String {
    [report.label, report.cachedAt.map(MachineReport.asOf)].compactMap { $0 }.joined(separator: " · ")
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
    let report: AtlasTreeProjection.Report<WorkExecution>
    @ViewBuilder let content: (Run?) -> Content
    @State private var run: Run?

    var body: some View {
        if report.cachedAt == nil, let position = report.value.primaryRun {
            content(run?.status == position ? run : nil)
                .task(id: position) {
                    let value = try? await store.run(position.id, on: report.machine)
                    guard !Task.isCancelled else { return }
                    run = value
                }
        } else {
            content(nil)
        }
    }
}

private struct AtlasVisitScroll: ViewModifier {
    private struct Extent: Equatable {
        let offset: Double
        let maximum: Double
    }

    let store: AtlasStore
    let canvas: AtlasCanvas
    @State private var position: ScrollPosition
    @State private var restoringOffset: Double?

    init(store: AtlasStore, canvas: AtlasCanvas) {
        self.store = store
        self.canvas = canvas
        let offset = store.canvas == canvas ? store.restoringVisit.scrollOffsetY : 0
        _position = State(initialValue: ScrollPosition(y: offset))
        _restoringOffset = State(initialValue: offset > 0 ? offset : nil)
    }

    func body(content: Content) -> some View {
        content
            .scrollPosition($position)
            .onScrollGeometryChange(for: Extent.self) { geometry in
                Extent(offset: max(0, geometry.contentOffset.y + geometry.contentInsets.top),
                       maximum: geometry.contentSize.height + geometry.contentInsets.top
                           + geometry.contentInsets.bottom - geometry.containerSize.height)
            } action: { _, extent in
                // Detail content can arrive after the Page's first layout.
                if let offset = restoringOffset, abs(extent.offset - offset) > 0.5 {
                    if extent.maximum >= offset { position.scrollTo(y: offset) }
                    return
                }
                restoringOffset = nil
                store.noteScroll(extent.offset, on: canvas)
            }
            .onScrollPhaseChange { _, phase, context in
                if phase == .tracking || phase == .interacting {
                    restoringOffset = nil
                    let geometry = context.geometry
                    store.noteScroll(max(0, geometry.contentOffset.y + geometry.contentInsets.top), on: canvas)
                }
            }
    }
}

extension View {
    func atlasVisitScroll(_ store: AtlasStore, canvas: AtlasCanvas) -> some View {
        modifier(AtlasVisitScroll(store: store, canvas: canvas))
    }
}
