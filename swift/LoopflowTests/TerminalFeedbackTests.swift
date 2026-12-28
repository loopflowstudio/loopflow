#if os(macOS) && canImport(GhosttyKit)
import AppKit
import Foundation
import GhosttyKit
import IOKit
import Loopflow
import QuartzCore
import Testing
@testable import LoopflowMac

@Suite("Terminal feedback", .serialized)
struct TerminalFeedbackTests {
    @Test @MainActor
    func terminalReadingSyncFindsWrappedPassagesAndKeepsTheViewportOnAMiss() async throws {
        let manager = GhosttyManager.shared
        manager.initialize()
        let terminal = TerminalIdentity.shell("reading-sync-\(UUID())", workspaceId: .init(rawValue: "ws_fixture"), machineId: fixtureMachineId)
        let pool = GhosttySurfacePool()
        let passage = "A distinctive reading passage long enough to wrap across several terminal rows"
        let below = "The newest terminal output"
        let rows = (1...65).map { "Output row \($0)" }.joined(separator: "\n")
        let script = """
            printf '%s\\n' '\(passage)'
            printf '%s\\n' '\(rows)'
            printf '%s\\n' '\(below)'
            exec /bin/cat
            """
        let view = pool.view(for: terminal)
        defer { pool.release(terminal) }
        view.workingDirectory = NSTemporaryDirectory()
        view.command = connectedRelay(script)
        view.setFrameSize(CGSize(width: 320, height: 360))
        view.createSurface(manager: manager)
        // Offscreen surfaces do not get display callbacks. Draw them here so
        // the native renderer publishes its scrollbar through the app callback.
        let surface = try #require(view.surface)
        ghostty_surface_set_occlusion(surface, true)
        try await waitForTerminal(view, timeout: .seconds(5)) {
            ghostty_surface_draw(surface)
            return view.connectionAcceptsInput && view.scrollbar.map { $0.offset > 0 } == true && terminalViewport(view).contains(below)
        }
        let bottom = try #require(view.scrollbar?.offset)

        func chat(reading text: String) -> SessionChatModel {
            let model = SessionChatModel()
            let key = ChatItemKey(sourceGen: "fixture", recordLocator: "0", partOrdinal: 0)
            let item = ChatItem(key: key, content: .message(body: .init(text)))
            let turn = ChatTurn(key: key, conversation: .init(harness: nil, agentSessionID: "fixture"),
                                state: .ended, items: [item])
            model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
            model.restoreReadingPlace(key, savedAt: .now) { _ in }
            return model
        }
        let missing = chat(reading: "This passage does not exist in the terminal.")
        // Output can advance before the next scrollbar callback. A miss must
        // restore the live bottom before another search can move the viewport.
        let extra = "One more line\r\n"
        ghostty_surface_process_output(surface, extra, UInt(extra.utf8.count))
        let latest = terminalViewport(view)
        try #require(latest.contains(below) && latest.contains("One more line"))
        pool.enterTerminal(terminal, from: missing)
        #expect(view.scrollbar?.offset == bottom)
        #expect(terminalViewport(view) == latest)

        let found = chat(reading: passage)
        pool.enterTerminal(terminal, from: found)
        try await waitForTerminal(view, timeout: .seconds(5)) {
            ghostty_surface_draw(surface)
            return view.scrollbar.map { $0.offset < bottom } == true && terminalViewport(view).contains(passage)
        }
        let detached = try #require(view.scrollbar?.offset)
        let reading = terminalViewport(view)

        pool.enterTerminal(terminal, from: missing)
        #expect(view.scrollbar?.offset == detached)
        #expect(terminalViewport(view) == reading)
    }

    @Test("Link hover classifies the target or refusal and changes the cursor")
    @MainActor
    func hyperlinkHover() {
        let view = GhosttyMetalView(terminal: .session("link-preview", machineId: fixtureMachineId))
        view.setMouseShape(GHOSTTY_MOUSE_SHAPE_POINTER)
        view.showLinkTarget("https://github.com@evil.example/")
        #expect(view.hoveredLinkFeedback == "Invalid web link.")
        #expect(view.terminalCursor == .operationNotAllowed)
        view.showLinkTarget("https://example.com/%E2%80%AEtest")
        #expect(view.hoveredLinkFeedback == "Invalid link.")
        view.showLinkTarget("")
        #expect(view.hoveredLinkFeedback == "Invalid link.")
        #expect(view.terminalCursor == .operationNotAllowed)
        view.setMouseShape(GHOSTTY_MOUSE_SHAPE_TEXT)
        view.showLinkTarget("../AGENTS.md:12")
        #expect(view.terminalCursor == .operationNotAllowed)
        let model = SessionChatModel()
        view.chatModel = model
        model.apply(.available(transcriptWithDirectories("swift")))
        view.showLinkTarget("../AGENTS.md:12")
        #expect(view.hoveredLinkFeedback == "../AGENTS.md:12")
        #expect(view.terminalCursor == .pointingHand)
        view.showLinkTarget("/tmp/file#L12")
        #expect(view.hoveredLinkFeedback == "/tmp/file#L12")
        #expect(view.terminalCursor == .pointingHand)
        view.showLinkTarget(nil)
        #expect(view.hoveredLinkFeedback == nil)
        #expect(view.terminalCursor == .iBeam)
    }

    @Test("A paused Session previews and opens its OSC 8 link", .requiresDisplay)
    @MainActor
    func sessionHyperlink() async throws {
        final class PointerWindow: NSWindow {
            var pointer = NSPoint.zero
            override var isKeyWindow: Bool { true }
            override var mouseLocationOutsideOfEventStream: NSPoint { pointer }
        }
        _ = NSApplication.shared
        let manager = GhosttyManager.shared
        manager.initialize()
        let view = GhosttyMetalView(terminal: .session("link-proof", machineId: fixtureMachineId))
        view.workingDirectory = NSTemporaryDirectory()
        view.command = #"/bin/sh -c 'printf "\033]8;;https://example.com\007link-proof\033]8;;\007\n"; exec /bin/cat'"#
        let mount = GhosttyTerminalMount(terminal: view)
        let window = PointerWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 480),
                                   styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = mount
        defer { view.destroySurface(); window.contentView = nil }
        mount.layoutSubtreeIfNeeded()
        view.createSurface(manager: manager)
        let surface = try #require(view.surface)
        try #require(!view.connectionAcceptsInput)
        let deadline = ContinuousClock.now + .seconds(5)
        while true {
            if case .available(let text, _) = try view.readText(region: .screen, maxBytes: 8192),
               text.contains("link-proof") { break }
            try #require(ContinuousClock.now < deadline, "The Session did not print its hyperlink.")
            try await Task.sleep(for: .milliseconds(10))
        }
        let grid = ghostty_surface_size(surface)
        let scale = window.backingScaleFactor
        let cell = NSPoint(x: GhosttyTerminalPadding.x + CGFloat(grid.cell_width_px) / scale / 2,
                           y: view.bounds.height - GhosttyTerminalPadding.y - CGFloat(grid.cell_height_px) / scale / 2)
        let point = view.convert(cell, to: nil)
        let command = NSEvent.ModifierFlags.command.union(.init(rawValue: UInt(NX_DEVICELCMDKEYMASK)))
        func mouse(_ type: NSEvent.EventType, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try #require(NSEvent.mouseEvent(with: type, location: point, modifierFlags: flags, timestamp: 0,
                                           windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                           clickCount: 1, pressure: 1))
        }
        func modifiers(_ flags: NSEvent.ModifierFlags) throws -> NSEvent {
            try #require(NSEvent.keyEvent(with: .flagsChanged, location: point, modifierFlags: flags, timestamp: 0,
                                          windowNumber: window.windowNumber, context: nil, characters: "",
                                          charactersIgnoringModifiers: "", isARepeat: false, keyCode: 0x37))
        }
        view.mouseMoved(with: try mouse(.mouseMoved))
        #expect(view.hoveredLinkFeedback == nil)
        view.flagsChanged(with: try modifiers(command))
        #expect(view.hoveredLinkFeedback == "https://example.com")
        view.cursorUpdate(with: try mouse(.mouseMoved, command))
        #expect(NSCursor.current == .pointingHand)
        view.flagsChanged(with: try modifiers([]))
        #expect(view.hoveredLinkFeedback == nil)

        window.pointer = point
        try #require(window.makeFirstResponder(nil))
        try #require(window.firstResponder !== view)
        NSApp.sendEvent(try modifiers(command))
        #expect(view.hoveredLinkFeedback == "https://example.com")
        #expect(view.terminalCursor == .pointingHand)
        NSApp.sendEvent(try modifiers([]))
        #expect(view.hoveredLinkFeedback == nil)
        #expect(view.terminalCursor != .pointingHand)
        #expect(window.firstResponder !== view)

        var opened: TerminalHyperlink?
        view.onOpenLink = { opened = $0 }
        view.mouseDown(with: try mouse(.leftMouseDown, command))
        view.mouseUp(with: try mouse(.leftMouseUp, command))
        try await eventually { opened != nil }
        #expect(opened == .web(try #require(URL(string: "https://example.com"))))

        // A prompt arriving between mouse-up and delivery cannot move the link.
        func output(_ text: String) {
            ghostty_surface_process_output(surface, text, UInt(text.utf8.count))
            manager.tick()
        }
        opened = nil
        let model = SessionChatModel()
        view.chatModel = model
        model.apply(.available(transcriptWithDirectories("swift")))
        output("\u{1b}]7;file://remote.invalid/checkout/\u{7}\u{1b}[2J\u{1b}[HLoopflow/Foo.swift:42")
        view.mouseMoved(with: try mouse(.mouseMoved, command))
        view.mouseDown(with: try mouse(.leftMouseDown, command))
        view.mouseUp(with: try mouse(.leftMouseUp, command))
        model.apply(.available(transcriptWithDirectories("rust")))
        output("\u{1b}]7;file://remote.invalid/checkout/rust/\u{7}")
        #expect(view.reportedDirectory == "/checkout/rust/")
        try await eventually { opened != nil }
        #expect(opened == TerminalHyperlink(target: "Loopflow/Foo.swift:42", directories: ["swift", "/checkout/"]))
    }

    @Test("A mouse-reporting TUI still previews and opens OSC 8 links on bare ⌘", .requiresDisplay)
    @MainActor
    func mouseCapturedHyperlink() async throws {
        final class PointerWindow: NSWindow {
            var pointer = NSPoint.zero
            override var isKeyWindow: Bool { true }
            override var mouseLocationOutsideOfEventStream: NSPoint { pointer }
        }
        _ = NSApplication.shared
        let manager = GhosttyManager.shared
        manager.initialize()
        let view = GhosttyMetalView(terminal: .session("link-captured", machineId: fixtureMachineId))
        view.workingDirectory = NSTemporaryDirectory()
        view.command = #"/bin/sh -c 'printf "\033[?1002h\033[?1006h\033]8;;https://github.com/loopflowstudio/loopflow/pull/2061\007PR #2061\033]8;;\007\n"; exec /bin/cat'"#
        let mount = GhosttyTerminalMount(terminal: view)
        let window = PointerWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 480),
                                   styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = mount
        defer { view.destroySurface(); window.contentView = nil }
        mount.layoutSubtreeIfNeeded()
        view.createSurface(manager: manager)
        let surface = try #require(view.surface)
        let deadline = ContinuousClock.now + .seconds(5)
        while true {
            if case .available(let text, _) = try view.readText(region: .screen, maxBytes: 8192),
               text.contains("PR #2061"), ghostty_surface_mouse_captured(surface) { break }
            try #require(ContinuousClock.now < deadline, "The TUI did not enable mouse capture and print its hyperlink.")
            try await Task.sleep(for: .milliseconds(10))
        }
        let grid = ghostty_surface_size(surface)
        let scale = window.backingScaleFactor
        let cell = NSPoint(x: GhosttyTerminalPadding.x + CGFloat(grid.cell_width_px) / scale / 2,
                           y: view.bounds.height - GhosttyTerminalPadding.y - CGFloat(grid.cell_height_px) / scale / 2)
        let point = view.convert(cell, to: nil)
        window.pointer = point
        let command = NSEvent.ModifierFlags.command.union(.init(rawValue: UInt(NX_DEVICELCMDKEYMASK)))
        func mouse(_ type: NSEvent.EventType, _ flags: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try #require(NSEvent.mouseEvent(with: type, location: point, modifierFlags: flags, timestamp: 0,
                                           windowNumber: window.windowNumber, context: nil, eventNumber: 0,
                                           clickCount: 1, pressure: 1))
        }
        func modifiers(_ flags: NSEvent.ModifierFlags) throws -> NSEvent {
            try #require(NSEvent.keyEvent(with: .flagsChanged, location: point, modifierFlags: flags, timestamp: 0,
                                          windowNumber: window.windowNumber, context: nil, characters: "",
                                          charactersIgnoringModifiers: "", isARepeat: false, keyCode: 0x37))
        }
        try #require(window.makeFirstResponder(view))
        view.mouseMoved(with: try mouse(.mouseMoved))
        #expect(view.hoveredLinkFeedback == nil)
        view.flagsChanged(with: try modifiers(command))
        #expect(view.hoveredLinkFeedback == "https://github.com/loopflowstudio/loopflow/pull/2061")
        #expect(view.terminalCursor == .pointingHand)
        view.flagsChanged(with: try modifiers([]))
        #expect(view.hoveredLinkFeedback == nil)

        try #require(window.makeFirstResponder(nil))
        NSApp.sendEvent(try modifiers(command))
        #expect(view.hoveredLinkFeedback == "https://github.com/loopflowstudio/loopflow/pull/2061")
        #expect(view.terminalCursor == .pointingHand)

        var opened: TerminalHyperlink?
        view.onOpenLink = { opened = $0 }
        view.mouseDown(with: try mouse(.leftMouseDown, command))
        view.mouseUp(with: try mouse(.leftMouseUp, command))
        let clickDeadline = ContinuousClock.now + .seconds(2)
        while opened == nil {
            try #require(ContinuousClock.now < clickDeadline, "Ghostty did not deliver the OSC 8 click under mouse capture.")
            try await Task.sleep(for: .milliseconds(10))
        }
        #expect(opened == .web(try #require(URL(string: "https://github.com/loopflowstudio/loopflow/pull/2061"))))
    }

    @Test("Host Copy, Paste and Find do not consume modified TUI shortcuts")
    func shortcutOwnership() {
        for (key, shortcut) in [("c", GhosttyTerminalShortcut.copy), ("v", .paste), ("f", .find)] {
            #expect(GhosttyTerminalShortcut(characters: key, modifiers: .command) == shortcut)
            #expect(GhosttyTerminalShortcut(characters: key.uppercased(), modifiers: [.command, .capsLock]) == shortcut)
            for extra in [NSEvent.ModifierFlags.shift, .control, .option] {
                #expect(GhosttyTerminalShortcut(characters: key, modifiers: [.command, extra]) == nil)
            }
            #expect(GhosttyTerminalShortcut(characters: key, modifiers: .control) == nil)
            #expect(GhosttyTerminalShortcut(characters: key, modifiers: []) == nil)
        }
        #expect(GhosttyTerminalShortcut(characters: "t", modifiers: .command) == nil)
    }

    @Test("⌘` and ⌘⇧` leave the terminal to cycle windows; ⌃` and plain ` stay with it")
    func windowCycleBelongsToAppKit() {
        #expect(GhosttyTerminalShortcut(characters: "`", modifiers: .command) == .cycleWindows)
        #expect(GhosttyTerminalShortcut(characters: "~", modifiers: [.command, .shift]) == .cycleWindows)
        #expect(GhosttyTerminalShortcut(characters: "`", modifiers: .control) == nil)
        #expect(GhosttyTerminalShortcut(characters: "`", modifiers: []) == nil)
        #expect(GhosttyTerminalShortcut(characters: "`", modifiers: [.command, .option]) == nil)
    }

    @Test("Copy notices stay with the originating window and retained view")
    @MainActor
    func copyNoticeOwnership() {
        let firstPool = GhosttySurfacePool()
        let secondPool = GhosttySurfacePool()
        let terminal = TerminalIdentity.shell("copy-notice", workspaceId: .init(rawValue: "ws_fixture"), machineId: fixtureMachineId)
        let first = firstPool.view(for: terminal)
        _ = secondPool.view(for: terminal)
        for message in ["Copied 1 line", nil] {
            let notice = Notification(name: .ghosttyCopyConfirmation, object: first.programStatus.incarnation,
                                      userInfo: message.map { ["message": $0] })
            #expect(firstPool.ownsCopyConfirmation(notice, terminal: terminal))
            #expect(!secondPool.ownsCopyConfirmation(notice, terminal: terminal))
        }
        firstPool.release(terminal)
        _ = firstPool.view(for: terminal)
        let lateDismissal = Notification(name: .ghosttyCopyConfirmation, object: first.programStatus.incarnation)
        #expect(!firstPool.ownsCopyConfirmation(lateDismissal, terminal: terminal))
    }

    @Test("Copy, Find and hidden retained surfaces preserve text", .requiresDisplay)
    @MainActor
    func retainedFeedback() async throws {
        _ = NSApplication.shared
        let manager = GhosttyManager.shared
        manager.initialize()
        let view = GhosttyMetalView(terminal: .shell("feedback-proof", workspaceId: .init(rawValue: "ws_fixture"), machineId: "fixture"))
        view.workingDirectory = NSTemporaryDirectory()
        let fixture = ProcessInfo.processInfo.environment["LOOPFLOW_TERMINAL_FEEDBACK_INPUT"]
        let script = fixture.map { "cat \(shellEscape($0))" } ?? #"printf "error alpha\nerror 界 é\nfeedback-ready\n""#
        view.command = connectedRelay(script + "; exec /bin/cat")
        let mount = GhosttyTerminalMount(terminal: view)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 480),
                              styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = mount
        defer { view.destroySurface(); window.contentView = nil }
        mount.layoutSubtreeIfNeeded()
        view.createSurface(manager: manager)
        let surface = try #require(view.surface)
        try await waitForTerminal(view, timeout: .seconds(5)) {
            view.connectionAcceptsInput && terminalViewport(view).contains("feedback-ready")
        }
        // The offscreen window stays occluded. Copy receipts require a visible surface.
        ghostty_surface_set_feedback(surface, true, NSWorkspace.shared.accessibilityDisplayShouldReduceMotion)
        var observations: [[String: Any]] = []
        func measure(_ scenario: String, _ action: () -> Void) {
            let state = observations.contains { $0["scenario"] as? String == scenario } ? "warm" : "first"
            let start = CACurrentMediaTime()
            action()
            ghostty_surface_draw(surface)
            observations.append(["scenario": scenario, "metric": "action_to_draw_call_ms",
                                 "state": state, "scale": window.backingScaleFactor,
                                 "milliseconds": (CACurrentMediaTime() - start) * 1000])
        }
        for _ in 0..<5 { measure("idle") {} }
        view.performBinding("select_all")
        var text = ghostty_text_s()
        var receipt: UInt64 = 0
        #expect(ghostty_surface_read_selection_receipt(surface, &text, &receipt))
        let original = String(decoding: UnsafeRawBufferPointer(start: text.text, count: Int(text.text_len)), as: UTF8.self)
        ghostty_surface_free_text(surface, &text)
        #expect(original.contains("feedback-ready"))
        #expect(original.contains("界"))
        #expect(window.makeFirstResponder(view))
        let copy = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: .command, timestamp: 0, windowNumber: window.windowNumber, context: nil,
            characters: "c", charactersIgnoringModifiers: "c", isARepeat: false, keyCode: 8))
        for _ in 0..<5 {
            measure("copy") { #expect(view.performKeyEquivalent(with: copy)) }
            #expect(NSPasteboard.general.string(forType: .string) == original)
        }
        #expect(ghostty_surface_read_selection_receipt(surface, &text, &receipt))
        ghostty_surface_free_text(surface, &text)
        #expect(ghostty_surface_confirm_copy(surface, receipt))
        view.performBinding("select_all")
        #expect(!ghostty_surface_confirm_copy(surface, receipt))
        view.searchBar.open(needle: "error")
        for _ in 0..<5 { measure("find") { view.performBinding("navigate_search:next") } }
        view.performBinding("end_search")
        view.searchBar.end()
        for _ in 0..<5 {
            measure("retained-return") {
                window.contentView = NSView()
                window.contentView = mount
                mount.layoutSubtreeIfNeeded()
            }
            #expect(view.surface == surface)
        }
        for _ in 0..<5 {
            measure("typing") { view.insertText("unsent-draft", replacementRange: NSRange(location: NSNotFound, length: 0)) }
        }
        ghostty_surface_set_feedback(surface, true, true)
        ghostty_surface_set_feedback(surface, false, true)
        #expect(!ghostty_surface_confirm_copy(surface, receipt))
        if let output = ProcessInfo.processInfo.environment["LOOPFLOW_TERMINAL_FEEDBACK_OUTPUT"] {
            let data = try JSONSerialization.data(withJSONObject: observations, options: [.prettyPrinted, .sortedKeys])
            try data.write(to: URL(fileURLWithPath: output))
        }
    }
}
#endif
