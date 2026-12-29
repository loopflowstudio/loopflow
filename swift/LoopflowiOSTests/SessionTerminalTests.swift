import GhosttyKit
import LoopflowDesign
import Loopflow
import XCTest
import UIKit
import SwiftUI
import ViewInspector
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
        try await until("terminal did not start receiving bytes") { carrier.waiting }
        link.close()
        XCTAssertTrue(carrier.closed)
    }

    private final class Tap: UITapGestureRecognizer {
        var point = CGPoint.zero
        override func location(in view: UIView?) -> CGPoint {
            view?.convert(point, from: nil) ?? point
        }
    }

    private func tap(_ controller: SessionTerminalController, row: Int) {
        let terminal = controller.terminal
        let tap = Tap()
        tap.point = terminal.convert(CGPoint(x: 10, y: (CGFloat(row) + 0.5) * terminal.rowHeight), to: nil)
        controller.tapped(tap)
    }

    func testSameNameThemeEditRepaintsOpenTerminal() async throws {
        let (_, client, task) = try await remoteTask()
        let controller = SessionTerminalController(link: TerminalLink(client: client, task: task, target: .shell))
        defer { controller.terminal.close(); controller.link.close() }
        controller.loadViewIfNeeded()
        for hex in ["eff1f5", "f9eeea"] {
            let text = "background=\(hex)\nforeground=4c4f69"
            let theme = try ThemeFile.parse(Data(text.utf8), name: "Catppuccin Latte").theme
            controller.apply(theme)
            XCTAssertEqual(controller.view.backgroundColor, theme.terminal.background.uiColor)
        }
    }

    func testTerminalTapResolvesVisibleLinksBeforeFocusing() async throws {
        let (_, client, task) = try await remoteTask()
        let controller = SessionTerminalController(link: TerminalLink(client: client, task: task, target: .shell))
        let window = UIWindow(frame: UIScreen.main.bounds)
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true; controller.terminal.close(); controller.link.close() }
        controller.loadViewIfNeeded()
        let scroll = try XCTUnwrap(controller.view.subviews.compactMap { $0 as? UIScrollView }.first)
        XCTAssertEqual(scroll.keyboardDismissMode, .interactive)
        controller.view.layoutIfNeeded()
        tap(controller, row: 0)
        XCTAssertFalse(controller.terminal.isFirstResponder)
        controller.hardwareKeyboardConnected = true
        var links: [TerminalHyperlink] = []
        controller.onLink = { links.append($0) }
        controller.terminal.feed(Data((0..<200).map { "https://example.org/\($0)\r\n\r\n" }.joined().utf8))
        try await until { scroll.contentOffset.y > 0 }
        controller.terminal.scroll(toRow: 40)
        try await until { abs(scroll.contentOffset.y - 40 * controller.terminal.rowHeight) < 1 }
        tap(controller, row: 2)
        tap(controller, row: 3)
        XCTAssertEqual(links, Array(repeating: .init(target: "https://example.org/21"), count: 2))
        XCTAssertFalse(controller.terminal.isFirstResponder)
        controller.terminal.feed(Data("\u{1b}c".utf8))
        tap(controller, row: 0)
        XCTAssertTrue(controller.terminal.isFirstResponder)
        controller.hardwareKeyboardConnected = false
        XCTAssertFalse(controller.terminal.isFirstResponder)
    }

    private func terminalDeck(_ carrier: HeldTerminal, panel: MobilePanelDeck.Panel = .chat) async throws
        -> (HeldServer, MobileDeckView, TaskWorkspaceView) {
        let (server, feed, task) = try await startTask(terminal: carrier)
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.select(task)
        root.deck.rest(on: panel)
        let workspace = try root.inspect().find(TaskWorkspaceView.self).actualView()
        let target: TerminalTarget = panel == .companion ? .shell : .session(try XCTUnwrap(task.primarySession))
        workspace.terminal.open(target, client: feed.client, task: task)
        return (server, root, workspace)
    }

    func testTerminalRefusesUnsafeLinksWithoutAnOpenAction() async throws {
        let (_, root, workspace) = try await terminalDeck(HeldTerminal())
        defer { workspace.terminal.close() }
        let view = try workspace.inspect().find(TerminalView.self).actualView()
        for (target, message) in [
            ("slack://channel", "App link blocked · slack://channel"),
            ("https://user@example.com", "Invalid web link."),
            ("/checkout/loo-10/file", "This file reference is outside the Workspace."),
        ] {
            view.openLink(.init(target: target))
            XCTAssertEqual(root.feed.notices.current?.text, message)
            XCTAssertNil(root.feed.notices.current?.action)
            XCTAssertNil(workspace.sheet.top)
        }
    }

    func testRemoteTerminalDirectoryResetsWithTheSurface() async throws {
        let (_, client, task) = try await remoteTask()
        let controller = SessionTerminalController(link: TerminalLink(client: client, task: task, target: .shell))
        defer { controller.link.close(); controller.terminal.close() }
        controller.loadViewIfNeeded()
        controller.view.layoutIfNeeded()
        let surface = controller.terminal
        let directory = "/checkout/loo-1/swift"
        let report = Data("\u{1b}]7;file://remote.example\(directory)\u{7}".utf8)
        surface.feed(report)
        try await until { surface.reportedDirectory == directory }
        surface.feed(Data("\u{1b}]7;\u{7}".utf8))
        try await until { surface.reportedDirectory == nil }
        surface.feed(report)
        try await until { surface.reportedDirectory == directory }
        surface.feed(report) // Still queued when the snapshot replaces the screen.
        controller.link.render?(Data(), true)
        XCTAssertNil(surface.reportedDirectory)
        ghostty_app_tick(try XCTUnwrap(GhosttyRuntime.shared.app))
        XCTAssertNil(surface.reportedDirectory)
        controller.link.render?(report, true)
        try await until { surface.reportedDirectory == directory }
        surface.close()
        XCTAssertNil(surface.reportedDirectory)
    }

    func testTerminalTapChoosesFileOrDiffFromTheReportedDirectory() async throws {
        let cases: [(MobilePanelDeck.Panel, String, String, MobileSheetStack.Page?, [String])] = [
            (.chat, "", "./changed.swift:42", .diff(path: "src/changed.swift", line: 42), []),
            (.companion, "swift", "Loopflow/Foo.swift:2", .file(path: "swift/Loopflow/Foo.swift", line: 2), ["swift/Loopflow/Foo.swift"]),
            (.companion, "swift", "src/changed.swift:42", .diff(path: "src/changed.swift", line: 42), ["swift/src/changed.swift"]),
            (.companion, "swift", "../src/changed.swift:42", .diff(path: "src/changed.swift", line: 42), []),
            (.companion, "swift", "../../outside.swift", nil, []),
            (.companion, "src", "./changed.swift:42", .diff(path: "src/changed.swift", line: 42), []),
        ]
        for (panel, subdir, target, destination, probes) in cases {
            let carrier = HeldTerminal()
            let (server, root, workspace) = try await terminalDeck(carrier, panel: panel)
            defer { workspace.terminal.close(); root.feed.stop() }
            let view = root.environment(\.scenePhase, .active)
            try await capture(view, name: "terminal-\(subdir)-\(target)") { window in
                try await self.until { carrier.waiting }
                try carrier.attach()
                try await self.until { workspace.terminal.link?.state == .live }
                let surface = try XCTUnwrap(window.firstView(GhosttySurfaceView.self))
                let controller = try XCTUnwrap(surface.superview?.next as? SessionTerminalController)
                let directory = "/checkout/loo-1/\(subdir)"
                surface.feed(Data("\u{1b}]7;kitty-shell-cwd://remote.example\(directory)\u{7}\u{1b}[5;1H\(target)".utf8))
                surface.prepareFrame()
                try await self.until { surface.reportedDirectory == directory }
                if panel == .chat {
                    let model = try XCTUnwrap(controller.chatModel)
                    let tool = ChatItem(key: .init(sourceGen: "test", recordLocator: "1", partOrdinal: 0),
                        content: .tool(name: "bash", effect: .runs, status: .completed, input: nil, output: nil,
                                       duration: nil, workingDirectory: "src"))
                    let turn = ChatTurn(key: tool.key, conversation: .init(harness: "claude", agentSessionID: "test"),
                                        state: .ended, items: [tool])
                    model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
                } else {
                    XCTAssertNil(controller.chatModel)
                }
                self.tap(controller, row: 4)
                guard let destination else {
                    XCTAssertEqual(root.feed.notices.current?.text, "This file reference is outside the Workspace.")
                    XCTAssertNil(workspace.sheet.top)
                    return
                }
                try await self.until { workspace.sheet.top == destination }
                try await self.until {
                    guard let sheet = window.rootViewController?.presentedViewController else { return false }
                    return workspace.terminal.link == nil && sheet.transitionCoordinator == nil
                }
            }
            let observed = await server.fileReads.filter { $0.maxBytes == 0 }.map(\.path)
            XCTAssertEqual(observed, probes)
        }
    }

    func testTerminalLinkNoticeAndFileSheet() async throws {
        enum Scene: String { case notice, file, diff }
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            for scene in [Scene.notice, .file, .diff] {
                let panel: MobilePanelDeck.Panel = scene == .notice ? .chat : .companion
                let carrier = HeldTerminal()
                let (server, root, workspace) = try await terminalDeck(carrier, panel: panel)
                defer { workspace.terminal.close(); root.feed.stop() }
                var opened: URL?
                let view = root.environment(\.scenePhase, .active).environment(\.theme, theme)
                    .environment(\.colorScheme, theme.colorScheme).environment(\.palette, theme.palette)
                    .environment(\.openURL, OpenURLAction { opened = $0; return .handled })
                try await capture(view, name: "terminal-\(scene.rawValue)-\(theme.name)", width: 375) { window in
                    try await self.until { carrier.waiting }
                    try carrier.attach()
                    try await self.until { workspace.terminal.link?.state == .live }
                    let surface = try XCTUnwrap(window.firstView(GhosttySurfaceView.self))
                    let controller = try XCTUnwrap(surface.superview?.next as? SessionTerminalController)
                    let pr = "github.com/loopflowstudio/loopflow/pull/2252"
                    let url = "https://\(pr)?tab=files"
                    let file = "file://machine/checkout/loo-1/AGENTS.md#L12-L15"
                    let output = "\u{1b}[5;1HPull request published\r\n\(url)"
                        + "\u{1b}[9;1H\u{1b}]8;;\(file)\u{7}guide\u{1b}]8;;\u{7}"
                        + "\u{1b}[11;1Hsrc/changed.swift:42"
                    surface.feed(Data(output.utf8))
                    surface.prepareFrame()
                    switch scene {
                    case .notice:
                        self.tap(controller, row: 5)
                        let notice = try XCTUnwrap(root.feed.notices.current)
                        XCTAssertEqual(notice.text, pr)
                        XCTAssertEqual(notice.action?.title, "Open link")
                        XCTAssertNil(opened)
                        notice.action?.perform()
                        XCTAssertEqual(opened?.absoluteString, url)
                    case .file:
                        self.tap(controller, row: 8)
                        XCTAssertEqual(workspace.sheet.top, .fileReference(.init(path: "AGENTS.md", line: 12)))
                        try await self.until { workspace.sheet.top == .file(path: "AGENTS.md", line: 12) }
                        try await self.until { workspace.terminal.link == nil }
                    case .diff:
                        self.tap(controller, row: 10)
                        try await self.until { workspace.sheet.top == .diff(path: "src/changed.swift", line: 42) }
                    }
                    try await Task.sleep(for: .milliseconds(500))
                }
                if scene == .file {
                    let reads = await server.fileReads
                    XCTAssertTrue(reads.contains { $0.path == "AGENTS.md" })
                }
            }
        }
    }

    func testOpeningSheetWhileReplyStallsLeavesOriginalInChat() async throws {
        let carrier = HeldTerminal()
        let (server, root, workspace) = try await terminalDeck(carrier)
        defer { workspace.terminal.close() }
        let session = try XCTUnwrap(workspace.task.primarySession)
        let link = try XCTUnwrap(workspace.terminal.link)
        try await ViewHosting.host(root.environment(\.scenePhase, .active)) {
            try await self.until { carrier.waiting }
            try carrier.attach()
            try await self.until { link.state == .live }
            let original = "Check the last command"
            link.replies.edit(original, for: .session(session))
            XCTAssertTrue(link.reply(original, bracketed: false))
            try await self.until { carrier.stalled }
            workspace.sheet.present(.headlessSessions)
            try await self.until { workspace.terminal.link == nil }
            workspace.sheet.dismissAll()
            let copy = try workspace.inspect().find(TerminalRecoveryView.self)
            XCTAssertNoThrow(try copy.find(text: original))
            XCTAssertNoThrow(try copy.find(text: "Session · Chat"))
            XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        }
        XCTAssertTrue(carrier.closed)
        XCTAssertEqual(carrier.inputs.count, 1)
        let operations = await server.terminalOperations
        XCTAssertEqual(operations, ["session.attach"])
    }

    func testReplyFieldDisablesAutocorrectionAndAutocapitalization() async throws {
        let carrier = HeldTerminal()
        let (_, client, task) = try await remoteTask(terminal: carrier)
        let session = try XCTUnwrap(task.primarySession)
        let link = TerminalLink(client: client, task: task, target: .session(session))
        defer { link.close() }
        let view = TerminalView(link: link, replyTitle: { _ in MetaText("Session") },
                                openLink: { _ in }, showChanges: {})
        try await capture(view, name: "terminal-reply") { window in
            try await self.until { carrier.waiting }
            try carrier.attach()

            @MainActor func replyField() -> UITextView? {
                window.firstView(UITextView.self) { $0.isEditable }
            }
            try await self.until { replyField() != nil }
            let reply = try XCTUnwrap(replyField())
            XCTAssertTrue(reply.becomeFirstResponder())
            assertTyping(reply, .literal)

            reply.insertText("lf status")
            try await self.until { link.replies.draft(for: .session(session)) == "lf status" }
        }
    }

    func testReplyFieldKeepsRejectedTextAndShowsDisconnectedCopy() async throws {
        let carrier = HeldTerminal()
        let (server, client, task) = try await remoteTask(terminal: carrier)
        let session = try XCTUnwrap(task.primarySession)
        let link = TerminalLink(client: client, task: task, target: .session(session))
        defer { link.close() }
        link.fit(columns: 46, rows: 40)
        try await until { carrier.waiting }
        try carrier.attach()
        try await until { link.state == .live }
        let view = TerminalView(link: link, replyTitle: { _ in MetaText("Session") },
                                openLink: { _ in }, showChanges: {})
        let text = "Check the changed files"
        try view.inspect().find(ViewType.TextField.self).setInput(text)
        // No controller is mounted yet. The button must leave the field alone.
        try view.inspect().find(ViewType.Button.self) { try $0.accessibilityLabel().string() == "Send reply" }.tap()
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), text)
        XCTAssertEqual(link.replies.draft(for: .session(session)), text)
        let directory = SessionTranscriptCache(machineID: client.savedMachine.machineID).draftDirectory
        try FileManager.default.setAttributes([.posixPermissions: 0o500], ofItemAtPath: directory.path)
        defer { try? FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path) }
        XCTAssertFalse(link.reply(text, bracketed: false))
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), text)
        XCTAssertTrue(carrier.inputs.isEmpty)
        try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: directory.path)
        try view.inspect().find(button: "Retry").tap()
        XCTAssertNil(link.replies.warning)
        XCTAssertTrue(link.reply(text, bracketed: false))
        XCTAssertEqual(try view.inspect().find(ViewType.TextField.self).input(), "")
        try await until { carrier.stalled }
        carrier.close()
        try await until { if case .disconnected = link.state { return true }; return false }
        XCTAssertNoThrow(try view.inspect().find(text: text))
        try view.inspect().find(button: "Dismiss").tap()
        XCTAssertTrue(link.replies.uncertain.isEmpty)
        XCTAssertEqual(carrier.inputs.count, 1)
        let operations = await server.terminalOperations
        XCTAssertEqual(operations, ["session.attach"])
    }

    func testCloseWithReplyStalled() async throws {
        for stall in [0, 1] {
            let carrier = HeldTerminal()
            carrier.stall = stall
            let (server, client, task) = try await remoteTask(terminal: carrier)
            let session = try XCTUnwrap(task.primarySession)
            let link = TerminalLink(client: client, task: task, target: .session(session))
            let controller = SessionTerminalController(link: link)
            defer { link.close(); controller.terminal.close() }
            link.fit(columns: 46, rows: 40)
            try await until { carrier.waiting }
            try carrier.attach()
            try await until { link.state == .live }
            let original = "one\ntwo\u{1b}"
            link.replies.edit(original, for: .session(session))
            XCTAssertFalse(TerminalActions().reply(original))
            XCTAssertFalse(controller.reply("\u{1b}"))
            XCTAssertEqual(link.replies.draft(for: .session(session)), original)
            XCTAssertTrue(controller.reply(original))
            XCTAssertEqual(link.replies.draft(for: .session(session)), "")
            XCTAssertTrue(link.replies.uncertain.isEmpty)
            link.replies.edit("next", for: .session(session))
            try await until { carrier.stalled || carrier.written == 1 }
            link.close()
            XCTAssertFalse(controller.reply("next"))
            XCTAssertEqual(link.replies.uncertain.map(\.text), [original])
            let restored = server.client().terminalReplies(for: task.id)
            XCTAssertEqual(restored.uncertain.map(\.address), [.session(session)])
            XCTAssertEqual(restored.uncertain.map(\.text), [original])
            XCTAssertEqual(restored.draft(for: .session(session)), "next")
            let operations = await server.terminalOperations
            XCTAssertEqual(operations, ["session.attach"])
            XCTAssertEqual(carrier.inputs, [try OwnerStream.input(Data("one two\r".utf8))])
            XCTAssertEqual(carrier.written, stall)
            let directory = SessionTranscriptCache(machineID: client.savedMachine.machineID).draftDirectory
            XCTAssertEqual(try directory.resourceValues(forKeys: [.isExcludedFromBackupKey]).isExcludedFromBackup, true)
        }
    }

    private func remoteTask(terminal: HeldTerminal? = nil) async throws -> (HeldServer, RemoteMobileClient, MobileTask) {
        let (server, feed, task) = try await startTask(terminal: terminal)
        feed.stop()
        return (server, feed.client, task)
    }

    private func startTask(terminal: HeldTerminal?) async throws -> (HeldServer, TaskFeed, MobileTask) {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", terminalTicket: terminal != nil)
        let client = terminal.map { terminal in server.client(openTerminal: { _, _ in terminal }) } ?? server.client()
        let feed = TaskFeed(client: client)
        addTeardownBlock { @MainActor in try feed.forget() }
        await feed.start()
        try await until("task feed did not load") { feed.loaded }
        return (server, feed, MobileTask(try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)))
    }

    private func until(_ failure: @autoclosure () -> String = "The terminal fixture did not respond", _ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while !ready() {
            guard ContinuousClock.now < deadline else { throw RegistryQueryError(failure()) }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private final class HeldTerminal: TerminalCarrier {
        private var receive: CheckedContinuation<Data, any Error>?
        var waiting: Bool { receive != nil }
        private(set) var closed = false

        var stall = 0
        private var write: CheckedContinuation<Void, any Error>?
        var stalled: Bool { write != nil }
        private(set) var inputs: [Data] = []
        private(set) var written = 0

        func attach() throws {
            let reply = Data(#"{"answers":1,"seq":2,"kind":"attached","viewer":"phone","nonce":"fixture","terminal":true,"owner":"phone"}"#.utf8)
            let resize = Data("\u{1b}_lf1;fixture;{\"seq\":3,\"type\":\"resize\",\"rows\":40,\"cols\":46}\u{1b}\\".utf8)
            receive?.resume(returning: try OwnerStream.frame(.reply, body: reply) + OwnerStream.frame(.out, body: resize))
            receive = nil
        }

        func sendBytes(_ bytes: Data) async throws {
            guard bytes.first == OwnerTag.input.rawValue else { return }
            inputs.append(bytes)
            if written == stall { try await withCheckedThrowingContinuation { write = $0 } }
            written += 1
        }

        func receiveBytes() async throws -> Data {
            try await withCheckedThrowingContinuation { receive = $0 }
        }

        func close() {
            closed = true
            write?.resume(throwing: CancellationError())
            write = nil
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

    private func target(row: Int) -> String? {
        terminal.linkTarget(at: CGPoint(x: 10, y: (CGFloat(row) + 0.5) * terminal.rowHeight))
    }

    private func assertProbeSentNothing() {
        // Writes arrive asynchronously. Wait for a key sent after the probe.
        terminal.press(usage: DesktopKey.enter.usage)
        wait("Return never arrived") { written.last == 13 }
        XCTAssertEqual(String(decoding: written, as: UTF8.self), "\r")
    }

    func testLayoutAfterCloseCannotReopenTheSurface() {
        feed("https://example.org")
        terminal.close()
        terminal.setNeedsLayout()
        terminal.layoutIfNeeded()
        XCTAssertNil(terminal.surface)
        XCTAssertNil(target(row: 0))
    }

    func testRepeatedAndWrappedTerminalLinks() throws {
        let file = "file:///checkout/AGENTS.md#L12"
        let wrapped = "https://example.com/" + String(repeating: "x", count: try XCTUnwrap(grid).columns)
        feed("\u{1b}]8;;\(file)\u{7}guide\u{1b}]8;;\u{7}\r\nhttps://example.org\r\n\(wrapped)")
        XCTAssertEqual(target(row: 0), file)
        XCTAssertEqual(target(row: 0), file)
        XCTAssertEqual(target(row: 1), "https://example.org")
        XCTAssertEqual(target(row: 3), wrapped)
        XCTAssertNil(target(row: 4))
        assertProbeSentNothing()
    }

    func testLinkUnderButtonTracking() {
        feed("\u{1b}[?1002h\u{1b}[?1006hhttps://example.org")
        XCTAssertEqual(target(row: 0), "https://example.org")
        assertProbeSentNothing()
    }

    func testAnyMotionTrackingSkipsLinkProbe() {
        feed("\u{1b}[?1003h\u{1b}[?1006hhttps://example.org")
        XCTAssertNil(target(row: 0))
        assertProbeSentNothing()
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
        XCTAssertEqual(RemoteAttachment.replyBytes("one\ntwo\u{1b}", bracketed: true),
                       Data("\u{1b}[200~one\ntwo\u{1b}[201~\r".utf8))
        XCTAssertEqual(RemoteAttachment.replyBytes("one\ntwo", bracketed: false), Data("one two\r".utf8))
        XCTAssertNil(RemoteAttachment.replyBytes("\u{1b}\u{7}", bracketed: true))
    }

    private func waitForScroll(_ message: String, until ready: () -> Bool) async throws {
        try await until("\(message) (\(scroll), grid rows \(String(describing: grid?.rows)))") {
            if ready() { return true }
            // Ghostty publishes the scrollbar on draw. The fixture is offscreen.
            terminal.prepareFrame()
            return false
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
