#if os(macOS)
import AppKit
import Testing
@testable import LoopflowMac

@MainActor
func preservePasteboard(_ pasteboard: NSPasteboard) -> () -> Void {
    let savedItems = (pasteboard.pasteboardItems ?? []).map { item in
        let saved = NSPasteboardItem()
        for type in item.types {
            if let data = item.data(forType: type) { saved.setData(data, forType: type) }
        }
        return saved
    }
    return {
        pasteboard.clearContents()
        pasteboard.writeObjects(savedItems)
    }
}

func terminalKeyEvent(_ text: String, _ code: UInt16, _ flags: NSEvent.ModifierFlags = [],
                      type: NSEvent.EventType = .keyDown, unmodified: String? = nil,
                      repeating: Bool = false, windowNumber: Int = 0) throws -> NSEvent {
    try #require(NSEvent.keyEvent(with: type, location: .zero, modifierFlags: flags,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: windowNumber, context: nil,
        characters: text, charactersIgnoringModifiers: unmodified ?? text,
        isARepeat: repeating, keyCode: code))
}

func takeOverReading() throws -> ServerConnectionReading {
    try roundTrip(ServerConnectionReading.self, loadFixture("server_connection_reading_take_over.json"))
}

// Keep the status socket open for the lifetime of the fixture command.
func statusRelayScript(
    _ command: String,
    reading: String = #"{"generation":1,"state":"connected","native_ready":true,"message":null,"close":null,"take_over_cost":null}"#
) -> String {
    #"""
    exec 3>&1
    { printf '%s\n' \#(shellEscape(reading)); ( \#(command) ) >&3; } | /usr/bin/nc -U "$LF_SERVER_STATUS"
    """#
}
let echoingRelayScript = statusRelayScript("/bin/cat")

#if canImport(GhosttyKit)
import GhosttyKit
import Loopflow

extension GhosttyMetalView {
    func press(_ text: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = []) throws {
        let event = try terminalKeyEvent(text, code, modifiers, windowNumber: try #require(window).windowNumber)
        if !performKeyEquivalent(with: event) { keyDown(with: event) }
    }

    func selectCells(row: UInt16, from column: CGFloat, through end: CGFloat? = nil) throws {
        let window = try #require(self.window)
        let surface = try #require(self.surface)
        func point(row: UInt16, column: CGFloat) -> CGPoint {
            let size = ghostty_surface_size(surface)
            let scale = window.backingScaleFactor
            return CGPoint(
                x: GhosttyTerminalPadding.x + (column + 0.5) * CGFloat(size.cell_width_px) / scale,
                y: bounds.height - GhosttyTerminalPadding.y
                    - (CGFloat(row) + 0.5) * CGFloat(size.cell_height_px) / scale
            )
        }
        func mouse(_ type: NSEvent.EventType, _ point: CGPoint) throws {
            let event = try #require(NSEvent.mouseEvent(
                with: type, location: convert(point, to: nil), modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: window.windowNumber, context: nil,
                eventNumber: 1, clickCount: 1, pressure: 1
            ))
            switch type {
            case .leftMouseDown: mouseDown(with: event)
            case .leftMouseDragged: mouseDragged(with: event)
            default: mouseUp(with: event)
            }
        }
        try mouse(.leftMouseDown, point(row: row, column: column))
        if let end { try mouse(.leftMouseDragged, point(row: row, column: end)) }
        try mouse(.leftMouseUp, point(row: row, column: end ?? column))
    }
}

func buildGhosttyShellCommand(argv: [String], env: [String: String]) -> String? {
    guard !argv.isEmpty else { return nil }
    let assignments = env.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }
    let command = assignments.isEmpty ? argv : ["env"] + assignments + argv
    return command.map(shellEscape).joined(separator: " ")
}

let echoingAttachment = WorkTerminalAttachment(workingDirectory: terminalTemporaryDirectory().path,
                                               executable: "/bin/sh", arguments: ["-c", echoingRelayScript])
let echoingRelay = buildGhosttyShellCommand(argv: echoingAttachment.argv, env: [:])

@MainActor
func connectedRelay(_ command: String) -> String? {
    buildGhosttyShellCommand(argv: ["/bin/sh", "-c", statusRelayScript(command)], env: [:])
}

@MainActor
func terminalViewport(_ view: GhosttyMetalView) -> String {
    if case .available(let text, _) = try? view.readText(region: .screen, maxBytes: 65536) { return text }
    return ""
}

@MainActor
func waitForTerminal(_ view: GhosttyMetalView, timeout: Duration = .seconds(20),
                     at location: SourceLocation = #_sourceLocation,
                     until condition: () -> Bool) async throws {
    let deadline = ContinuousClock.now + timeout
    while !condition() {
        try #require(ContinuousClock.now < deadline,
                     "Connection \(String(describing: view.connectionReading)), screen \(terminalViewport(view))",
                     sourceLocation: location)
        GhosttyManager.shared.tick()
        try await Task.sleep(for: .milliseconds(20))
    }
}

@MainActor
func waitForTerminalLine(_ line: String, in view: GhosttyMetalView, timeout: Duration = .seconds(20),
                         at location: SourceLocation = #_sourceLocation) async throws {
    try await waitForTerminal(view, timeout: timeout, at: location) {
        view.connectionAcceptsInput && terminalViewport(view).split(separator: "\n").contains(Substring(line))
    }
}

/// The same prepared Session a Desktop pane opens, on a private Machine with a stand-in provider.
@MainActor
func withPreparedSession(provider providerScript: String,
                         run: (BuiltLf, LocalServerFixture, SessionRecord) async throws -> Void) async throws {
    let root = URL(fileURLWithPath: "/tmp").appendingPathComponent("lf-session-proof-\(UUID().uuidString)")
    let home = root.appendingPathComponent("home")
    let fm = FileManager.default
    try fm.createDirectory(at: home.appendingPathComponent("bin"), withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: root) }
    let binary = try BuiltLf.binary("lf")
    let provider = home.appendingPathComponent("bin/claude")
    try providerScript.write(to: provider, atomically: true, encoding: .utf8)
    let entry = home.appendingPathComponent("bin/lf")
    try "#!/bin/sh\nif [ \"$1\" = install ] && [ \"$2\" = server ]; then exit 0; fi\nexec \(shellEscape(binary)) \"$@\"\n"
        .write(to: entry, atomically: true, encoding: .utf8)
    for file in [provider, entry] { try fm.setAttributes([.posixPermissions: 0o755], ofItemAtPath: file.path) }
    let lf = try BuiltLf(home: home, overriding: ["PATH": home.appendingPathComponent("bin").path + ":/usr/bin:/bin:/usr/sbin:/sbin", "LF_BIN": entry.path])
    for args in [["init", "-b", "main"], ["config", "user.name", "Fixture"],
                 ["config", "user.email", "fixture@example.invalid"], ["commit", "--allow-empty", "-m", "Fixture"]] {
        _ = try await lf.run(args, executable: "/usr/bin/git")
    }
    // Preparing the Session finishes first-open migrations before the server readiness check.
    let prepared = try await lf.run(["session", "resume", "--prepare", "--json", "-a", "claude"])
    let record = try JSONDecoder().decode(SessionRecord.self, from: Data(prepared.utf8))
    let server = LocalServerFixture(lf)
    do {
        _ = try await server.status()
        try await run(lf, server, record)
    } catch {
        await server.stop()
        throw error
    }
    await server.stop()
}
#endif
#endif
