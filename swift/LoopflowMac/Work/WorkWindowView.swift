import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkWindowView: View {
    let store: WorkStore
    let deck: WorkSessionDeckStore
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @FocusState private var filterFocused: Bool
    @State private var sidebarFocused = false

    var body: some View {
        WindowScaffold(sidebarVisible: !store.preferences.sidebarCollapsed, header: WorkTopBarView(store: store)) {
            WorkSidebarHeader(store: store)
        } sidebar: {
            WorkSidebarView(store: store, keyboardFocusChanged: { sidebarFocused = $0 })
                .frame(width: density == .compact ? 244 : 268)
                .frameAnchor(.sidebar)
        } canvas: {
            canvas
        }
        .ignoresSafeArea(.container, edges: .top)
        .measuredWindowMetrics()
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .frame(minWidth: 840, minHeight: 480)
        .background { WorkKeyMonitor(store: store, sidebarFocused: sidebarFocused).frame(width: 0, height: 0) }
        .overlay {
            if store.switcher.mode != nil {
                Rectangle().fill(.black.opacity(0.12))
                    .onTapGesture { store.switcher.cancel() }
                MRUSwitcherHUD(store: store)
            }
        }
        .overlay(alignment: .bottom) { NoticeView(center: store.notices) }
        .focusedSceneValue(\.workStore, store)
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
        switch store.canvas {
        case .allWork:
            Pane(isFocused: true) {
                WorkOutlinerView(store: store, filterFocused: $filterFocused)
            }
        case .work, .workspace, .session:
            let selection = store.canvas
            WorkPage(store: store, selection: selection, deck: deck)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .id(selection)
        }
    }
}

private struct WorkStoreKey: FocusedValueKey { typealias Value = WorkStore }

extension FocusedValues {
    var workStore: WorkStore? {
        get { self[WorkStoreKey.self] }
        set { self[WorkStoreKey.self] = newValue }
    }
}

func workMachineName(_ machine: MachineRef) -> String {
    machine.label ?? machine.id ?? "Unknown Machine"
}

func workEvidence<Value: Sendable>(_ report: WorkTreeProjection.Report<Value>) -> String {
    [report.label, report.cachedAt.map(MachineReport.asOf)].compactMap { $0 }.joined(separator: " · ")
}

func workFlowName(_ run: Run) -> String {
    switch run.flow {
    case .named(let name): name
    case .ephemeral: "One-off Flow"
    }
}

/// Read full steps only for mounted, live Run summaries. The store keeps
/// the reading across remounts while that Machine still reports the position.
struct WorkRunRead<Content: View>: View {
    let store: WorkStore
    let report: WorkTreeProjection.Report<WorkExecution>
    @ViewBuilder let content: (Run?) -> Content
    var body: some View {
        if report.cachedAt == nil, let status = report.value.primaryRun {
            let position = WorkTreeProjection.RunPosition(machine: report.machine, status: status)
            content(store.runReading(at: position)?.value)
                .task(id: position) { await store.readRun(at: position) }
        } else {
            content(nil)
        }
    }
}

private struct WorkVisitScroll: ViewModifier {
    private struct Extent: Equatable {
        let offset: Double
        let maximum: Double
    }

    let store: WorkStore
    let canvas: ViewAddress.Place
    @State private var position: ScrollPosition
    @State private var restoringOffset: Double?

    init(store: WorkStore, canvas: ViewAddress.Place) {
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
    func workVisitScroll(_ store: WorkStore, canvas: ViewAddress.Place) -> some View {
        modifier(WorkVisitScroll(store: store, canvas: canvas))
    }
}
