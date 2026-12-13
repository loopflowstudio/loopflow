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
    var enabled: (WorkStore) -> Bool = { _ in true }
    let run: (WorkStore) -> Void

    static let search = Self(id: "search", title: "Command Palette", defaultKey: .init(.character("k"), .command)) { $0.switcher.open(.search, in: $0) }
    static let allWork = Self(id: "all-work", title: "All Work", defaultKey: .init(.character("m"), [])) { $0.navigate(to: .init(place: .allWork)) }
    static let sidebar = Self(id: "toggle-sidebar", title: "Toggle Sidebar", defaultKey: .init(.character("\\"), .command)) {
        $0.preferences.sidebarCollapsed.toggle()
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
                                  enabled: { !$0.projection.waiting.isEmpty }) { $0.jumpToNextWaiting() }
    static let unattend = Self(id: "unattend", title: "Unattend Work", defaultKey: .init(.character("w"), .command),
                            enabled: { store in !store.triaging && store.selectedAttendedWork.map { store.canSetAttended($0) } == true }) {
        if let work = $0.selectedAttendedWork { $0.unattend(work) }
    }
    static let undo = Self(id: "undo-triage", title: "Undo Sidebar Triage", defaultKey: .init(.character("z"), .command),
                           enabled: { $0.canUndoTriage }) { store in
        Task { await store.undoTriage() }
    }
    static let numbered = (1...9).map { number in
        Self(id: "goto-\(number)", title: "Sidebar Target \(number)", defaultKey: .init(.character(Character(String(number))), .command),
             enabled: { $0.navigationTargets.count >= number }) {
            if let target = $0.navigationTargets.dropFirst(number - 1).first { $0.navigate(to: .init(place: target)) }
        }
    }

    static let openFile = Self(id: "open-file", title: "Open File", defaultKey: .init(.character("p"), .command),
                               enabled: { $0.canvas.selection != nil }) { store in
        store.companion(for: store.canvas).searchRequest += 1
        store.navigate(to: .init(place: store.canvas, target: .files))
    }

    static let modes = CompanionMode.allCases.enumerated().map { index, mode in
        Self(id: "companion-" + mode.rawValue.lowercased(), title: mode.rawValue,
             defaultKey: .init(.character(Character(String(index + 1))), [.option, .command]),
             enabled: { $0.canvas.selection != nil }) { $0.showCompanion(mode) }
    }

    static let shell = Self(id: "toggle-shell", title: "Toggle Shell", defaultKey: .init(.character("j"), .command),
                            enabled: { $0.canvas.selection != nil }) { $0.toggleShell() }
    static let zoom = Self(id: "zoom-pane", title: "Zoom Pane", defaultKey: .init(.return, [.command, .shift]),
                           enabled: { $0.canvas.selection != nil }) { $0.preferences.zoomed.toggle() }

    private static let navigation = [search, openFile, shell, zoom, allWork, sidebar, back, forward, recent, reverse, nextWaiting] + modes
    private static let triage = [unattend, undo]
    static let all = navigation + triage + numbered
    static let go = navigation.filter { $0.id != reverse.id }
    static let commands = go.filter { $0.id != search.id } + triage

    // A menu or palette choice has no modifier release to commit a held switch.
    func choose(in store: WorkStore) {
        if id == Self.recent.id { store.switcher.open(.picker, in: store) }
        else { perform(store) }
    }

    @discardableResult
    func perform(_ store: WorkStore) -> Bool {
        guard enabled(store) else { return false }
        run(store)
        return true
    }
}

struct WorkKeyMonitor: NSViewRepresentable {
    let store: WorkStore
    let sidebarFocused: Bool

    func makeCoordinator() -> Coordinator { Coordinator(store: store) }

    func makeNSView(context: Context) -> NSView {
        let view = WindowReader(store: store)
        context.coordinator.install(for: view)
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        context.coordinator.sidebarFocused = sidebarFocused
    }

    static func dismantleNSView(_ view: NSView, coordinator: Coordinator) { coordinator.uninstall() }

    private final class WindowReader: NSView {
        weak var store: WorkStore?

        init(store: WorkStore) {
            self.store = store
            super.init(frame: .zero)
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            store?.window = window
            if let window, window.styleMask.contains(.titled) {
                window.titlebarAppearsTransparent = true
                window.titleVisibility = .hidden
                window.styleMask.insert(.fullSizeContentView)
            }
        }
    }

    @MainActor
    final class Coordinator: NSObject {
        let store: WorkStore
        private weak var view: NSView?
        private var monitor: Any?
        private var heldModifier: NSEvent.ModifierFlags = []
        var sidebarFocused = false

        init(store: WorkStore) { self.store = store }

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
            center.addObserver(self, selector: #selector(interrupt(_:)), name: NSWindow.didResignKeyNotification, object: nil)
            center.addObserver(self, selector: #selector(interrupt(_:)), name: NSWindow.willBeginSheetNotification, object: nil)
        }

        func uninstall() {
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            NotificationCenter.default.removeObserver(self)
            store.switcher.cancel()
            store.saveViewport()
        }

        @objc private func interrupt(_ note: Notification) {
            guard let window = note.object as? NSWindow, window === view?.window else { return }
            store.switcher.cancel()
            store.saveViewport()
        }

        func handle(_ event: NSEvent, in window: NSWindow) -> Bool {
            switch event.type {
            case .flagsChanged:
                if store.switcher.mode == .held, !event.modifierFlags.contains(heldModifier) { store.switcher.commit(in: store) }
                // Ghostty and WebKit still need the modifier-up event.
                return false
            case .scrollWheel:
                return store.switcher.mode == nil && trackSwipe(event, in: window)
            case .keyDown:
                break
            default:
                return false
            }

            let responder = window.firstResponder
            guard (responder as? NSTextInputClient)?.hasMarkedText() != true else { return false }
            if store.switcher.mode != nil {
                switch event.keyCode {
                case 53: store.switcher.cancel(); return true
                case 36, 76: store.switcher.commit(in: store); return true
                case 125: store.switcher.move(1); return true
                case 126: store.switcher.move(-1); return true
                default: break
                }
                if store.switcher.mode == .search {
                    // Pass editing keys only to the palette field, never to a parked terminal.
                    return !(responder is NSTextView || responder is NSTextField)
                }
            }
            let actions = store.switcher.mode == nil ? WorkAction.all : [.recent, .reverse]
            for action in actions {
                let binding = action.key
                guard binding.matches(characters: event.charactersIgnoringModifiers, keyCode: event.keyCode,
                                      specialKey: event.specialKey, modifiers: event.modifierFlags) else { continue }
                if action.id == WorkAction.allWork.id, binding.modifiers.isEmpty,
                   sidebarFocused || Self.acceptsTyping(responder) { continue }
                if action.id == WorkAction.undo.id, Self.acceptsTyping(responder) { continue }
                guard action.perform(store) else { continue }
                if store.switcher.mode == .held, [WorkAction.recent.id, WorkAction.reverse.id].contains(action.id),
                   let modifier = [NSEvent.ModifierFlags.control, .command, .option].first(where: binding.modifiers.contains) {
                    heldModifier = modifier
                }
                return true
            }
            return store.switcher.mode != nil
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
            guard store.canStep(direction), !Self.consumesSwipe(content.hitTest(location), direction: direction) else { return false }
            let generation = store.navigationGeneration
            event.trackSwipeEvent(options: [.lockDirection, .clampGestureAmount],
                                  dampenAmountThresholdMin: -1, max: 1) { [weak self, weak window] amount, _, complete, _ in
                guard complete, abs(amount) >= 1, let self, let window,
                      window.acceptsPaneEvent(from: window), self.store.navigationGeneration == generation else { return }
                self.store.step(direction)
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
    @FocusedValue(\.workStore) private var store
    let openWork: () -> Void

    var body: some View {
        if let store {
            ForEach(WorkAction.go) { action in
                menuItem(action, in: store)
            }
            Menu("Go to Sidebar Target") {
                ForEach(WorkAction.numbered) { action in
                    menuItem(action, in: store)
                }
            }
        } else {
            Button(WorkAction.allWork.title, action: openWork)
        }
    }

    @ViewBuilder
    private func menuItem(_ action: WorkAction, in store: WorkStore) -> some View {
        let button = Button(action.title) { action.choose(in: store) }
            .disabled(!action.enabled(store))
        let key = action.key
        if !key.eventModifiers.isEmpty {
            button.keyboardShortcut(key)
        } else {
            button
        }
    }

}
