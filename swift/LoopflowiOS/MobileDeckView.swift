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
    @State private var task: MobileTask?
    @State private var deck = MobilePanelDeck()
    @State private var sheet = MobileSheetStack()
    @State private var terminal = MobileTerminal()
    @AppStorage("repository") private var savedRepository = ""
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.hardwareKeyboardConnected) private var keyboardConnected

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
            let width = viewport.size.width
            ZStack {
                TaskListView(client: client, feed: feed, onForget: onForget, onChangeAddress: onChangeAddress,
                             open: open, repository: repository)
                    .mobilePanel(.list, in: deck, width: width, covered: sheet.top != nil)
                if let task {
                    TaskWorkspaceView(client: client, feed: feed, task: task, deck: deck, width: width,
                                      sheet: sheet, terminal: terminal, showPanel: rest)
                        .id(task.id)
                }
            }
            .frame(width: width, height: viewport.size.height)
            .clipped()
            .contentShape(Rectangle())
            .gesture(MobileDeckPan(
                admits: { view, start, travel in
                    task != nil && terminal.link == nil && sheet.top == nil
                        && MobilePanelDeck.admitsSwipe(from: deck.resting, startX: start, width: width,
                                                      x: travel.x, y: travel.y)
                        && (deck.resting != .chat || !ChatTranscriptSelection.isActive(in: view.window))
                },
                moved: { delta in deck.drag(deltaX: delta, width: width) },
                ended: { prediction in
                    withAnimation(snapAnimation) {
                        if let prediction { deck.endDrag(predictedRemainingX: prediction, width: width) }
                        else { deck.rest(on: deck.resting) }
                    }
                }
            ))
        }
        .background(theme.palette.background)
        .overlay { NoticeView(center: feed.notices) }
        .background {
            if keyboardConnected && task != nil && sheet.top == nil {
                Group {
                    Button("Previous panel") { step(-1) }.keyboardShortcut("[")
                    Button("Next panel") { step(1) }.keyboardShortcut("]")
                }
                .opacity(0)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
        }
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

    private var snapAnimation: Animation? { reduceMotion ? nil : .snappy }

    private func open(_ task: MobileTask) {
        terminal.close()
        sheet.dismissAll()
        self.task = task
        withAnimation(snapAnimation) { deck.selectTask(hasConversation: task.primarySession != nil) }
    }

    private func rest(_ panel: MobilePanelDeck.Panel) {
        if panel != deck.resting { terminal.close() }
        withAnimation(snapAnimation) { deck.rest(on: panel) }
    }

    private func step(_ direction: Int) {
        if let panel = MobilePanelDeck.Panel(rawValue: deck.resting.rawValue + direction) { rest(panel) }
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
