// SwiftUI view for embedding Ghostty terminal.
// Uses NSViewRepresentable to bridge the Metal-rendered terminal surface.

import LoopflowDesign
import SwiftUI
import AppKit
import OSLog
import QuartzCore
import Observation
import Loopflow

typealias TerminalLinkAction = @MainActor (TerminalHyperlink) async -> Void

#if GHOSTTY_ENABLED
import GhosttyKit

private let shortcutModifiers: NSEvent.ModifierFlags = [.command, .control, .option, .shift]

enum GhosttyTerminalShortcut {
    case copy, paste, find, useSelectionForFind, cycleWindows

    init?(characters: String?, modifiers: NSEvent.ModifierFlags) {
        switch (modifiers.intersection(shortcutModifiers), characters?.lowercased()) {
        case (.command, "c"): self = .copy
        case (.command, "v"): self = .paste
        case (.command, "f"): self = .find
        case (.command, "e"): self = .useSelectionForFind
        case (.command, "`"), ([.command, .shift], "~"): self = .cycleWindows
        default: return nil
        }
    }

    /// AppKit fires a menu item that requires Shift for the same chord without it:
    /// ⇧⌘↩ Zoom Pane answers ⌘↩ and ⇧⌘E Toggle Browser answers ⌘E. A chord that
    /// no menu item names exactly belongs to the terminal. Enabled and hidden
    /// states don't matter: AppKit validates at dispatch, and a disabled or
    /// hidden item still consumes its chord.
    static func shadowedByShiftedMenuItem(characters: String?, modifiers: NSEvent.ModifierFlags, in menu: NSMenu?) -> Bool {
        let held = modifiers.intersection(shortcutModifiers)
        guard !held.contains(.shift), let key = characters?.lowercased(), !key.isEmpty, let menu else { return false }
        var shifted = false
        func visit(_ menu: NSMenu) -> Bool {
            for item in menu.items {
                var required = item.keyEquivalentModifierMask.intersection(shortcutModifiers)
                // An uppercase equivalent implies Shift.
                if item.keyEquivalent != item.keyEquivalent.lowercased() { required.insert(.shift) }
                if item.keyEquivalent.lowercased() == key {
                    if required == held { return true }
                    if required == held.union(.shift) { shifted = true }
                }
                if let submenu = item.submenu, visit(submenu) { return true }
            }
            return false
        }
        return !visit(menu) && shifted
    }
}

struct GhosttyTerminalView: View {
    let repository: String?
    let workingDirectory: String
    let argv: [String]
    let env: [String: String]
    let terminal: TerminalIdentity
    let surfacePool: GhosttySurfacePool?
    let isFocused: Bool
    let onSurfaceCreated: () -> Void
    let onSurfaceFailed: (String) -> Void
    let onFocus: () -> Void
    let onOpenLink: TerminalLinkAction
    @ObservedObject var manager: GhosttyManager

    init(
        repository: String? = nil,
        workingDirectory: String,
        argv: [String] = [],
        env: [String: String] = [:],
        terminal: TerminalIdentity,
        surfacePool: GhosttySurfacePool? = nil,
        isFocused: Bool = false,
        onSurfaceCreated: @escaping () -> Void = {},
        onSurfaceFailed: @escaping (String) -> Void = { _ in },
        onFocus: @escaping () -> Void = {},
        onOpenLink: @escaping TerminalLinkAction = { _ in },
        manager: GhosttyManager = .shared
    ) {
        self.repository = repository
        self.workingDirectory = workingDirectory
        self.argv = argv
        self.env = env
        self.terminal = terminal
        self.surfacePool = surfacePool
        self.isFocused = isFocused
        self.onSurfaceCreated = onSurfaceCreated
        self.onSurfaceFailed = onSurfaceFailed
        self.onFocus = onFocus
        self.onOpenLink = onOpenLink
        self.manager = manager
    }

    var body: some View {
        GeometryReader { geo in
            GhosttyTerminalRepresentable(
                repository: repository,
                workingDirectory: workingDirectory,
                command: shellCommand,
                terminal: terminal,
                surfacePool: surfacePool,
                isFocused: isFocused,
                onSurfaceCreated: onSurfaceCreated,
                onSurfaceFailed: onSurfaceFailed,
                onFocus: onFocus,
                onOpenLink: onOpenLink,
                size: geo.size,
                manager: manager
            )
        }
    }

    private var shellCommand: String? {
        let command = buildGhosttyShellCommand(argv: argv, env: env)
        // An attachment with no command must never become a local login shell.
        if case .shell = terminal { return command ?? "/usr/bin/false" }
        return command
    }
}

struct GhosttyTerminalRepresentable: NSViewRepresentable {
    let repository: String?
    @Environment(\.isEnabled) private var isEnabled
    let workingDirectory: String
    let command: String?
    let terminal: TerminalIdentity
    let surfacePool: GhosttySurfacePool?
    let isFocused: Bool
    let onSurfaceCreated: () -> Void
    let onSurfaceFailed: (String) -> Void
    let onFocus: () -> Void
    let onOpenLink: TerminalLinkAction
    let size: CGSize
    @ObservedObject var manager: GhosttyManager

    func makeNSView(context: Context) -> GhosttyTerminalMount {
        let view: GhosttyMetalView
        if let surfacePool {
            view = surfacePool.view(for: terminal)
        } else {
            view = GhosttyMetalView(terminal: terminal)
        }
        if case .uninitialized = manager.state {
            manager.initialize()
        }

        view.recordMountLifecycle("make")
        return GhosttyTerminalMount(terminal: view)
    }

    func updateNSView(_ mount: GhosttyTerminalMount, context: Context) {
        let nsView = mount.terminal
        nsView.recordMountLifecycle("update focused=\(isFocused) enabled=\(isEnabled)", host: mount)
        let enabled = isEnabled
        mount.configure = { nsView in
            nsView.measurementRepository = repository
            nsView.workingDirectory = workingDirectory
            nsView.command = command
            nsView.onSurfaceCreated = onSurfaceCreated
            nsView.onSurfaceFailed = onSurfaceFailed
            nsView.onFocus = onFocus
            nsView.onOpenLink = onOpenLink
            let searchHeight = nsView.searchBar.isHidden ? 0 : TerminalSearchBar.height
            nsView.sizeDidChange(CGSize(width: size.width, height: max(0, size.height - searchHeight)))

            if case .ready = manager.state, nsView.surface == nil, !nsView.childExited,
               size.width > 0, size.height > 0 {
                nsView.createSurface(manager: manager)
            }
            if case .failed(let reason) = manager.state { onSurfaceFailed(reason) }
            nsView.updateFocus(isFocused: isFocused, isEnabled: enabled)
        }
        guard nsView.superview === mount else { return }
        mount.configure?(nsView)
    }
}

/// SwiftUI owns each mount; the workspace owns the terminal. Splitting a pane
/// can retire the old representable after its terminal has moved to a new one.
/// Only a mount attached to a window may adopt the terminal: SwiftUI can lay out
/// and discard an off-window replacement without ever displaying it.
final class GhosttyTerminalMount: NSView {
    let terminal: GhosttyMetalView
    var configure: ((GhosttyMetalView) -> Void)?

    init(terminal: GhosttyMetalView) {
        self.terminal = terminal
        super.init(frame: terminal.frame)
        terminal.recordMountLifecycle("mount-created", host: self)
    }

    required init?(coder: NSCoder) { nil }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        terminal.recordMountLifecycle("mount-superview", host: self)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        terminal.recordMountLifecycle("mount-window", host: self)
        guard window != nil else { return }
        configure?(terminal)
        terminal.autoresizingMask = []
        addSubview(terminal)
        addSubview(terminal.searchBar)
        addSubview(terminal.connectionBar)
        needsLayout = true
    }

    override func layout() {
        super.layout()
        guard terminal.superview === self else { return }
        let searchHeight = terminal.searchBar.isHidden ? 0 : min(TerminalSearchBar.height, bounds.height)
        // Connection feedback overlays the retained screen. Showing or clearing
        // it must not resize the provider or move its cursor.
        terminal.frame = NSRect(x: 0, y: 0, width: bounds.width, height: max(0, bounds.height - searchHeight))
        let connectionHeight: CGFloat = terminal.connectionBar.isHidden ? 0 : min(36, terminal.frame.height)
        terminal.connectionBar.frame = NSRect(x: 8, y: terminal.frame.maxY - connectionHeight, width: max(0, bounds.width - 16), height: connectionHeight)
        terminal.layoutConnectionBar()
        terminal.searchBar.frame = NSRect(x: 0, y: terminal.frame.maxY, width: bounds.width, height: searchHeight)
    }
}

/// Retains live terminal views for one repository across navigation and window
/// closure. Its current window mounts the views; different repositories have
/// separate pools because an NSView can only live in one view hierarchy.
/// With a runtime, a Session's terminal can start before any pane mounts it;
/// a pool without one (a headless store) only retains views mounts create.
@MainActor @Observable
final class GhosttySurfacePool {
    private var views: [TerminalIdentity: GhosttyMetalView] = [:]
    @ObservationIgnored private var retiring: [TerminalIdentity: (view: GhosttyMetalView, task: Task<Void, Never>)] = [:]
    @ObservationIgnored private let runtime: GhosttyManager?
    /// The size mounts last gave a terminal; an unmounted start uses it so the
    /// provider lays out for the pane it will appear in.
    @ObservationIgnored var lastMountedSizes: [TerminalIdentity: CGSize] = [:]

    init(runtime: GhosttyManager? = nil) { self.runtime = runtime }

    func view(for id: TerminalIdentity) -> GhosttyMetalView {
        if let existing = views[id] { return existing }
        let view = GhosttyMetalView(terminal: id)
        view.pool = self
        views[id] = view
        return view
    }

    /// Start `argv` in a Session's terminal now, mounted or not. The view later
    /// mounted for this identity adopts the running surface. Nothing starts without
    /// a runtime, a command, or after this view's child exited.
    @discardableResult
    func start(_ id: TerminalIdentity, workingDirectory: String, argv: [String],
               onSurfaceCreated: @escaping () -> Void, onSurfaceFailed: @escaping (String) -> Void) -> Bool {
        guard let runtime, let size = lastMountedSizes[id],
              let command = buildGhosttyShellCommand(argv: argv, env: [:]) else { return false }
        let view = view(for: id)
        guard view.surface == nil, !view.childExited else { return false }
        view.workingDirectory = workingDirectory
        view.command = command
        view.onSurfaceCreated = onSurfaceCreated
        view.onSurfaceFailed = onSurfaceFailed
        if case .uninitialized = runtime.state { runtime.initialize() }
        switch runtime.state {
        case .ready:
            view.sizeDidChange(size)
            view.createSurface(manager: runtime)
            return view.surface != nil
        case .failed(let reason):
            onSurfaceFailed(reason)
            return false
        case .uninitialized, .initializing:
            return false
        }
    }

    /// Type `line` and Enter into a shell, as a person would: at once when its
    /// surface runs, else as the surface's initial input when it starts.
    func submit(_ line: String, terminal id: TerminalIdentity) throws {
        try validateDesktopLiteralText(line)
        let view = view(for: id)
        view.submitted += 1
        if let surface = view.surface {
            ghostty_surface_text(surface, line + "\r", UInt(line.utf8.count + 1))
        } else {
            view.pendingInput = (view.pendingInput ?? "") + line + "\r"
        }
    }

    /// Never allocates a view; a shell without a live surface reports nothing.
    func commandStatus(for id: TerminalIdentity) -> DesktopCommandStatus? {
        guard let view = views[id], view.surface != nil || view.submitted > 0 else { return nil }
        return DesktopCommandStatus(submitted: view.submitted, finished: view.finished, exitStatus: view.lastExitStatus)
    }

    /// Inspection never allocates a view or retires an exited child. The
    /// surface owner supplies its lifetime, independently of pane occurrences.
    func surfaceIncarnation(for id: TerminalIdentity) -> String? {
        guard let view = views[id], view.surface != nil else { return nil }
        return view.programStatus.incarnation.uuidString.lowercased()
    }

    func readText(_ request: DesktopTextRequest, terminal: TerminalIdentity) throws -> DesktopTextResult {
        // Do not use view(for:) or hasSurface: those allocate or schedule cleanup.
        guard let view = views[terminal], view.surface != nil else {
            return .unavailable(reason: .missingSurface)
        }
        guard view.programStatus.incarnation.uuidString.lowercased() == request.surface else {
            throw RegistryQueryError("The terminal surface was replaced. Inspect Desktop again; no text was read.")
        }
        return try view.readText(region: request.region, maxBytes: request.maxBytes)
    }

    func insertText(_ text: String, terminal: TerminalIdentity, surface: String) throws {
        try validateDesktopLiteralText(text)
        let view = try inputView(terminal: terminal, surface: surface)
        _ = view.insertTerminalText(text)
    }

    func sendKey(_ key: DesktopKey, terminal: TerminalIdentity, surface: String) throws {
        let view = try inputView(terminal: terminal, surface: surface)
        view.sendTerminalKey(key)
    }

    private func inputView(terminal: TerminalIdentity, surface incarnation: String) throws -> GhosttyMetalView {
        // Never allocate, clean up, acquire a client, or fall back to focus.
        guard let view = views[terminal], let surface = view.surface else {
            throw RegistryQueryError("The retained pane has no native surface; no input was sent.")
        }
        guard view.programStatus.incarnation.uuidString.lowercased() == incarnation else {
            throw RegistryQueryError("The terminal surface was replaced. Inspect Desktop again; no input was sent.")
        }
        guard !view.childExited, !ghostty_surface_process_exited(surface) else {
            throw RegistryQueryError("The terminal child exited; no input was sent or client reopened.")
        }
        guard view.connectionAcceptsInput else {
            throw RegistryQueryError("Session input is paused or held by another viewer; no input was sent.")
        }
        guard !view.hasMarkedText() else {
            throw RegistryQueryError("The terminal has an active input-method composition; finish it before sending input.")
        }
        return view
    }

    func programStatus(for id: TerminalIdentity) -> ProgramStatusSurface? {
        views[id]?.programStatus
    }

    func associateProgramStatus(_ records: [SessionRecord]) {
        for view in views.values {
            let marker = view.terminalMarker
            if case .session(let id, _) = view.terminal {
                if let record = records.first(where: {
                    $0.id == id && $0.workspace?.machineId == view.terminal.machineId
                }) {
                    view.observeSessionForMeasurements(record)
                    view.programStatus.associate(sessionId: id,
                        provider: SessionProviderReading(record: record, terminal: marker))
                }
                continue
            }
            let matches = records.compactMap { record -> (SessionRecord, SessionProviderReading)? in
                guard record.workspace?.machineId == view.terminal.machineId,
                      let provider = SessionProviderReading(record: record, terminal: marker)
                else { return nil }
                return (record, provider)
            }
            let match = matches.count == 1 ? matches[0] : nil
            view.observeSessionForMeasurements(match?.0)
            view.programStatus.associate(
                sessionId: match?.0.id,
                provider: match?.1
            )
        }
    }

    func ownsCopyConfirmation(_ notification: Notification, terminal: TerminalIdentity) -> Bool {
        guard let source = notification.object as? UUID, let view = views[terminal] else { return false }
        return view.programStatus.incarnation == source
    }

    func connectionReading(for id: TerminalIdentity) -> ServerConnectionReading? {
        views[id]?.connectionReading
    }

    func title(for id: TerminalIdentity) -> String? {
        views[id]?.terminalTitle
    }

    /// True only while the surface's child is still running. A provider killed
    /// from another client leaves the surface displaying an exit banner; that
    /// must not read as live, and the dead surface is freed so an explicit
    /// reopen relaunches.
    func hasSurface(_ id: TerminalIdentity) -> Bool {
        guard let view = views[id], let surface = view.surface else { return false }
        if ghostty_surface_process_exited(surface) {
            Task { @MainActor in view.handleSurfaceClose() }
            return false
        }
        return true
    }

    /// Drops a view whose child exited so a later reopen mints a fresh view
    /// instead of reviving a dead one.
    func discard(_ view: GhosttyMetalView) {
        guard views[view.terminal] === view else { return }
        views.removeValue(forKey: view.terminal)
        lastMountedSizes.removeValue(forKey: view.terminal)
    }

    func enterTerminal(_ id: TerminalIdentity, from model: SessionChatModel) {
        view(for: id).enterTerminal(from: model)
    }

    func returnToChat(_ id: TerminalIdentity, model: SessionChatModel) {
        if let view = views[id] { view.returnToChat(model) }
        else { model.returnToChat(offset: nil, atBottom: false) { nil } }
    }

    func screen(_ id: TerminalIdentity) -> String? {
        guard let view = views[id], case .available(let text, _) = try? view.readText(region: .screen, maxBytes: 16384) else { return nil }
        return text
    }

    func retirement(of id: TerminalIdentity) -> Task<Void, Never>? { retiring[id]?.task }

    /// Leaving a pane detaches its lf relay (Ctrl+]) before freeing the surface,
    /// so the Session owner records a deliberate leave without waiting for
    /// connection-loss detection across SSH. Refresh awaits retirement before
    /// preparing a replacement, so the old viewer cannot block it with Busy.
    @discardableResult
    func release(_ id: TerminalIdentity) -> Task<Void, Never>? {
        lastMountedSizes.removeValue(forKey: id)
        guard let view = views.removeValue(forKey: id) else { return retiring[id]?.task }
        view.updateFocus(isFocused: false, isEnabled: false)
        guard view.detachRelay() else {
            view.destroySurface()
            return retiring[id]?.task
        }
        let previous = retiring[id]?.task
        let task = Task<Void, Never> { [weak self] in
            await previous?.value
            try? await Task.sleep(for: .milliseconds(500))
            view.destroySurface()
            if self?.retiring[id]?.view === view { self?.retiring.removeValue(forKey: id) }
        }
        retiring[id] = (view, task)
        return task
    }

    /// Begin ordinary leave for every attached relay before the app exits.
    func detachForQuit() {
        for view in views.values { _ = view.detachRelay() }
    }

    var hasRunningRelays: Bool {
        views.values.contains { view in
            guard let surface = view.surface else { return false }
            return !ghostty_surface_process_exited(surface)
        }
    }

    func clearFocus() {
        for view in views.values { view.updateFocus(isFocused: false, isEnabled: false) }
    }

    func focus(_ id: TerminalIdentity) {
        views[id]?.requestFocus()
    }
}

// MARK: - GhosttyMetalView

/// Space between the pane edge and the terminal grid, in points. Ghostty lays
/// the grid out from the top-left with this padding; block overlays and
/// pointer rows use the same numbers.
enum GhosttyTerminalPadding {
    static let x: CGFloat = 12
    static let y: CGFloat = 8
}

func ghosttyViewportRow(
    at point: CGPoint,
    bounds: CGRect,
    rows: Int,
    cellHeight: CGFloat
) -> Int? {
    guard rows > 0, cellHeight > 0 else { return nil }
    let distanceFromTop = bounds.height - point.y - GhosttyTerminalPadding.y
    guard distanceFromTop >= 0, distanceFromTop < CGFloat(rows) * cellHeight else { return nil }
    return Int(distanceFromTop / cellHeight)
}

/// The full-width band covering a block's rows. Under the Loopflow prompt a
/// blank row precedes every header; each edge that borders one moves half a
/// row down, so the gap is shared evenly by the blocks on either side.
func ghosttyCommandBlockFrame(
    _ block: GhosttyCommandBlockLayout,
    bounds: CGRect,
    cellHeight: CGFloat,
    blankRowAbove: Bool = false,
    blankRowBelow: Bool = false
) -> CGRect {
    let origin = bounds.height - GhosttyTerminalPadding.y
    let top = origin - (CGFloat(block.startRow) + (blankRowAbove ? 0.5 : 0)) * cellHeight
    let bottom = origin - (CGFloat(block.endRow + 1) + (blankRowBelow ? 0.5 : 0)) * cellHeight
    return CGRect(x: 0, y: bottom, width: bounds.width, height: max(0, top - bottom))
}

/// Where a header row's text is drawn: on its row, at the grid's left edge.
func ghosttyBlockHeaderFrame(row: Int, bounds: CGRect, cellHeight: CGFloat) -> CGRect {
    CGRect(
        x: GhosttyTerminalPadding.x,
        y: bounds.height - GhosttyTerminalPadding.y - CGFloat(row + 1) * cellHeight,
        width: max(0, bounds.width - 2 * GhosttyTerminalPadding.x),
        height: cellHeight
    )
}

/// Gutter accents only. Ghostty composes cell backgrounds before text contrast.
func ghosttyCommandBlockAccent(block: GhosttyCommandBlockLayout, hovered: Bool, palette: LoopflowPalette) -> NSColor {
    // A selected failure retains its renderer background and neutral gutter.
    NSColor(block.selected ? palette.selectionEdge : block.failed ? palette.failure : hovered ? palette.textSecondary : .clear)
}

/// A right-click on the selected block opens the menu for that block. Ghostty
/// would select the word under the pointer instead, which ends the block
/// selection; a press inside a text selection it already leaves alone.
func ghosttyRightClickKeepsBlock(row: Int?, blocks: [GhosttyCommandBlockLayout]) -> Bool {
    guard let row else { return false }
    return blocks.contains { $0.selected && $0.contains(row) }
}

@MainActor
final class GhosttyMetalView: NSView, @preconcurrency NSTextInputClient {
    /// Bounded debug evidence for a pooled surface moving between SwiftUI mounts.
    private(set) var mountLifecycle: [String] = []
    private var lastMountObservation: String?

    func recordMountLifecycle(_ event: String, host: NSView? = nil) {
        #if DEBUG
        func identity(_ view: NSView?) -> String {
            guard let view else { return "nil" }
            return "\(type(of: view))@\(ObjectIdentifier(view))"
        }
        let host = host ?? superview
        let parents = sequence(first: host?.superview, next: { $0?.superview })
            .prefix(4).map { identity($0) }.joined(separator: "/")
        let observation = "\(event) host=\(identity(host)) owner=\(identity(superview)) hostWindow=\(host?.window?.windowNumber.description ?? "nil") window=\(window?.windowNumber.description ?? "nil") parents=\(parents) frame=\(frame)"
        guard observation != lastMountObservation else { return }
        lastMountObservation = observation
        mountLifecycle.append("\(ProcessInfo.processInfo.systemUptime): \(observation)")
        if mountLifecycle.count > 48 { mountLifecycle.removeFirst(mountLifecycle.count - 48) }
        #endif
    }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        recordMountLifecycle("terminal-superview")
    }

    var workingDirectory: String = ""
    var command: String?
    let terminal: TerminalIdentity
    var onSurfaceCreated: () -> Void = {}
    var onSurfaceFailed: (String) -> Void = { _ in }
    var onFocus: () -> Void = {}
    var onOpenLink: TerminalLinkAction = { _ in }
    private var hoveredLink: (target: String, refusal: String?)?
    var hoveredLinkFeedback: String? { hoveredLink?.refusal ?? hoveredLink?.target }
    private var mouseShapeCursor = NSCursor.arrow
    var terminalCursor: NSCursor {
        guard let hoveredLink else { return mouseShapeCursor }
        return hoveredLink.refusal == nil ? .pointingHand : .operationNotAllowed
    }
    weak var pool: GhosttySurfacePool?
    /// Typed into the surface when it starts (`lf desktop run` before the tab is drawn).
    var measurementRepository: String?
    private let measurementOwner = UUID()
    private var responseObservation: ResponseVisibility?
    private var measuredSession: SessionRecord?
    private var lastResponseCheck: CFTimeInterval = 0

    func observeSessionForMeasurements(_ record: SessionRecord?) {
        measuredSession = record
    }

    var pendingInput: String?
    private(set) var scrollbar: (total: Int, offset: Int, visible: Int)?
    private weak var pendingChatPlace: SessionChatModel?
    /// Lines `lf desktop run` submitted, and commands the shell reported finished.
    var submitted = 0
    var finished = 0
    var lastExitStatus: Int?
    /// Set when the surface's child ended; blocks implicit relaunch — reopening
    /// a Session or shell is an explicit action that mints a fresh view.
    private(set) var childExited = false
    let programStatus = ProgramStatusSurface()
    var terminalMarker: String {
        switch terminal {
        case .shell(let id, _, _): id
        case .session: programStatus.incarnation.uuidString.lowercased()
        }
    }
    var terminalTitle: String?
    private var retainedSearchBar: TerminalSearchBar?
    var searchBar: TerminalSearchBar {
        if let retainedSearchBar { return retainedSearchBar }
        let bar = TerminalSearchBar(terminal: self)
        retainedSearchBar = bar
        return bar
    }
    private(set) var copyConfirmation: String?
    private var copyDismissal: Task<Void, Never>?
    nonisolated(unsafe) var surface: ghostty_surface_t? {
        // A new surface may reuse a freed address; it starts with nothing applied.
        didSet { if surface != oldValue { appliedScale = nil; appliedSize = nil; appliedFeedback = nil; appliedFocus = nil } }
    }

    private nonisolated(unsafe) var displayLink: CADisplayLink?
    private var trackingArea: NSTrackingArea?
    private var hoverModifierMonitor: Any?
    private var theme = GhosttyManager.shared.theme
    private nonisolated(unsafe) var themeObserver: NSObjectProtocol?
    private var _markedRange = NSRange(location: NSNotFound, length: 0)
    private var _selectedRange = NSRange(location: 0, length: 0)
    private var pendingCommandTimestamp: TimeInterval?
    // AppKit can call insertText several times while interpreting one key.
    private var keyText: String?
    private var dropHighlight: NSView?
    private let commandBlockOverlay = CALayer()
    private var commandBlocks: [GhosttyCommandBlockLayout] = []
    /// Header text by viewport row, read from the terminal on each refresh.
    private var blockHeaders: [Int: String] = [:]
    /// Set once this shell has shown a Loopflow header: its prompts start
    /// with a blank row, which block edges then share.
    private var promptHasBlankRow = false
    private var hoveredRow: Int?
    /// Where the left button went down, until a drag moves away from it.
    private var clickOrigin: CGPoint?
    private var lastCommandBlockRefresh: CFTimeInterval = 0
    private var focusRequested = false
    private var inputEnabled = true
    private var serverConnection: ServerConnection?
    private var connectionReadonly = false
    var connectionReading: ServerConnectionReading? { serverConnection?.reading }
    var connectionAcceptsInput: Bool { serverConnection?.reading.acceptsInput ?? true }
    let connectionLabel = NSTextField(labelWithString: "")
    lazy var retryConnection = NSButton(title: "Retry connection", target: self, action: #selector(retryServerConnection))
    lazy var connectionBar: NSView = {
        let bar = NSView()
        bar.isHidden = true
        bar.wantsLayer = true
        connectionLabel.lineBreakMode = .byTruncatingTail
        bar.addSubview(connectionLabel)
        bar.addSubview(retryConnection)
        return bar
    }()

    /// A relay's close reason can run longer than the pane: the message
    /// truncates so Retry connection stays beside it, inside the bar.
    func layoutConnectionBar() {
        let bounds = connectionBar.bounds
        let button = retryConnection.isHidden ? .zero : retryConnection.fittingSize
        let reserved = button.width > 0 ? button.width + 8 : 0
        let label = connectionLabel.fittingSize
        let labelWidth = min(label.width, max(0, bounds.width - reserved))
        connectionLabel.frame = NSRect(x: 0, y: (bounds.height - label.height) / 2, width: labelWidth, height: label.height)
        retryConnection.frame = NSRect(x: labelWidth + (button.width > 0 ? 8 : 0), y: (bounds.height - button.height) / 2,
                                       width: button.width, height: button.height)
    }

    @objc private func retryServerConnection() {
        serverConnection?.retry()
    }

    private func showConnection(_ reading: ServerConnectionReading) {
        let readonly = !reading.acceptsInput
        let becameUsable = connectionReadonly && !readonly
        if surface != nil, connectionReadonly != readonly {
            performBinding("toggle_readonly")
            connectionReadonly = readonly
        }
        connectionLabel.stringValue = reading.title ?? ""
        connectionLabel.toolTip = reading.title
        connectionBar.isHidden = reading.title == nil
        retryConnection.isHidden = !(serverConnection?.canRetry ?? false)
        superview?.needsLayout = true
        if becameUsable {
            syncChatPlace()
            restoreInputFocus()
        }
    }

    private func restoreInputFocus() {
        guard focusRequested, retainedSearchBar?.isHidden != false,
              !hasMarkedText(), let window,
              window.firstResponder == nil || window.firstResponder === window || window.firstResponder === self,
              requestFocus() else { return }
        syncSurfaceFocus()
        recordInputReadiness()
    }

    /// Ghostty sees focus only while this view is first responder in the key
    /// window. A held Session's relay turns the resulting focus reports into
    /// `focus` requests, so the view the person is looking at sizes the terminal.
    private func syncSurfaceFocus(firstResponder: Bool? = nil) {
        guard let surface else { return }
        let focused = (firstResponder ?? (window?.firstResponder === self)) && window?.isKeyWindow == true
        if let applied = appliedFocus, applied.surface == surface, applied.focused == focused { return }
        appliedFocus = (surface, focused)
        ghostty_surface_set_focus(surface, focused)
    }

    @objc private func windowKeyChanged(_ notification: Notification) {
        guard let window, notification.object as? NSWindow === window else { return }
        syncSurfaceFocus()
        // ⌘ is often released in the app a click just activated.
        if !window.isKeyWindow { clearLinkHover() }
    }

    /// Last values sent to the current surface. SwiftUI calls updateNSView on every
    /// parent render; unchanged size, scale and feedback must not reach Ghostty.
    private nonisolated(unsafe) var appliedScale: (surface: ghostty_surface_t, scale: CGFloat)?
    private nonisolated(unsafe) var appliedSize: (surface: ghostty_surface_t, width: UInt32, height: UInt32)?
    private nonisolated(unsafe) var appliedFeedback: (surface: ghostty_surface_t, visible: Bool, reduceMotion: Bool)?
    private nonisolated(unsafe) var appliedFocus: (surface: ghostty_surface_t, focused: Bool)?
    /// Open from a key press until the next display-link draw.
    private var keyToDraw: OSSignpostIntervalState?

    init(terminal: TerminalIdentity, frame frameRect: NSRect = .zero) {
        self.terminal = terminal
        super.init(frame: frameRect)
        if case .session(let id, _) = terminal {
            programStatus.associate(sessionId: id, provider: nil)
        }
        setupView()
        themeObserver = NotificationCenter.default.addObserver(forName: .loopflowThemeChanged, object: nil, queue: .main) { [weak self] notification in
            guard let theme = notification.object as? ThemeDefinition else { return }
            MainActor.assumeIsolated { self?.applyTheme(theme) }
        }
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(updateFeedbackPreferences),
            name: NSWorkspace.accessibilityDisplayOptionsDidChangeNotification, object: nil)
        NotificationCenter.default.addObserver(self, selector: #selector(updateFeedbackPreferences),
            name: NSWindow.didChangeOcclusionStateNotification, object: nil)
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            NotificationCenter.default.addObserver(self, selector: #selector(windowKeyChanged), name: name, object: nil)
        }
    }

    required init?(coder: NSCoder) {
        // Terminal identity comes from its application owner, never a nib.
        return nil
    }

    private func setupView() {
        wantsLayer = true
        layerContentsRedrawPolicy = .onSetNeedsDisplay
        autoresizingMask = [.width, .height]
        registerForDraggedTypes(ghosttyDropTypes)
        applyTheme(theme)
    }

    private func applyTheme(_ theme: ThemeDefinition) {
        self.theme = theme
        appearance = NSAppearance(named: theme.isDark ? .darkAqua : .aqua)
        searchBar.applyTheme(theme)
        layer?.backgroundColor = theme.terminal.background.nsColor.cgColor
        connectionBar.layer?.backgroundColor = theme.terminal.background.nsColor.cgColor
        dropHighlight?.layer?.borderColor = NSColor(theme.palette.keyboardFocus).cgColor
        dropHighlight?.layer?.backgroundColor = NSColor(theme.palette.keyboardFocus).withAlphaComponent(0.08).cgColor
        renderCommandBlocks()
        needsDisplay = true
    }

    func createSurface(manager: GhosttyManager) {
        guard surface == nil, !childExited else { return }

        let surfaceCommand: String?
        if case .session = terminal, let command {
            let connection = ServerConnection()
            do {
                try connection.start { [weak self] reading in self?.showConnection(reading) }
            } catch {
                onSurfaceFailed("Cannot open native connection status: \(error.localizedDescription)")
                return
            }
            serverConnection = connection
            let script = "export LF_SERVER_STATUS=\(shellEscape(connection.path)); export LF_SERVER=1; export LF_RELAY_FOCUSED=0; export LF_TERMINAL_ID=\(shellEscape(terminalMarker)); export LF_TERMINAL_TTY=\"$(tty)\"; exec \(command)"
            surfaceCommand = ["/bin/sh", "-c", script].map(shellEscape).joined(separator: " ")
        } else {
            surfaceCommand = command
        }
        surface = manager.createSurface(
            workingDirectory: workingDirectory,
            command: surfaceCommand,
            initialInput: pendingInput,
            view: self
        )
        if surface != nil { pendingInput = nil }

        if surface != nil {
            if let serverConnection { showConnection(serverConnection.reading) }
            updateContentScale()
            updateSurfaceSize()
            installCommandBlockOverlay()
            ghostty_surface_set_command_block_chrome(surface, isShellPane, -1)
            updateFeedbackPreferences()
            if window != nil { setupDisplayLink() }
            setupTrackingArea()
            observeHoverModifiers()
            syncSurfaceFocus()
            restoreInputFocus()
            onSurfaceCreated()
        } else {
            serverConnection?.stop()
            serverConnection = nil
            onSurfaceFailed("Could not create the native terminal surface.")
        }
    }

    private func setupDisplayLink() {
        let link = displayLink(target: self, selector: #selector(displayLinkFired))
        link.add(to: .main, forMode: .common)
        displayLink = link
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        recordMountLifecycle("terminal-window")
        updateFeedbackPreferences()
        syncSurfaceFocus()
        if window == nil {
            displayLink?.invalidate()
            displayLink = nil
            stopObservingHoverModifiers()
            showLinkTarget(nil)
        } else if surface != nil, displayLink == nil {
            setupDisplayLink()
            updateContentScale()
            updateSurfaceSize()
        }
        observeHoverModifiers()
        if focusRequested, retainedSearchBar?.isHidden != false, !hasMarkedText() {
            requestFocus()
        }
    }

    func updateFocus(isFocused: Bool, isEnabled: Bool) {
        inputEnabled = isEnabled
        updateFeedbackPreferences()
        let requested = isFocused && acceptsFirstResponder
        let changed = focusRequested != requested
        focusRequested = requested
        if requested && changed {
            // Attachment handles a request made before the view has a window.
            // Later polls and resizes must leave the search field's focus alone.
            requestFocus()
        } else if !isEnabled || changed, window?.firstResponder === self {
            window?.makeFirstResponder(nil)
        }
    }

    func readText(region: DesktopTextRegion, maxBytes: Int) throws -> DesktopTextResult {
        guard let surface else { return .unavailable(reason: .missingSurface) }
        // The native reader formats directly into this fixed buffer under the
        // renderer lock. Never read a whole terminal and truncate it in Swift.
        var bytes = [CChar](repeating: 0, count: maxBytes)
        var written = 0
        var truncated = false
        let succeeded = bytes.withUnsafeMutableBufferPointer { buffer in
            if region == .selection {
                return ghostty_surface_read_text_bounded(
                    surface, nil, buffer.baseAddress, buffer.count, &written, &truncated)
            }
            let tag = region == .screen ? GHOSTTY_POINT_VIEWPORT : GHOSTTY_POINT_SCREEN
            var selection = ghostty_selection_s(
                top_left: ghostty_point_s(tag: tag, coord: GHOSTTY_POINT_COORD_TOP_LEFT, x: 0, y: 0),
                bottom_right: ghostty_point_s(tag: tag, coord: GHOSTTY_POINT_COORD_BOTTOM_RIGHT, x: 0, y: 0),
                rectangle: false)
            return ghostty_surface_read_text_bounded(
                surface, &selection, buffer.baseAddress, buffer.count, &written, &truncated)
        }
        guard succeeded else {
            throw RegistryQueryError("The terminal region could not be read; no unbounded fallback was used.")
        }
        let text = bytes.withUnsafeBytes { String(decoding: $0.prefix(written), as: UTF8.self) }
        return .available(text: text, truncated: truncated)
    }

    func receiveScrollbar(total: Int, offset: Int, visible: Int) {
        scrollbar = (total, offset, visible)
        syncChatPlace()
    }

    var selectionForFind: String? {
        guard case let .available(text, _) = try? readText(region: .selection, maxBytes: 4096),
              !text.isEmpty else { return nil }
        return text
    }

    func enterTerminal(from model: SessionChatModel) {
        pendingChatPlace = model
        syncChatPlace()
    }

    func returnToChat(_ model: SessionChatModel) {
        let bar = pendingChatPlace == nil ? scrollbar : nil
        pendingChatPlace = nil
        let atBottom = bar.map { $0.offset + $0.visible >= $0.total } ?? false
        model.returnToChat(offset: bar?.offset, atBottom: atBottom) {
            if case .available(let text, _) = try? readText(region: .screen, maxBytes: 16 * 1024) { return text }
            return nil
        }
    }

    private func syncChatPlace() {
        guard let model = pendingChatPlace, let bar = scrollbar, let surface, connectionAcceptsInput else { return }
        pendingChatPlace = nil
        let bottom = max(0, bar.total - bar.visible)
        let entry = model.terminalReadingMatch().map { match in
            findReadingRow(surface: surface, from: bar.offset, bottom: bottom, step: max(1, bar.visible / 2), match: match)
        } ?? bar.offset
        scrollbar?.offset = entry
        model.enteredTerminal(offset: entry, atBottom: entry >= bottom)
    }

    private func findReadingRow(surface: ghostty_surface_t, from original: Int, bottom: Int, step: Int,
                                match: (String) -> Bool) -> Int {
        // The text API unwraps lines and clamps exact coordinates to a viewport.
        // Sample overlapping viewports by physical row, newest first (256 KiB max).
        var offset = original
        func scroll(to row: Int) {
            guard offset != row else { return }
            let action = "scroll_to_row:\(row)"
            if action.withCString({ ghostty_surface_binding_action(surface, $0, UInt(action.utf8.count)) }) {
                offset = row
            }
        }
        var row = bottom
        for _ in 0..<16 {
            scroll(to: row)
            guard offset == row else { break }
            if case .available(let text, _) = try? readText(region: .screen, maxBytes: 16 * 1024), match(text) {
                return row
            }
            guard row > 0 else { break }
            row = max(0, row - step)
        }
        if original >= bottom, offset != original {
            // A retained surface may have received output since its last draw.
            performBinding("scroll_to_bottom")
        } else {
            scroll(to: original)
        }
        return original
    }

    /// Released by Desktop: the child's exit is our detach, not a closed pane.
    private var detaching = false

    /// Type the relay's detach key into a running child; false when none runs.
    func detachRelay() -> Bool {
        guard let surface, !childExited, !ghostty_surface_process_exited(surface) else { return false }
        detaching = true
        ghostty_surface_text(surface, "\u{1d}", 1)
        return true
    }

    func destroySurface() {
        pendingChatPlace = nil
        scrollbar = nil
        updateFocus(isFocused: false, isEnabled: false)
        serverConnection?.stop()
        serverConnection = nil
        copyDismissal?.cancel()
        publishCopyConfirmation(nil)
        showLinkTarget(nil)
        stopObservingHoverModifiers()
        retainedSearchBar?.end()
        programStatus.close()
        // A released view may still be mounted until SwiftUI reconciles it.
        // Only an explicit reopen with a fresh view may launch another child.
        childExited = true
        displayLink?.invalidate()
        displayLink = nil
        commandBlockOverlay.removeFromSuperlayer()
        commandBlocks = []
        blockHeaders = [:]
        hoveredRow = nil
        clickOrigin = nil

        if let trackingArea {
            removeTrackingArea(trackingArea)
            self.trackingArea = nil
        }

        guard let surface else { return }
        self.surface = nil
        ghostty_surface_free(surface)
    }

    /// The surface's child process ended — a provider exit, a shell exit, or an
    /// `lf resume` elsewhere taking it over. Frees the dead surface so pool and
    /// Session state stop reporting it live, and announces the closure so the
    /// UI can reclassify immediately instead of waiting for the next poll.
    func handleSurfaceClose() {
        guard surface != nil else { return }
        if detaching {
            destroySurface()
            return
        }
        var output: String?
        if case .available(let text, let truncated) = try? readText(region: .screen, maxBytes: 16384) {
            let excerpt = text.trimmingCharacters(in: .whitespacesAndNewlines)
            output = excerpt.isEmpty ? nil : excerpt + (truncated ? "\n[Terminal output truncated]" : "")
        }
        destroySurface()
        pool?.discard(self)
        NotificationCenter.default.post(name: .ghosttySurfaceClosed, object: terminal,
            userInfo: output.map { ["output": $0] })
    }

    @objc private func displayLinkFired(_ link: CADisplayLink) {
        guard let surface,
              window != nil,
              !isHiddenOrHasHiddenAncestor,
              window?.occlusionState.contains(.visible) != false
        else { return }
        if Perf.awaitsTerminal { recordInputReadiness() }
        if let keyToDraw {
            // Ghostty owns its render thread and display link. Forcing a draw
            // every frame serializes Metal work with scrolling on the main
            // thread. Only the pending key measurement needs a synchronous draw.
            ghostty_surface_draw(surface)
            self.keyToDraw = nil
            if case .session(let id, _) = terminal { Perf.agentInput("key_draw", session: id) }
            Perf.signposter.endInterval(Perf.terminalKeyToDraw, keyToDraw)
        }
        let now = CACurrentMediaTime()
        if responseObservation != nil, now - lastResponseCheck >= 0.1 {
            lastResponseCheck = now
            observeResponseVisibility()
        }
        if isShellPane, now - lastCommandBlockRefresh >= 0.1 {
            lastCommandBlockRefresh = now
            refreshCommandBlocks()
        }
    }

    private var isShellPane: Bool {
        if case .shell = terminal { return true }
        return false
    }

    private func installCommandBlockOverlay() {
        guard isShellPane, let rootLayer = layer else { return }
        commandBlockOverlay.removeFromSuperlayer()
        commandBlockOverlay.frame = bounds
        commandBlockOverlay.autoresizingMask = [.layerWidthSizable, .layerHeightSizable]
        commandBlockOverlay.masksToBounds = true
        commandBlockOverlay.zPosition = 20
        commandBlockOverlay.contentsScale = window?.backingScaleFactor ?? 2
        rootLayer.addSublayer(commandBlockOverlay)
        refreshCommandBlocks()
    }

    private func refreshCommandBlocks() {
        guard isShellPane, let surface else { return }
        let size = ghostty_surface_size(surface)
        let capacity = max(Int(size.rows), 1)
        var rawBlocks = Array(repeating: ghostty_command_block_s(), count: capacity)
        let count = rawBlocks.withUnsafeMutableBufferPointer { buffer in
            ghostty_surface_command_blocks(surface, buffer.baseAddress, buffer.count)
        }
        let nextBlocks = rawBlocks.prefix(min(count, rawBlocks.count)).map {
            GhosttyCommandBlockLayout(
                startRow: Int($0.start_row),
                endRow: Int($0.end_row),
                exitCode: $0.exit_code < 0 ? nil : Int($0.exit_code),
                selected: $0.selected
            )
        }
        let nextHeaders = readBlockHeaders(blocks: nextBlocks, size: size)
        if !nextHeaders.isEmpty { promptHasBlankRow = true }
        guard nextBlocks != commandBlocks
            || nextHeaders != blockHeaders
            || commandBlockOverlay.frame != bounds
        else { return }
        commandBlocks = nextBlocks
        blockHeaders = nextHeaders
        renderCommandBlocks()
    }

    /// A selected block is for copying. Once input goes to the shell the
    /// highlight would sit stale above the new command, so it ends there:
    /// on text and on every key, Escape included, except Command chords,
    /// which are app and Ghostty bindings such as copy and jump to prompt.
    private func clearBlockSelection() {
        guard isShellPane, let surface, commandBlocks.contains(where: \.selected) else { return }
        // No block holds this row, which clears the selection.
        _ = ghostty_surface_select_command_block(surface, .max)
        refreshCommandBlocks()
    }

    private func readBlockHeaders(
        blocks: [GhosttyCommandBlockLayout],
        size: ghostty_surface_size_s
    ) -> [Int: String] {
        guard let surface else { return [:] }
        var headers: [Int: String] = [:]
        for row in GhosttyBlockHeader.candidateRows(blocks: blocks, rows: Int(size.rows)) {
            func point(_ column: Int) -> ghostty_point_s {
                ghostty_point_s(
                    tag: GHOSTTY_POINT_VIEWPORT,
                    coord: GHOSTTY_POINT_COORD_EXACT,
                    x: UInt32(column),
                    y: UInt32(row)
                )
            }
            // Ghostty clamps the end column to the grid.
            let line = readText {
                ghostty_surface_read_text(
                    surface,
                    ghostty_selection_s(
                        top_left: point(0),
                        bottom_right: point(GhosttyBlockHeader.columns - 1),
                        rectangle: true
                    ),
                    $0
                )
            }
            headers[row] = line.flatMap(GhosttyBlockHeader.text(inRow:))
        }
        return headers
    }

    /// The non-empty text a Ghostty read produced.
    private func readText(_ read: (UnsafeMutablePointer<ghostty_text_s>) -> Bool) -> String? {
        guard let surface else { return nil }
        var text = ghostty_text_s()
        guard read(&text) else { return nil }
        defer { ghostty_surface_free_text(surface, &text) }
        guard let bytes = text.text, text.text_len > 0 else { return nil }
        return String(decoding: UnsafeRawBufferPointer(start: bytes, count: Int(text.text_len)), as: UTF8.self)
    }

    private func renderCommandBlocks() {
        guard isShellPane, let surface else { return }
        let surfaceSize = ghostty_surface_size(surface)
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        let cellHeight = CGFloat(surfaceSize.cell_height_px) / scale

        CATransaction.begin()
        CATransaction.setDisableActions(true)
        commandBlockOverlay.frame = bounds
        let blockLayers = commandBlocks.map { block in
            let frame = ghosttyCommandBlockFrame(
                block,
                bounds: bounds,
                cellHeight: cellHeight,
                // A block scrolled past its header has no blank row in view.
                blankRowAbove: blockHeaders[block.startRow + 1] != nil,
                blankRowBelow: promptHasBlankRow
            )
            let surfaceLayer = CALayer()
            surfaceLayer.frame = frame

            // A hairline above each block separates it from the one before.
            let separator = CALayer()
            separator.frame = CGRect(x: 0, y: frame.height - 1, width: frame.width, height: 1)
            separator.backgroundColor = NSColor(theme.palette.border).cgColor
            surfaceLayer.addSublayer(separator)

            // The accent bar sits in the left gutter, clear of the text.
            let accentLayer = CALayer()
            accentLayer.frame = CGRect(x: 4, y: 2, width: 3, height: max(0, frame.height - 5))
            accentLayer.cornerRadius = 1.5
            accentLayer.backgroundColor = ghosttyCommandBlockAccent(
                block: block, hovered: hoveredRow.map(block.contains) ?? false, palette: theme.palette
            ).cgColor
            surfaceLayer.addSublayer(accentLayer)
            return surfaceLayer
        }
        let font = NSFont.monospacedSystemFont(ofSize: GhosttyBlockHeader.fontSize, weight: .regular)
        let lineHeight = ceil(font.ascender - font.descender + font.leading)
        let headerLayers = blockHeaders.map { row, text in
            let rowFrame = ghosttyBlockHeaderFrame(row: row, bounds: bounds, cellHeight: cellHeight)
            let textLayer = CATextLayer()
            textLayer.frame = CGRect(
                x: rowFrame.minX,
                y: rowFrame.midY - lineHeight / 2,
                width: rowFrame.width,
                height: lineHeight
            )
            textLayer.string = text
            textLayer.font = font
            textLayer.fontSize = font.pointSize
            textLayer.foregroundColor = NSColor(theme.palette.textSecondary).cgColor
            textLayer.truncationMode = .start
            textLayer.contentsScale = scale
            return textLayer
        }
        commandBlockOverlay.sublayers = blockLayers + headerLayers
        CATransaction.commit()
    }

    private func viewportRow(at point: CGPoint) -> Int? {
        guard let surface else { return nil }
        let size = ghostty_surface_size(surface)
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        return ghosttyViewportRow(
            at: point,
            bounds: bounds,
            rows: Int(size.rows),
            cellHeight: CGFloat(size.cell_height_px) / scale
        )
    }

    private func setupTrackingArea() {
        let area = NSTrackingArea(
            rect: bounds,
            options: [.activeInKeyWindow, .mouseMoved, .mouseEnteredAndExited, .cursorUpdate, .inVisibleRect],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(area)
        trackingArea = area
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let trackingArea {
            removeTrackingArea(trackingArea)
        }
        setupTrackingArea()
    }

    override var acceptsFirstResponder: Bool { inputEnabled && !childExited && !detaching }

    @discardableResult
    func requestFocus() -> Bool {
        // AppKit can give focus to the window when the requested view refuses it.
        guard acceptsFirstResponder, !isHiddenOrHasHiddenAncestor, let window else { return false }
        if window.firstResponder !== self { window.makeFirstResponder(self) }
        return window.firstResponder === self
    }

    override func becomeFirstResponder() -> Bool {
        guard acceptsFirstResponder else { return false }
        let accepted = super.becomeFirstResponder()
        if accepted, surface != nil {
            syncSurfaceFocus(firstResponder: true)
            recordInputReadiness()
        }
        return accepted
    }

    private func recordInputReadiness() {
        guard let window, window.firstResponder === self, acceptsFirstResponder, connectionAcceptsInput,
              surface != nil else { return }
        let ids: [String]
        switch terminal {
        case .session(let id, _): ids = [id]
        case .shell(let id, _, _):
            guard let session = programStatus.sessionId, measuredSession?.availability == .available else { return }
            ids = [id, session]
        }
        if Perf.isPending(.coldStart) {
            Perf.launchVisible(repository: measurementRepository, liveSessions: nil, window: window)
        }
        for id in ids {
            Perf.terminalReady(session: id, window: window) { [weak self] in
                if let surface = self?.surface { ghostty_surface_draw(surface) }
            }
        }
    }

    private func beginResponseObservation(_ event: NSEvent) {
        guard event.keyCode == 36 || event.keyCode == 76,
              event.modifierFlags.intersection(shortcutModifiers).isEmpty,
              let record = measuredSession, record.provider == "codex",
              case .available(let before, _) = try? readText(region: .screen, maxBytes: 16384) else { return }
        Perf.userAction(.firstWord, scenario: "send_to_response_observed", id: record.id,
                        repository: measurementRepository, liveSessions: nil, owner: measurementOwner) {
            if CGPreflightScreenCaptureAccess() {
                responseObservation = ResponseVisibility(previous: record.preview, before: before,
                    submittedAt: Int64(Date().timeIntervalSince1970))
            } else {
                Perf.finish(.firstWord, id: record.id, owner: measurementOwner, outcome: .unmeasured)
            }
            Perf.acknowledged(.firstWord, id: record.id, owner: measurementOwner)
        }
    }

    private func observeResponseVisibility() {
        guard let observation = responseObservation, let record = measuredSession, let preview = record.preview,
              case .available(let visible, _) = try? readText(region: .screen, maxBytes: 16384),
              observation.matches(preview, visible: visible) else { return }
        responseObservation = nil
        Perf.stateObserved(.firstWord, id: record.id, owner: measurementOwner) { [weak self] in
            if let surface = self?.surface { ghostty_surface_draw(surface) }
        }
    }

    override func resignFirstResponder() -> Bool {
        syncSurfaceFocus(firstResponder: false)
        return super.resignFirstResponder()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        updateContentScale()
    }

    override func viewDidHide() {
        super.viewDidHide()
        updateFeedbackPreferences()
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        updateFeedbackPreferences()
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        updateSurfaceSize()
        if isShellPane { refreshCommandBlocks() }
    }

    private func updateContentScale() {
        guard let surface else { return }
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
        if let applied = appliedScale, applied.surface == surface, applied.scale == scale { return }
        appliedScale = (surface, scale)
        ghostty_surface_set_content_scale(surface, scale, scale)
    }

    private(set) var surfaceResizeCount = 0

    private func updateSurfaceSize() {
        guard let surface else { return }
        // Unmounted, the view has no window to convert through; use the scale the
        // surface was given so its grid matches the pane it will mount in.
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2.0
        let backingSize = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        guard backingSize.width > 0, backingSize.height > 0 else { return }
        let width = UInt32(backingSize.width), height = UInt32(backingSize.height)
        // A resize reaches the PTY as SIGWINCH; an unchanged size must not.
        if let applied = appliedSize, applied.surface == surface, applied.width == width, applied.height == height { return }
        appliedSize = (surface, width, height)
        surfaceResizeCount += 1
        ghostty_surface_set_size(surface, width, height)
    }

    func sizeDidChange(_ newSize: CGSize) {
        guard newSize.width > 0, newSize.height > 0 else { return }
        if window != nil { pool?.lastMountedSizes[terminal] = newSize }
        if frame.size != newSize { setFrameSize(newSize) }
        updateContentScale()
    }

    // MARK: - Keyboard Input

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        // AppKit visits sibling views for key equivalents; only the keyboard
        // responder may consume a terminal shortcut or send it to its PTY.
        guard event.type == .keyDown, window?.firstResponder === self, !hasMarkedText() else { return false }
        guard let surface else { return super.performKeyEquivalent(with: event) }

        let mods = event.modifierFlags
        let characters = event.charactersIgnoringModifiers
        // Only the exact host shortcuts belong here. Modified combinations
        // retain Ghostty bindings and the application's terminal key protocol.
        switch GhosttyTerminalShortcut(characters: characters, modifiers: mods) {
        case .cycleWindows:
            return false
        case .copy:
            return copySelection()
        case .paste:
            return pasteFromClipboard()
        case .find:
            searchBar.open(needle: nil)
            return true
        case .useSelectionForFind:
            if let selectionForFind {
                SharedFindPasteboard.shared.publish(selectionForFind)
                searchBar.refreshFind(using: .shared)
                return true
            }
            // Preserve Ghostty bindings when there is no selection.
            if connectionAcceptsInput, event.hasGhosttyBinding(in: surface) {
                keyDown(with: event)
                return true
            }
            return false
        case nil:
            break
        }

        guard connectionAcceptsInput else { return false }
        let controlReturn = mods.contains(.control) && !mods.contains(.command) && characters == "\r"
        let controlSlash = mods.intersection(shortcutModifiers) == .control && characters == "/"
        if controlReturn || controlSlash || event.hasGhosttyBinding(in: surface)
            || GhosttyTerminalShortcut.shadowedByShiftedMenuItem(characters: characters, modifiers: mods, in: NSApp.mainMenu) {
            keyDown(with: event)
            return true
        }

        // AppKit can turn ⌘. into cancelOperation: after menus decline it.
        // doCommand re-sends that event. Synthetic events have no timestamp.
        guard event.timestamp != 0 else { return false }
        guard !mods.isDisjoint(with: [.command, .control]) else {
            pendingCommandTimestamp = nil
            return false
        }
        if pendingCommandTimestamp == event.timestamp {
            keyDown(with: event)
            return true
        }
        pendingCommandTimestamp = event.timestamp
        return false
    }

    override func keyDown(with event: NSEvent) {
        pendingCommandTimestamp = nil
        // Ghostty uses a key to dismiss an exited child. An ended relay no
        // longer accepts input, but must still let that local close happen.
        let exited = surface.map { ghostty_surface_process_exited($0) } ?? false
        guard connectionAcceptsInput || exited else { return }
        guard let surface else {
            super.keyDown(with: event)
            return
        }
        beginResponseObservation(event)
        programStatus.receive(.interaction, incarnation: programStatus.incarnation)
        if case .session(let id, _) = terminal { Perf.agentInput("key_received", session: id) }
        if keyToDraw == nil {
            keyToDraw = Perf.signposter.beginInterval(Perf.terminalKeyToDraw, id: Perf.signposter.makeSignpostID())
        }
        if !event.modifierFlags.contains(.command) { clearBlockSelection() }

        let translated = event.translatedForText(in: surface)
        let wasComposing = hasMarkedText()
        keyText = ""
        interpretKeyEvents([translated])
        let inserted = keyText ?? ""
        keyText = nil

        if wasComposing || hasMarkedText() {
            // AppKit may return the control character that ended composition.
            if let first = inserted.utf8.first, first >= 0x20 || inserted.utf8.count > 1 {
                sendCommittedText(inserted, to: surface)
            }
            return
        }

        let key = event.ghosttyKey(translationFlags: translated.modifierFlags)
        let text = inserted.isEmpty ? translated.characters : inserted
        if let text, let scalar = text.unicodeScalars.first?.value,
           scalar >= 0x20, scalar != 0x7f, !(0xf700...0xf8ff).contains(scalar) {
            key.send(to: surface, text: text)
        } else {
            ghostty_surface_key(surface, key)
        }
    }

    override func keyUp(with event: NSEvent) {
        guard connectionAcceptsInput else { return }
        guard let surface else {
            super.keyUp(with: event)
            return
        }

        ghostty_surface_key(surface, event.ghosttyKey(composing: hasMarkedText()))
    }

    override func flagsChanged(with event: NSEvent) {
        guard !hasMarkedText() else { return }
        guard let surface else {
            super.flagsChanged(with: event)
            return
        }

        // The relay sets Ghostty read-only when input pauses. Ghostty still
        // uses these events for link hover and suppresses the PTY write.
        if let key = event.ghosttyModifierKey { ghostty_surface_key(surface, key) }
        if ghostty_surface_mouse_captured(surface) {
            refreshLinkHover(with: event, requireUnfocused: false)
        }
    }

    private func observeHoverModifiers() {
        guard hoverModifierMonitor == nil, window != nil, surface != nil else { return }
        hoverModifierMonitor = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged) { [weak self] event in
            self?.refreshLinkHover(with: event, requireUnfocused: true)
            return event
        }
    }

    private func stopObservingHoverModifiers() {
        guard let hoverModifierMonitor else { return }
        NSEvent.removeMonitor(hoverModifierMonitor)
        self.hoverModifierMonitor = nil
    }

    /// Ghostty suppresses ⌘-hover and ⌘-click while a TUI captures the mouse
    /// unless Shift is also set. Xterm mouse reporting carries no Command bit,
    /// so adding Shift for a bare ⌘ opens links in TUIs like agy without
    /// sending stray clicks to the program.
    private func pointerMods(for flags: NSEvent.ModifierFlags, surface: ghostty_surface_t) -> ghostty_input_mods_e {
        var mods = flags.ghosttyMods
        if flags.intersection([.command, .control, .option]) == .command,
           ghostty_surface_mouse_captured(surface) {
            mods = ghostty_input_mods_e(mods.rawValue | GHOSTTY_MODS_SHIFT.rawValue)
        }
        return mods
    }

    private func refreshLinkHover(with event: NSEvent, requireUnfocused: Bool) {
        guard let window, event.window === window,
              (!requireUnfocused || window.firstResponder !== self),
              let surface, let content = window.contentView,
              event.modifierFlags.contains(.command) || hoveredLink != nil else { return }
        guard window.acceptsPaneEvent(from: event.window) else { return clearLinkHover() }
        let location = window.mouseLocationOutsideOfEventStream
        let windowPoint = content.superview?.convert(location, from: nil) ?? location
        guard let hit = content.hitTest(windowPoint), hit === self || hit.isDescendant(of: self) else {
            return clearLinkHover()
        }
        let point = convert(location, from: nil)
        let mods = pointerMods(for: event.modifierFlags, surface: surface)
        // Ghostty ignores stationary pointer updates. Leave and re-enter to
        // apply the modifiers without sending a key to the PTY.
        ghostty_surface_mouse_pos(surface, -1, -1, mods)
        ghostty_surface_mouse_pos(surface, point.x, bounds.height - point.y, mods)
    }

    // MARK: - NSTextInputClient

    func insertText(_ string: Any, replacementRange: NSRange) {
        guard connectionAcceptsInput, let surface,
              let text = (string as? NSAttributedString)?.string ?? string as? String else { return }

        if hasMarkedText() { unmarkText() }
        if keyText != nil {
            keyText?.append(text)
        } else {
            sendCommittedText(text, to: surface)
        }
    }

    private func sendCommittedText(_ text: String, to surface: ghostty_surface_t) {
        guard !text.isEmpty else { return }
        var key = ghostty_input_key_s()
        key.action = GHOSTTY_ACTION_PRESS
        key.send(to: surface, text: text)
    }

    override func doCommand(by selector: Selector) {
        if let pendingCommandTimestamp, let event = NSApp.currentEvent,
           event.timestamp == pendingCommandTimestamp {
            NSApp.sendEvent(event)
        }
    }

    func setMarkedText(_ string: Any, selectedRange: NSRange, replacementRange: NSRange) {
        guard connectionAcceptsInput else { return }
        guard let text = (string as? NSAttributedString)?.string ?? string as? String else { return }
        _selectedRange = selectedRange
        guard !text.isEmpty else {
            unmarkText()
            return
        }
        _markedRange = NSRange(location: 0, length: text.utf16.count)
        if let surface {
            text.withCString { ghostty_surface_preedit(surface, $0, UInt(text.utf8.count)) }
        }
    }

    func unmarkText() {
        _markedRange = NSRange(location: NSNotFound, length: 0)

        // Clear preedit
        if let surface {
            ghostty_surface_preedit(surface, nil, 0)
        }
    }

    func selectedRange() -> NSRange {
        _selectedRange
    }

    func markedRange() -> NSRange {
        _markedRange
    }

    func hasMarkedText() -> Bool {
        _markedRange.location != NSNotFound
    }

    func attributedSubstring(forProposedRange range: NSRange, actualRange: NSRangePointer?) -> NSAttributedString? {
        nil
    }

    func validAttributesForMarkedText() -> [NSAttributedString.Key] {
        []
    }

    func firstRect(forCharacterRange range: NSRange, actualRange: NSRangePointer?) -> NSRect {
        guard let surface else { return .zero }

        var x: Double = 0, y: Double = 0, w: Double = 0, h: Double = 0
        ghostty_surface_ime_point(surface, &x, &y, &w, &h)

        let point = NSPoint(x: x, y: bounds.height - y - h)
        let windowPoint = convert(point, to: nil)
        let screenPoint = window?.convertPoint(toScreen: windowPoint) ?? windowPoint

        return NSRect(x: screenPoint.x, y: screenPoint.y, width: w, height: h)
    }

    func characterIndex(for point: NSPoint) -> Int {
        0
    }

    // MARK: - Mouse Input

    func openLink(_ link: TerminalHyperlink) async {
        guard window != nil, surface != nil else { return }
        clearLinkHover()
        await onOpenLink(link)
    }

    /// Drop Ghostty's hover when the pointer or ⌘ can leave without this view seeing it.
    private func clearLinkHover() {
        guard hoveredLink != nil else { return }
        showLinkTarget(nil)
        if let surface { ghostty_surface_mouse_pos(surface, -1, -1, GHOSTTY_MODS_NONE) }
    }

    func showLinkTarget(_ target: String?) {
        hoveredLink = target.map { ($0, TerminalHyperlink(target: $0).refusal) }
        updateTerminalCursor()
    }

    func setMouseShape(_ shape: ghostty_action_mouse_shape_e) {
        switch shape {
        case GHOSTTY_MOUSE_SHAPE_POINTER: mouseShapeCursor = .pointingHand
        case GHOSTTY_MOUSE_SHAPE_TEXT: mouseShapeCursor = .iBeam
        case GHOSTTY_MOUSE_SHAPE_VERTICAL_TEXT: mouseShapeCursor = .iBeamCursorForVerticalLayout
        case GHOSTTY_MOUSE_SHAPE_CROSSHAIR: mouseShapeCursor = .crosshair
        case GHOSTTY_MOUSE_SHAPE_GRAB: mouseShapeCursor = .openHand
        case GHOSTTY_MOUSE_SHAPE_GRABBING: mouseShapeCursor = .closedHand
        case GHOSTTY_MOUSE_SHAPE_NOT_ALLOWED, GHOSTTY_MOUSE_SHAPE_NO_DROP: mouseShapeCursor = .operationNotAllowed
        default: mouseShapeCursor = .arrow
        }
        updateTerminalCursor()
    }

    private func updateTerminalCursor() {
        if let window, window.isKeyWindow, bounds.contains(convert(window.mouseLocationOutsideOfEventStream, from: nil)) {
            terminalCursor.set()
        }
    }

    override func cursorUpdate(with event: NSEvent) { terminalCursor.set() }

    // The terminal owns both selections. Every pointer event reaches Ghostty,
    // so a drag selects text inside a block; a plain click that selected no
    // text selects the block under it, or clears the block outside one.
    override func mouseDown(with event: NSEvent) {
        focusForPointerInput()
        guard let surface else { return }
        let point = convert(event.locationInWindow, from: nil)
        let mods = pointerMods(for: event.modifierFlags, surface: surface)
        clickOrigin = event.clickCount == 1 ? point : nil
        // Ghostty skips link refresh on stationary pointer updates when over_link is false.
        if event.modifierFlags.contains(.command), hoveredLink == nil {
            ghostty_surface_mouse_pos(surface, -1, -1, mods)
        }
        ghostty_surface_mouse_pos(surface, point.x, bounds.height - point.y, mods)
        _ = ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_LEFT, mods)
    }

    override func mouseUp(with event: NSEvent) {
        guard let surface else { return }
        _ = ghostty_surface_mouse_button(
            surface,
            GHOSTTY_MOUSE_RELEASE,
            GHOSTTY_MOUSE_LEFT,
            pointerMods(for: event.modifierFlags, surface: surface)
        )
        guard isShellPane,
              clickOrigin != nil,
              event.modifierFlags.intersection(shortcutModifiers).isEmpty,
              !ghostty_surface_has_selection(surface)
        else { return }
        clickOrigin = nil
        // A row outside the grid selects nothing, which clears the block.
        let row = viewportRow(at: convert(event.locationInWindow, from: nil))
        _ = ghostty_surface_select_command_block(surface, row.map(UInt16.init) ?? .max)
        refreshCommandBlocks()
    }

    override func rightMouseDown(with event: NSEvent) {
        focusForPointerInput()
        guard let surface else { return }
        let point = convert(event.locationInWindow, from: nil)
        guard !ghosttyRightClickKeepsBlock(row: viewportRow(at: point), blocks: commandBlocks) else {
            showContextMenu(at: point)
            return
        }

        // Send to terminal first, at the press's own position: Ghostty keeps
        // a text selection the press lands in and otherwise selects the word.
        let mods = event.modifierFlags.ghosttyMods
        ghostty_surface_mouse_pos(surface, point.x, bounds.height - point.y, mods)
        let consumed = ghostty_surface_mouse_button(surface, GHOSTTY_MOUSE_PRESS, GHOSTTY_MOUSE_RIGHT, mods)
        // A word selected by the press ended any block selection.
        refreshCommandBlocks()

        // If terminal didn't consume it, show context menu
        if !consumed {
            showContextMenu(at: point)
        }
    }

    override func rightMouseUp(with event: NSEvent) {
        guard let surface else { return }
        _ = ghostty_surface_mouse_button(
            surface,
            GHOSTTY_MOUSE_RELEASE,
            GHOSTTY_MOUSE_RIGHT,
            event.modifierFlags.ghosttyMods
        )
    }

    override func mouseMoved(with event: NSEvent) {
        guard let surface else { return }
        let point = convert(event.locationInWindow, from: nil)
        if isShellPane {
            let row = viewportRow(at: point)
            if row != hoveredRow {
                hoveredRow = row
                ghostty_surface_set_command_block_chrome(surface, true, Int32(row ?? -1))
                renderCommandBlocks()
            }
        }
        let y = bounds.height - point.y
        ghostty_surface_mouse_pos(surface, point.x, y, pointerMods(for: event.modifierFlags, surface: surface))
    }

    override func mouseDragged(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if let origin = clickOrigin, hypot(point.x - origin.x, point.y - origin.y) > 3 {
            clickOrigin = nil
        }
        mouseMoved(with: event)
        // A drag that started a text selection ended the block selection.
        if commandBlocks.contains(where: \.selected) { refreshCommandBlocks() }
    }

    override func mouseExited(with event: NSEvent) {
        showLinkTarget(nil)
        if hoveredRow != nil {
            hoveredRow = nil
            if let surface { ghostty_surface_set_command_block_chrome(surface, true, -1) }
            renderCommandBlocks()
        }
        guard let surface else { return }
        // Send -1, -1 to indicate mouse left the view
        ghostty_surface_mouse_pos(surface, -1, -1, event.modifierFlags.ghosttyMods)
    }

    override func scrollWheel(with event: NSEvent) {
        guard let surface else { return }

        // Match Ghostty's own view: precise (trackpad) deltas are doubled, and the
        // momentum phase rides in the mods so inertial scrolling stays smooth.
        let precise = event.hasPreciseScrollingDeltas
        let scale: CGFloat = precise ? 2 : 1
        var scrollMods: ghostty_input_scroll_mods_t = precise ? 1 : 0
        scrollMods |= ghostty_input_scroll_mods_t(Self.momentum(event.momentumPhase).rawValue) << 1

        ghostty_surface_mouse_scroll(
            surface,
            event.scrollingDeltaX * scale,
            event.scrollingDeltaY * scale,
            scrollMods
        )
    }

    private static func momentum(_ phase: NSEvent.Phase) -> ghostty_input_mouse_momentum_e {
        switch phase {
        case .began: GHOSTTY_MOUSE_MOMENTUM_BEGAN
        case .stationary: GHOSTTY_MOUSE_MOMENTUM_STATIONARY
        case .changed: GHOSTTY_MOUSE_MOMENTUM_CHANGED
        case .ended: GHOSTTY_MOUSE_MOMENTUM_ENDED
        case .cancelled: GHOSTTY_MOUSE_MOMENTUM_CANCELLED
        case .mayBegin: GHOSTTY_MOUSE_MOMENTUM_MAY_BEGIN
        default: GHOSTTY_MOUSE_MOMENTUM_NONE
        }
    }

    // MARK: - Context Menu

    private func showContextMenu(at point: NSPoint) {
        let menu = NSMenu()

        let copyItem = NSMenuItem(title: "Copy", action: #selector(copyAction), keyEquivalent: "c")
        copyItem.target = self
        menu.addItem(copyItem)

        let pasteItem = NSMenuItem(title: "Paste", action: #selector(pasteAction), keyEquivalent: "v")
        pasteItem.target = self
        menu.addItem(pasteItem)

        menu.addItem(NSMenuItem.separator())

        let clearItem = NSMenuItem(title: "Clear", action: #selector(clearAction), keyEquivalent: "")
        clearItem.target = self
        menu.addItem(clearItem)

        menu.popUp(positioning: nil, at: point, in: self)
    }

    @objc private func copyAction() {
        _ = copySelection()
    }

    @objc private func pasteAction() {
        _ = pasteFromClipboard()
    }

    @objc private func clearAction() {
        guard connectionAcceptsInput else { return }
        guard let surface else { return }
        // Send clear screen sequence
        let clearCmd = "clear\n"
        clearCmd.withCString { ptr in
            ghostty_surface_text(surface, ptr, UInt(clearCmd.utf8.count))
        }
    }

    // MARK: - Copy/Paste

    /// Copies whichever selection the terminal holds, read at copy time.
    private func copySelection() -> Bool {
        guard let surface else { return false }
        var receipt: UInt64 = 0
        guard let selection = readText({ ghostty_surface_read_selection_receipt(surface, $0, &receipt) })
        else { return false }
        let pasteboard = NSPasteboard.general
        pasteboard.clearContents()
        guard pasteboard.setString(selection, forType: .string) else { return false }
        _ = ghostty_surface_confirm_copy(surface, receipt)
        showCopyConfirmation(selection)
        return true
    }

    private func showCopyConfirmation(_ text: String) {
        guard let message = terminalCopyMessage(text) else { return }
        copyDismissal?.cancel()
        publishCopyConfirmation(message)
        NSAccessibility.post(element: self, notification: .announcementRequested, userInfo: [
            .announcement: message, .priority: NSAccessibilityPriorityLevel.medium.rawValue,
        ])
        copyDismissal = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(1.4)) } catch { return }
            self?.publishCopyConfirmation(nil)
        }
    }

    private func publishCopyConfirmation(_ message: String?) {
        copyConfirmation = message
        NotificationCenter.default.post(name: .ghosttyCopyConfirmation, object: programStatus.incarnation,
                                        userInfo: message.map { ["message": $0] })
    }

    @objc private func updateFeedbackPreferences() {
        guard let surface else { return }
        let visible = window != nil && !isHiddenOrHasHiddenAncestor
            && window?.occlusionState.contains(.visible) != false
        let reduceMotion = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        if let applied = appliedFeedback, applied.surface == surface,
           applied.visible == visible, applied.reduceMotion == reduceMotion { return }
        appliedFeedback = (surface, visible, reduceMotion)
        // Retained off-window Sessions keep their PTY and history, but must
        // release the renderer's display link and interactive scheduling.
        ghostty_surface_set_occlusion(surface, visible)
        ghostty_surface_set_feedback(surface, visible, reduceMotion)
    }

    func performBinding(_ action: String) {
        guard let surface else { return }
        action.withCString { _ = ghostty_surface_binding_action(surface, $0, UInt(action.utf8.count)) }
    }

    @objc override func selectAll(_ sender: Any?) {
        performBinding("select_all")
    }

    private func focusForPointerInput() {
        onFocus()
        requestFocus()
    }

    private func pasteFromClipboard() -> Bool {
        guard connectionAcceptsInput else { return false }
        if case .session = terminal,
           ghosttyPrefersImageShortcut(NSPasteboard.general) {
            return sendImagePasteShortcut()
        }
        guard let text = terminalPasteText(from: NSPasteboard.general) else { return false }
        return insertTerminalText(text)
    }

    private func sendImagePasteShortcut() -> Bool {
        guard let surface else { return false }
        var key = ghostty_input_key_s()
        key.action = GHOSTTY_ACTION_PRESS
        key.mods = GHOSTTY_MODS_CTRL
        key.consumed_mods = GHOSTTY_MODS_NONE
        key.keycode = 0x09 // macOS V key
        key.unshifted_codepoint = 118 // v
        ghostty_surface_key(surface, key)
        key.action = GHOSTTY_ACTION_RELEASE
        ghostty_surface_key(surface, key)
        return true
    }

    override func draggingEntered(_ sender: any NSDraggingInfo) -> NSDragOperation {
        guard surface != nil,
              ghosttyAcceptsDrop(sender.draggingPasteboard.types)
        else { return [] }
        showDropHighlight()
        return .copy
    }

    override func draggingExited(_ sender: (any NSDraggingInfo)?) {
        hideDropHighlight()
    }

    override func draggingEnded(_ sender: any NSDraggingInfo) {
        hideDropHighlight()
    }

    override func performDragOperation(_ sender: any NSDraggingInfo) -> Bool {
        hideDropHighlight()
        guard let text = terminalPasteText(from: sender.draggingPasteboard) else { return false }
        return insertTerminalText(text)
    }

    private func showDropHighlight() {
        if dropHighlight == nil {
            let highlight = NSView()
            highlight.wantsLayer = true
            highlight.layer?.borderWidth = 2
            highlight.layer?.cornerRadius = 6
            highlight.layer?.borderColor = NSColor(theme.palette.keyboardFocus).cgColor
            highlight.layer?.backgroundColor =
                NSColor(theme.palette.keyboardFocus).withAlphaComponent(0.08).cgColor
            highlight.autoresizingMask = [.width, .height]
            addSubview(highlight)
            dropHighlight = highlight
        }
        dropHighlight?.frame = bounds
        dropHighlight?.isHidden = false
    }

    private func hideDropHighlight() {
        dropHighlight?.isHidden = true
    }

    fileprivate func insertTerminalText(_ text: String) -> Bool {
        guard connectionAcceptsInput else { return false }
        guard let surface else { return false }
        programStatus.receive(.interaction, incarnation: programStatus.incarnation)
        clearBlockSelection()
        text.withCString { ptr in
            ghostty_surface_text(surface, ptr, UInt(text.utf8.count))
        }
        return true
    }

    fileprivate func sendTerminalKey(_ input: DesktopKey) {
        guard connectionAcceptsInput else { return }
        guard let surface else { return }
        programStatus.receive(.interaction, incarnation: programStatus.incarnation)
        clearBlockSelection()
        var key = ghostty_input_key_s()
        key.action = GHOSTTY_ACTION_PRESS
        key.mods = GHOSTTY_MODS_NONE
        key.consumed_mods = GHOSTTY_MODS_NONE
        key.keycode = input.macKeyCode
        ghostty_surface_key(surface, key)
        key.action = GHOSTTY_ACTION_RELEASE
        ghostty_surface_key(surface, key)
    }

    deinit {
        if let themeObserver { NotificationCenter.default.removeObserver(themeObserver) }
        MainActor.assumeIsolated {
            NSWorkspace.shared.notificationCenter.removeObserver(self)
            NotificationCenter.default.removeObserver(self)
            destroySurface()
        }
    }
}

/// Raw image bytes go to the provider's Ctrl+V clipboard-image shortcut; a
/// copied file — even an image file — pastes as its path, matching drops.
func ghosttyPrefersImageShortcut(_ pasteboard: NSPasteboard) -> Bool {
    if let urls = pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL],
       urls.contains(where: \.isFileURL) {
        return false
    }
    return NSImage(pasteboard: pasteboard) != nil
}

func terminalPasteText(from pasteboard: NSPasteboard) -> String? {
    if let urls = pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL],
       let first = urls.first(where: \.isFileURL) {
        return shellEscape(first.path)
    }

    if let image = NSImage(pasteboard: pasteboard),
       let tiff = image.tiffRepresentation,
       let bitmap = NSBitmapImageRep(data: tiff),
       let png = bitmap.representation(using: .png, properties: [:]) {
        let path = terminalTemporaryDirectory()
            .appendingPathComponent("loopflow-image-\(UUID().uuidString.lowercased()).png")
        guard (try? png.write(to: path, options: .atomic)) != nil else { return nil }
        return shellEscape(path.path)
    }

    if let text = pasteboard.string(forType: .string) { return text }
    if let url = pasteboard.string(forType: .URL) { return shellEscape(url) }
    return nil
}

#else

// Stub view when GhosttyKit is not available
@MainActor @Observable
final class GhosttySurfacePool {
    var lastMountedSizes: [TerminalIdentity: CGSize] = [:]
    init(runtime: GhosttyManager? = nil) {}
    @discardableResult
    func start(_ id: TerminalIdentity, workingDirectory: String, argv: [String],
               onSurfaceCreated: @escaping () -> Void, onSurfaceFailed: @escaping (String) -> Void) -> Bool { false }
    func surfaceIncarnation(for id: TerminalIdentity) -> String? { nil }
    func readText(_ request: DesktopTextRequest, terminal: TerminalIdentity) throws -> DesktopTextResult {
        .unavailable(reason: .missingSurface)
    }
    func insertText(_ text: String, terminal: TerminalIdentity, surface: String) throws {
        try validateDesktopLiteralText(text)
        throw RegistryQueryError("This Desktop build has no native terminal; no input was sent.")
    }
    func sendKey(_ key: DesktopKey, terminal: TerminalIdentity, surface: String) throws {
        throw RegistryQueryError("This Desktop build has no native terminal; no input was sent.")
    }
    func submit(_ line: String, terminal: TerminalIdentity) throws {
        throw RegistryQueryError("This Desktop build has no native terminal; no input was sent.")
    }
    func commandStatus(for id: TerminalIdentity) -> DesktopCommandStatus? { nil }
    func hasSurface(_ id: TerminalIdentity) -> Bool { false }
    func programStatus(for id: TerminalIdentity) -> ProgramStatusSurface? { nil }
    func associateProgramStatus(_ records: [SessionRecord]) {}
    func ownsCopyConfirmation(_ notification: Notification, terminal: TerminalIdentity) -> Bool { false }
    func connectionReading(for id: TerminalIdentity) -> ServerConnectionReading? { nil }
    func title(for id: TerminalIdentity) -> String? { nil }
    func enterTerminal(_ id: TerminalIdentity, from model: SessionChatModel) {}
    func returnToChat(_ id: TerminalIdentity, model: SessionChatModel) {
        model.returnToChat(offset: nil, atBottom: false) { nil }
    }
    func screen(_ id: TerminalIdentity) -> String? { nil }
    func retirement(of id: TerminalIdentity) -> Task<Void, Never>? { nil }
    @discardableResult
    func release(_ id: TerminalIdentity) -> Task<Void, Never>? { nil }
    func detachForQuit() {}
    var hasRunningRelays: Bool { false }
    func clearFocus() {}
    func focus(_ id: TerminalIdentity) {}
}

struct GhosttyTerminalView: View {
    let repository: String?
    let workingDirectory: String
    let argv: [String]
    let env: [String: String]
    let terminal: TerminalIdentity
    let surfacePool: GhosttySurfacePool?
    let isFocused: Bool
    let onSurfaceCreated: () -> Void
    let onSurfaceFailed: (String) -> Void
    let onFocus: () -> Void
    @ObservedObject var manager: GhosttyManager

    init(
        repository: String? = nil,
        workingDirectory: String,
        argv: [String] = [],
        env: [String: String] = [:],
        terminal: TerminalIdentity,
        surfacePool: GhosttySurfacePool? = nil,
        isFocused: Bool = false,
        onSurfaceCreated: @escaping () -> Void = {},
        onSurfaceFailed: @escaping (String) -> Void = { _ in },
        onFocus: @escaping () -> Void = {},
        onOpenLink: @escaping TerminalLinkAction = { _ in },
        manager: GhosttyManager = .shared
    ) {
        self.repository = repository
        self.workingDirectory = workingDirectory
        self.argv = argv
        self.env = env
        self.terminal = terminal
        self.surfacePool = surfacePool
        self.isFocused = isFocused
        self.onSurfaceCreated = onSurfaceCreated
        self.onSurfaceFailed = onSurfaceFailed
        self.onFocus = onFocus
        self.manager = manager
    }

    @Environment(\.theme) private var theme

    var body: some View {
        VStack {
            Image(systemName: "terminal")
                .font(Typography.lede)
                .foregroundStyle(theme.palette.textSecondary)
            Text("Embedded terminal not available")
                .font(Typography.lede)
            Text("Build GhosttyKit to enable this feature")
                .font(Typography.meta)
                .foregroundStyle(theme.palette.textSecondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(theme.terminal.background.color)
        .onAppear { onSurfaceFailed("Embedded terminal not available in this build.") }
    }
}

#endif

// Block geometry and the header format stay outside the Ghostty build.
// GhosttyResources/task-zshenv prints the same marker in the shell prompt.

/// The directory line above a command. The Loopflow prompt prints it as
/// concealed terminal text, so it scrolls, reflows and survives with its rows;
/// the overlay reads it back and draws it smaller and dimmer than the command.
enum GhosttyBlockHeader {
    /// Starts a header row. Nothing a person types begins a prompt row with it.
    static let marker = "\u{B6} "
    /// The prompt truncates the directory to this many characters.
    static let maxLength = 60
    /// Columns read from each candidate row.
    static let columns = marker.count + maxLength

    /// Smaller than the terminal's 13pt body.
    static let fontSize: CGFloat = 11

    /// The header a terminal row holds, or `nil` for any other row.
    static func text(inRow row: String) -> String? {
        guard row.hasPrefix(marker) else { return nil }
        let text = row.dropFirst(marker.count).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    /// Viewport rows that can hold a header: a block's first two rows (its
    /// first row when the blank row above scrolled away) and every row outside
    /// a completed block, where the live prompt and empty prompts sit.
    static func candidateRows(blocks: [GhosttyCommandBlockLayout], rows: Int) -> [Int] {
        (0..<rows).filter { row in
            guard let block = blocks.first(where: { $0.contains(row) }) else { return true }
            return row <= block.startRow + 1
        }
    }
}

/// A completed shell command as Ghostty reports it: viewport rows, the exit
/// status the shell gave, and whether it is the terminal's selected block.
struct GhosttyCommandBlockLayout: Equatable {
    let startRow: Int
    let endRow: Int
    /// `nil` when the shell reported no status; never drawn as a failure.
    let exitCode: Int?
    let selected: Bool

    var failed: Bool { (exitCode ?? 0) > 0 }

    func contains(_ row: Int) -> Bool {
        startRow...endRow ~= row
    }
}

let ghosttyDropTypes: [NSPasteboard.PasteboardType] = [
    .fileURL, .URL, .tiff, .png, .string,
]

func ghosttyAcceptsDrop(_ types: [NSPasteboard.PasteboardType]?) -> Bool {
    guard let types else { return false }
    return !Set(types).isDisjoint(with: ghosttyDropTypes)
}

func buildGhosttyShellCommand(argv: [String], env: [String: String]) -> String? {
    let command = argv.map(shellEscape).joined(separator: " ")
    guard !command.isEmpty else { return nil }

    let envPrefix = env
        .sorted { $0.key < $1.key }
        .map { key, value in "\(key)=\(shellEscape(value))" }
        .joined(separator: " ")

    if envPrefix.isEmpty {
        return command
    }

    return ["env", envPrefix, command].joined(separator: " ")
}

func shellEscape(_ value: String) -> String {
    let escaped = value.replacingOccurrences(of: "'", with: "'\\''")
    return "'\(escaped)'"
}

// Control bytes in a paste can submit or edit a shell when bracketed paste is
// disabled. Keep the text/key boundary independent of the child program's mode.
func validateDesktopLiteralText(_ text: String) throws {
    guard !text.unicodeScalars.contains(where: { $0.value < 0x20 || (0x7f...0x9f).contains($0.value) }) else {
        throw RegistryQueryError("Literal text cannot contain control characters; use an explicit key action. No input was sent.")
    }
}

private extension DesktopKey {
    var macKeyCode: UInt32 {
        switch self {
        case .enter: 0x24
        case .tab: 0x30
        case .escape: 0x35
        case .backspace: 0x33
        case .delete: 0x75
        case .left: 0x7b
        case .right: 0x7c
        case .up: 0x7e
        case .down: 0x7d
        case .home: 0x73
        case .end: 0x77
        }
    }
}
