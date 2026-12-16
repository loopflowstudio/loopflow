import GhosttyKit
import LoopflowDesign
import Loopflow
import XCTest
import UIKit
@testable import LoopflowMobile
@testable import LoopflowiOS

/// A real Ghostty terminal with no Session behind it: bytes in, bytes out.
@MainActor
final class SessionTerminalTests: XCTestCase {
    private var terminal: GhosttySurfaceView!
    private var written = Data()
    private var scroll = GhosttySurfaceView.Scroll()
    private var grid: (columns: Int, rows: Int)?

    override func setUp() async throws {
        GhosttyRuntime.shared.apply(.dark, fontSize: 12)
        terminal = GhosttySurfaceView(frame: CGRect(x: 0, y: 0, width: 390, height: 600))
        terminal.onWrite = { [unowned self] in written.append($0) }
        terminal.onScroll = { [unowned self] in scroll = $0 }
        terminal.onGrid = { [unowned self] in grid = ($0, $1) }
        terminal.layoutIfNeeded()
        XCTAssertNotNil(terminal.surface, "Ghostty made no surface")
    }

    override func tearDown() async throws {
        terminal.close()
        terminal = nil
        written = Data()
        scroll = .init()
        grid = nil
    }

    private func feed(_ text: String) { terminal.feed(Data(text.utf8)) }

    private func wait(_ what: String, until done: () -> Bool) {
        let deadline = Date().addingTimeInterval(5)
        while !done(), Date() < deadline { RunLoop.main.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertTrue(done(), what)
    }

    private func sent(_ key: DesktopKey) -> String {
        written = Data()
        terminal.press(usage: key.usage)
        wait("\(key.title) sent nothing") { !written.isEmpty }
        return String(decoding: written, as: UTF8.self)
    }

    func testClosingBeforeTheFirstGridAttachCancelsTheQueuedOpen() async throws {
        let (server, client, task) = try await remoteTask()
        let link = TerminalLink(client: client, task: task, target: .session(try XCTUnwrap(task.primarySession)))
        link.fit(columns: 46, rows: 40)
        link.close()
        // Ghostty can still report layout on the way out and a queued retry can run.
        link.fit(columns: 47, rows: 40)
        await link.open()
        await Task.yield()
        let operations = await server.terminalOperations
        XCTAssertEqual(operations, [])
    }

    func testClosingWhileTheHolderIsStillAttachingClosesTheByteStream() async throws {
        let carrier = HeldTerminal()
        let (_, client, task) = try await remoteTask(terminal: carrier)
        let link = TerminalLink(client: client, task: task, target: .session(try XCTUnwrap(task.primarySession)))
        defer { link.close() }
        link.fit(columns: 46, rows: 40)
        try await until { carrier.waiting }
        link.close()
        XCTAssertTrue(carrier.closed)
    }

    func testTerminalTapCannotFocusWithoutAHardwareKeyboard() async throws {
        let (_, client, task) = try await remoteTask()
        let controller = SessionTerminalController(link: TerminalLink(client: client, task: task, target: .shell))
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true; controller.terminal.close(); controller.link.close() }
        controller.loadViewIfNeeded()
        let scroll = try XCTUnwrap(controller.view.subviews.compactMap { $0 as? UIScrollView }.first)
        XCTAssertEqual(scroll.keyboardDismissMode, .interactive)
        controller.focusTerminal()
        XCTAssertFalse(controller.terminal.isFirstResponder)
        controller.hardwareKeyboardConnected = true
        controller.focusTerminal()
        XCTAssertTrue(controller.terminal.isFirstResponder)
        controller.hardwareKeyboardConnected = false
        XCTAssertFalse(controller.terminal.isFirstResponder)
    }

    private func remoteTask(terminal: HeldTerminal? = nil) async throws -> (HeldServer, RemoteMobileClient, MobileTask) {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", terminalTicket: terminal != nil)
        let client = terminal.map { terminal in server.client(openTerminal: { _, _ in terminal }) } ?? server.client()
        let feed = TaskFeed(client: client, notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        return (server, client, MobileTask(try XCTUnwrap(feed.shownRepositories().first?.tasks.first)))
    }

    private func until(_ condition: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !condition() {
            guard ContinuousClock.now < deadline else { throw RegistryQueryError("The terminal fixture did not respond") }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private final class HeldTerminal: TerminalCarrier {
        private var receive: CheckedContinuation<Data, any Error>?
        var waiting: Bool { receive != nil }
        private(set) var closed = false

        func sendBytes(_ bytes: Data) async throws {}
        func receiveBytes() async throws -> Data {
            try await withCheckedThrowingContinuation { receive = $0 }
        }

        func close() {
            closed = true
            receive?.resume(throwing: CancellationError())
            receive = nil
        }
    }

    func testReportsTheGridThatFitsTheView() throws {
        let grid = try XCTUnwrap(grid)
        let size = ghostty_surface_size(try XCTUnwrap(terminal.surface))
        XCTAssertEqual(grid.columns, Int(size.width_px / size.cell_width_px))
        XCTAssertEqual(grid.rows, Int(size.height_px / size.cell_height_px))
        XCTAssertGreaterThan(grid.columns, 20)
        XCTAssertGreaterThan(grid.rows, 10)
    }

    func testAnswersTheProgramStatusQuery() {
        feed("\u{1b}]7501;?\u{7}")
        wait("no answer to OSC 7501") { !written.isEmpty }
        XCTAssertEqual(String(decoding: written, as: UTF8.self), "\u{1b}]7501;?\u{7}")
    }

    func testKeyRowHonoursApplicationCursorMode() {
        XCTAssertEqual(sent(.up), "\u{1b}[A")
        XCTAssertEqual(sent(.escape), "\u{1b}")
        XCTAssertEqual(sent(.tab), "\t")
        XCTAssertEqual(sent(.enter), "\r")
        feed("\u{1b}[?1h")
        XCTAssertEqual(sent(.up), "\u{1b}OA")
        XCTAssertEqual(sent(.down), "\u{1b}OB")
        XCTAssertEqual(sent(.right), "\u{1b}OC")
        XCTAssertEqual(sent(.left), "\u{1b}OD")
    }

    func testReplyIsOnePasteThatFollowsTheProgramsPasteMode() {
        XCTAssertFalse(terminal.bracketedPaste)
        feed("\u{1b}[?2004h")
        XCTAssertTrue(terminal.bracketedPaste)
        XCTAssertEqual(SessionTerminalController.replyBytes("one\ntwo\u{1b}", bracketed: true),
                       Data("\u{1b}[200~one\ntwo\u{1b}[201~".utf8))
        XCTAssertEqual(SessionTerminalController.replyBytes("one\ntwo", bracketed: false), Data("one two".utf8))
        XCTAssertNil(SessionTerminalController.replyBytes("\u{1b}\u{7}", bracketed: true))
    }

    private func waitForScroll(_ message: String, until ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !ready() {
            guard ContinuousClock.now < deadline else {
                throw RegistryQueryError("\(message) (\(scroll), grid rows \(String(describing: grid?.rows)))")
            }
            // Ghostty publishes the scrollbar on draw. The fixture is offscreen.
            terminal.prepareFrame()
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private func fillScrollback() async throws {
        // Layout reports the new grid while the renderer can still be using its initial size.
        let rows = try XCTUnwrap(grid).rows
        try await waitForScroll("renderer did not reach the fitted grid") { scroll.visible == rows && rows > 0 }
        feed((1...300).map { "line \($0)\r\n" }.joined())
        try await waitForScroll("no scrollback reported") { scroll.total > scroll.visible }
    }

    func testEarlierLinesStayPutWhileOutputArrives() async throws {
        try await fillScrollback()
        XCTAssertFalse(scroll.readingEarlier)

        terminal.scroll(toRow: 40)
        try await waitForScroll("did not scroll up") { scroll.offset == 40 }
        XCTAssertTrue(scroll.readingEarlier)

        let before = scroll.total
        feed((301...400).map { "line \($0)\r\n" }.joined())
        try await waitForScroll("new output was not counted") { scroll.total > before }
        XCTAssertEqual(scroll.offset, 40)

        terminal.scrollToLatest()
        try await waitForScroll("Latest did not return to the end") { !scroll.readingEarlier }
    }

    func testAClearedScreenDropsItsHistory() async throws {
        try await fillScrollback()
        feed("\u{1b}c")
        try await waitForScroll("history survived the reset") { scroll.total == scroll.visible }
    }

    func testEveryBundledThemeLoadsWithoutComplaint() throws {
        for theme in [ThemeDefinition.light, .dark] {
            let config = try XCTUnwrap(GhosttyRuntime.load(GhosttyRuntime.configuration(theme, fontSize: 14.5)))
            defer { ghostty_config_free(config) }
            XCTAssertEqual(ghostty_config_diagnostics_count(config), 0, theme.id)
            var color = ghostty_config_color_s()
            XCTAssertTrue(ghostty_config_get(config, &color, "background", 10))
            XCTAssertEqual(UInt32(color.r) << 16 | UInt32(color.g) << 8 | UInt32(color.b), theme.terminal.background.hex)
        }
    }

    func testHardwareKeysTypeOnlyWhatTheyPrint() {
        XCTAssertEqual(GhosttySurfaceView.typed("a"), "a")
        XCTAssertEqual(GhosttySurfaceView.typed("é"), "é")
        XCTAssertNil(GhosttySurfaceView.typed(UIKeyCommand.inputUpArrow))
        XCTAssertNil(GhosttySurfaceView.typed("\u{3}"))
        XCTAssertNil(GhosttySurfaceView.typed(""))
        XCTAssertEqual(GhosttySurfaceView.mods([.control, .shift]).rawValue,
                       GHOSTTY_MODS_CTRL.rawValue | GHOSTTY_MODS_SHIFT.rawValue)
    }
}
