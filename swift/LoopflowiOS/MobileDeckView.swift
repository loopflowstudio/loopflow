import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI
import UIKit

/// Shell follows the live terminal. Only reading modes survive a visit.
enum MobileCompanion: Hashable {
    case mode(CompanionMode)
    case shell

    @MainActor static func items(for work: WorkId) -> [ModeStrip<Self>.Item] {
        var items = CompanionMode.modes(for: work).map {
            ModeStrip<Self>.Item(.mode($0), $0.label(for: work), symbol: $0.symbol)
        }
        if !work.isRepository { items.append(.init(.shell, "Shell", symbol: "terminal")) }
        return items
    }

    @MainActor init(_ mode: CompanionMode, terminal: MobileTerminal) {
        self = terminal.link?.target == .shell ? .shell : .mode(mode)
    }
}

/// One viewport onto Home, Chat and Companion. Moving the track never
/// changes a panel's identity or layout.
struct MobileDeckView: View {
    let feed: TaskFeed
    private var client: RemoteMobileClient { feed.client }
    let onForget: () -> Void
    let onChangeAddress: () -> Void
    let themeNotice: MachineThemeNotice?
    let onShowTheme: () -> Void
    private var ready: MobileReadyFeed { feed.ready }
    @State private(set) var deck = MobilePanelDeck()
    @State private var panelAsOf: String?
    @State private var connectionRetry = 0
    @State private var sheet = MobileSheetStack()
    @State private var terminal = MobileTerminal()
    @State private var incomingLink: URL?
    @State private var selectedSession: String?
    @State private var awaitingScope = false
    @AppStorage("scope") private var savedScope = ""
    @Environment(SceneActivity.self) private var activity: SceneActivity?
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.theme) private var theme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.hardwareKeyboardConnected) private var keyboardConnected

    private var scope: WorkId? {
        get {
            guard !savedScope.isEmpty else { return nil }
            let id = WorkId(savedScope)
            guard !feed.loaded || feed.tree?.rows[id]?.ended == false else { return nil }
            return id
        }
        nonmutating set {
            feed.search = ""
            deck.foldAgents(outside: newValue)
            awaitingScope = false
            savedScope = newValue?.rawValue ?? ""
        }
    }

    private var path: Binding<[WorkId]> {
        let revision = deck.workNavigationRevision
        return Binding(get: { feed.tree?.scopes.scopePath(scope) ?? [] }, set: { path in
            if revision == deck.workNavigationRevision, path.last != scope { scope = path.last }
        })
    }

    private var followsReady: Bool {
        guard scenePhase == .active else { return false }
        if sheet.shownSession != nil { return true }
        if deck.resting != .list && deck.task != nil && terminal.link == nil { return true }
        return deck.resting == .list && deck.homePage == .waiting
    }

    var body: some View {
        VStack(spacing: 0) {
            GeometryReader { viewport in
                track(size: viewport.size)
            }
            // Float below the Work header, clear of the composer and bottom tabs.
            .overlay(alignment: deck.resting == .list ? .bottom : .top) {
                NoticeView(center: feed.notices)
                    .padding(.horizontal, Spacing.md)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.top, deck.resting == .list ? 0 : HitTarget.touch)
            }
            if let task = deck.task {
                if deck.resting == .companion {
                    ModeStrip(items: MobileCompanion.items(for: WorkId(task.id)),
                              selection: MobileCompanion(deck.mode, terminal: terminal)) { destination in
                        switch destination {
                        case .shell:
                            if terminal.link == nil { terminal.open(.shell, client: client, task: task) }
                        case .mode(let mode):
                            terminal.close()
                            deck.mode = mode
                        }
                    }
                    .accessibilityIdentifier("companion-modes")
                }
                DeckTabBar([(.list, "Work"), (.chat, "Chat"), (.companion, "Companion")],
                           selection: deck.resting, select: rest)
            }
        }
        .ignoresSafeArea(.keyboard, edges: .bottom)
        .background(theme.palette.stage)
        .tint(theme.palette.text)
        .onPreferenceChange(MobilePanelAsOf.self) { asOf in
            panelAsOf = asOf
        }
        .safeAreaInset(edge: .top, spacing: 0) {
            if let connectionLine { connectionStatus(connectionLine) }
        }
        .confirmationDialog(
            feed.completing.map { TaskChildPolicy.question(issue: $0.noticeName, openChildren: $0.openChildren) }
                ?? "Complete Work?",
            isPresented: Binding(get: { feed.completing != nil }, set: { if !$0 { feed.completing = nil } }),
            titleVisibility: .visible,
            presenting: feed.completing
        ) { task in
            Button("Move Children Up") { feed.complete(task, children: .rehome) { open(MobileTask(task)) } }
            Button("Abandon Children", role: .destructive) {
                feed.complete(task, children: .abandon) { open(MobileTask(task)) }
            }
            Button("Cancel", role: .cancel) {}
        } message: { _ in
            Text("Move children up to keep them open, or abandon open children (merged ones are marked done).")
        }
        .background { shortcuts }
        .onChange(of: activity?.workLink, initial: true) { _, url in
            if let url {
                requestDeepLink(url)
                activity?.workLink = nil
            }
        }
        .onChange(of: feed.reading) { _, _ in
            feed.observed()
            guard awaitingScope, let task = deck.task,
                  let enclosing = feed.tree?.scopes.nearestScope(of: WorkId(task.id)) else { return }
            scope = enclosing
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
            if phase == .active {
                feed.sessionChats.setForeground(true)
                if !followsReady { ready.checkPending() }
            }
            if phase == .background {
                terminal.close()
                feed.sessionChats.setForeground(false)
            }
        }
        .task(id: scenePhase == .active) {
            if scenePhase == .active { await feed.start() } else { feed.stop() }
        }
        .task(id: followsReady ? connectionRetry : nil) {
            if followsReady { await ready.follow(client) }
        }
        .onChange(of: feed.pendingChanges.link) { _, link in
            if link == .connected {
                ready.checkPending()
                feed.submissions.reconcile()
            } else { ready.markCached() }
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
        let pinch = MobileAgentsPinch(admits: { view in
            deck.resting == .chat && !deck.isDragging
                && terminal.link == nil && sheet.top == nil && !ChatTranscriptSelection.isActive(in: view.window)
        }, open: showAgents)
        return ZStack {
            home
                .mobilePanel(.list, in: deck, width: width, covered: sheet.top != nil)
            if let task = deck.task {
                TaskWorkspaceView(feed: feed, task: task, deck: deck, width: width,
                                  sheet: sheet, terminal: terminal, showPanel: rest,
                                  showAgents: showAgents, openWork: open,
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

    private func workList(_ level: WorkId?) -> some View {
        TaskListView(feed: feed, onForget: onForget, onChangeAddress: onChangeAddress,
                     themeNotice: themeNotice, onShowTheme: onShowTheme, open: open,
                     scope: level, active: deck.task?.id,
                     agentsExpanded: Binding(get: { deck.agentsExpanded(at: level) },
                                             set: { deck.setAgentsExpanded($0, at: level) }),
                     agentsJump: level == nil ? deck.agentsJump : 0,
                     stepIn: { scope = $0 })
    }

    private var home: some View {
        VStack(spacing: 0) {
            DeckTabBar([(.waiting, "Waiting"), (.work, "Work")], selection: deck.homePage) { deck.homePage = $0 }
            ZStack {
                NavigationStack(path: path) {
                    workList(nil)
                        .navigationDestination(for: WorkId.self) { workList($0) }
                }
                .id(deck.workNavigationRevision)
                .opacity(deck.homePage == .work ? 1 : 0)
                .allowsHitTesting(deck.homePage == .work)
                .accessibilityHidden(deck.homePage != .work)
                if deck.homePage == .waiting {
                    MobileReadyView(feed: feed, visible: deck.allowsHitTesting(.list) && sheet.top == nil,
                                    retry: { connectionRetry += 1 }, open: open, openDeepLink: requestDeepLink)
                }
            }
        }
    }

    @ViewBuilder private var shortcuts: some View {
        if keyboardConnected && deck.task != nil && sheet.top == nil {
            Group {
                Button("Agents") {
                    if deck.resting == .list && deck.homePage == .work && deck.agentsExpanded(at: nil) {
                        rest(.chat)
                    } else {
                        showAgents()
                    }
                }.keyboardShortcut("o")
                Button("Previous panel") { step(-1) }.keyboardShortcut("[")
                Button("Next panel") { step(1) }.keyboardShortcut("]")
            }
            .opacity(0)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }

    private var snapAnimation: Animation? { reduceMotion ? nil : .snappy }

    private var connectionLine: MobileConnectionLine? {
        let asOf = if deck.resting == .list && deck.homePage == .work {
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

    private func requestDeepLink(_ url: URL) {
        if url.scheme?.lowercased() == "loopflow" { incomingLink = url }
    }

    func openDeepLink(_ url: URL) async {
        do {
            let target = try await client.query.workLink(url).target
            guard !Task.isCancelled else { return }
            if let id = target.taskId {
                let task = try await client.task(id: id)
                if let path = target.path {
                    let file = try await client.file(task: task.id, path: path)
                    guard file.state != .missing else {
                        throw RegistryQueryError("The file could not be found in the Workspace.")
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
            } else if target.session == nil, target.path == nil {
                let id = try await target.workID(using: client.query)
                guard !Task.isCancelled else { return }
                prepareWorkList(scope: id)
                rest(.list)
            } else {
                throw RegistryQueryError("This link needs a Workspace or conversation on iPhone.")
            }
        } catch is CancellationError {
        } catch {
            if !Task.isCancelled {
                feed.notices.post(Notice(error.localizedDescription, key: "work-link"))
            }
        }
    }

    private func showAgents() {
        let wasScoped = scope != nil
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            prepareWorkList(scope: nil)
            let agents = feed.shown(in: nil).agents
            let hasActiveTile = agents.contains { $0.id.rawValue == deck.task?.id }
            // A fresh root avoids a pop restoring its offset and puts the heading at the top.
            deck.jumpToAgents(replacingWorkNavigation: !agents.isEmpty && (wasScoped || !hasActiveTile))
        }
        rest(.list)
    }

    private func prepareWorkList(scope: WorkId?) {
        terminal.close()
        sheet.dismissAll()
        deck.homePage = .work
        self.scope = scope
    }

    private func open(_ task: MobileTask) {
        let id = WorkId(task.id)
        feed.submissions.opened(id)
        // A cold link can open Chat before the first list reading.
        let enclosing = feed.tree?.scopes.nearestScope(of: id)
        scope = enclosing ?? scope
        awaitingScope = enclosing == nil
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
private struct MobileAgentsPinch: UIGestureRecognizerRepresentable {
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
