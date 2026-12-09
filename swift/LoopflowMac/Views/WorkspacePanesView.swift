import AppKit
import Foundation
import Loopflow
import SwiftUI

/// Inputs owned by the window mounting the panes, not by the layout.
@MainActor
struct PaneContext {
    let notices: () -> NoticeCenter
    var isOpening: () -> Bool = { false }
    var openConversation: (() async -> Void)?
    var savedReason: () -> String? = { nil }
    var showsSidebar: () -> Bool = { false }
    var startOffer: () -> AnyView? = { nil }
    var task: (String) -> RoadmapTask? = { _ in nil }
    var taskSessions: (String) -> [TaskSession]? = { _ in nil }
    var chatWorkItems: () -> [RoadmapTask] = { [] }
    var chatCommands: (PaneState) -> [SessionChatCommand] = { _ in [] }
    var graph: (String) -> TaskGraph? = { _ in nil }
    var taskContent: ((String, WorkspaceIdentity?) -> AnyView)?
    var graphLog: ((String, WorkspaceIdentity?, @escaping () -> Void) -> AnyView)?
    var sessionChanged: (String) -> Void = { _ in }
    var openWorkLink: ((URL) async throws -> Void)?
    enum Source: Equatable {
        case window(ObjectIdentifier)
        case inputs(UUID)
    }

    /// Reused only when the actions all capture the same owners.
    var source: Source = .inputs(UUID())
}

/// Render a Work’s retained pane layout and content stores.
struct WorkspacePanesView: View {
    let workspace: SessionsWorkspace
    let isFocused: Bool
    let sessions: SessionsStore
    let context: PaneContext
    let onFocus: (String, String?) -> Void
    var face: PaneState? = nil
    var onEnter: (() -> Void)? = nil

    var body: some View {
        WorkspacePaneLayout(workspace: workspace, isFocused: isFocused, face: face,
            show: { pane in onFocus(pane.id, pane.sessionId) }) { pane, focused in
                SessionPaneView(pane: pane, isFocused: focused, sessions: sessions,
                    workspace: workspace, context: context, onFocus: onFocus, onEnter: onEnter)
            } recovery: {
                if !workspace.showsConversation(held: Set(sessions.sessions.map(\.id)),
                                                inventory: context.taskSessions) {
                    ConversationOpenButton(failed: workspace.conversationError != nil, open: context.openConversation)
                }
            }
    }
}

/// The split tree, focus, and geometry are shared. Each surface owns its leaf
/// content and recovery actions, so Atlas does not prepare legacy records.
struct WorkspacePaneLayout<Pane: View, Recovery: View>: View {
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var windowVisible = true
    let workspace: SessionsWorkspace
    let isFocused: Bool
    var face: PaneState? = nil
    /// Desk margin around the panes; Atlas sets none because its stage insets itself.
    var inset: CGFloat = PaneGeometry.spacing
    let show: (PaneState) -> Void
    @ViewBuilder let paneContent: (PaneState, Bool) -> Pane
    @ViewBuilder let recovery: () -> Recovery

    var body: some View {
        let store = workspace.multiplexer
        let solo = face ?? store.zoomedPaneId.flatMap { store.layout.pane(for: $0) }
        Group {
            if let layout = solo.map(LayoutNode.leaf) ?? store.visibleLayout {
                panes(layout, animateBrowser: solo == nil)
            } else {
                EmptyState(title: "Panes collapsed", sentence: "Your panes are kept. Show a pane to continue.") {
                    recovery()
                    Button("Show pane") { show(store.focusedPane) }
                }
            }
        }
        .environment(workspace)
        .environment(\.paneWindowVisible, windowVisible)
        .background(palette.desk)
        .background { PaneWindowVisibility(visible: $windowVisible) }
        .onChange(of: store.zoomedPaneId) { _, _ in endWorkspaceAction() }
        .onChange(of: store.collapsedPaneIds) { _, _ in endWorkspaceAction() }
    }

    private func panes(_ layout: LayoutNode, animateBrowser: Bool) -> some View {
        MultiplexerPaneViews(layout: layout,
            focusedPaneId: isFocused ? workspace.multiplexer.focusedPaneId : "",
            browserAnimation: DesignAnimation.panel(!animateBrowser || reduceMotion || !windowVisible),
            store: workspace.multiplexer, paneContent: paneContent)
            .padding(inset)
            .accessibilityIdentifier("sessions-multiplexer")
    }

    private func endWorkspaceAction() {
        Perf.stateObserved(Perf.retainedWorkspaceAction, id: "workspace", owner: workspace.performanceOwner)
    }
}

extension View {
    func paneStage(focused: Bool) -> some View {
        modifier(PaneStage(focused: focused))
    }
}

private struct PaneStage: ViewModifier {
    let focused: Bool
    @Environment(\.palette) private var palette
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.paneWindowVisible) private var windowVisible

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.pane)
        let animation = DesignAnimation.standard(reduceMotion || !windowVisible)
        // Animate the frame separately from the retained terminal's layout.
        content
            .background {
                shape.fill(focused ? palette.stage : palette.desk)
                    .animation(animation, value: focused)
            }
            .clipShape(shape)
            .overlay {
                shape.strokeBorder(focused ? palette.stageEdge : .clear, lineWidth: Mark.hairline)
                    .animation(animation, value: focused)
                    .allowsHitTesting(false)
            }
            .onChange(of: focused) { _, focused in
                if focused && windowVisible { MacHaptics.paneStageFocused.play(reduceMotion: reduceMotion) }
            }
    }
}

/// The one action of a Work whose conversation is not open here.
struct ConversationOpenButton: View {
    let failed: Bool
    let open: (() async -> Void)?

    var body: some View {
        if let open {
            Button(failed ? "Retry" : "Open conversation") {
                Task { await open() }
            }
            .help(failed ? "Try opening this conversation again" : "Open this conversation here, starting it if it has none")
            .accessibilityIdentifier("open-conversation")
        }
    }
}

/// The Session slot before any conversation is open here, in a pane or a
/// Dashboard tile. Every Work opens its own; this says why it has not and
/// offers the one next action. An unstarted Task has no checkout and so no
/// conversation: it says what Start will run.
struct ConversationPlaceholder: View {
    let workspace: SessionsWorkspace
    let context: PaneContext

    var body: some View {
        if context.isOpening() {
            SessionOpeningView(screen: nil)
        } else if let offer = context.startOffer() {
            offer
        } else {
            let error = workspace.conversationError
            EmptyState(title: error == nil ? "Conversation not open" : "Conversation failed to open",
                       sentence: error == nil ? note : nil, machine: error, titleFont: Typography.lede) {
                ConversationOpenButton(failed: error != nil, open: context.openConversation)
            }
        }
    }

    private var note: String? {
        if workspace.conversationClosed { return "Closed here. Select it again to reopen the conversation." }
        return context.savedReason()
    }

    /// Whether a pane on screen draws this workspace's failed opening as its
    /// own state, so the line above the panes does not say it a second time.
    @MainActor
    static func namesFailure(in workspace: SessionsWorkspace, context: PaneContext, sessions: SessionsStore) -> Bool {
        if context.isOpening() || context.startOffer() != nil { return false }
        let store = workspace.multiplexer
        let panes = store.zoomedPaneId.flatMap { store.layout.pane(for: $0) }.map { [$0] }
            ?? store.visibleLayout?.allPanes ?? []
        return panes.contains { pane in
            guard case .session(let id, _) = pane.content else { return false }
            return !sessions.sessions.contains { $0.id == id }
        }
    }
}

/// Opening keeps available history readable until the terminal takes its place.
/// An empty pane delays its centered spinner briefly so fast opens never flash;
/// retained output stays clear of overlays while the pane strip shows progress.
struct SessionOpeningView: View {
    @Environment(\.paneWindowVisible) private var windowVisible
    let screen: String?
    var spinnerDelay: Duration = .milliseconds(180)
    @Environment(\.palette) private var palette
    @State private var showsSpinner: Bool

    init(screen: String?, spinnerDelay: Duration = .milliseconds(180)) {
        self.screen = screen
        self.spinnerDelay = spinnerDelay
        _showsSpinner = State(initialValue: spinnerDelay <= .zero)
    }

    var body: some View {
        Group {
            if let screen {
                ScrollView {
                    Text(screen).font(Typography.mono)
                        .foregroundStyle(palette.text)
                        .opacity(0.6)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            } else {
                ZStack {
                    if showsSpinner && windowVisible {
                        ProgressView()
                            .accessibilityLabel("Opening session")
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .task(id: spinnerDelay) {
                    guard !showsSpinner else { return }
                    try? await Task.sleep(for: spinnerDelay)
                    guard !Task.isCancelled else { return }
                    showsSpinner = true
                }
            }
        }
    }
}

/// Compare the pane inputs. The actions capture the owning view's references.
extension WorkspacePanesView: Equatable {
    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        MainActor.assumeIsolated {
            lhs.workspace === rhs.workspace && lhs.isFocused == rhs.isFocused && lhs.sessions === rhs.sessions
                && lhs.context.source == rhs.context.source && lhs.face == rhs.face
        }
    }
}

enum PaneGeometry {
    // Keep pane outlines inside the native window's larger lower corners.
    static let windowInset: CGFloat = 10
    static let spacing: CGFloat = 6
    static let cornerRadius = CornerRadius.pane
    /// Pane chrome and content keep clear of the corner arc on every edge.
    static let inset = cornerRadius
    // Nested curves share a center at the workspace's lower corners.
    static let workspaceCornerRadius = cornerRadius + spacing
    /// Square across the titlebar; rounded where the workspace nests in the window.
    static let workspaceShape = UnevenRoundedRectangle(
        topLeadingRadius: 0, bottomLeadingRadius: workspaceCornerRadius,
        bottomTrailingRadius: workspaceCornerRadius, topTrailingRadius: 0)
}

private struct MultiplexerPaneViews<Pane: View>: View {
    let layout: LayoutNode
    let focusedPaneId: String
    let browserAnimation: Animation?
    let store: MultiplexerStore
    @ViewBuilder let paneContent: (PaneState, Bool) -> Pane

    var body: some View {
        GeometryReader { geometry in
            let frames = SplitFrames(layout, size: geometry.size)
            let browserID = frames.panes.first { $0.pane.kind == .browser }?.pane.id
            ZStack {
                // Pane identity stays flat when a split is pruned.
                ForEach(frames.panes, id: \.pane.id) { entry in
                    let isBrowser = entry.pane.kind == .browser
                    paneContent(entry.pane, entry.pane.id == focusedPaneId)
                        .frame(width: entry.frame.width, height: entry.frame.height)
                        .clipped()
                        .position(x: entry.frame.midX, y: entry.frame.midY)
                        .transaction { $0.animation = nil }
                        .transition(isBrowser ? .panelSlide(from: .trailing) : .identity)
                        .zIndex(isBrowser ? 1 : 0)
                }
                ForEach(frames.dividers) { divider in
                    SplitDivider(axis: divider.axis, ratio: divider.ratio, sizing: divider.sizing,
                        update: { store.updateRatio(between: divider.id.first, and: divider.id.second, ratio: $0) })
                        .frame(width: divider.frame.width, height: divider.frame.height)
                        .position(x: divider.frame.midX, y: divider.frame.midY)
                        .transition(.identity)
                        .transaction { $0.animation = nil }
                }
            }
            .animation(browserAnimation, value: browserID)
            .clipped()
        }
    }
}

private struct SplitFrames {
    struct Divider: Identifiable {
        struct ID: Hashable {
            let first: String
            let second: String
        }
        let id: ID
        let axis: SplitAxis
        let ratio: Double
        let sizing: SplitSizing
        let frame: CGRect
    }

    private(set) var panes: [(pane: PaneState, frame: CGRect)] = []
    private(set) var dividers: [Divider] = []

    init(_ layout: LayoutNode, size: CGSize) {
        place(layout, in: CGRect(origin: .zero, size: size))
    }

    private mutating func place(_ node: LayoutNode, in bounds: CGRect) {
        switch node {
        case .leaf(let pane):
            panes.append((pane, bounds))
        case .split(let axis, let first, let second, let ratio):
            let vertical = axis == .vertical
            let extent = vertical ? bounds.width : bounds.height
            let firstSize = first.minimumPaneSize
            let secondSize = second.minimumPaneSize
            let sizing = SplitSizing(extent: extent,
                firstMinimum: vertical ? firstSize.width : firstSize.height,
                secondMinimum: vertical ? secondSize.width : secondSize.height)
            let displayedRatio = sizing.constrain(ratio)
            let firstExtent = max(0, extent * displayedRatio - sizing.divider / 2)
            let edge: CGRectEdge = vertical ? .minXEdge : .minYEdge
            let (firstFrame, rest) = bounds.divided(atDistance: firstExtent, from: edge)
            let (divider, secondFrame) = rest.divided(atDistance: sizing.divider, from: edge)
            dividers.append(Divider(id: .init(first: first.firstPane.id, second: second.firstPane.id),
                axis: axis, ratio: displayedRatio, sizing: sizing, frame: divider))
            place(first, in: firstFrame)
            place(second, in: secondFrame)
        }
    }
}

/// Minimums follow the visible split tree; short windows shrink them together.
extension LayoutNode {
    var minimumPaneSize: CGSize {
        switch self {
        case .leaf: return CGSize(width: 240, height: 140)
        case .split(let axis, let first, let second, _):
            let a = first.minimumPaneSize, b = second.minimumPaneSize
            if axis == .vertical {
                return CGSize(width: a.width + b.width + PaneGeometry.spacing, height: max(a.height, b.height))
            } else {
                return CGSize(width: max(a.width, b.width), height: a.height + b.height + PaneGeometry.spacing)
            }
        }
    }
}

struct SplitSizing {
    let extent: CGFloat
    let firstMinimum: CGFloat
    let secondMinimum: CGFloat
    var divider: CGFloat { min(PaneGeometry.spacing, max(0, extent)) }

    func constrain(_ ratio: Double) -> Double {
        guard extent > 0 else { return 0.5 }
        let available = max(0, extent - divider)
        let scale = min(1, available / max(1, firstMinimum + secondMinimum))
        let lower = (firstMinimum * scale + divider / 2) / extent
        let upper = 1 - (secondMinimum * scale + divider / 2) / extent
        return min(max(ratio, lower), max(lower, upper))
    }

    func snapped(_ ratio: Double) -> Double {
        let bounded = constrain(ratio)
        for target in [1 - LayoutNode.goldenRatio, LayoutNode.goldenRatio] {
            if abs(bounded - target) * extent <= 10, abs(constrain(target) - target) < 0.000001 {
                return target
            }
        }
        return bounded
    }
}

struct SplitDivider: View {
    let axis: SplitAxis
    let ratio: Double
    let sizing: SplitSizing
    let update: (Double) -> Void
    var commit: ((Double) -> Void)? = nil
    @Environment(\.palette) private var palette
    @State private var dragStart: Double?
    @State private var hovering = false

    var body: some View {
        Rectangle()
            .fill(hovering || dragStart != nil ? palette.borderActive : .clear)
            .frame(width: axis == .vertical ? sizing.divider : nil,
                   height: axis == .horizontal ? sizing.divider : nil)
            .overlay { DeskSeamTicks(vertical: axis == .vertical) }
            .contentShape(Rectangle())
            .onHover { inside in
                guard hovering != inside else { return }
                hovering = inside
                if inside { (axis == .vertical ? NSCursor.resizeLeftRight : NSCursor.resizeUpDown).push() }
                else { NSCursor.pop() }
            }
            .onDisappear { if hovering { NSCursor.pop(); hovering = false } }
            .gesture(
                DragGesture(minimumDistance: 0, coordinateSpace: .global)
                    .onChanged { value in
                        let start = dragStart ?? ratio
                        if dragStart == nil { dragStart = ratio }
                        let delta = axis == .vertical ? value.translation.width : value.translation.height
                        guard sizing.extent > 0 else { return }
                        update(sizing.snapped(start + Double(delta / sizing.extent)))
                    }
                    .onEnded { value in
                        let delta = axis == .vertical ? value.translation.width : value.translation.height
                        if sizing.extent > 0 { commit?(sizing.snapped((dragStart ?? ratio) + Double(delta / sizing.extent))) }
                        dragStart = nil
                    }
            )
            .accessibilityLabel(axis == .vertical ? "Resize panes horizontally" : "Resize panes vertically")
            .accessibilityValue("\(Int(ratio * 100)) percent")
            .accessibilityAdjustableAction { direction in
                let value = sizing.constrain(ratio + (direction == .increment ? 0.02 : -0.02))
                update(value)
                commit?(value)
            }
    }
}

/// Two register ticks at the ends of a Desk seam, centered across it.
struct DeskSeamTicks: View {
    let vertical: Bool
    @Environment(\.palette) private var palette

    var body: some View {
        let stack = vertical ? AnyLayout(VStackLayout(spacing: 0)) : AnyLayout(HStackLayout(spacing: 0))
        stack {
            tick
            Spacer(minLength: 0)
            tick
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }

    private var tick: some View {
        Rectangle()
            .fill(palette.registerTick)
            .frame(width: vertical ? Mark.tick.width : Mark.tick.height,
                   height: vertical ? Mark.tick.height : Mark.tick.width)
            .padding(vertical ? .vertical : .horizontal, Spacing.xxs)
    }
}

struct SessionPaneView: View {
    @Environment(AtlasStore.self) private var atlas: AtlasStore?
    @Environment(\.interfaceDensity) private var density
    @Environment(\.paneWindowVisible) private var windowVisible
    @Environment(\.theme) private var theme
    private let transcripts = SessionTranscriptRegistry.shared
    @State private var changingSession = false
    let pane: PaneState
    let isFocused: Bool
    let sessions: SessionsStore
    let workspace: SessionsWorkspace
    let context: PaneContext
    let onFocus: (String, String?) -> Void
    var onEnter: (() -> Void)? = nil

    private var store: MultiplexerStore { workspace.multiplexer }
    private var hover: HoverFlag { workspace.stripHover(pane.id) }
    @State private var bellRinging = false
    @State private var terminalTitle: String?
    @State private var copyConfirmation: String?
    @State private var externalLink: ExternalLinkConfirmation?
    @State private var compactTerminalSwitcher = true
    @State private var peeking: SessionTranscriptKey?
    @State private var chatHost = UUID()
    @State private var chatCompletions = SessionChatCompletions()
    @State private var filesDocked = false

    private var item: SessionItem? {
        sessions.interactiveSession(in: pane)
    }

    private var headlessSession: TaskSession? {
        guard item == nil, let id = pane.sessionId else { return nil }
        return workspace.headlessSession(id, inventory: context.taskSessions)
    }

    private var showsStrip: Bool {
        if pane.content.kind != .session { return true }
        return item != nil || headlessSession != nil || (store.visibleLayout?.allPanes.count ?? 0) > 1
    }

    /// Show progress beside the name only when the pane already has content
    /// (retained scrollback or a mounted terminal), so an empty pane never shows two spinners.
    private var showsStripSpinner: Bool {
        guard let item else { return false }
        let hasPaneContent = item.surface != nil || item.lastScreen != nil
        if changingSession { return hasPaneContent }
        switch item.state {
        case .opening: return item.lastScreen != nil
        case .prepared: return hasPaneContent && sessions.attachment(item.id) == .opening
        case .pending: return context.isOpening() && item.lastScreen != nil
        case .live, .failed, .ended: return false
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            if showsStrip {
                strip
            }
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onGeometryChange(for: Bool.self) { $0.size.width >= TaskFileChrome.dockedWidth } action: { filesDocked = $0 }
        .paneStage(focused: isFocused)
        .ghostHintSurface()
        .renderFlash()
        .accessibilityElement(children: .contain)
        .accessibilityLabel("\(_title), \(isFocused ? "active" : "open")")
        .accessibilityIdentifier(pane.sessionId.map { "session-pane-\($0)" } ?? "session-pane-empty")
        .modifier(CreationPresentation(recovery: .shared, resource: .session(item?.id ?? ""), visible: item != nil))
        .background {
            Color.clear.sheet(item: $externalLink) { link in
                TerminalExternalLinkSheet(link: link)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .ghosttyTerminalBell)) { notification in
            guard let terminal = notification.object as? TerminalIdentity,
                  terminal == _terminalIdentity else { return }
            bellRinging = true
        }
        .onReceive(NotificationCenter.default.publisher(for: .ghosttyTerminalTitle)) { notification in
            guard let update = notification.object as? GhosttyTerminalTitle,
                  update.terminal == _terminalIdentity else { return }
            terminalTitle = sessions.surfaces.title(for: update.terminal)
        }
        .onReceive(NotificationCenter.default.publisher(for: .ghosttyCopyConfirmation)) { notification in
            guard let terminal = _terminalIdentity,
                  sessions.surfaces.ownsCopyConfirmation(notification, terminal: terminal) else { return }
            copyConfirmation = notification.userInfo?["message"] as? String
        }
        .onChange(of: isFocused) { _, focused in
            if focused { bellRinging = false }
        }
        .onChange(of: pane.content.selectedShell?.incarnation ?? pane.incarnation) { _, _ in
            bellRinging = false
            terminalTitle = nil
            copyConfirmation = nil
        }
    }

    private var chatMode: SessionChatStateStore.Mode? {
        guard let key = SessionTranscriptKey(pane: pane, workspace: workspace) else { return nil }
        if headlessSession != nil { return .chat }
        guard item != nil else { return nil }
        return sessions.sessionMode(key, in: pane)
    }

    private var strip: some View {
        Group {
            if chatMode == .chat && !isPeeking {
                stripContents.padding(.leading, density.textInset).readingColumn(density)
            } else {
                stripContents.padding(.horizontal, density.columnInset)
            }
        }
        .frame(height: density.stripHeight)
        .overlay(alignment: .bottom) {
            Rectangle().fill(theme.palette.stageEdge).frame(height: Mark.hairline)
                .allowsHitTesting(false)
        }
        .contentShape(Rectangle())
        .background(PaneHoverRegion(identifier: "pane-hover-\(pane.id)") { [hover] inside in
            if hover.isHovered != inside { hover.isHovered = inside }
        })
        .renderFlash()
        .onTapGesture { focusPane() }
        .contextMenu { paneActions }
        .accessibilityIdentifier("pane-strip-\(pane.id)")
    }

    private var isPeeking: Bool {
        guard isFocused, let peeking, peeking == SessionTranscriptKey(pane: pane, workspace: workspace),
              let item else { return false }
        return sessions.showsTerminal(in: pane, for: item)
    }

    private var stripContents: some View {
        HStack(spacing: Spacing.sm) {
            HStack(spacing: Spacing.sm) {
                if pane.content.kind == .browser {
                    browserTabs.frame(minWidth: HitTarget.touch)
                } else {
                    titleMenu
                    if pane.content.kind == .shell { shellTabs }
                    if showsContext, let folder = pane.content.location?.worktree, !folder.isEmpty {
                        Text(URL(fileURLWithPath: folder).lastPathComponent)
                            .font(Typography.meta)
                            .foregroundStyle(theme.palette.textSecondary)
                            .lineLimit(1)
                            .help(folder)
                            .accessibilityIdentifier("pane-context-\(pane.id)")
                    }
                }
                stripStatus
                if let copyConfirmation {
                    Text(copyConfirmation)
                        .font(Typography.meta)
                        .foregroundStyle(theme.palette.text)
                        .lineLimit(1)
                        .allowsHitTesting(false)
                        .accessibilityIdentifier("terminal-copy-confirmation")
                }
                if bellRinging {
                    Image(systemName: "bell.fill")
                        .font(Typography.meta)
                        .foregroundStyle(theme.palette.available)
                        .accessibilityLabel("Session ready")
                }
                Spacer(minLength: 0)
            }
            .overlay(alignment: .trailing) { hoverActions }
            if case .browser(let taskId, _, _, _) = pane.content, pane.content.selectedBrowserTab == .files {
                let task = context.task(taskId)
                if let files = try? workspace.files(for: pane.content, task: task, query: sessions.query, follow: false),
                   !files.notStarted, files.shownPage(hasTask: task != nil) == .files {
                    FileDocumentControls(store: files, docked: filesDocked)
                        .layoutPriority(1)
                }
            }
            if chatMode == .chat, !isPeeking,
               let key = SessionTranscriptKey(pane: pane, workspace: workspace),
               let transcript = transcripts.store(for: key) {
                ChatLiveTailToggle(model: transcript.model)
                    .toggleStyle(.checkbox)
                    .font(Typography.meta)
                    .controlSize(.small)
                    .buttonStyle(LoopflowButtonStyle())
                    .fixedSize()
            }
            if item != nil, let chatMode { sessionModeToggle(selected: chatMode) }
        }
    }

    private var titleMenu: some View {
        Menu {
            paneContentChoices
        } label: {
            Text(stripTitle)
                .scaledPaneTitle()
                .foregroundStyle(theme.palette.text)
                .lineLimit(1)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize(horizontal: false, vertical: true)
        .help([_title, pane.content.location?.worktree].compactMap { $0 }.joined(separator: "\n"))
        .accessibilityIdentifier("pane-program-\(pane.id)")
    }

    @ViewBuilder
    private var stripStatus: some View {
        if showsStripSpinner && windowVisible {
            ProgressView().controlSize(.mini).accessibilityLabel("Opening session")
                .accessibilityIdentifier("pane-opening-session")
        }
        if let report = _programStatus?.summary, report.state == .blocked || report.state == .error {
            Label(report.displayText, systemImage: report.state == .blocked ? "pause.circle" : "exclamationmark.circle")
                .foregroundStyle(report.state.workTone.ink(in: theme.palette))
                .font(Typography.meta)
                .lineLimit(1)
                .help(report.displayText)
        }
        if let reason = staleStatus {
            Label("Stale", systemImage: "exclamationmark.circle")
                .font(Typography.meta)
                .foregroundStyle(theme.palette.textSecondary)
                .help(reason).accessibilityLabel(reason)
        }
    }

    private var staleStatus: String? {
        if let reason = _programStatusSurface?.observationError { return reason }
        guard let item, let connection = sessions.connectionReading(item.id),
              connection.state == .unavailable else { return nil }
        return connection.title
    }

    private var hoverActions: some View {
        // Overlay the flexible title area so mode and document controls
        // remain clickable even when the pane actions are visible.
        HoverRevealed(flag: hover) {
            HStack(spacing: Spacing.xxs) {
                let zoomed = store.zoomedPaneId == pane.id
                stripButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                            label: zoomed ? "Zoom out" : "Zoom pane", id: "pane-zoom",
                            shortcut: DesktopAction.shortcut("zoom"),
                            disabled: !store.canClose) {
                    workspace.toggleFocus(pane.id)
                }
                if isFocused, pane.content.selectedTabID != nil {
                    stripButton("xmark", label: "Close tab", id: "pane-close",
                                shortcut: DesktopAction.shortcut("close"), disabled: !store.canClose) {
                        closePane()
                    }
                }
                stripButton("eye.slash", label: "Hide pane", id: "pane-hide",
                            help: "Hide this pane; Show… in the header brings it back", disabled: !store.canClose) {
                    workspace.setCollapsed(paneId: pane.id, collapsed: true)
                }
            }
            .padding(.leading, Spacing.xxs)
            .background(isFocused ? theme.palette.stage : theme.palette.desk)
            .accessibilityIdentifier("pane-actions")
        }
    }

    private func sessionModeToggle(selected: SessionChatStateStore.Mode) -> some View {
        HStack(spacing: Spacing.xxs) {
            ForEach(SessionChatStateStore.Mode.allCases, id: \.self) { mode in
                paneTab(mode.rawValue, selected: mode == selected, id: "session-mode-\(mode.rawValue.lowercased())") {
                    sessions.showSessionMode(mode, in: pane, workspace: workspace)
                    focusPane()
                }
            }
        }
        .buttonStyle(.plain).font(Typography.meta)
        .fixedSize()
        .ghostHint("Switch between Chat and TUI", shortcut: DesktopAction.shortcut("toggle-chat"))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Session view")
        .accessibilityIdentifier("session-view-mode")
    }

    @ViewBuilder
    private var paneContentChoices: some View {
        if item != nil || primarySession != nil {
            Section {
                if let item {
                    Button("Refresh session", systemImage: "arrow.clockwise") { refreshSession(item) }
                        .disabled(changingSession)
                        .accessibilityIdentifier("pane-refresh-session")
                }
                if let session = primarySession {
                    Button("Reset session", systemImage: "plus.bubble") { resetSession(session) }
                        .disabled(changingSession)
                        .help("Start fresh with current Work context. Keeps history; discards unsent input.")
                        .accessibilityIdentifier("pane-reset-session")
                }
            }
        }
        if let taskId = paneTaskId {
            if pane.content.kind == .session {
                let interactive = sessions.sessions.filter { $0.record.interactive && $0.record.names(task: taskId) }
                if !interactive.isEmpty {
                    Section("Conversations") {
                        ForEach(interactive) { session in
                            Button(session.record.title) {
                                showSession(session.id, at: session.record.workspace?.identity)
                            }.disabled(session.id == pane.sessionId)
                        }
                    }
                }
                let headless = context.taskSessions(taskId)?.headlessSessions(forMenu: true) ?? []
                if !headless.isEmpty {
                    Section("Headless Sessions") {
                        ForEach(headless) { session in
                            Button(session.headlessMenuTitle) {
                                showSession(session.id, at: workspace.location)
                            }.disabled(session.id == pane.sessionId)
                        }
                    }
                }
            }
            // The Task's own pane already has these as its tabs.
            if pane.content.kind != .browser {
                ForEach(TaskFilesStore.Page.allCases, id: \.self) { page in
                    Button("Show \(page.rawValue)", systemImage: page.symbol) {
                        guard let browser = workspace.showBrowser(.files, from: pane) else { return }
                        do {
                            let files = try workspace.files(for: browser.content, task: context.task(taskId), query: sessions.query)
                            files.page = page
                        } catch { paneFailed(error) }
                    }
                }
            }
            Button("Show Brief", systemImage: "list.bullet") {
                workspace.showBrowser(.task, from: pane)
            }
            Button("Show process log", systemImage: "list.bullet.rectangle") {
                workspace.showBrowser(.graphLog, from: pane)
            }
        }
        if workspace.key.taskId != nil {
            Button("Show Shell", systemImage: "terminal") {
                if let shell = store.shellPane, shell.content.selectedShell != nil { store.setFocusedPane(shell.id) }
                else { do { try workspace.newShell() } catch { paneFailed(error) } }
            }
        }
    }

    private func showSession(_ id: String, at location: WorkspaceIdentity?) {
        workspace.visit()
        workspace.showSession(id, at: location, replacing: pane)
        onFocus(store.focusedPaneId, id)
    }

    private var primarySession: SessionItem? {
        guard paneSessions.count == 1, let session = paneSessions.first,
              session.record.taskPrimary || session.record.primaryScope != nil else { return nil }
        return session
    }

    private var paneTaskId: String? {
        switch pane.content {
        case .browser(let task, _, _, _): return task
        default:
            if let work = primarySession?.record.work, work.kind == .task { return work.id }
            return workspace.key.taskId
        }
    }

    private func refreshSession(_ item: SessionItem) {
        workspace.visit()
        changingSession = true
        Perf.userAction(.reconnect, scenario: "refresh_to_typing", id: item.id,
                        repository: sessions.repoPath, liveSessions: sessions.sessions.count,
                        owner: workspace.performanceOwner) {
            Perf.acknowledged(.reconnect, id: item.id, owner: workspace.performanceOwner)
            Task { @MainActor in
                defer { changingSession = false }
                await sessions.refresh(item.id)
                Perf.reconnected(id: item.id, owner: workspace.performanceOwner)
            }
        }
    }

    private func resetSession(_ session: SessionItem) {
        workspace.visit()
        changingSession = true
        let notices = context.notices()
        Task { @MainActor in
            defer { changingSession = false }
            do {
                let record = try await sessions.reset(session.id)
                guard store.layout.pane(for: pane.id)?.incarnation == pane.incarnation else { return }
                if case .shell = pane.content {
                    store.reveal(sessionId: record.id, location: record.workspace?.identity)
                } else {
                    store.replace(pane.id, with: .session(id: record.id, location: record.workspace?.identity))
                }
                workspace.presentation.selectedSessionId = record.id
                context.sessionChanged(record.id)
            } catch { paneFailed(error, in: notices) }
        }
    }

    /// The asking window's Notice; a late reply keeps the window it started in.
    private func paneFailed(_ error: Error, in notices: NoticeCenter? = nil) {
        (notices ?? context.notices()).post(Notice("Could not change pane: \(error.localizedDescription)"))
    }

    @ViewBuilder
    private var paneActions: some View {
        Button(store.zoomedPaneId == pane.id ? "Exit zoom" : "Zoom pane") { store.toggleZoom(pane.id) }
        Divider()
        Button("Close view") { closePane() }.disabled(!store.canClose)
        if pane.content.kind == .browser {
            Divider()
            paneContentChoices
        }
    }

    private func closePane() { workspace.closePane(pane.id) }

    /// One strip glyph with a hit target larger than its symbol.
    @ViewBuilder
    private func stripButton(
        _ systemImage: String, label: String, id: String, help: String? = nil, shortcut: String? = nil,
        disabled: Bool = false, action: @escaping () -> Void
    ) -> some View {
        let button = Button(action: action) {
            Image(systemName: systemImage)
                .font(Typography.meta)
                .foregroundStyle(theme.palette.textSecondary)
                .frame(width: 22, height: 20)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityIdentifier(id)
        if let help {
            button.help(help).disabled(disabled)
        } else {
            button.ghostHint(label, shortcut: shortcut).disabled(disabled)
        }
    }

    private var paneSessions: [SessionItem] {
        if case .shell = pane.content {
            guard let terminal = pane.terminal else { return [] }
            return sessions.sessions.filter {
                sessions.localTerminal(for: $0.record) == terminal
            }
        }
        return item.map { [$0] } ?? []
    }

    private func focusPane() {
        onFocus(pane.id, pane.sessionId ?? (paneSessions.count == 1 ? paneSessions.first?.id : nil))
    }

    /// Types into this workspace's conversation and focuses it; you send.
    /// The result says whether the text reached the input.
    private func conversationInput() -> ((String) -> Bool)? {
        guard let session = store.layout.pane(of: .session), let terminal = session.terminal,
              sessions.surfaces.surfaceIncarnation(for: terminal) != nil else { return nil }
        return { text in
            do {
                guard let surface = sessions.surfaces.surfaceIncarnation(for: terminal) else {
                    throw RegistryQueryError("The conversation has no terminal surface; nothing was typed.")
                }
                try sessions.surfaces.insertText(text, terminal: terminal, surface: surface)
                store.setFocusedPane(session.id)
                sessions.surfaces.focus(terminal)
                return true
            } catch {
                paneFailed(error)
                return false
            }
        }
    }

    @ViewBuilder private var shellTabs: some View {
        if case .shell(let tabs, let selected) = pane.content {
            ScrollView(.horizontal) {
                HStack(spacing: Spacing.xs) {
                    ForEach(Array(tabs.enumerated()), id: \.element.id) { index, tab in
                        paneTab("\(index + 1)", selected: tab.id == selected, id: "shell-tab-\(tab.id)") {
                            store.selectShell(tab.id)
                        }
                        .accessibilityLabel("Shell \(index + 1)")
                        .help("Shell \(index + 1)")
                    }
                    Button { do { try workspace.newShell() } catch { paneFailed(error) } }
                        label: { Image(systemName: "plus") }
                        .accessibilityLabel("New shell tab")
                }.buttonStyle(.plain).font(Typography.meta)
            }.fixedSize(horizontal: false, vertical: true)
        }
    }

    /// One row names everything the pane can show: the Task's Brief, Diff and
    /// Files, then whatever else is open beside them.
    @ViewBuilder private var browserTabs: some View {
        if case .browser(let taskId, _, _, _) = pane.content {
            let task = context.task(taskId)
            let (tabs, selectedID) = workspace.browserTabs(in: pane, task: task)
            ScrollViewReader { proxy in
                ViewThatFits(in: .horizontal) {
                    browserTabRow(tabs, selectedID: selectedID, compact: false)
                    ScrollView(.horizontal) {
                        browserTabRow(tabs, selectedID: selectedID, compact: true)
                    }
                }.fixedSize(horizontal: false, vertical: true)
                .onChange(of: selectedID, initial: true) { if let selectedID { proxy.scrollTo(selectedID) } }
                .onGeometryChange(for: CGFloat.self, of: \.size.width) { _ in
                    if let selectedID { proxy.scrollTo(selectedID) }
                }
            }
            // Files follows this window's reading of the Task when it changes.
            .onChange(of: try? workspace.filesPlace(for: pane.content, task: task), initial: true) { _, place in
                if let place { workspace.follow(place) }
            }
        }
    }

    private func browserTabRow(_ tabs: [BrowserPaneTab], selectedID: String?, compact: Bool) -> some View {
        HStack(spacing: Spacing.xs) {
            ForEach(tabs) { tab in
                let shortcut: String? = if case .detail(let page) = tab {
                    DesktopAction.shortcut("details", args: ["page": page.rawValue.lowercased()])
                } else {
                    nil
                }
                paneTab(tab.title, icon: compact ? browserTabIcon(tab) : nil, selected: tab.id == selectedID,
                        id: "browser-tab-\(tab.accessibilityID)") {
                    workspace.selectBrowserTab(tab, focus: true)
                }
                .help(compact && shortcut == nil ? tab.title : "")
                .ghostHint(tab.title, shortcut: shortcut)
                .id(tab.id)
            }
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
    }

    private func browserTabIcon(_ tab: BrowserPaneTab) -> String {
        switch tab {
        case .detail(let page): page.symbol
        case .retained(.files): "folder"
        case .retained(.graphLog): "point.3.connected.trianglepath.dotted"
        case .retained(.task): "doc.text"
        case .retained(.changes): TaskFilesStore.Page.changes.symbol
        case .retained(.url): "globe"
        }
    }

    private func paneTab(
        _ title: String, icon: String? = nil, selected: Bool, id: String, action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            Group {
                if let icon { Image(systemName: icon) }
                else { Text(title).lineLimit(1) }
            }
            .fontWeight(selected ? .semibold : .regular)
            .padding(.horizontal, Spacing.sm)
            .frame(height: density.controlHeight)
            .tabSelection(selected, palette: theme.palette)
        }
        .accessibilityLabel(title)
        .accessibilityIdentifier(id)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    @ViewBuilder
    private var content: some View {
        if let key = SessionTranscriptKey(pane: pane, workspace: workspace), let item {
            sessionContent(key: key, item: item)
        } else if let key = SessionTranscriptKey(pane: pane, workspace: workspace), let headlessSession {
            sessionContent(key: key, headless: headlessSession.transcriptSession)
        } else {
            companionContent.padding(pane.terminal == nil ? 0 : PaneGeometry.inset)
        }
    }

    private func sessionContent(key: SessionTranscriptKey, item: SessionItem? = nil, headless: TranscriptSession? = nil) -> some View {
        let mode = sessions.sessionMode(key, in: pane)
        let hasTerminal = item.map { sessions.showsTerminal(in: pane, for: $0) } == true
        let takingPeek = mode == .chat && isPeeking
        let showsChat = mode == .chat && !takingPeek
        let transcript = transcripts.store(for: key)
        let taskId = item?.record.workspace?.taskId ?? paneTaskId
        let task = taskId.flatMap(context.task)
        let checkout = chatCheckout(item?.record, task: task)
        let machine = checkout?.machineId ?? key.machineId
        let owner = key.task == nil ? key.machineId : task?.ownerMachineId ?? workspace.owner
            ?? machine ?? pane.content.location?.machineId ?? workspace.location?.machineId
        let remote = owner.map { $0 != workspace.localMachineId } ?? false
        let hostSession = headless ?? item.map { item in
            let record = item.record
            let held = record.state == .active || record.state == .detached
            return TranscriptSession(interactive: record.interactive, title: record.title, skill: nil, endedAt: nil,
                                     harness: record.provider, model: record.model,
                                     modelSwitch: held ? .restartRequired : nil)
        }
        let switcher: SessionChatActions.ModelSwitcher? = machine.map { machine in
            (machine, { refresh in
                try await sessions.query.harnessCatalog(machine: machine, refresh: refresh)
            }, { agent, confirmed in
                try await sessions.switchAgent(key.sessionId, task: key.task, machine: machine,
                                               agent: agent, confirmRestart: confirmed)
            })
        }
        let presentation: SessionTranscriptStore.Presentation = !windowVisible || takingPeek
            ? .covered : showsChat ? .chat : .terminal
        return ZStack {
            if let transcript, mode == .chat {
                chat(transcript, item: item, key: key, hostSession: hostSession, showsComposer: showsChat,
                     checkout: checkout, task: task, taskId: taskId, switcher: switcher)
                    .id(key)
                    .opacity(showsChat ? 1 : 0)
                    .disabled(!showsChat)
                    .allowsHitTesting(showsChat)
                    .accessibilityHidden(!showsChat)
            } else if showsChat && windowVisible {
                if remote { StateView("Waking Machine…") }
                else { ProgressView().accessibilityLabel("Reading transcript") }
            }
            if !showsChat, let item {
                VStack(spacing: 0) {
                    sessionTUI(item, peeking: takingPeek)
                        .padding(pane.terminal == nil ? 0 : PaneGeometry.inset)
                    if !takingPeek, let transcript, let hostSession, let switcher {
                        terminalSwitcher(transcript.model, session: hostSession, switcher: switcher)
                            .id(key)
                    }
                }
                .disabled(takingPeek)
                .allowsHitTesting(!takingPeek)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background {
            if mode == .chat {
                PaneFocusTarget(isFocused: isFocused, searching: transcript?.model.hasReadingOverlay == true)
            }
        }
        .background {
            if headless == nil && mode == .chat && isFocused {
                SessionPanePeekMonitor(onChange: { held in peeking = held ? key : nil }, onHandoff: {
                    guard peeking == nil, let model = transcript?.model, model.canHandoffReading else { return false }
                    Task { await model.handoffReading() }
                    return true
                }, isCovered: { transcript?.model.hasReadingOverlay == true }, hasTerminal: hasTerminal).id(key)
            }
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.willSleepNotification)) { _ in
            transcript?.sleep()
        }
        .onReceive(NSWorkspace.shared.notificationCenter.publisher(for: NSWorkspace.didWakeNotification)) { _ in
            transcript?.wake()
        }
        .task(id: key) {
            peeking = nil
            await transcripts.open(key, in: sessions)
        }
        .background {
            if let transcript {
                Color.clear
                    .onChange(of: presentation, initial: true) {
                        transcript.activate(chatHost, as: presentation, remote: remote)
                    }
                    .onChange(of: remote) {
                        transcript.activate(chatHost, as: presentation, remote: remote)
                    }
                    .onDisappear { transcript.deactivate(chatHost) }
                    .id(key)
            }
        }
        .onChange(of: mode) { peeking = nil }
        .onChange(of: isFocused) { _, focused in
            if !focused { peeking = nil }
        }
        .onDisappear { peeking = nil }
    }

    @ViewBuilder
    private func sessionTUI(_ item: SessionItem, peeking: Bool) -> some View {
        if let surface = item.surface {
            _terminal(item: item, surface: surface, startsSurface: !peeking, isFocused: isFocused && !peeking)
        } else if let message = item.error {
            EmptyState(title: "Session failed to open", machine: message) {
                if let action = item.record.action {
                    Button(action.label) { sessions.showSessionMode(.tui, in: pane, workspace: workspace) }
                        .help(action.help)
                        .accessibilityIdentifier("session-open-here-\(item.id)")
                }
            }
        } else {
            SessionOpeningView(screen: item.lastScreen)
        }
    }

    private func terminalSwitcher(_ model: SessionChatModel, session: TranscriptSession,
                                  switcher: SessionChatActions.ModelSwitcher) -> some View {
        HStack(spacing: Spacing.sm) {
            HarnessModelSwitcherView(model: model, session: session, switcher: switcher, connected: true,
                                     compact: compactTerminalSwitcher)
            HarnessModelSwitchFeedback(model: model).lineLimit(1)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, Spacing.sm)
        .frame(height: 28)
        .background(theme.palette.stage)
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compactTerminalSwitcher = $0 }
        .accessibilityIdentifier("terminal-model-dock")
    }

    private func chat(_ transcript: SessionTranscriptStore, item: SessionItem?, key: SessionTranscriptKey,
                      hostSession: TranscriptSession?, showsComposer: Bool, checkout: WorkspaceIdentity?,
                      task: RoadmapTask?, taskId: String?, switcher: SessionChatActions.ModelSwitcher?) -> some View {
        let report = item?.record.programStatus?.summary
        let trackerPrefixes = (task?.task.identifier)
            .flatMap { $0.split(separator: "-").first }.map { Set([String($0)]) } ?? []
        let referencePlace = item?.record.workspace?.identity ?? pane.content.location ?? checkout
        let directory = localChatDirectory(checkout)
        let remoteMachine = key.machineId.flatMap { $0 == workspace.localMachineId ? nil : $0 }
        let work = item?.record.workId ?? task.map { WorkId($0.runtime?.workId ?? $0.id) }
        let reported = work.flatMap { atlas?.projection.checkpoint(for: $0) }
        let checkpoint = reported?.value
        let checkpointReply: SessionChatActions.CheckpointReply? = if let atlas, let work, let machine = reported?.machine {
            { request, id in try await atlas.reply(request, work: work, machine: machine, requestID: id) }
        } else {
            nil
        }
        // The Session or Work owner can change while this draft is open.
        func currentLocalDirectory() -> String? {
            let record = sessions.sessions.first(where: { $0.id == key.sessionId })?.record
            guard hostSession?.isHeadless == true || record != nil else { return nil }
            return localChatDirectory(chatCheckout(hostSession?.isHeadless == true ? nil : record,
                                                    task: taskId.flatMap(context.task)))
        }

        let attachImage: SessionChatActions.AttachImage?
        let runShell: SessionChatActions.RunShell?
        if let directory {
            attachImage = { payload in
                guard currentLocalDirectory() == directory else {
                    throw RegistryQueryError("Image paste needs a local checkout.")
                }
                let attachment = try await payload.save(in: directory)
                guard currentLocalDirectory() == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed while saving the image.")
                }
                return attachment
            }
            runShell = { command in
                guard currentLocalDirectory() == directory else {
                    throw RegistryQueryError("The Session’s local checkout changed. Use the Shell tab (⌃`).")
                }
                return try await ChatShellRunner.run(command, directory: directory)
            }
        } else {
            if remoteMachine != nil || key.task != nil {
                attachImage = { [weak transcript] payload in
                    guard let transcript else { throw RegistryQueryError("The Session closed.") }
                    guard transcript.model.awaitingFirstLive == nil else {
                        throw RegistryQueryError("Wait for the Machine to wake before attaching images.")
                    }
                    return try await payload.upload(session: key.sessionId, task: key.task,
                                                    machine: remoteMachine, using: sessions.query)
                }
            } else {
                attachImage = nil
            }
            runShell = nil
        }
        return VStack(spacing: 0) {
            if let failure = transcript.pagingFailure {
                FailureLine("Could not load more transcript.", machine: failure).padding(Spacing.sm)
            }
            SessionChatView(model: transcript.model, actions: SessionChatActions(
                steer: { [weak transcript] body, requestID, delivery in
                    guard let transcript else { throw SessionChatModel.SteerRejected("The Session closed.") }
                    return try await transcript.steer(body: body, requestID: requestID, delivery: delivery)
                },
                loadEarlier: { Task { await transcript.loadEarlier() } },
                loadMore: { key in Task { await transcript.loadMore(key) } },
                retry: transcript.retry,
                openTerminal: item.map { _ in { sessions.showSessionMode(.tui, in: pane, workspace: workspace) } },
                openReference: { reference in Task { await openChatReference(reference, at: referencePlace) } },
                openDeepLink: { url in Task { await openTerminalLink(.work(url), at: referencePlace) } },
                reviewComments: taskId == nil ? nil : workspace.reviewComments,
                readPage: taskId.map { id in
                    { path, maxBytes in
                        try await sessions.query.taskFile(issue: task?.runtime?.workId ?? id, path: path, maxBytes: maxBytes)
                    }
                },
                openPage: { path in
                    Task {
                        do {
                            guard let taskId else { return }
                            let place = try workspace.filesPlace(taskId: taskId, task: task, location: referencePlace)
                            let snapshot = try await sessions.query.taskFile(issue: place.taskId, path: path)
                            try await workspace.revealFile(snapshot, at: place, query: sessions.query)
                            onEnter?()
                        } catch is CancellationError {
                        } catch {
                            context.notices().post(Notice(error.localizedDescription))
                        }
                    }
                },
                readTurnDiffs: {
                    try await sessions.query.sessionTurnDiffs(session: key.sessionId, task: key.task,
                                                            machine: key.machineId)
                },
                readPatch: taskId.map { id in
                    { before, after in
                        try await sessions.query.taskDiff(issue: task?.runtime?.workId ?? id, path: nil,
                                                          base: before, head: after)
                    }
                },
                commands: { context.chatCommands(pane) },
                completions: { trigger in
                    switch trigger.kind {
                    case .file:
                        return await chatCompletions.files(matching: trigger.query, task: task?.runtime?.workId ?? taskId,
                                                           checkout: checkout, query: sessions.query)
                    case .work:
                        return SessionChatCompletions.work(matching: trigger.query, items: context.chatWorkItems())
                    case .skill:
                        guard let checkout, directory != nil else {
                            return ChatCompletions([], note: "Skill completion needs a local checkout.")
                        }
                        return await chatCompletions.skills(matching: trigger.query, checkout: checkout)
                    }
                },
                completionCheckout: checkout,
                attachImage: attachImage,
                runShell: runShell,
                shellUnavailable: chatShellUnavailable(checkout, task: task),
                modelSwitcher: switcher,
                checkpointReply: checkpointReply,
                forkTurn: { afterOID in try await sessions.query.forkTurn(session: key.sessionId, afterOID: afterOID) }
            ), session: hostSession, waitingInTerminal: report?.state == .blocked ? report?.displayText : nil,
                referencePrefixes: trackerPrefixes, showsComposer: showsComposer, checkpoint: checkpoint,
                checkpointShortcuts: isFocused)
            .environment(\.extendsDiffSelection, { NSEvent.modifierFlags.contains(.shift) })
        }
        .simultaneousGesture(TapGesture().onEnded { focusPane() })
    }

    private func chatCheckout(_ record: SessionRecord?, task: RoadmapTask?) -> WorkspaceIdentity? {
        guard let record else {
            guard let place = workspace.location, task?.ownerMachineId == nil || task?.ownerMachineId == place.machineId
            else { return nil }
            return place
        }
        let place = record.workspace?.identity
        let machine = task?.ownerMachineId ?? workspace.owner ?? place?.machineId ?? pane.content.location?.machineId
        guard let machine else { return nil }
        let directory = place?.machineId == machine && record.workspace?.unavailable == nil ? place?.worktree : nil
        return WorkspaceIdentity(machineId: machine, worktree: directory ?? "")
    }

    private func localChatDirectory(_ checkout: WorkspaceIdentity?) -> String? {
        guard let checkout, checkout.machineId == workspace.localMachineId, checkout.worktree.hasPrefix("/") else { return nil }
        var directory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: checkout.worktree, isDirectory: &directory), directory.boolValue else { return nil }
        return checkout.worktree
    }

    private func chatShellUnavailable(_ checkout: WorkspaceIdentity?, task: RoadmapTask?) -> String {
        if let machine = checkout?.machineId, machine != workspace.localMachineId {
            let label = task?.ownerMachineId == machine ? task?.runtime?.owner?.machine.label : nil
            return "Checkout is on \(label ?? machine). Use the Shell tab (⌃`)."
        }
        return "Local checkout is unavailable. Use the Shell tab (⌃`)."
    }

    @ViewBuilder
    private var companionContent: some View {
        switch pane.content {
        case .session:
            ConversationPlaceholder(workspace: workspace, context: context)
        case .shell where !workspace.canOpenTerminals && pane.content.selectedShell != nil:
            Button("Open shell") {
                focusPane()
                workspace.visit()
            }
        case .shell:
            VStack(spacing: 0) {
                if let tab = pane.content.selectedShell,
                          let location = tab.location, let terminal = tab.terminal {
                    if workspace.notStartedShells.contains(tab.id) {
                        EmptyState(title: "Not started", sentence: "This Task has no checkout on its Machine yet.") {
                            Button("Reconnect") { workspace.reconnectShell(tab) }
                            Button("New Shell") { do { try workspace.newShell() } catch { paneFailed(error) } }
                        }
                    } else if workspace.disconnectedShells.contains(tab.id) {
                        VStack {
                            if let screen = workspace.shellScreens[tab.id] {
                                ScrollView { Text(screen).font(Typography.mono).textSelection(.enabled) }
                            }
                            Text("Shell attachment ended. Reconnect checks the same execution; New Shell starts fresh.")
                            Button("Reconnect") { workspace.reconnectShell(tab) }
                            Button("New Shell") { do { try workspace.newShell() } catch { paneFailed(error) } }
                        }
                    } else if let command = try? workspace.shellAttachment(tab) {
                        GhosttyTerminalView(
                            repository: sessions.repoPath,
                            workingDirectory: NSHomeDirectory(),
                            argv: command,
                            terminal: terminal,
                            surfacePool: sessions.surfaces,
                            isFocused: isFocused,
                            onFocus: focusPane,
                            onOpenLink: { await openTerminalLink($0, at: location) }
                        )
                        .id(tab.id)
                    } else {
                        Text("Retained shell is not attached. Add a new shell to start another process.")
                    }
                } else {
                    Text("Shell location is unavailable. Add a new shell in this Work.")
                }
            }
        case .browser(let taskId, _, _, let location):
            VStack(spacing: 0) {
                switch pane.content.selectedBrowserTab {
                case .graphLog:
                    context.graphLog?(taskId, location, { workspace.showBrowser(.files, from: pane) })
                        .id(pane.incarnation)
                        .background(PaneFocusTarget(isFocused: isFocused))
                        .simultaneousGesture(TapGesture().onEnded { focusPane() })
                case .files, .changes:
                    let task = context.task(taskId)
                    switch Result(catching: { try workspace.files(for: pane.content, task: task, query: sessions.query, follow: false) }) {
                    case .success(let files) where files.notStarted:
                        EmptyState(title: "Not started", sentence: "This Task has no checkout on its Machine yet.") {
                            Button("Retry") { Task { await files.retry() } }
                        }
                    case .success(let files):
                        TaskFilesView(store: files, checkoutBase: task?.reference.workspace?.baseCommit, docked: filesDocked, task: task,
                            graph: task.flatMap { context.graph($0.id) }, isFocused: isFocused, addToConversation: conversationInput())
                            .background(PaneFocusTarget(isFocused: isFocused, searching: files.filePicker != nil || files.find != nil))
                            .task(id: pane.content.selectedBrowserTab?.id) {
                                // A tab names its own comparison, never one Graph step's.
                                files.diffReview.showStep(nil)
                                if case .changes(let comparison) = pane.content.selectedBrowserTab {
                                    files.diffReview.comparison = comparison
                                    files.page = .changes
                                } else if files.diffReview.comparison != .workingTree(base: "parent") {
                                    files.diffReview.comparison = .workingTree(base: "parent")
                                }
                            }
                            .simultaneousGesture(TapGesture().onEnded { focusPane() })
                    case .failure(let error as TaskNotStarted):
                        EmptyState(title: error.localizedDescription)
                    case .failure(let error):
                        EmptyState(title: "Files did not open", machine: error.localizedDescription)
                    }
                case .task:
                    context.taskContent?(taskId, location)
                case .url(let id, let url):
                    BrowserPageView(pages: workspace.pages, id: id, url: url,
                                    isFocused: isFocused, onFocus: focusPane).id(id)
                case nil:
                    EmptyState(title: "Nothing open", sentence: "Open this Task’s Files or Graph processes.") {
                        Button("Files") { workspace.showBrowser(.files, from: pane) }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func _terminal(item: SessionItem, surface: SessionRecord, startsSurface: Bool, isFocused: Bool) -> some View {
        if let location = pane.content.location, surface.workspace?.identity == location,
           let terminal = pane.terminal {
            GhosttyTerminalView(
                repository: sessions.repoPath,
                workingDirectory: sessions.presentationDirectory(for: surface, checkout: location.worktree),
                argv: item.record.openArgv,
                terminal: terminal,
                surfacePool: sessions.surfaces,
                startsSurface: startsSurface,
                isFocused: isFocused,
                onSurfaceCreated: {
                    Perf.agentInput("surface_created", session: item.id)
                    sessions.beginPaneLoad(item.id)
                },
                onSurfaceFailed: { reason in
                    sessions.recordPaneFailure(item, reason: reason)
                },
                onFocus: focusPane,
                onOpenLink: { await openTerminalLink($0, at: location) }
            )
            .background(theme.terminal.background.color)
            .id(item.launchId)
        } else {
            EmptyState(title: "Session location unavailable")
        }
    }

    func openTerminalLink(_ link: TerminalHyperlink, at location: WorkspaceIdentity?) async {
        let notices = context.notices()
        do {
            switch link {
            case .defaultApp(let url):
                if !NSWorkspace.shared.open(url) { notices.post(Notice("No app could open the link.")) }
            case .externalScheme(let url):
                externalLink = ExternalLinkConfirmation(url: url, notices: notices)
            case .work(let url):
                guard let open = context.openWorkLink else {
                    throw RegistryQueryError("This window cannot open Work links.")
                }
                try await open(url)
            case .file(let file):
                guard let location else { throw RegistryQueryError("The Session’s checkout is unavailable.") }
                try await openTerminalFile(file, at: location)
            case .refused(let reason):
                notices.post(Notice(reason))
            }
        } catch is CancellationError {
            return
        } catch {
            notices.post(Notice(error.localizedDescription))
        }
    }

    private func openChatReference(_ reference: MarkdownReference, at location: WorkspaceIdentity?) async {
        let notices = context.notices()
        switch reference {
        case .file(let path, let line):
            guard let location else {
                notices.post(Notice("The Session’s checkout is unavailable."))
                return
            }
            await openTerminalLink(Self.chatFile(path, line: line, at: location, localMachine: workspace.localMachineId),
                                   at: location)
        case .task(let id):
            var address = URLComponents()
            address.scheme = "loopflow"
            address.host = URL(fileURLWithPath: sessions.repoPath).lastPathComponent
            address.path = "/task/\(id)"
            address.queryItems = workspace.key.legacy.map { [URLQueryItem(name: "repository", value: $0.repository)] }
            if let url = address.url {
                await openTerminalLink(.work(url), at: location)
            } else {
                notices.post(Notice("No Work link is available for \(id)."))
            }
        case .pullRequest(let number):
            guard let taskId = paneTaskId, let pr = context.task(taskId)?.pr,
                  let published = pr.publication?.github, published.number == number else {
                notices.post(Notice("No pull request link is available for #\(number)."))
                return
            }
            if let head = pr.publication?.presentation?.headSha,
               workspace.showBrowser(.changes(comparison: .pullRequest(number: number, base: pr.baseCommit, head: head)),
                                     from: pane, focus: false) != nil {
                onEnter?()
            } else {
                await openTerminalLink(TerminalHyperlink(target: published.url.absoluteString), at: location)
            }
        }
    }

    static func chatFile(_ path: String, line: Int?, at location: WorkspaceIdentity, localMachine: String?) -> TerminalHyperlink {
        let absolute: String
        if path.hasPrefix("~") {
            guard path.hasPrefix("~/"), location.machineId == localMachine else {
                return .refused("A home-relative file link needs this Mac’s checkout.")
            }
            absolute = (path as NSString).expandingTildeInPath
        } else if path.hasPrefix("/") {
            absolute = path
        } else {
            guard !path.isEmpty, location.worktree.hasPrefix("/") else {
                return .refused("A relative file link needs the Session’s checkout.")
            }
            absolute = location.worktree + (location.worktree.hasSuffix("/") ? "" : "/") + path
        }
        // Keep a literal filename (including # or %) separate from the line
        // fragment, and use the same path validation as terminal hyperlinks.
        var link = URLComponents()
        link.scheme = "file"
        link.host = ""
        link.path = absolute
        link.fragment = line.map { "L\($0)" }
        return TerminalHyperlink(target: link.string)
    }

    private var activeFilesPlace: SessionsWorkspace.FilesPlace? {
        guard let ownTask = workspace.key.taskId,
              case .browser(let taskId, _, _, let location)? = store.browserPane?.content else { return nil }
        let task = context.task(ownTask)
        guard let place = try? workspace.filesPlace(taskId: taskId, task: task, location: workspace.location ?? location),
              let machine = place.machine ?? workspace.localMachineId else { return nil }
        if let owner = task?.ownerMachineId ?? workspace.owner, owner != machine { return nil }
        return place
    }

    private func openTerminalFile(_ file: TerminalHyperlink.File, at location: WorkspaceIdentity) async throws {
        let place = activeFilesPlace
        let destination = try await file.destination(from: location, localMachine: workspace.localMachineId,
                                                     files: place, query: sessions.query)
        switch destination {
        case .document(let url):
            // Reveal in Finder rather than launching by pathname so a replaced or
            // command-bearing document outside the checkout never executes.
            NSWorkspace.shared.activateFileViewerSelecting([url])
        case .checkout(let path, let snapshot):
            // A remote read can finish after the Task moves. Only reveal the
            // file in the checkout the click addressed.
            guard let place, place == activeFilesPlace else {
                throw RegistryQueryError("The Task’s checkout moved before the file could open.")
            }
            let files = workspace.files(at: place, query: sessions.query)
            if let snapshot {
                await files.reconcileDocument(files.document(path), with: snapshot)
                try Task.checkCancellation()
                guard place == activeFilesPlace, files.machine == place.machine, files.cwd == place.cwd else {
                    throw RegistryQueryError("The Task’s checkout moved before the file could open.")
                }
            }
            let filesLocation = WorkspaceIdentity(machineId: location.machineId, worktree: place.cwd)
            guard store.showBrowser(.files, location: filesLocation, focus: false) != nil else {
                throw RegistryQueryError("The Files pane is unavailable.")
            }
            files.openPresentation(.init(path: path, lines: file.lines), reusingSnapshot: snapshot != nil)
            onEnter?()
        }
    }

    /// A pane hosting exactly one conversation is named by that Session;
    /// otherwise the terminal's own title, then the pane kind.
    private var _title: String {
        if let headlessSession { return headlessSession.title }
        if case .shell = pane.content, paneSessions.count == 1, let session = paneSessions.first {
            return session.record.title
        }
        let title = terminalTitle ?? _terminalIdentity.flatMap { sessions.surfaces.title(for: $0) }
        if let title, !title.isEmpty { return title }
        return switch pane.content {
        case .session: item?.record.detail ?? "Workspace"
        case .shell: "Shell"
        case .browser: pane.content.selectedBrowserTab?.title ?? "Browser"
        }
    }

    private var stripTitle: String {
        if let headlessSession {
            let live = SessionTranscriptKey(pane: pane, workspace: workspace).flatMap { transcripts.store(for: $0)?.model.session }
            return ProgramStatusReport.displaySafe(live?.headlessTitle ?? headlessSession.title)
        }
        return pane.content.kind == .shell ? "Shell" : workspace.title
    }

    private var showsContext: Bool {
        !context.showsSidebar() && (workspace.key.taskId == nil || pane.content.location != workspace.location)
    }

    private var _programStatusSurface: ProgramStatusSurface? {
        _terminalIdentity.flatMap { sessions.surfaces.programStatus(for: $0) }
    }

    private var _programStatus: ProgramStatusRecords? {
        if case .session = pane.content { return item?.record.programStatus }
        if let id = _programStatusSurface?.sessionId {
            return sessions.sessions.first { $0.id == id }?.record.programStatus
        }
        return _programStatusSurface?.snapshot
    }

    private var _terminalIdentity: TerminalIdentity? {
        switch pane.content {
        case .session:
            item?.surface.flatMap { record in
                guard record.workspace?.identity == pane.content.location else { return nil }
                return pane.terminal
            }
        case .shell:
            pane.terminal
        case .browser:
            nil
        }
    }
}

private struct ExternalLinkConfirmation: Identifiable {
    let url: URL
    let notices: NoticeCenter
    var id: URL { url }
}

private struct TerminalExternalLinkSheet: View {
    let link: ExternalLinkConfirmation
    @Environment(\.dismiss) private var dismiss
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            Text("Open link in another app?")
                .font(Typography.lede)
            ScrollView {
                Text(link.url.absoluteString)
                    .font(Typography.text)
                    .foregroundStyle(palette.textSecondary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxHeight: 120)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }
                    .buttonStyle(LoopflowButtonStyle())
                    .keyboardShortcut(.cancelAction)
                Button("Open") {
                    dismiss()
                    if !NSWorkspace.shared.open(link.url) { link.notices.post(Notice("No app could open the link.")) }
                }
                .buttonStyle(LoopflowButtonStyle(.accent))
            }
        }
        .padding(Spacing.xl)
        .frame(width: 420)
        .background(palette.background)
    }
}

/// Hover over a pane strip, tracked by an AppKit tracking area so it stays
/// reliable beside a Metal-backed terminal. It never takes a click.
struct PaneHoverRegion: NSViewRepresentable {
    let identifier: String
    let onChange: (Bool) -> Void

    func makeNSView(context: Context) -> TrackingView {
        let view = TrackingView()
        view.identifier = NSUserInterfaceItemIdentifier(identifier)
        view.onChange = onChange
        return view
    }

    func updateNSView(_ view: TrackingView, context: Context) {
        view.onChange = onChange
    }

    final class TrackingView: NSView {
        var onChange: ((Bool) -> Void)?

        override func updateTrackingAreas() {
            super.updateTrackingAreas()
            for area in trackingAreas { removeTrackingArea(area) }
            addTrackingArea(NSTrackingArea(
                rect: bounds, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                owner: self, userInfo: nil
            ))
        }

        override func mouseEntered(with event: NSEvent) { onChange?(true) }
        override func mouseExited(with event: NSEvent) { onChange?(false) }
        override func hitTest(_ point: NSPoint) -> NSView? { nil }
    }
}

/// A focused Chat keeps AppKit's key-up alongside key-down. A shortcut in
/// DesktopActions can only express the downstroke.
struct SessionPanePeekMonitor: NSViewRepresentable {
    let onChange: (Bool) -> Void
    let onHandoff: () -> Bool
    var isCovered: () -> Bool = { false }
    var hasTerminal: Bool

    func makeNSView(context: Context) -> TrackingView { TrackingView() }
    func updateNSView(_ view: TrackingView, context: Context) {
        view.onChange = onChange
        view.onHandoff = onHandoff
        view.isCovered = isCovered
        view.hasTerminal = hasTerminal
    }
    static func dismantleNSView(_ view: TrackingView, coordinator: ()) { view.stop() }

    final class TrackingView: NSView {
        var onChange: ((Bool) -> Void)?
        var onHandoff: (() -> Bool)?
        var isCovered: () -> Bool = { false }
        var hasTerminal = true
        private var monitor: Any?
        private var holding = false

        override func viewWillMove(toWindow window: NSWindow?) {
            super.viewWillMove(toWindow: window)
            stop()
            guard let window else { return }
            for name in [NSWindow.didResignKeyNotification, NSWindow.willBeginSheetNotification] {
                NotificationCenter.default.addObserver(self, selector: #selector(windowInterrupted),
                                                       name: name, object: window)
            }
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .keyUp]) { [weak self] event in
                guard let self else { return event }
                return self.handle(event, from: event.window)
            }
        }

        func handle(_ event: NSEvent, from eventWindow: NSWindow?) -> NSEvent? {
            guard let window, window.acceptsPaneEvent(from: eventWindow), !isCovered() else {
                endHold()
                return event
            }
            let isPeekKey = event.keyCode == 0x32
            if event.type == .keyUp {
                guard isPeekKey, holding else { return event }
                endHold()
                return nil
            }
            if isPeekKey, holding { return nil }
            guard !(window.firstResponder is NSTextView), !(window.firstResponder is NSTextField),
                  event.modifierFlags.intersection([.shift, .control, .option, .command, .function]).isEmpty
            else { return event }
            if !isPeekKey {
                guard !holding, !event.isARepeat, event.charactersIgnoringModifiers == "h" else { return event }
                return onHandoff?() == true ? nil : event
            }
            guard hasTerminal else { return event }
            if !event.isARepeat {
                holding = true
                onChange?(true)
            }
            return nil
        }

        @objc private func windowInterrupted(_ notification: Notification) { endHold() }

        private func endHold() {
            guard holding else { return }
            holding = false
            onChange?(false)
        }

        func stop() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            holding = false
            NotificationCenter.default.removeObserver(self)
        }
    }
}

// Giving AppKit an observation responder prevents clearing terminal focus from
// advancing straight to another visible terminal in the same key-view loop.
private struct PaneFocusTarget: NSViewRepresentable {
    let isFocused: Bool
    var searching = false

    func makeNSView(context: Context) -> FocusView { FocusView() }

    func updateNSView(_ view: FocusView, context: Context) {
        let closedSearch = view.searching && !searching
        if !view.searching, searching, isFocused,
           let previous = view.window?.firstResponder, SessionChatModel.isComposerResponder(previous) {
            view.previousComposer = previous as? NSView
        }
        view.searching = searching
        if closedSearch {
            // SwiftUI removes the search field after updating its siblings.
            let previous = view.previousComposer
            view.previousComposer = nil
            Task { @MainActor [weak view] in
                guard let view, view.focusRequested, !view.searching else { return }
                if let window = view.window, let previous, previous.window === window,
                   window.makeFirstResponder(previous) { return }
                view.applyFocus()
            }
        }
        guard view.focusRequested != isFocused else { return }
        view.focusRequested = isFocused
        view.applyFocus()
    }

    final class FocusView: NSView {
        var focusRequested = false
        var searching = false
        weak var previousComposer: NSView?
        override var acceptsFirstResponder: Bool { focusRequested }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            applyFocus()
        }

        func applyFocus() {
            guard let window else { return }
            if focusRequested {
                if let view = window.firstResponder as? NSView {
                    // The field editor can live outside its text field's subtree.
                    let owner = (view as? NSTextView).flatMap { $0.isFieldEditor ? $0.delegate as? NSView : nil } ?? view
                    let frame = convert(bounds, to: nil)
                    if owner.isDescendant(of: self) || (!owner.visibleRect.isEmpty &&
                        frame.contains(owner.convert(owner.visibleRect, to: nil))) { return }
                }
                window.makeFirstResponder(self)
            } else if window.firstResponder === self {
                window.makeFirstResponder(nil)
            }
        }
    }
}
