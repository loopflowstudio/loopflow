import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkWindowView: View {
    let window: WorkWindow
    private var deck: WorkSessionDeckStore { window.deck }
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        WindowScaffold(sidebarVisible: !window.state.sidebarCollapsed, header: WorkTopBarView(window: window)) {
            WorkSidebarHeader(window: window)
        } sidebar: {
            WorkSidebarView(window: window)
                .frame(width: density == .compact ? 244 : 268)
                .frameAnchor(.sidebar)
        } canvas: {
            canvas
        }
        .ignoresSafeArea(.container, edges: .top)
        .navigationTitle(window.store.projection.windowTitle(for: window.scope))
        .measuredWindowMetrics()
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .frame(minWidth: 840, minHeight: 480)
        .background { WorkKeyMonitor(workWindow: window).frame(width: 0, height: 0) }
        .overlay {
            if window.switcher.mode != nil {
                WorkPaletteView(window: window, query: deck.query)
            }
        }
        .overlay(alignment: .bottom) { NoticeView(center: window.notices) }
        .sheet(item: Binding(get: { window.completing }, set: { if $0 == nil { window.cancelCompleting() } })) { question in
            CompleteChildrenSheet(question: question, cancel: window.cancelCompleting) { policy in
                Task {
                    guard window.completing?.id == question.id else { return }
                    await window.answerCompleting(policy)
                }
            }
        }
        .focusedSceneValue(\.workWindow, window)
        .onChange(of: window.store.projection.retainedSessions, initial: true) { _, sessions in
            deck.pruneStatuses(keeping: sessions)
        }
        .onChange(of: window.canvas) { _, canvas in
            if canvas.selection == nil { deck.retain([]) }
        }
        .onDisappear { deck.retain([]) }
    }

    @ViewBuilder
    private var canvas: some View {
        switch window.canvas {
        case .portfolio:
            Pane(isFocused: true) {
                WorkOutlinerView(window: window)
            }
        case .work, .workspace, .session:
            let selection = window.canvas
            WorkPage(window: window, selection: selection)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .id(selection)
        }
    }
}

private struct WorkWindowKey: FocusedValueKey { typealias Value = WorkWindow }

extension FocusedValues {
    var workWindow: WorkWindow? {
        get { self[WorkWindowKey.self] }
        set { self[WorkWindowKey.self] = newValue }
    }
}

func workEvidence<Value: Sendable>(_ report: WorkTreeProjection.Report<Value>) -> String {
    MetaLine.plainText([report.label, report.cachedAt.map(MachineReport.asOf)])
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

    let window: WorkWindow
    let canvas: ViewAddress.Place
    @State private var position: ScrollPosition
    @State private var restoringOffset: Double?

    init(window: WorkWindow, canvas: ViewAddress.Place) {
        self.window = window
        self.canvas = canvas
        let offset = window.canvas == canvas ? window.restoringVisit.scrollOffsetY : 0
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
                window.noteScroll(extent.offset, on: canvas)
            }
            .onScrollPhaseChange { _, phase, context in
                if phase == .tracking || phase == .interacting {
                    restoringOffset = nil
                    let geometry = context.geometry
                    window.noteScroll(max(0, geometry.contentOffset.y + geometry.contentInsets.top), on: canvas)
                }
            }
    }
}

extension View {
    func workVisitScroll(_ window: WorkWindow, canvas: ViewAddress.Place) -> some View {
        modifier(WorkVisitScroll(window: window, canvas: canvas))
    }
}
