import AppKit
import Loopflow
import SwiftUI
import WebKit

@MainActor
struct WorkAction: Identifiable {
    let id: String
    let title: String
    let defaultKey: DesktopKeyBinding
    var shortcut: DesktopShortcut {
        DesktopShortcut(table: .work, action: id, title: title, scope: .window, defaultKey: defaultKey)
    }
    var key: DesktopKeyBinding { DesktopShortcutStore.shared.key(for: shortcut) }
    var companionMode: CompanionMode?
    var enabled: (WorkWindow) -> Bool = { _ in true }
    let run: (WorkWindow) -> Void

    static let newWindow = Self(id: "new-window", title: "New Window", defaultKey: .init(.character("n"), .command)) {
        $0.store.newWindow(scope: $0.scope)
    }
    static let search = Self(id: "search", title: "Command Palette", defaultKey: .init(.character("k"), .command)) { $0.switcher.open(.search, in: $0) }
    static let portfolio = Self(id: "all-work", title: "All Work", defaultKey: .init(.character("m"), [])) { $0.navigate(to: .init(place: .portfolio)) }
    static let scopeUp = Self(id: "scope-up", title: "Go to Parent Scope", defaultKey: .init(.up, .command),
                              enabled: { $0.scope != nil }) { window in
        guard let scope = window.scope else { return }
        window.setScope(window.store.projection.scopeParent(of: scope))
        window.sidebarCursor = scope
    }
    static let sidebar = Self(id: "toggle-sidebar", title: "Toggle Sidebar", defaultKey: .init(.character("\\"), .command)) {
        $0.state.sidebarCollapsed.toggle()
    }
    static let back = Self(id: "back", title: "Back", defaultKey: .init(.character("["), .command),
                           enabled: { $0.canStep(.back) }) { $0.step(.back) }
    static let forward = Self(id: "forward", title: "Forward", defaultKey: .init(.character("]"), .command),
                              enabled: { $0.canStep(.forward) }) { $0.step(.forward) }
    static let recent = Self(id: "next", title: "Recent Visits", defaultKey: .init(.tab, .control),
                             enabled: { !$0.recent.isEmpty }) {
        $0.switcher.cycle(1, in: $0)
    }
    static let reverse = Self(id: "previous", title: "Recent Visits in Reverse", defaultKey: .init(.tab, [.control, .shift]),
                              enabled: { !$0.recent.isEmpty }) {
        $0.switcher.cycle(-1, in: $0)
    }
    static let nextWaiting = Self(id: "next-waiting", title: "Next Waiting Work", defaultKey: .init(.character("u"), [.command, .shift]),
                                  enabled: { !$0.store.projection.waiting.isEmpty }) { $0.jumpToNextWaiting() }
    static let undo = Self(id: "undo-triage", title: "Undo Sidebar Triage", defaultKey: .init(.character("z"), .command),
                           enabled: { $0.canUndoTriage }) { workWindow in
        Task { await workWindow.undoTriage() }
    }
    static let numbered = (1...9).map { number in
        Self(id: "goto-\(number)", title: "Sidebar Target \(number)", defaultKey: .init(.character(Character(String(number))), .command),
             enabled: { $0.sidebarEntries.count >= number }) { window in
            let row = window.sidebarEntries[number - 1]
            window.navigate(to: .init(place: .work(row.id)))
        }
    }

    static let openFile = Self(id: "open-file", title: "Open File", defaultKey: .init(.character("p"), .command),
                               enabled: { $0.canShowCompanion(.files) }) { workWindow in
        workWindow.companion(for: workWindow.canvas).searchRequest += 1
        workWindow.navigate(to: .init(place: workWindow.canvas, target: .files))
    }

    static let modes = CompanionMode.allCases.enumerated().map { index, mode in
        Self(id: "companion-" + mode.rawValue.lowercased(), title: mode.rawValue,
             defaultKey: .init(.character(Character(String(index + 1))), [.option, .command]),
             companionMode: mode, enabled: { $0.canShowCompanion(mode) }) { $0.showCompanion(mode) }
    }

    static let shell = Self(id: "toggle-shell", title: "Toggle Shell", defaultKey: .init(.character("j"), .command),
                            enabled: { $0.canvas.selection != nil }) { $0.toggleShell() }
    static let zoom = Self(id: "zoom-pane", title: "Zoom Pane", defaultKey: .init(.return, [.command, .shift]),
                           enabled: { $0.canvas.selection != nil }) { $0.state.zoomed.toggle() }

    private static let navigation = [search, openFile, shell, zoom, portfolio, scopeUp, sidebar, back, forward, recent, reverse, nextWaiting] + modes
    static let all = navigation + [newWindow, undo] + numbered
    static let go = navigation.filter { $0.id != reverse.id }
    static let commands = go.filter { $0.id != search.id } + [newWindow, undo]

    func title(in window: WorkWindow) -> String {
        if let companionMode { return companionMode.label(for: window.companionWork) }
        return id == Self.portfolio.id ? window.store.projection.title(for: .portfolio, in: window.scope) : title
    }

    // A menu or palette choice has no modifier release to commit a held switch.
    func choose(in workWindow: WorkWindow) {
        if id == Self.recent.id { workWindow.switcher.open(.picker, in: workWindow) }
        else { perform(workWindow) }
    }

    @discardableResult
    func perform(_ workWindow: WorkWindow) -> Bool {
        guard enabled(workWindow) else { return false }
        run(workWindow)
        return true
    }
}

struct WorkRowAction {
    let title: String
    var enabled = true
    var help: String?
    let perform: @MainActor (WorkWindow) -> Void
}

extension WorkWindow {
    func canChangeAttendance(_ id: WorkId) -> Bool {
        !triaging && store.canSetAttended(id)
    }

    func rowMenu(for place: ViewAddress.Place) -> [[WorkRowAction]] {
        var navigation = [
            WorkRowAction(title: "Open in New Window") { window in
                let store = window.store
                store.newWindow(scope: store.projection.nearestScope(for: place), selecting: place)
            }
        ]
        guard case .work(let id) = place else { return [navigation] }
        if let work = store.projection.work(id), store.projection.canScope(id) {
            navigation.append(WorkRowAction(title: "Scope Window to “\(work.displayName)”") { $0.setScope(id) })
        }
        // A menu keeps its tooltip while the list refreshes. Pin the displayed
        // Attend route, but always Unattend every current holder.
        let (attend, machines) = store.attendanceGate(for: id)
        let attendance = WorkRowAction(title: attend ? "Attend" : "Unattend",
                                       enabled: canChangeAttendance(id),
                                       help: store.attendanceHelp(id)) { window in
            guard !window.triaging, window.store.isAttended(id) != attend else { return }
            window.store.setAttended(attend, for: id, on: attend ? machines : nil, notices: window.notices)
        }
        var sections = [[attendance], navigation]
        if let abandon = abandonAction(for: id) { sections.append([abandon]) }
        return sections
    }

    func abandonAction(for id: WorkId) -> WorkRowAction? {
        let reason: String?
        switch store.endRoute(.abandon, for: id) {
        case nil: return nil
        case .offline(let machine): reason = store.offlineReason(machine, for: id)
        case .live: reason = canStartTriage ? nil : "Another triage action is in progress."
        }
        return WorkRowAction(title: "Abandon Work…", enabled: reason == nil, help: reason) { window in
            Task { await window.triage(.abandon, works: [id]) }
        }
    }
}

struct WorkKeyMonitor: NSViewRepresentable {
    let workWindow: WorkWindow

    func makeCoordinator() -> Coordinator { Coordinator(workWindow: workWindow) }

    func makeNSView(context: Context) -> NSView {
        let view = WindowReader(workWindow: workWindow)
        context.coordinator.install(for: view)
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {}

    static func dismantleNSView(_ view: NSView, coordinator: Coordinator) { coordinator.uninstall() }

    private final class WindowReader: NSView {
        weak var workWindow: WorkWindow?

        init(workWindow: WorkWindow) {
            self.workWindow = workWindow
            super.init(frame: .zero)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            guard let workWindow else { return }
            workWindow.nsWindow = window
            if window?.isKeyWindow == true { workWindow.store.becameKey(workWindow) }
        }
    }

    @MainActor
    final class Coordinator: NSObject {
        let workWindow: WorkWindow
        private weak var view: NSView?
        private var monitor: Any?
        private var heldModifier: NSEvent.ModifierFlags = []

        init(workWindow: WorkWindow) { self.workWindow = workWindow }

        func install(for view: NSView) {
            self.view = view
            monitor = NSEvent.addLocalMonitorForEvents(matching: [.keyDown, .flagsChanged, .scrollWheel]) { [weak self] event in
                guard let self, let window = self.view?.window else { return event }
                // Modifier transitions sometimes arrive without a window.
                let eventWindow = event.type == .flagsChanged ? event.window ?? NSApp.keyWindow : event.window
                guard window.acceptsPaneEvent(from: eventWindow) else { return event }
                return self.handle(event, in: window) ? nil : event
            }
            let center = NotificationCenter.default
            for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification,
                         NSWindow.willBeginSheetNotification, NSWindow.willCloseNotification] {
                center.addObserver(self, selector: #selector(windowChanged(_:)), name: name, object: nil)
            }
        }

        func uninstall() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            NotificationCenter.default.removeObserver(self)
            workWindow.switcher.cancel()
            workWindow.saveViewport()
        }

        @objc private func windowChanged(_ note: Notification) {
            guard let window = note.object as? NSWindow, window === view?.window else { return }
            switch note.name {
            case NSWindow.didBecomeKeyNotification: workWindow.store.becameKey(workWindow)
            case NSWindow.willCloseNotification: workWindow.store.close(workWindow)
            default:
                workWindow.switcher.cancel()
                workWindow.saveViewport()
            }
        }

        func handle(_ event: NSEvent, in window: NSWindow) -> Bool {
            switch event.type {
            case .flagsChanged:
                if workWindow.switcher.mode == .held, !event.modifierFlags.contains(heldModifier) { workWindow.switcher.commit(in: workWindow) }
                // Ghostty and WebKit still need the modifier-up event.
                return false
            case .scrollWheel:
                return workWindow.switcher.mode == nil && trackSwipe(event, in: window)
            case .keyDown:
                break
            default:
                return false
            }

            // Close before a switcher or embedded terminal can consume the key.
            if DesktopKeyBinding.closeWindow.matches(event) {
                window.performClose(nil)
                return true
            }
            let responder = window.firstResponder
            guard (responder as? NSTextInputClient)?.hasMarkedText() != true else { return false }
            if workWindow.switcher.mode != nil {
                switch event.keyCode {
                case 53: workWindow.switcher.cancel(); return true
                case 36, 76: workWindow.switcher.commit(in: workWindow); return true
                case 125: workWindow.switcher.move(1); return true
                case 126: workWindow.switcher.move(-1); return true
                default: break
                }
                if workWindow.switcher.mode == .search {
                    // Pass editing keys only to the palette field, never to a parked terminal.
                    return !(responder is NSTextView || responder is NSTextField)
                }
            }
            let actions = workWindow.switcher.mode == nil ? WorkAction.all : [.recent, .reverse]
            for action in actions {
                let binding = action.key
                guard binding.matches(event) else { continue }
                let unmodifiedTableShortcut = action.id == WorkAction.portfolio.id && binding.modifiers.isEmpty
                if unmodifiedTableShortcut || action.id == WorkAction.undo.id || action.id == WorkAction.scopeUp.id,
                   Self.acceptsTyping(responder) { continue }
                guard action.perform(workWindow) else { continue }
                if workWindow.switcher.mode == .held, [WorkAction.recent.id, WorkAction.reverse.id].contains(action.id),
                   let modifier = [NSEvent.ModifierFlags.control, .command, .option].first(where: binding.modifiers.contains) {
                    heldModifier = modifier
                }
                return true
            }
            return workWindow.switcher.mode != nil
        }

        static func acceptsTyping(_ responder: NSResponder?) -> Bool {
            if let editor = responder as? NSTextView {
                return ((editor.isFieldEditor ? editor.delegate as? NSTextField : nil)?.isEditable ?? editor.isEditable)
            }
            #if GHOSTTY_ENABLED
            if responder is GhosttyMetalView { return true }
            #endif
            if let view = responder as? NSView, insideWebView(view) { return true }
            return (responder as? NSTextField)?.isEditable == true
        }

        private func trackSwipe(_ event: NSEvent, in window: NSWindow) -> Bool {
            guard NSEvent.isSwipeTrackingFromScrollEventsEnabled, event.hasPreciseScrollingDeltas,
                  event.phase == .began, abs(event.scrollingDeltaX) > abs(event.scrollingDeltaY),
                  let content = window.contentView else { return false }
            let direction: WorkHistoryDirection = event.scrollingDeltaX > 0 ? .back : .forward
            let location = content.superview?.convert(event.locationInWindow, from: nil) ?? event.locationInWindow
            guard workWindow.canStep(direction), !Self.consumesSwipe(content.hitTest(location), direction: direction) else { return false }
            let generation = workWindow.navigationGeneration
            event.trackSwipeEvent(options: [.lockDirection, .clampGestureAmount],
                                  dampenAmountThresholdMin: -1, max: 1) { [weak self, weak window] amount, _, complete, _ in
                guard complete, abs(amount) >= 1, let self, let window,
                      window.acceptsPaneEvent(from: window), self.workWindow.navigationGeneration == generation else { return }
                self.workWindow.step(direction)
            }
            return true
        }

        private static func insideWebView(_ view: NSView?) -> Bool {
            var current = view
            while let parent = current {
                if parent is WKWebView { return true }
                current = parent.superview
            }
            return false
        }

        private static func consumesSwipe(_ view: NSView?, direction: WorkHistoryDirection) -> Bool {
            if insideWebView(view) { return true }
            var current = view
            while let parent = current {
                if let scroll = parent as? NSScrollView, let document = scroll.documentView {
                    let visible = scroll.documentVisibleRect
                    if direction == .back ? visible.minX > document.bounds.minX : visible.maxX < document.bounds.maxX {
                        return true
                    }
                }
                current = parent.superview
            }
            return false
        }
    }
}

struct WorkGoActions: View {
    @FocusedValue(\.workWindow) private var workWindow
    let openWork: () -> Void

    var body: some View {
        if let workWindow {
            ForEach(WorkAction.go) { action in
                menuItem(action, in: workWindow)
            }
            Menu("Go to Sidebar Target") {
                ForEach(WorkAction.numbered) { action in
                    menuItem(action, in: workWindow)
                }
            }
        } else {
            Button(WorkAction.portfolio.title, action: openWork)
        }
    }

    @ViewBuilder
    private func menuItem(_ action: WorkAction, in workWindow: WorkWindow) -> some View {
        let button = Button(action.title(in: workWindow)) { action.choose(in: workWindow) }
            .disabled(!action.enabled(workWindow))
        let key = action.key
        // A menu equivalent would reclaim ⌘↑ after the monitor yields to an editor.
        if !key.eventModifiers.isEmpty, action.id != WorkAction.scopeUp.id {
            button.keyboardShortcut(key)
        } else {
            button
        }
    }

}
