import Loopflow
import LoopflowMobile
import SwiftUI
import UIKit

/// One viewport onto the list, Chat and checkout. Moving the track never
/// changes a panel's identity or layout.
struct MobileDeckView: View {
    private enum HomePage: String, CaseIterable {
        case working = "Working"
        case ready = "Ready"
    }

    let client: RemoteMobileClient
    let machineTheme: MachineTheme
    let onForget: () -> Void
    let onChangeAddress: () -> Void
    @State private var feed: TaskFeed
    @State private var ready = MobileReadyFeed()
    @State private var homePage = HomePage.working
    @State private var deck = MobilePanelDeck()
    @State private var panelAsOf: String?
    @State private var connectionRetry = 0
    @State private var sheet = MobileSheetStack()
    @State private var terminal = MobileTerminal()
    @State private var incomingLink: URL?
    @State private var selectedSession: String?
    @AppStorage("repository") private var savedRepository = ""
    @Environment(SceneActivity.self) private var activity: SceneActivity?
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

    private var followsReady: Bool {
        guard scenePhase == .active else { return false }
        if sheet.shownSession != nil { return true }
        if deck.resting == .chat && deck.task != nil && !deck.showingOverview && terminal.link == nil { return true }
        return deck.resting == .list && homePage == .ready
    }

    var body: some View {
        VStack(spacing: 0) {
            GeometryReader { viewport in
                ZStack {
                    track(size: viewport.size)
                        .allowsHitTesting(!deck.showingOverview)
                        .accessibilityHidden(deck.showingOverview)
                    if deck.showingOverview {
                        SessionOverviewGridView(cards: overviewCards, active: deck.task?.id, filterTitle: feed.filter.title,
                                                emptyTitle: feed.emptyTitle, chats: feed.sessionChats,
                                                link: feed.pendingChanges.link, open: open, close: closeOverview)
                    }
                }
            }
            if deck.task != nil && !deck.showingOverview { panelTabs }
        }
        .ignoresSafeArea(.keyboard, edges: .bottom)
        .background(theme.palette.desk)
        .onPreferenceChange(MobilePanelAsOf.self) { asOf in
            panelAsOf = asOf
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if let connectionLine { connectionStatus(connectionLine) }
        }
        .overlay { NoticeView(center: feed.notices) }
        .background { shortcuts }
        .onChange(of: activity?.workLink, initial: true) { _, url in
            if let url {
                requestDeepLink(url)
                activity?.workLink = nil
            }
        }
        .task(id: incomingLink) {
            guard let url = incomingLink else { return }
            await openDeepLink(url)
            if !Task.isCancelled { incomingLink = nil }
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
        .task(id: followsReady ? connectionRetry : nil) {
            if followsReady { await ready.follow(client) }
        }
        .onChange(of: feed.pendingChanges.link) { _, link in
            if link != .connected { ready.markCached() }
        }
        .onDisappear {
            terminal.close()
            feed.stop()
            feed.sessionChats.show(deck: nil, sheet: nil)
        }
    }

    /// Tasks · Chat · Checkout: the resting panel wears a 2 pt spine on the Desk's edge.
    private var panelTabs: some View {
        HStack(spacing: 0) {
            ForEach([(MobilePanelDeck.Panel.list, "Tasks"), (.chat, "Chat"), (.checkout, "Checkout")], id: \.1) { panel, name in
                let selected = deck.resting == panel
                Button { rest(panel) } label: {
                    Text(name)
                        .font(selected ? Typography.textStrong : Typography.text)
                        .foregroundStyle(selected ? theme.palette.text : theme.palette.textSecondary)
                        .frame(maxWidth: .infinity, minHeight: HitTarget.touch)
                        .overlay(alignment: .bottom) {
                            Rectangle().fill(selected ? theme.palette.accentInk : .clear).frame(height: 2)
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .accessibilityIdentifier("mobile-tab-\(name.lowercased())")
            }
        }
        .background(theme.palette.desk)
        .overlay(alignment: .top) { Rectangle().fill(theme.palette.stageEdge).frame(height: 1) }
    }

    private func track(size: CGSize) -> some View {
        let width = size.width
        let pan = MobileDeckPan(admits: { view, start, travel in
            deck.task != nil && terminal.link == nil && sheet.top == nil
                && MobilePanelDeck.admitsSwipe(from: deck.resting, startX: start, width: width, x: travel.x, y: travel.y)
                && (deck.resting != .chat || !ChatTranscriptSelection.isActive(in: view.window))
        }, moved: { delta in
            deck.drag(deltaX: delta, width: width)
        }, ended: { prediction in
            withAnimation(snapAnimation) {
                if let prediction { deck.endDrag(predictedRemainingX: prediction, width: width) }
                else { deck.rest(on: deck.resting) }
            }
        })
        let pinch = MobileOverviewPinch(admits: { view in
            deck.resting == .chat && !deck.isDragging && !deck.showingOverview
                && terminal.link == nil && sheet.top == nil && !ChatTranscriptSelection.isActive(in: view.window)
        }, open: openOverview)
        return ZStack {
            home
                .mobilePanel(.list, in: deck, width: width, covered: sheet.top != nil)
            if let task = deck.task {
                TaskWorkspaceView(client: client, feed: feed, ready: ready, task: task, deck: deck, width: width,
                                  sheet: sheet, terminal: terminal, showPanel: rest, openOverview: openOverview,
                                  connectionRetry: connectionRetry, selectedSession: $selectedSession,
                                  openDeepLink: requestDeepLink)
                    .id(task.id)
            }
        }
        .frame(width: width, height: size.height)
        .clipped()
        .contentShape(Rectangle())
        .gesture(pan)
        .gesture(pinch)
    }

    private var home: some View {
        ZStack {
            TaskListView(client: client, feed: feed, onForget: onForget, onChangeAddress: onChangeAddress,
                         open: open, repository: repository)
                .opacity(homePage == .working ? 1 : 0)
                .allowsHitTesting(homePage == .working)
                .accessibilityHidden(homePage != .working)
            if homePage == .ready {
                MobileReadyView(client: client, ready: ready, feed: feed, retry: { connectionRetry += 1 })
            }
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            Picker("Home", selection: $homePage) {
                ForEach(HomePage.allCases, id: \.self) { page in Text(page.rawValue).tag(page) }
            }
            .pickerStyle(.segmented)
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.sm)
            .background(theme.palette.background)
        }
    }

    @ViewBuilder private var shortcuts: some View {
        if keyboardConnected && deck.task != nil && sheet.top == nil {
            Group {
                Button("Session Overview") {
                    if deck.showingOverview { closeOverview() } else { openOverview() }
                }.keyboardShortcut("o")
                if !deck.showingOverview {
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
        SessionOverviewCard.cards(in: feed.shownRepositories(in: repository.wrappedValue),
                                  pairedMachine: client.savedMachine.machineID, labels: feed.machineLabels ?? [:])
    }

    private var connectionLine: MobileConnectionLine? {
        let asOf = if deck.showingOverview || (deck.resting == .list && homePage == .working) {
            MobileConnectionLine.asOf(feed.receivedAt)
        } else if deck.resting == .list {
            nil as String?
        } else {
            panelAsOf
        }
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
        guard deck.task != nil, sheet.top == nil else { return }
        terminal.close()
        deck.rest(on: deck.resting)
        deck.showingOverview = true
    }

    private func closeOverview() { deck.showingOverview = false }

    private func requestDeepLink(_ url: URL) {
        if url.scheme?.lowercased() == "loopflow" { incomingLink = url }
    }

    func openDeepLink(_ url: URL) async {
        do {
            let target = try await client.query.workLink(url).target
            guard !Task.isCancelled else { return }
            if let id = target.taskId {
                guard let task = try await client.task(id: id, directory: target.repositoryPath) else {
                    throw RegistryQueryError("The linked Task is unavailable on this Machine.")
                }
                if let path = target.path {
                    let file = try await client.query.taskFile(issue: task.id, path: path)
                    guard file.state != .missing else {
                        throw RegistryQueryError("The file could not be found in the Task’s checkout.")
                    }
                    guard !Task.isCancelled else { return }
                    if deck.task?.id != task.id { open(task) }
                    sheet.present(.file(path: path, line: target.line.map(Int.init)))
                } else {
                    guard !Task.isCancelled else { return }
                    open(task)
                    selectedSession = target.session
                    if selectedSession != nil { rest(.chat) }
                }
            } else if let repositoryID = target.repositoryId, target.session == nil, target.path == nil {
                terminal.close()
                sheet.dismissAll()
                repository.wrappedValue = repositoryID
                feed.wave = target.wave
                homePage = .working
                closeOverview()
                rest(.list)
            } else {
                throw RegistryQueryError("This link needs a Task checkout or Session on iPhone.")
            }
        } catch is CancellationError {
        } catch {
            if !Task.isCancelled {
                feed.notices.post(Notice(error.localizedDescription, key: "work-link"))
            }
        }
    }

    private func open(_ task: MobileTask) {
        incomingLink = nil
        selectedSession = nil
        terminal.close()
        sheet.dismissAll()
        withAnimation(snapAnimation) { deck.select(task) }
    }

    private func rest(_ panel: MobilePanelDeck.Panel) {
        if panel != deck.resting { terminal.close() }
        withAnimation(snapAnimation) { deck.rest(on: panel) }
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
