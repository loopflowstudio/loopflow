#if os(macOS) && canImport(GhosttyKit)
import AppKit
import Foundation
import GhosttyKit
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite(.requiresDisplay, .serialized)
@MainActor
struct SessionConnectionProofTests {
    @Test("A mounted Session keeps selected scrollback through server replacement, shared input and exit", .timeLimit(.minutes(1)))
    func nativeOpeningAndRecovery() async throws {
        _ = NSApplication.shared
        try await withPreparedSession(provider: #"""
        #!/bin/bash
        if [ "$1" = --version ]; then echo '2.1.302'; exit; fi
        printf '%s\n' "$$" >> "$HOME/launches"
        stty echo < /dev/tty
        for n in {1..100}; do printf 'history-%03d\n' "$n"; done
        printf 'session-proof-ready\n'
        while IFS= read -r -t 20 line < /dev/tty; do
          [ "$line" = quit ] && exit 0
          printf '%s\n' "$line" >> "$HOME/answers"
          printf 'received:%s\n' "$line"
        done
        """#) { lf, server, record in
            let manager = GhosttyManager.shared
            manager.initialize()
            try #require(manager.state == .ready)
            let view = GhosttyMetalView(terminal: .session(record.id, machineId: fixtureMachineId))
            view.workingDirectory = lf.cwd.path
            view.command = buildGhosttyShellCommand(argv: record.openArgv, env: lf.environment)
            let mount = GhosttyTerminalMount(terminal: view)
            let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 800, height: 480),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.contentView = mount
            defer { view.destroySurface(); window.contentView = nil }
            mount.layoutSubtreeIfNeeded()
            view.createSurface(manager: manager)
            let surface = try #require(view.surface)
            try #require(window.makeFirstResponder(view))
            try await waitForTerminal(view) { view.connectionAcceptsInput && terminalViewport(view).contains("session-proof-ready") }
            let frame = view.frame
            try type("before\r", into: view)
            try await waitForTerminal(view) { terminalViewport(view).contains("received:before") }
            let restore = preservePasteboard(.general)
            defer { restore() }
            let incarnation = view.programStatus.incarnation
            @MainActor func press(_ text: String, _ code: UInt16) throws {
                let event = try terminalKeyEvent(text, code, .command, windowNumber: window.windowNumber)
                if !view.performKeyEquivalent(with: event) { view.keyDown(with: event) }
            }
            @MainActor func checkReading(_ viewport: String, selection: String) throws {
                #expect(view.surface == surface)
                #expect(view.programStatus.incarnation == incarnation)
                #expect(view.frame == frame)
                #expect(window.firstResponder === view)
                #expect(terminalViewport(view) == viewport)
                #expect(view.selectionForFind == selection)
                NSPasteboard.general.clearContents()
                try press("c", 8)
                #expect(NSPasteboard.general.string(forType: .string) == selection)
            }

            try press("\u{f72c}", 116)
            let middle = terminalViewport(view)
            try #require(!middle.contains("received:before") && middle.hasPrefix("history-"))
            try view.selectCells(row: 4, from: 0, through: 10.4)
            let selected = try #require(middle.components(separatedBy: "\n").dropFirst(4).first)
            try #require(view.selectionForFind == selected)
            await server.stop()
            try await waitForTerminal(view) { !view.connectionAcceptsInput }
            try checkReading(middle, selection: selected)
            try press("\u{f729}", 115)
            let top = terminalViewport(view)
            try #require(top.contains("history-001\n") && top != middle)
            try type("discarded\r", into: view)
            try checkReading(top, selection: selected)
            _ = try await server.status()
            try await waitForTerminal(view) { view.connectionAcceptsInput }
            try checkReading(top, selection: selected)

            let location = server.location()
            let machine = try await ServerClient.machineID(location: location)
            let transport = LiveWorkTransport(location: location)
            var viewers: Viewers?
            let observer = Task {
                for try await session in transport.observeSession(record.id, on: machine) {
                    viewers = session.viewers
                }
            }
            defer { observer.cancel() }
            try await eventually("Desktop owns the size") { viewers?.sizeOwner != nil }
            let desktop = try #require(viewers)
            let second = GhosttyMetalView(terminal: view.terminal)
            second.frame = frame
            second.workingDirectory = lf.cwd.path
            second.command = buildGhosttyShellCommand(argv: [lf.binary, "session", "resume", record.id], env: lf.environment)
            second.createSurface(manager: manager)
            defer { second.destroySurface() }
            try await waitForTerminalLine("received:before", in: second)
            try type("shared\r", into: second)
            try await waitForTerminalLine("received:shared", in: second)
            try await eventually("second viewer owns the size", showing: { String(describing: viewers) }) {
                viewers?.viewerCount == 2 && viewers?.sizeOwner != nil && viewers?.sizeOwner != desktop.sizeOwner
            }
            #expect(viewers?.terminalId == desktop.terminalId)
            #expect(view.connectionAcceptsInput)
            try checkReading(top, selection: selected)
            // An offscreen NSWindow never becomes key. Send the same focus change as AppKit.
            ghostty_surface_set_focus(surface, true)
            try await eventually("Desktop focus takes sizing back") { viewers?.sizeOwner == desktop.sizeOwner }
            try checkReading(top, selection: selected)
            try type("after\r", into: view)
            try await waitForTerminal(view) { terminalViewport(view).contains("received:after") }
            #expect(try String(contentsOf: lf.cwd.appendingPathComponent("answers"), encoding: .utf8) == "before\nshared\nafter\n")
            #expect(try String(contentsOf: lf.cwd.appendingPathComponent("launches"), encoding: .utf8).split(separator: "\n").count == 1)
            try type("quit\r", into: view)
            try await waitForTerminal(view) { view.childExited && view.connectionReading?.state == .ended }
            #expect(view.connectionReading?.title == "Session ended.")
            #expect(!view.connectionBar.isHidden)
            #expect(terminalViewport(view).contains("received:after"))
            try press("\u{f729}", 115)
            try view.selectCells(row: 4, from: 0, through: 10.4)
            let finalSelection = try #require(top.components(separatedBy: "\n").dropFirst(4).first)
            try checkReading(top, selection: finalSelection)
            view.destroySurface()
            #expect(view.surface == nil)
        }
    }

    private func type(_ text: String, into view: GhosttyMetalView) throws {
        for character in text {
            let value = String(character)
            let key = try terminalKeyEvent(value, character == "\r" ? 36 : 0, windowNumber: view.window?.windowNumber ?? 0)
            view.keyDown(with: key)
        }
    }
}
#endif
