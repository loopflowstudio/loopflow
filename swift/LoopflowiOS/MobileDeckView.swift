import Loopflow
import LoopflowMobile
import SwiftUI
import UIKit

/// One viewport onto the list, Chat and checkout. Moving the track never
/// changes a panel's identity or layout.
struct MobileDeckView: View {
    let client: RemoteMobileClient
    let machineTheme: MachineTheme
    let onForget: () -> Void
    let onChangeAddress: () -> Void
    @State private var feed: TaskFeed
    @State private var navigation = Navigation()
    @State private var panelAsOf: String?
    @State private var connectionRetry = 0
    @State private var sheet = MobileSheetStack()
    @State private var terminal = MobileTerminal()
    @AppStorage("repository") private var savedRepository = ""
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.hardwareKeyboardConnected) private var keyboardConnected

    /// Keep the destination and the track that leads there in the same state.
    @Observable fileprivate final class Navigation {
        var task: MobileTask?
        var deck = MobilePanelDeck()
        var showingOverview = false
    }

    private var task: MobileTask? { navigation.task }
    private var deck: MobilePanelDeck { navigation.deck }
    private var showingOverview: Bool { navigation.showingOverview }

    init(client: RemoteMobileClient, machineTheme: MachineTheme, onForget: @escaping () -> Void, onChangeAddress: @escaping () -> Void) {
        self.client = client
        self.machineTheme = machineTheme
        self.onForget = onForget
        self.onChangeAddress = onChangeAddress
        _feed = State(initialValue: TaskFeed(client: client, notices: NoticeCenter()))
    }

    private var repository: Binding<String> {
        Binding(get: {
            !feed.loaded || feed.repositories.contains { $0.repository == savedRepository } ? savedRepository : ""
        }, set: {
            savedRepository = $0
            feed.wave = nil
        })
    }

    var body: some View {
        GeometryReader { viewport in
            ZStack {
                track(size: viewport.size)
                    .allowsHitTesting(!showingOverview)
                    .accessibilityHidden(showingOverview)
                if showingOverview {
                    SessionOverviewGridView(cards: overviewCards, active: task?.id, filterTitle: feed.filter.title,
                                            emptyTitle: feed.emptyTitle, chats: feed.sessionChats,
                                            link: feed.pendingChanges.link, open: open, close: closeOverview)
                }
            }
        }
        .background(theme.palette.background)
        .onPreferenceChange(MobilePanelAsOf.self) { asOf in
            if panelAsOf != asOf { panelAsOf = asOf }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if let connectionLine { connectionStatus(connectionLine) }
        }
        .overlay { NoticeView(center: feed.notices) }
        .background { shortcuts }
        .onChange(of: sheet.top != nil) { _, presented in
            if presented { terminal.close() }
        }
        .onChange(of: scenePhase, initial: true) { _, phase in
            if phase == .active { feed.sessionChats.setForeground(true) }
            if phase == .background {
                terminal.close()
                feed.sessionChats.setForeground(false)
            }
        }
        .task(id: scenePhase == .active) {
            if scenePhase == .active { await machineTheme.refresh(client) }
        }
        .task(id: [feed.filter.rawValue, feed.wave ?? "", String(scenePhase == .active)]) {
            if scenePhase == .active { await feed.start() } else { feed.stop() }
        }
        .onDisappear {
            terminal.close()
            feed.stop()
            feed.sessionChats.show(deck: nil, sheet: nil)
        }
    }

    private func track(size: CGSize) -> some View {
        let width = size.width
        let pan = MobileDeckPan(admits: { view, start, travel in
            task != nil && terminal.link == nil && sheet.top == nil
                && MobilePanelDeck.admitsSwipe(from: deck.resting, startX: start, width: width, x: travel.x, y: travel.y)
                && (deck.resting != .chat || !ChatTranscriptSelection.isActive(in: view.window))
        }, moved: { delta in
            navigation.deck.drag(deltaX: delta, width: width)
        }, ended: { prediction in
            withAnimation(snapAnimation) {
                if let prediction { navigation.deck.endDrag(predictedRemainingX: prediction, width: width) }
                else { navigation.deck.rest(on: deck.resting) }
            }
        })
        let pinch = MobileOverviewPinch(admits: { view in
            deck.resting == .chat && !deck.isDragging && !showingOverview
                && terminal.link == nil && sheet.top == nil && !ChatTranscriptSelection.isActive(in: view.window)
        }, open: openOverview)
        return ZStack {
            TaskListView(client: client, feed: feed, onForget: onForget, onChangeAddress: onChangeAddress,
                         open: open, repository: repository)
                .mobilePanel(.list, in: deck, width: width, covered: sheet.top != nil)
            if let task {
                TaskWorkspaceView(client: client, feed: feed, task: task, deck: deck, width: width,
                                  sheet: sheet, terminal: terminal, showPanel: rest, openOverview: openOverview,
                                  coveredByOverview: showingOverview, connectionRetry: connectionRetry)
                    .id(task.id)
            }
        }
        .frame(width: width, height: size.height)
        .clipped()
        .contentShape(Rectangle())
        .gesture(pan)
        .gesture(pinch)
    }

    @ViewBuilder private var shortcuts: some View {
        if keyboardConnected && task != nil && sheet.top == nil {
            Group {
                Button("Session Overview") {
                    if showingOverview { closeOverview() } else { openOverview() }
                }.keyboardShortcut("o")
                if !showingOverview {
                    Button("Previous panel") { step(-1) }.keyboardShortcut("[")
                    Button("Next panel") { step(1) }.keyboardShortcut("]")
                }
            }
            .opacity(0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }

    private var snapAnimation: Animation? { reduceMotion ? nil : .snappy }

    private var overviewCards: [SessionOverviewCard] {
        SessionOverviewProjection.cards(repositories: feed.shownRepositories, repository: repository.wrappedValue,
                                        pairedMachine: client.savedMachine.machineID, labels: feed.machineLabels ?? [:])
    }

    private var connectionLine: MobileConnectionLine? {
        let asOf = showingOverview || deck.resting == .list ? MobileConnectionLine.asOf(feed.receivedAt) : panelAsOf
        return MobileConnectionLine(link: feed.pendingChanges.link, asOf: asOf)
    }

    private func connectionStatus(_ line: MobileConnectionLine) -> some View {
        HStack(spacing: Spacing.sm) {
            Text(verbatim: line.text)
                .font(Typography.meta)
                .foregroundStyle(theme.palette.textSecondary)
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilityIdentifier("mobile-connection-status")
            if line.offersRetry {
                Button("Retry") {
                    connectionRetry += 1
                    feed.sessionChats.retryUnavailable()
                    Task { await feed.refresh() }
                }
                .buttonStyle(LoopflowButtonStyle())
            }
        }
        .padding(.horizontal, Spacing.lg)
        .padding(.vertical, Spacing.xs)
        .background(theme.palette.surfaceMuted)
    }

    private func openOverview() {
        guard task != nil, sheet.top == nil else { return }
        terminal.close()
        navigation.deck.rest(on: deck.resting)
        navigation.showingOverview = true
    }

    private func closeOverview() { navigation.showingOverview = false }

    private func open(_ task: MobileTask) {
        closeOverview()
        terminal.close()
        sheet.dismissAll()
        navigation.task = task
        withAnimation(snapAnimation) { navigation.deck.selectTask(hasConversation: task.primarySession != nil) }
    }

    private func rest(_ panel: MobilePanelDeck.Panel) {
        if panel != deck.resting { terminal.close() }
        withAnimation(snapAnimation) { navigation.deck.rest(on: panel) }
    }

    private func step(_ direction: Int) {
        if let panel = MobilePanelDeck.Panel(rawValue: deck.resting.rawValue + direction) { rest(panel) }
    }
}

/// A panel reports the date of the reading it actually shows, not the link's
/// last activity. Only the resting panel contributes evidence.
enum MobilePanelAsOf: PreferenceKey {
    static let defaultValue: String? = nil

    static func reduce(value: inout String?, nextValue: () -> String?) {
        if let next = nextValue() { value = next }
    }
}

/// Use the native recognizer's window to yield to UIKit text selection.
private struct MobileOverviewPinch: UIGestureRecognizerRepresentable {
    let admits: (UIView) -> Bool
    let open: () -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPinchGestureRecognizer {
        let pinch = UIPinchGestureRecognizer()
        pinch.delegate = context.coordinator
        pinch.cancelsTouchesInView = false
        return pinch
    }

    func updateUIGestureRecognizer(_ pinch: UIPinchGestureRecognizer, context: Context) {
        context.coordinator.admits = admits
    }

    func handleUIGestureRecognizerAction(_ pinch: UIPinchGestureRecognizer, context: Context) {
        guard pinch.state == .changed, pinch.scale < 0.85, let view = pinch.view, admits(view) else { return }
        open()
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var admits: ((UIView) -> Bool)?

        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            gesture.view.map { admits?($0) == true } ?? false
        }

        func gestureRecognizer(_ gesture: UIGestureRecognizer,
                               shouldRecognizeSimultaneouslyWith other: UIGestureRecognizer) -> Bool {
            other is UIPanGestureRecognizer
        }
    }
}

extension View {
    func mobilePanel(_ panel: MobilePanelDeck.Panel, in deck: MobilePanelDeck, width: CGFloat, covered: Bool) -> some View {
        frame(width: width)
            .allowsHitTesting(!covered && deck.allowsHitTesting(panel))
            .accessibilityHidden(covered || deck.resting != panel)
            .offset(x: (CGFloat(panel.rawValue) - deck.position) * width)
    }
}

/// Admit only a horizontal pan before it can compete with a scroll or tap.
/// Translation is measured in the stationary viewport, not the moving track.
private struct MobileDeckPan: UIGestureRecognizerRepresentable {
    var admits: (UIView, CGFloat, CGPoint) -> Bool
    var moved: (CGFloat) -> Void
    var ended: (CGFloat?) -> Void

    func makeCoordinator(converter: CoordinateSpaceConverter) -> Coordinator { Coordinator() }

    func makeUIGestureRecognizer(context: Context) -> UIPanGestureRecognizer {
        let pan = UIPanGestureRecognizer()
        pan.maximumNumberOfTouches = 1
        pan.delegate = context.coordinator
        return pan
    }

    func updateUIGestureRecognizer(_ pan: UIPanGestureRecognizer, context: Context) {
        let converter = context.converter
        context.coordinator.admits = { view, travel in
            admits(view, converter.localLocation.x - travel.x, travel)
        }
    }

    func handleUIGestureRecognizerAction(_ pan: UIPanGestureRecognizer, context: Context) {
        let translation = pan.translation(in: pan.view).x
        switch pan.state {
        case .began, .changed, .ended:
            moved(translation - context.coordinator.lastTranslation)
            context.coordinator.lastTranslation = translation
            if pan.state == .ended {
                context.coordinator.lastTranslation = 0
                ended(pan.velocity(in: pan.view).x * 0.16)
            }
        case .cancelled, .failed:
            context.coordinator.lastTranslation = 0
            ended(nil)
        default: break
        }
    }

    final class Coordinator: NSObject, UIGestureRecognizerDelegate {
        var admits: ((UIView, CGPoint) -> Bool)?
        var lastTranslation: CGFloat = 0

        // Inside the deck, a horizontal swipe wins before an embedded scroll
        // view or list pan does. A vertical swipe fails admission and scrolls normally.
        func gestureRecognizer(_ gesture: UIGestureRecognizer,
                               shouldBeRequiredToFailBy other: UIGestureRecognizer) -> Bool {
            guard other is UIPanGestureRecognizer, let viewport = gesture.view, let child = other.view else { return false }
            return child === viewport || child.isDescendant(of: viewport)
        }

        func gestureRecognizerShouldBegin(_ gesture: UIGestureRecognizer) -> Bool {
            guard let pan = gesture as? UIPanGestureRecognizer, let view = pan.view else { return false }
            let travel = pan.translation(in: view)
            return admits?(view, travel) == true
        }
    }
}
