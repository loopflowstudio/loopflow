import Foundation
@testable import LoopflowDesign
@testable import Loopflow
import SwiftUI
import UIKit
import UniformTypeIdentifiers
import ViewInspector
import WebKit
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

private extension UIScrollView {
    var atBottom: Bool {
        abs(bounds.maxY - contentSize.height - adjustedContentInset.bottom) < 1
    }
}

private extension UINavigationBar {
    func shows(_ title: String) -> Bool {
        guard let navigation = delegate as? UINavigationController else { return false }
        return topItem?.title == title && navigation.transitionCoordinator == nil
    }
}

@MainActor
final class SessionChatTests: XCTestCase {
    func testModelFilterTakesKeyboardFocus() async throws {
        let models = (1...17).map { ["id": "model-\($0)", "monospace": false, "is_default": false] as [String: Any] }
        let catalog = try JSONDecoder().decode(HarnessCatalog.self, from: JSONSerialization.data(withJSONObject: [
            "observed_at": 1, "harnesses": [["harness": "pi", "label": "Pi", "installed": true,
                "model_switch": "live_model_switch", "models": models, "models_error": NSNull()]]
        ]))
        let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil, agent: nil, modelSwitch: nil)
        let selection = HarnessModelSelection()
        let picker = HarnessModelPicker(session: session, busy: false, catalog: .available(catalog), loading: false,
                                        selection: selection, close: {}, retry: {}, pick: { _, _ in })
            .environment(\.hardwareKeyboardConnected, true)
        try await capture(picker, name: "model-filter") { window in
            let field = try await Self.mounted(UITextField.self, in: window) { $0.isFirstResponder }
            field.insertText("17")
            try await Self.until { selection.highlighted == "pi:model-17" }
        }
    }

    private func actions(loadEarlier: @escaping () -> Void = {}) -> SessionChatActions {
        SessionChatActions(steer: { _, _, _ in throw CancellationError() },
            loadEarlier: loadEarlier, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in })
    }

    func testFindAndCommandFieldsKeepTypedWords() async throws {
        let body = ChatText("""
            The tests are running on the Machine where you started the Task. You can close this window while they finish.

            Run lf status to check progress.
            """)
        let message = ChatItem(key: .init(sourceGen: "test", recordLocator: "1", partOrdinal: 0),
                               content: .message(body: body))
        let turn = ChatTurn(key: message.key, conversation: .init(harness: "codex", agentSessionID: "find"),
                            state: .running, items: [message])

        func type(_ text: String, in window: UIWindow, line: UInt = #line) async throws {
            let field = try await Self.mounted(UITextField.self, in: window, line: line) { $0.isFirstResponder }
            assertTyping(field, .literal, line: line)
            field.insertText(text)
            XCTAssertEqual(field.text, text, line: line)
        }

        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let model = SessionChatModel()
            model.apply(.available(ChatTranscript(source: .read, turns: [turn])))
            let chat = SessionChatView(model: model, actions: actions()).ground(.surface).scene(theme)
            model.openFind()
            try await capture(chat, name: "chat-find-\(theme.name)") { window in
                try await type("lf status", in: window)
                try await Self.until { model.find?.query == "lf status" && model.find?.current?.key == message.key }
            }

            model.closeFind()
            model.openCommandList()
            try await capture(chat, name: "chat-command-list-\(theme.name)") { window in
                try await type("find", in: window)
            }
        }
    }

    private static func transcriptScroll(in window: UIWindow, line: UInt = #line) async throws -> UIScrollView {
        try await mounted(UIScrollView.self, in: window, line: line) {
            $0.contentSize.height > $0.bounds.height
        }
    }

    func testFindEarlierHistoryAndFollowAHandoffInLongChat() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let model = SessionChatModel()
            // A tall reply after each target gives the bottom of the viewport a known key.
            let detail = (1...48).map { "Revision \($0) kept its changes." }.joined(separator: "\n\n")
            let messages = (0...100).map { number in
                let body = switch number {
                case 8: "The first retry kept the draft."
                case 9, 49: detail
                default: "Checking revision \(number)"
                }
                return ChatItem(key: .init(sourceGen: "test", recordLocator: String(number), partOrdinal: 0),
                                content: .message(body: ChatText(body)))
            }
            func show(_ range: ClosedRange<Int>) {
                let turn = ChatTurn(key: range.lowerBound == 0 ? messages[0].key : nil,
                                    conversation: .init(harness: "codex", agentSessionID: "history"),
                                    state: .running, items: Array(messages[range]))
                model.apply(.available(ChatTranscript(source: .read, hasOlder: range.lowerBound > 0, turns: [turn])))
            }
            show(20...99)
            let chat = SessionChatView(model: model, actions: actions { show(0...100) })
                .ground(.surface).scene(theme)
            try await capture(chat, name: "chat-history-\(theme.name)") { window in
                let scroll = try await Self.transcriptScroll(in: window)
                try await Self.until { scroll.atBottom && model.lastVisibleKey == messages[99].key }

                let key = try JSONSerialization.jsonObject(with: JSONEncoder().encode(messages[48].key))
                let data = try JSONSerialization.data(withJSONObject: [
                    "from": ["id": "desktop", "device": "Mac"], "last_read_key": key, "handed_off_at": 1796507000000,
                ])
                model.applyReadingHandoff(try JSONDecoder().decode(SessionReadingHandoff.self, from: data), follow: true)
                try await Self.until {
                    !scroll.atBottom && model.lastSeenKey == messages[48].key && model.lastVisibleKey == messages[49].key
                }
                XCTAssertFalse(model.isFollowingLatest)

                model.jumpToLatest()
                try await Self.until { scroll.atBottom }
                show(20...100)
                try await Self.until { scroll.atBottom && model.lastVisibleKey == messages[100].key }
                XCTAssertTrue(model.isFollowingLatest)

                try chat.inspect().find(button: "Load earlier").tap()
                let fullHeight = scroll.bounds.height
                model.openFind()
                model.queryFind("retry")
                try await Self.until {
                    model.find?.current?.key == messages[8].key && model.lastVisibleKey == messages[9].key
                }
                model.closeFind()
                // Inspect the passage once the keyboard has left the transcript.
                try await Self.until {
                    guard let presented = scroll.layer.presentation()?.bounds else { return false }
                    return abs(presented.height - fullHeight) < 1 && abs(presented.minY - scroll.bounds.minY) < 1
                        && model.lastVisibleKey == messages[9].key
                }
                XCTAssertFalse(model.isFollowingLatest)
            }
        }
    }

    func testMountHoldsADetachedPassageOutsideLoadedHistory() async throws {
        let turns = (1...30).map { number in
            let message = ChatItem(key: .init(sourceGen: "test", recordLocator: String(number), partOrdinal: 0),
                                   content: .message(body: ChatText("Reading passage \(number)")))
            return ChatTurn(key: message.key, conversation: .init(harness: "codex", agentSessionID: "chat"),
                            state: .ended, items: [message])
        }
        let place = turns[0].items[0].key
        let model = SessionChatModel()
        var reported: Set<ChatItemKey?> = []
        model.restoreReadingPlace(nil, savedAt: .distantPast) { reported.insert($0) }
        model.apply(.available(ChatTranscript(source: .read, turns: turns)))
        model.setFollowingLatest(false)
        model.lastVisibleKey = place

        // Leaving Chat can discard the earlier page while keeping its reading place.
        model.apply(.available(ChatTranscript(source: .read, hasOlder: true, turns: Array(turns.dropFirst()))))
        XCTAssertNil(model.pendingRestore)
        reported.removeAll()
        let chat = SessionChatView(model: model, actions: actions()).ground(.surface).scene(.light)
        try await capture(chat, name: "chat-detached-history") { _ in
            try await Self.until { model.lastVisibleKey == model.latestKey }
            XCTAssertEqual(model.pendingRestore?.place, place)
            XCTAssertFalse(model.isFollowingLatest)
            XCTAssertEqual(model.latestLabel, "Latest")
            XCTAssertEqual(reported, [place])
        }
    }

    func testUnavailableBriefAndWaitingAcrossThemes() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let guidance = "Check the connection to Studio and try again."
        let diagnostic = "rpc: read tcp: connection reset by peer"
        let waiting = FailureText.sentence(guidance, machine: diagnostic)
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            await fixture.server.failBriefAndWaiting(brief: "sqlite: database is locked (5)", waiting: waiting)
            let root = fixture.root
            root.deck.homePage = .waiting
            try await capture(root.scene(theme), name: "waiting-unavailable-\(theme.name)") { _ in
                try await Self.until { fixture.feed.ready.failure != nil }
                XCTAssertEqual(fixture.feed.ready.failure, waiting)
                let pane = try root.inspect().find(MobileReadyView.self)
                XCTAssertEqual(try pane.find(text: guidance).attributes().font(), Typography.text)
                XCTAssertEqual(try pane.find(text: diagnostic).attributes().font(), Typography.mono)
                XCTAssertNoThrow(try pane.find(button: "Retry"))
            }
            root.deck.select(fixture.work)
            root.deck.mode = .brief
            root.deck.rest(on: .companion)
            try await capture(root.scene(theme), name: "brief-unavailable-\(theme.name)") { _ in
                try await Self.until { await fixture.server.requestCounts["work.show"] != nil }
            }
        }
    }

    func testMobileHomeChatAndCompanion() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (scene, theme, size) in [
            ("waiting", ThemeDefinition.light, DynamicTypeSize.large),
            ("work", .dark, .large), ("chat", .light, .large), ("brief", .dark, .large),
            ("changes", terracotta, .large), ("workflow", .light, .accessibility2),
            ("files", .dark, .large)
        ] {
            let fixture = try await Fixture(waiting: true)
            defer { fixture.forget() }
            let root = fixture.root
            XCTAssertEqual(root.deck.homePage, .waiting)
            await fixture.server.showTranscript(try fixture.page(message:
                "I kept the draft on this device and checked that it survives a reconnect. The reply is sent only once."))
            if scene != "waiting" { root.deck.homePage = .work }
            if !["waiting", "work"].contains(scene) {
                root.deck.select(fixture.work)
                if scene != "chat" {
                    root.deck.mode = try XCTUnwrap(CompanionMode.allCases.first { $0.rawValue.lowercased() == scene })
                    root.deck.rest(on: .companion)
                }
            }
            let view = root.environment(\.scenePhase, .active).environment(\.theme, theme)
                .environment(\.colorScheme, theme.colorScheme).environment(\.palette, theme.palette)
                .environment(\.dynamicTypeSize, size)
            try await capture(view, name: "mobile-" + scene, width: 375) { _ in
                if scene == "chat" {
                    let stream = fixture.workChat()
                    try await Self.until { stream.isLive }
                } else if scene == "files" {
                    try await Self.until { await fixture.server.requestCounts["workspace.files.ls"] != nil }
                    try await Self.until { await fixture.server.subscriptions.contains("workspace.files.watch") }
                }
            }
            let operations = await fixture.server.terminalOperations
            XCTAssertTrue(operations.isEmpty)
        }
    }

    func testRepositoryCompanionShowsOverviewAndReviewWithoutShell() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let repository = try XCTUnwrap(fixture.feed.row(WorkId(HeldServer.repository)))
        XCTAssertEqual(MobileCompanion.items(for: repository.id).map(\.id), [.mode(.brief), .mode(.review)])
        XCTAssertEqual(MobileCompanion.items(for: fixture.work.id).map(\.id),
                       CompanionMode.allCases.map(MobileCompanion.mode) + [.shell])
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let root = fixture.root
            root.deck.select(MobileWork(repository))
            root.deck.mode = .workflow
            root.deck.rest(on: .companion)
            try await capture(root.scene(theme), name: "mobile-overview-\(theme.name)", width: 375)
        }
    }

    func testRepositoryReviewOpensWithoutAWorkspaceAndReadsPagesOnlyOnDemand() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let repository = try XCTUnwrap(fixture.feed.row(WorkId(HeldServer.repository)))
        XCTAssertNil(repository.workspace)
        let root = fixture.root
        root.deck.select(MobileWork(repository))
        root.deck.mode = .review
        ViewHosting.host(view: root.scene(.light))
        defer { ViewHosting.expel() }
        try await Self.until { await !fixture.server.reviewReads.isEmpty }
        let reads = await fixture.server.reviewReads
        XCTAssertTrue(reads.allSatisfy { $0["work_id"] == .string(HeldServer.repository) && $0["kind"] == .string("work.review") })
        let files = await fixture.server.fileReads
        XCTAssertTrue(files.isEmpty)
    }

    func testMobileReviewSkipsOfflineMachinesAndKeepsTheCursorWhenFiling() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        await fixture.server.setPeerOnline(false)
        try await Self.until { fixture.feed.machines["mini"] != nil }
        let tree = try XCTUnwrap(fixture.feed.tree)
        let root = WorkId(HeldServer.repository)
        let query = fixture.client.query
        var review = await ReviewContents.load(
            machines: fixture.feed.machines, local: fixture.client.machineID,
            checkpoints: tree.reviewCheckpoints(in: root).pages, parentName: { tree.rows[$0]?.displayName }
        ) { machine in
            try await query.workReview(root, after: nil, on: machine)
        }
        let reads = await fixture.server.reviewReads
        XCTAssertEqual(reads.map { $0["machine"] }, [.string(fixture.client.machineID)])
        XCTAssertEqual(review.unavailable, [.init(machine: "mini", failed: false)])
        let page = try XCTUnwrap(review.pages.first)
        XCTAssertEqual(page.work, fixture.work.id)
        XCTAssertEqual(page.title, "Draft recovery")
        let file = try await query.workspaceFile(page.address, path: page.path)
        XCTAssertTrue(file.content?.contains("<h1>Draft recovery</h1>") == true)
        let groups = ReviewGroups(review.landed, ended: { fixture.feed.row($0)?.ended }, next: review.next)
        XCTAssertEqual(groups.openMerged.map(\.id), [WorkId(HeldServer.task(2))])
        let landing = try XCTUnwrap(groups.landed.first)
        XCTAssertEqual(landing.parent, "fixture")
        XCTAssertEqual(landing.retainedPages.first?.title, "Retained QA")
        let note = try XCTUnwrap(FollowUpSubmission(item: landing, kind: .followUp, note: "Check offline recovery",
                                                    id: UUID().uuidString))
        let receipt = try await query.fileFollowUp(note)
        review.record(note, receipt: receipt)
        let commands = await fixture.server.commands
        XCTAssertEqual(commands.first?["follows"]["work_id"], .string("merged"))
        XCTAssertEqual(commands.first?["creation_id"], .string(note.id))
        XCTAssertEqual(review.landed.last?.followUps.first?.title, "Check offline recovery")
        XCTAssertEqual(review.next?.workId, landing.id)
    }

    private static func clickLink(_ href: String, in page: WKWebView) async throws {
        _ = try await page.callAsyncJavaScript("""
            const link = document.createElement("a");
            link.setAttribute("href", href);
            document.body.appendChild(link);
            link.click();
            """, arguments: ["href": href], in: nil, contentWorld: .page)
    }

    func testMobileReviewPageShowsMissedSiblingFilesNotice() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let target = ViewAddress.Target.retainedPage(machineId: fixture.client.machineID, work: WorkId("merged"), path: "qa.html")
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let html = RetainedPageFixture.handwritten
        await fixture.server.showRetainedPage(html)
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            @MainActor func noticeHeight(_ view: some View, name: String) async throws -> CGFloat {
                var height: CGFloat = 0
                try await capture(view.ground(.stage).scene(theme), name: "\(name)-\(theme.name)", width: 375) { window in
                    let page = try await self.reviewPage(in: window)
                    let top = page.convert(page.bounds, to: window).minY
                    _ = try await page.evaluateJavaScript(RetainedPageFixture.loadSibling)
                    try await Self.until { page.convert(page.bounds, to: window).minY > top + Spacing.sm }
                    XCTAssertTrue(window.firstView(WKWebView.self) === page)
                    height = page.convert(page.bounds, to: window).minY - top
                }
                return height
            }
            let live = MobileReviewPage(html: html, path: ".lf/scratch/preview.html", client: fixture.client,
                                        interaction: nil, openLink: { _ in XCTFail() }).padding(Spacing.sm)
            let guidance = try await noticeHeight(live, name: "review-missed-files")
            let notice = try await noticeHeight(fixture.review(.constant(target)), name: "review-retained-missed-files")
            XCTAssertLessThan(notice, guidance, "A landed page omits the embed and rebuild instructions")
        }
    }

    func testRetainedReviewPages() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let target = ViewAddress.Target.retainedPage(machineId: fixture.client.machineID, work: WorkId("merged"), path: "qa.html")
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let view = fixture.review(.constant(target)).ground(.stage).scene(theme)
            try await capture(view, name: "review-retained-page-\(theme.name)", width: 375) { window in
                let page = try await self.reviewPage(in: window)
                let record = try await page.evaluateJavaScript(RetainedPageFixture.readsAsRecord)
                XCTAssertEqual(record as? Bool, true)
            }
        }
    }

    func testMobileReviewPageLinkRouting() throws {
        let sheet = MobileSheetStack()
        let notices = NoticeCenter()
        var work: URL?
        var opened: [URL] = []
        let links = MobileLinks(notices: notices, files: .workspace(checkout: "/co", sheet: sheet),
                                openWork: { work = $0 }, leave: { opened.append($0) })
        let path = ".lf/scratch/tech-map.html"
        func link(_ href: String) throws -> TerminalHyperlink {
            let url = try XCTUnwrap(URL(string: href))
            return try XCTUnwrap(TerminalHyperlink(pageLink: url, from: path))
        }

        let sibling = try link("tech-topics.html#topic:7")
        links.open(sibling)
        XCTAssertEqual(sheet.top, .fileReference(.init(path: ".lf/scratch/tech-topics.html", line: nil)))
        let openReviewLink = links.reviewHandler { sheet.push(.reviewPage(path: $0, fragment: $1)) }
        openReviewLink(sibling)
        XCTAssertEqual(sheet.top, .reviewPage(path: ".lf/scratch/tech-topics.html", fragment: "topic:7"))
        openReviewLink(try link("file:///co/parser.rs#L3"))
        XCTAssertEqual(sheet.top, .fileReference(.init(path: "parser.rs", line: 3)))
        for (href, message) in [
            ("../x.html", "File links need a path without parent-directory segments."),
            ("https://user@example.com", "Invalid web link."),
            ("slack://channel", "App link blocked · slack://channel"),
            ("javascript:void(0)", "App link blocked · javascript:void(0)"),
        ] {
            links.open(try link(href))
            XCTAssertEqual(notices.current?.text, message)
            XCTAssertNil(notices.current?.action)
        }
        links.open(try link("loopflow://open/task/LOO-1"))
        XCTAssertEqual(work?.absoluteString, "loopflow://open/task/LOO-1")
        links.open(try link("mailto:team@example.com"))
        XCTAssertEqual(notices.current?.text, "team@example.com")
        XCTAssertEqual(notices.current?.action?.title, "Open link")
        links.open(try link("https://github.com/team/repo/pull/42"))
        XCTAssertEqual(notices.current?.text, "github.com/team/repo/pull/42")
        XCTAssertTrue(opened.isEmpty)
        notices.current?.action?.perform()
        XCTAssertEqual(opened.map(\.absoluteString), ["https://github.com/team/repo/pull/42"])
    }

    func testRepositoryReviewOpensTheWorkWithItsQueuedNote() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let feed = fixture.feed
        let owner = fixture.work.id
        let root = WorkId(HeldServer.repository)
        let placement = try XCTUnwrap(feed.row(owner)?.workspace)
        let title = try XCTUnwrap(feed.workTitle(owner))
        let path = "study.html"
        let target = ViewAddress.Target.page(machineId: placement.machine, workspace: placement.workspace.id, path: path)
        let review = fixture.review(.constant(target))
        let detail = review.detail(target)
        XCTAssertNil(try? detail.inspect().find(button: "Open"))

        let comments = feed.reviewQueues[owner]
        comments.syncPage(path: path, buildID: "1", state: .object([:]), items: ["Check retry"])
        _ = try detail.inspect().find(text: "1 note goes with your next message in \(title)")
        try detail.inspect().find(button: "Open").tap()
        XCTAssertEqual(fixture.root.deck.work?.id, fixture.work.id)
        XCTAssertEqual(fixture.root.deck.resting, .chat)
        XCTAssertEqual(feed.reviewQueues[owner].items.map(\.path), [path])
        XCTAssertTrue(feed.reviewQueues[root].items.isEmpty)

        let workspace = try fixture.root.inspect().find(WorkPanelsView.self).actualView()
        workspace.deck.mode = .review
        let own = try workspace.inspect().find(MobileReviewView.self).actualView()
        let menu = try workspace.inspect().find(viewWithAccessibilityIdentifier: "task-metadata-menu")
        try menu.find(button: "Use terminal here").tap()
        try workspace.inspect().find(ViewType.ConfirmationDialog.self).find(button: "Open terminal").tap()
        XCTAssertNotNil(workspace.terminal.link)
        workspace.deck.rest(on: .companion)
        XCTAssertNil(try? own.detail(target).inspect().find(button: "Open"))
        _ = try own.detail(target).inspect().find(text: "1 note goes with your next message")
        try own.detail(target).inspect().find(button: "Chat").tap()
        XCTAssertNil(workspace.terminal.link)
        XCTAssertEqual(fixture.root.deck.resting, .chat)
        XCTAssertEqual(comments.queued(onPage: path), 1)

        comments.insert(route: .message) { _ in true }
        XCTAssertNil(try? detail.inspect().find(button: "Open"))
        XCTAssertNil(try? own.detail(target).inspect().find(button: "Chat"))
    }

    func testReviewPageForgetsAnOwnerConfirmedGone() {
        let work = WorkId("study")
        let live = reviewPageOwner(resolved: work, held: nil, machineIsLive: true)
        XCTAssertEqual(live, work)
        let offline = reviewPageOwner(resolved: nil, held: live, machineIsLive: false)
        XCTAssertEqual(offline, work)
        let gone = reviewPageOwner(resolved: nil, held: offline, machineIsLive: true)
        XCTAssertNil(gone)
        XCTAssertNil(reviewPageOwner(resolved: nil, held: gone, machineIsLive: false))
    }

    @Observable fileprivate final class ReviewSelection {
        var target: ViewAddress.Target = .review
    }

    func testReviewReadFailureOnlyShowsDiagnosticsFromALiveMachine() throws {
        var attempt = 0
        func reader(_ away: PageAway?) -> PageReader<Text> {
            PageReader(path: "study.html", attempt: Binding(get: { attempt }, set: { attempt = $0 }),
                       away: away, load: { "" }) { _, html in Text(verbatim: html) }
        }
        func labels(_ view: some View) throws -> [String] {
            try view.inspect().findAll(ViewType.Text.self).map { try $0.string() }
        }

        let peer = reader(.machine("Mini"))
        let held = peer.display("Study", failure: .interrupted)
        XCTAssertEqual(try labels(held), ["Mini is away; showing what was last read", "Retry", "Study"])
        try held.inspect().find(button: "Retry").tap()
        XCTAssertEqual(attempt, 1)
        XCTAssertEqual(try labels(peer.display(nil, failure: .interrupted)),
                       ["Page unavailable", "Mini is away. This page opens when it reconnects.", "Retry"])
        XCTAssertEqual(try labels(peer.display("Study", failure: nil)), ["Study"])

        let unnamed = reader(.machine(nil))
        XCTAssertEqual(try labels(unnamed.display("Study", failure: .interrupted)),
                       ["The Machine is away; showing what was last read", "Retry", "Study"])
        XCTAssertEqual(try labels(unnamed.display(nil, failure: .interrupted)),
                       ["Page unavailable", "This page opens when the Machine reconnects.", "Retry"])

        // A failed read can precede the link event. On return, the offline
        // attempt has no server diagnostic to show while the live retry runs.
        XCTAssertEqual(try labels(reader(.link).display("Study", failure: .read(.machine("socket closed")))), ["Study"])
        XCTAssertEqual(try labels(reader(nil).display("Study", failure: .interrupted)), ["Study"])
        XCTAssertEqual(try labels(reader(nil).display("Study", failure: .read(.sentence("File missing")))),
                       ["Page unavailable", "File missing", "Retry", "Study"])
    }

    func testUnnamedPeerPageUsesReconnectCopy() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let id = "home_unnamed"
        fixture.feed.ready.apply([.init(machine: id, label: nil, reading: .unreachable(lastSeenAt: nil, reason: "Offline"))])
        let target = ViewAddress.Target.page(machineId: id, workspace: nil, path: "study.html")
        let view = fixture.review(.constant(target)).detail(target)
        _ = try view.inspect().find(text: "This page opens when the Machine reconnects.")
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            try await capture(view.ground(.stage).scene(theme),
                              name: "review-unnamed-\(theme.name)", width: 375)
        }
    }

    func testReviewAwayListAndPageDestinations() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        await fixture.server.setPeerOnline(false)
        try await Self.until { fixture.feed.machines["mini"]?.name == "Mini" }
        let review = fixture.review(.constant(.review))
        let deepLink = ViewAddress.Target.page(machineId: "mini", workspace: nil, path: "study.html")
        _ = try review.detail(deepLink).inspect().find(text: "Mini is away. This page opens when it reconnects.")
        let source = ViewAddress.Target.page(machineId: "mini", workspace: nil, path: "study.page.html")
        _ = try review.detail(source).inspect().find(text: "This page is no longer available")

        let work = WorkId("merged")
        let retained = ViewAddress.Target.retainedPage(machineId: "mini", work: work, path: "qa.html")
        for (name, target) in [("list", ViewAddress.Target.review), ("landed", .landed(work: work)), ("retained", retained)] {
            let view = fixture.review(.constant(target)).ground(.stage).scene(.light)
            try await capture(view, name: "review-away-\(name)", width: 375)
        }
    }

    func testReviewLinkDownHidesBannerAndRestoresPeerAway() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            let feed = fixture.feed
            await fixture.server.setPeerOnline(false)
            try await Self.until { feed.machines["mini"]?.name == "Mini" }

            for (name, target) in [("list", ViewAddress.Target.review), ("landed", .landed(work: WorkId("merged")))] {
                let review = fixture.review(.constant(target)).ground(.stage).scene(theme)
                try await capture(review, name: "review-returned-\(name)-\(theme.name)", width: 375) { window in
                    let scroll = try await Self.mounted(UIScrollView.self, in: window) {
                        !($0 is UITextView) && $0.bounds.height > 0
                    }
                    let withBanner = scroll.bounds.height
                    let reads = await fixture.server.reviewReads.count
                    feed.pendingChanges.linkLost()
                    try await Self.until { scroll.bounds.height > withBanner }
                    XCTAssertTrue(scroll.window === window)
                    try await self.capture(window, name: "review-disconnected-\(name)-\(theme.name)")

                    feed.pendingChanges.linkReturned()
                    XCTAssertGreaterThan(scroll.bounds.height, withBanner)
                    let offlineReads = await fixture.server.reviewReads.count
                    XCTAssertEqual(offlineReads, reads)
                    await feed.refresh()
                    try await Self.until { await fixture.server.reviewReads.count > reads && scroll.bounds.height == withBanner }
                }
            }

            let root = fixture.root
            root.deck.select(MobileWork(try XCTUnwrap(feed.row(WorkId(HeldServer.repository)))))
            root.deck.mode = .review
            root.deck.rest(on: .companion)
            let baseline = await fixture.server.reviewReads.count
            try await capture(root.scene(theme), name: "review-offline-list-\(theme.name)", width: 375) { window in
                try await Self.until { await fixture.server.reviewReads.count > baseline }
                try await self.capture(window, name: "review-online-\(theme.name)")
                feed.pendingChanges.linkLost()
                _ = try root.inspect().find(ViewType.SafeAreaInset.self).find(text: "Reconnecting")
            }

            let empty = fixture.review(.constant(.review))
            let offline = try empty.inspect()
            _ = try offline.find(text: "Review unavailable")
            _ = try offline.find(text: "Review opens when the Machine reconnects.")
            _ = try offline.find(button: "Retry")
            try await capture(empty.ground(.stage).scene(theme), name: "review-offline-empty-\(theme.name)", width: 375)
            feed.pendingChanges.linkReturned()
            _ = try empty.inspect().find(text: "Loading Review…")
        }
    }

    @Observable fileprivate final class ReviewReaderState {
        var connected = true
        var reads: [Bool] = []
        var displayed: String?
        var mounts = 0
    }

    private struct ReviewReaderFixture: View {
        let state: ReviewReaderState

        var body: some View {
            let connected = state.connected
            PageReader(path: "sibling.html", attempt: .constant(0), away: connected ? nil : .link, load: {
                state.reads.append(connected)
                guard connected else { throw RegistryQueryError(lost: .disconnected) }
                return state.reads.count == 1 ? "First reading" : "Fresh reading"
            }) { _, html in
                Text(verbatim: html)
                    .onAppear { state.mounts += 1 }
                    .onChange(of: html, initial: true) { _, html in state.displayed = html }
            }
        }
    }

    func testReviewReaderKeepsItsPageAcrossReconnect() async throws {
        let state = ReviewReaderState()
        ViewHosting.host(view: ReviewReaderFixture(state: state))
        defer { ViewHosting.expel() }

        try await Self.until { state.displayed == "First reading" }
        state.connected = false
        try await Self.until { state.reads == [true, false] }
        XCTAssertEqual(state.displayed, "First reading")

        state.connected = true
        try await Self.until { state.displayed == "Fresh reading" }
        XCTAssertEqual(state.reads, [true, false, true])
        XCTAssertEqual(state.mounts, 1, "The page stayed mounted through the failed read")
    }

    private static func scrollReview(_ page: WKWebView) async throws -> CGFloat {
        _ = try await page.evaluateJavaScript("window.scrollTo(0, 320)")
        try await Self.until { page.scrollView.contentOffset.y > 300 }
        return page.scrollView.contentOffset.y
    }

    private func captureLinkedReviewAcrossReconnect() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let route = ControlRoute()
            let fixture = try await Fixture(route: route)
            defer { fixture.forget() }
            let feed = fixture.feed
            let placement = try XCTUnwrap(feed.row(fixture.work.id)?.workspace)
            let machine = placement.machine
            @Bindable var selection = ReviewSelection()
            selection.target = .page(machineId: machine, workspace: placement.workspace.id, path: "study.html")
            let review = fixture.review($selection.target)
            let view = review.ground(.stage).scene(theme)
            try await capture(view, name: "review-reconnected-\(theme.name)", width: 375) { window in
                let study = try await self.reviewPage(in: window)
                try await Self.clickLink("sibling.html", in: study)
                try await Self.until { study.window == nil }
                let page = try await self.reviewPage(in: window)
                let heading = try await page.evaluateJavaScript("document.querySelector('h1').textContent")
                XCTAssertEqual(heading as? String, "Delivery checks")
                let offset = try await Self.scrollReview(page)
                let height = page.bounds.height

                await route.point(to: nil)
                await fixture.server.close()
                try await Self.until { await route.failed && feed.liveMachines.isEmpty }
                XCTAssertTrue(window.firstView(WKWebView.self) === page)
                XCTAssertEqual(page.scrollView.contentOffset.y, offset, accuracy: 1)
                try await self.capture(window, name: "review-disconnected-\(theme.name)")
                XCTAssertEqual(page.bounds.height, height)

                let target = selection.target
                try await Self.clickLink("study.html", in: page)
                try await Self.until { feed.notices.current?.key == "link" }
                XCTAssertEqual(feed.notices.current?.text, "Open this link after the Machine reconnects.")
                XCTAssertEqual(selection.target, target)
                XCTAssertTrue(window.firstView(WKWebView.self) === page)
                XCTAssertEqual(page.scrollView.contentOffset.y, offset, accuracy: 1)
                feed.notices.clear(key: "link")

                // A fresh reader for that same link cannot borrow the mounted reader's owner.
                let empty = try review.detail(target).inspect()
                _ = try empty.find(text: "Page unavailable")
                _ = try empty.find(text: "This page opens when the Machine reconnects.")
                _ = try empty.find(button: "Retry")

                func sibling(_ fragment: String) -> ViewAddress.Target {
                    .page(machineId: machine, workspace: placement.workspace.id, path: "sibling.html", fragment: fragment)
                }
                try await Self.clickLink("#heading", in: page)
                try await Self.until { page.scrollView.contentOffset.y < 100 && selection.target == sibling("heading") }
                try await Self.clickLink("sibling.html#check6", in: page)
                try await Self.until { page.scrollView.contentOffset.y > 300 && selection.target == sibling("check6") }
                XCTAssertNotEqual(feed.notices.current?.key, "link")
                XCTAssertTrue(window.firstView(WKWebView.self) === page)
                let anchorOffset = page.scrollView.contentOffset.y

                let returned = try HeldServer(machineID: machine, placement: (machine, Fixture.checkout))
                await route.point(to: returned)
                await feed.refresh()
                try await Self.until { await !returned.fileReads.isEmpty && page.bounds.height == height }
                XCTAssertTrue(window.firstView(WKWebView.self) === page)
                XCTAssertEqual(page.scrollView.contentOffset.y, anchorOffset, accuracy: 1)
            }
        }
    }

    func testReturningToReviewWhilePeerIsAway() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            await fixture.server.setPeerOnline(true)
            try await Self.until { fixture.feed.liveMachines.contains("mini") }
            @Bindable var selection = ReviewSelection()
            selection.target = .page(machineId: "mini", workspace: nil, path: "study.html")
            let view = fixture.review($selection.target).ground(.stage).scene(theme)
            try await capture(view, name: "review-peer-away-list-\(theme.name)", width: 375) { window in
                // The layout and navigation checks only need a mounted browser.
                let page = try await Self.mounted(WKWebView.self, in: window) { $0.bounds.height > 0 }
                let height = page.bounds.height
                await fixture.server.setPeerOnline(false)
                try await Self.until { page.window === window && page.bounds.height < height }
                selection.target = .review
                try await Self.until { page.window == nil }
            }
        }
    }

    func testMobileReviewScreens() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let feed = fixture.feed
        let links = MobileLinks(notices: feed.notices, files: .workspace(checkout: "/co", sheet: MobileSheetStack()),
                                openWork: { _ in XCTFail() }, leave: { _ in XCTFail() })
        let root = WorkId(HeldServer.repository)
        let machine = fixture.client.machineID
        let query = fixture.client.query
        let contents = await ReviewContents.load(machines: feed.machines,
                                                 local: machine, checkpoints: [], parentName: { _ in "fixture" }) {
            try await query.workReview(root, after: nil, on: $0)
        }
        let page = try XCTUnwrap(contents.pages.first)
        let live = page.id
        let comments = feed.reviewQueues[page.work]
        let landing = try XCTUnwrap(contents.landed.first { !$0.row.open })
        let retained = try XCTUnwrap(landing.retainedPages.first).id
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            comments.syncPage(path: page.path, buildID: "1", state: .object([:]), items: ["Check retry", "Keep draft"])
            for (scene, target) in [("list", ViewAddress.Target.review), ("landing", landing.target),
                                    ("page", live), ("retained", retained), ("own", live), ("own-plural", live)] {
                let own = scene == "own" || scene == "own-plural"
                let review = MobileReviewView(feed: feed, work: own ? page.work : root,
                                              title: own ? "Session input study" : "fixture", target: .constant(target),
                                              connectionRetry: 0, openWork: { _ in }, showChat: {}, links: links)
                feed.notices.clear(key: "link")
                let view = review.ground(.stage)
                    .overlay {
                        NoticeView(center: feed.notices, edge: .top)
                            .padding(.top, HitTarget.touch)
                    }
                    .transaction { $0.disablesAnimations = true }
                    .environment(\.theme, theme).environment(\.palette, theme.palette).environment(\.colorScheme, theme.colorScheme)
                try await capture(view, name: "mobile-review-\(scene)-\(theme.name)", width: 375) { window in
                    if target == landing.target {
                        let summary = try review.landedDetail(landing).inspect().find(MarkdownBlocks.self)
                        let text = try summary.find(text: "Retry tests · Delivery notes").attributedString()
                        let urls = text.runs.compactMap(\.link)
                        let tap = try summary.environment(\.openURL)
                        tap(try XCTUnwrap(urls.first))
                        XCTAssertEqual(feed.notices.current?.text, ReviewLanding.filesUnavailable)
                        tap(try XCTUnwrap(urls.last))
                        XCTAssertEqual(feed.notices.current?.text, "github.com/team/repo/pull/42")
                        XCTAssertEqual(feed.notices.current?.action?.title, "Open link")
                        return
                    }
                    guard target == live || target == retained else { return }
                    let page = try await self.reviewPage(in: window)
                    let heading = try await page.evaluateJavaScript("document.querySelector('h1')?.textContent")
                    XCTAssertEqual(heading as? String, target == live ? "Draft recovery" : "Retained QA")
                    let bridge = "window.webkit?.messageHandlers?.loopflow"
                    let registered = try await page.evaluateJavaScript("Boolean(\(bridge))")
                    XCTAssertEqual(registered as? Bool, target == live)
                    if !own {
                        try await Self.clickLink("notes.txt", in: page)
                        let refusal = target == live ? "Open this page’s Work to view files."
                            : ReviewLanding.filesUnavailable
                        try await Self.until { feed.notices.current?.text == refusal }
                    }
                    guard target == live else { return }
                    let items = scene == "own-plural" ? ["Check retry", "Keep draft"] : ["Check retry"]
                    _ = try await page.callAsyncJavaScript("""
                        await \(bridge).postMessage({type:'sync', build_id:'1', state:{}, items:items})
                        """, arguments: ["items": items], in: nil, contentWorld: .page)
                    XCTAssertEqual(comments.items.count, items.count)
                    if own {
                        let label = items.count == 1 ? "1 note goes" : "2 notes go"
                        _ = try review.detail(target).inspect().find(text: "\(label) with your next message")
                    } else {
                        XCTAssertTrue(feed.reviewQueues[root].items.isEmpty)
                        _ = try await page.evaluateJavaScript("document.links[0].click()")
                        try await Self.until { feed.notices.current?.text == "github.com/team/repo/pull/42" }
                        XCTAssertEqual(feed.notices.current?.action?.title, "Open link")
                    }
                }
            }
        }
        let reads = await fixture.server.reviewReads
        XCTAssertTrue(reads.allSatisfy { $0["machine"] == .string(machine) })
        XCTAssertEqual(reads.filter { $0["kind"] == .string("work.review.page") }.count, 3)
        try await captureLinkedReviewAcrossReconnect()
    }

    func testChatHasNoCheckoutSnapshotsByDefault() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let diffs = try await fixture.workChat().loadTurnDiffs()
        XCTAssertTrue(diffs.isEmpty)
    }

    func testChatShowsCheckoutSnapshots() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            let page = try fixture.page()
            let turn = try XCTUnwrap(page.conversation?.readTurns.last?.key)
            await fixture.server.removeChatWorkspace()
            await fixture.feed.refresh()
            let row = try XCTUnwrap(fixture.feed.row(fixture.work.id))
            XCTAssertNil(row.checkout)
            await fixture.server.showTranscript(page)
            let diffs = try await fixture.server.showTurnDiffs(joining: turn)
            let interval = try XCTUnwrap(diffs.first)
            _ = try fixture.openWorkspace()
            let stream = fixture.workChat()
            let image = try await capturePixels(fixture.root.scene(theme), name: "chat-checkout-patch-\(theme.name)",
                                                width: 375) { window in
                try await Self.until { stream.isLive }
                try await Self.until { await !fixture.server.turnDiffReads.isEmpty }

                let transcript = try XCTUnwrap(stream.model.reading.value)
                let targets = stream.model.timeline.scrollTargets(diffs, hasOlder: transcript.hasOlder, includePages: true)
                let cards = targets.filter { if case .diff = $0 { true } else { false } }
                XCTAssertEqual(cards, diffs.map { .diff($0.id) })
                XCTAssertEqual(diffs.map(ChatTurnDiffCard.summary), [
                    "Checkout changes observed between snapshots · 3 files · +18 −2",
                    "Snapshot skipped: An untracked file exceeds 2 MiB",
                ])
                try await capture(window, name: "chat-checkout-snapshots-\(theme.name)")

                stream.model.toggleExpanded(interval.id)
                try await Self.until { await !fixture.server.patchReads.isEmpty }
                let patch = await fixture.server.patchReads.first
                XCTAssertEqual(patch?["before_oid"], .string(try XCTUnwrap(interval.beforeOID)))
                XCTAssertEqual(patch?["after_oid"], .string(try XCTUnwrap(interval.afterOID)))
                XCTAssertEqual(patch?["session_id"], .string(fixture.sessionID))
                XCTAssertEqual(patch?["work_id"], .string(fixture.work.id.rawValue))
                XCTAssertEqual(patch?["machine"], .null)
                stream.model.jumpToLatest()
            }
            let palette = theme.palette.definition
            let well = palette.codeWell.over(palette.stage)
            for color in [palette.diffAdded, palette.diffRemoved] {
                let line = ThemePaint(rgb: color, opacity: DiffHighlight.lineOpacity)
                try checkColor(image, fill: line.over(well), theme: theme)
            }
        }
    }

    func testCheckoutSnapshotsUseTheConversationRoute() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let expected = try await fixture.server.showTurnDiffs()
        let workChat = fixture.workChat()
        let standalone = fixture.feed.sessionChats.preview(for: fixture.sessionID, on: "mini")
        let workDiffs = try await workChat.loadTurnDiffs()
        let standaloneDiffs = try await standalone.loadTurnDiffs()

        XCTAssertEqual(workDiffs, expected)
        XCTAssertEqual(standaloneDiffs, expected)
        XCTAssertEqual(workDiffs.first?.turn?.recordLocator, "line:18")
        let reads = await fixture.server.turnDiffReads
        XCTAssertEqual(reads.map { $0["session_id"] }, [.string(fixture.sessionID), .string(fixture.sessionID)])
        XCTAssertEqual(reads.map { $0["work_id"] }, [.string(fixture.work.id.rawValue), .null])
        XCTAssertEqual(reads.map { $0["machine"] }, [.null, .string("mini")])

        let before = try XCTUnwrap(expected.first?.beforeOID)
        let after = try XCTUnwrap(expected.first?.afterOID)
        for stream in [workChat, standalone] {
            let patch = try await stream.loadTurnPatch(before: before, after: after)
            XCTAssertEqual(ReviewDiff.parse(patch.patch).files.map(\.path),
                           ["Route.swift", "History.swift", "Navigation.swift"])
        }
        let patches = await fixture.server.patchReads
        XCTAssertEqual(patches.map { $0["before_oid"] }, [.string(before), .string(before)])
        XCTAssertEqual(patches.map { $0["after_oid"] }, [.string(after), .string(after)])
        for key in ["session_id", "work_id", "machine"] {
            XCTAssertEqual(patches.map { $0[key] }, reads.map { $0[key] })
        }
    }

    func testLiveTailToggleLivesInTheChatMenu() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        await fixture.server.showTranscript(try fixture.page())
        let workspace = try fixture.openWorkspace()
        let stream = fixture.workChat()
        stream.resume()
        defer { stream.suspend() }
        try await Self.until { stream.isLive }

        let menu = try workspace.inspect().find(viewWithAccessibilityIdentifier: "task-metadata-menu")
        let toggle = try menu.find(ViewType.Toggle.self, where: { try $0.labelView().text().string() == "Live tail" })
        let defaults = UserDefaults.standard
        let key = UserDefaults.chatLiveTailKey
        let saved = defaults.object(forKey: key)
        defer { defaults.set(saved, forKey: key) }
        XCTAssertTrue(try toggle.isOn())
        try toggle.tap()
        XCTAssertFalse(try toggle.isOn())
        XCTAssertEqual(defaults.object(forKey: key) as? Bool, false)
        XCTAssertNoThrow(try workspace.inspect().find(text: "Check the retry"))
    }

    func testCachedChatKeepsItsRowsAndDisablesSendUntilRetryReadsLive() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let page = try fixture.page()
        let receivedAt = Date(timeIntervalSince1970: 1_796_508_000)
        fixture.save(page, receivedAt: receivedAt)
        let stream = fixture.workChat()
        stream.model.draft = "Keep this draft"
        stream.resume()
        try await Self.until { stream.model.reading.failure == .machine("Machine offline") }

        let workspace = try fixture.openWorkspace()
        let clock = receivedAt.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits))
        XCTAssertNoThrow(try workspace.inspect().find(text: "As of \(clock) · Nothing here says it stopped"))
        XCTAssertNoThrow(try workspace.inspect().find(text: "Check the retry"))
        XCTAssertTrue(try workspace.inspect().find(button: "Send").isDisabled())

        XCTAssertTrue(try workspace.inspect().find(viewWithAccessibilityIdentifier: "harness-model-switcher").isDisabled())

        await fixture.server.showTranscript(page)
        try workspace.inspect().find(button: "Retry").tap()
        try await Self.until { stream.isLive }
        XCTAssertThrowsError(try workspace.inspect().find(button: "Retry"))
        XCTAssertFalse(try workspace.inspect().find(button: "Send").isDisabled())
        XCTAssertEqual(stream.model.draft, "Keep this draft")
        XCTAssertFalse(try workspace.inspect().find(viewWithAccessibilityIdentifier: "harness-model-switcher").isDisabled())
        let reads = await fixture.server.subscriptions.filter { $0 == "session.transcript" }
        XCTAssertEqual(reads.count, 2)
        let terminalOperations = await fixture.server.terminalOperations
        XCTAssertEqual(terminalOperations, [])
    }

    func testWakingChatShowsCachedRowsAndHoldsAnUnsentDraft() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        fixture.save(try fixture.page())
        let stream = fixture.workChat()
        stream.model.beginWaking(at: .now.addingTimeInterval(-31))
        stream.model.draft = "Hold until live"
        let workspace = try fixture.openWorkspace()
        XCTAssertNoThrow(try workspace.inspect().find(text: "Check the retry"))
        XCTAssertNoThrow(try workspace.inspect().find(text: "Machine is still waking"))
        XCTAssertNoThrow(try workspace.inspect().find(button: "Try again"))
        try workspace.inspect().find(button: "Hold").tap()
        try await Self.until { stream.model.submissions.first?.state == .held }
        stream.persistDraft()
        XCTAssertEqual(try fixture.savedDraft(), .init(id: stream.model.submissions.first?.id, text: "Hold until live"))
        try workspace.inspect().find(button: "Cancel").tap()
        XCTAssertEqual(stream.model.draft, "Hold until live")
        XCTAssertTrue(stream.model.submissions.isEmpty)
    }

    func testHoldAndCommandReturnWaitForDraftRecovery() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        fixture.save(try fixture.page())
        try fixture.cache.save("unreadable", file: .chat(fixture.sessionID))
        let stream = fixture.workChat()
        stream.model.beginWaking()
        let workspace = try fixture.openWorkspace()
        let chat = try workspace.inspect().find(SessionChatContainerView.self).actualView()
        let composer = try chat.inspect().find(ChatComposerControls.self).actualView()
        let (window, editor) = try Self.hostEditor(composer)
        defer { window.isHidden = true }
        editor.insertText("Check the logs")
        XCTAssertTrue(try chat.inspect().find(button: "Hold").isDisabled())
        let send = try XCTUnwrap(editor.keyCommands?.first { $0.modifierFlags == .command && $0.input == "\r" })
        editor.perform(send.action)
        try await capture(chat, name: "hold-awaiting-draft")
        XCTAssertTrue(stream.model.submissions.isEmpty)
        XCTAssertEqual(stream.model.draft, "Check the logs")

        try fixture.cache.save(SavedChatDraft(text: "Run the tests"), file: .chat(fixture.sessionID))
        try chat.inspect().find(button: "Retry").tap()
        XCTAssertFalse(try chat.inspect().find(button: "Hold").isDisabled())
        XCTAssertTrue(stream.model.submissions.isEmpty)
        editor.perform(send.action)
        try await Self.until { stream.model.submissions.first?.state == .held }
        XCTAssertEqual(stream.model.submissions.first?.body, "Check the logs\n\nRun the tests")
    }

    func testComposerKeepsTypedTextVerbatim() throws {
        var draft = ""
        let input = ChatComposerInputIOS(
            text: Binding(get: { draft }, set: { draft = $0 }),
            focusRequest: UUID(), canRecall: false, focusChanged: { _, _ in },
            send: {}, recall: { false }, escape: { _ in false }, attachImages: { _ in }
        )
        let (window, editor) = try Self.hostEditor(input)
        defer { window.isHidden = true }
        let command = #"lf worktree create "auth probe" --stack"#
        editor.insertText(command)
        XCTAssertEqual(draft, command)
        assertTyping(editor, .prose)
    }

    func testPageCardQuestionFieldUsesProseTyping() async throws {
        let path = ".lf/scratch/review.html"
        let html = ReviewPageBridge.stamp + """
        {"path":"\(path)","build_id":"b1","controls":[
          {"kind":"question","id":"q1","label":"Answer","reference":"`\(path)` § Answer: ","options":[]}
        ]}
        """ + "</script>"
        let pages = ChatPages(
            comments: ReviewComments(),
            read: { filePath, _ in
                WorkspaceFileSnapshot(path: filePath,
                                      content: html, data: nil, state: .text, revision: "r", readOnlyReason: nil,
                                      sizeBytes: UInt64(html.utf8.count))
            },
            open: { _ in }
        )
        let card = ChatPageCard(path: path, pages: pages)
        try await capture(card, name: "page-card-question") { window in
            let field = try await Self.mounted(UITextField.self, in: window)
            assertTyping(field, .prose)
        }
    }

    func testNativeComposerContinuesMarkdownAndPastesPlainText() throws {
        let model = SessionChatModel()
        var sends = 0
        let input = ChatComposerInputIOS(
            text: Binding(get: { model.draft }, set: { model.draft = $0 }),
            focusRequest: model.composeFocus, canRecall: true, focusChanged: { _, _ in },
            send: { sends += 1 }, recall: { model.draft = "Recalled prompt"; return true },
            escape: { $0.resignFirstResponder() },
            attachImages: { _ in XCTFail("Plain text must go into the editor.") }
        )
        let (window, editor) = try Self.hostEditor(input)
        defer { window.isHidden = true }
        let recall = try XCTUnwrap(editor.keyCommands?.first { $0.input == UIKeyCommand.inputUpArrow })
        editor.perform(recall.action)
        XCTAssertEqual(model.draft, "Recalled prompt")
        let send = try XCTUnwrap(editor.keyCommands?.first { $0.modifierFlags == .command && $0.input == "\r" })
        editor.perform(send.action)
        XCTAssertEqual(sends, 1)

        editor.insertText("- **turtle**")
        editor.insertText("\n")
        XCTAssertEqual(model.draft, "- **turtle**\n- ")
        XCTAssertEqual(editor.textStorage.attribute(.foregroundColor, at: 2, effectiveRange: nil) as? UIColor, editor.mutedInk)
        editor.insertText("\n")
        XCTAssertEqual(model.draft, "- **turtle**\n")

        let clipboard = UIPasteboard.general
        let previous = clipboard.items
        defer { clipboard.items = previous }
        clipboard.items = []
        let paste = #selector(UIResponderStandardEditActions.paste(_:))
        XCTAssertFalse(editor.canPerformAction(paste, withSender: nil))
        clipboard.string = "Plain"
        XCTAssertTrue(editor.canPerformAction(paste, withSender: nil))
        editor.paste(nil)
        XCTAssertEqual(model.draft, "- **turtle**\nPlain")
    }

    func testNativeImagePasteUploadsToTaskMachineAndShowsFeedback() async throws {
        let fixture = try await Fixture(remoteMachine: "home_remote")
        defer { fixture.forget() }
        let stream = fixture.workChat()
        let workspace = try fixture.openWorkspace()
        let composer = try workspace.inspect().find(ChatComposerControls.self).actualView()
        let (window, editor) = try Self.hostEditor(composer)
        defer { window.isHidden = true }
        XCTAssertTrue(try XCTUnwrap(editor.pasteConfiguration).acceptableTypeIdentifiers.contains(UTType.image.identifier))

        let clipboard = UIPasteboard.general
        let previous = clipboard.items
        defer { clipboard.items = previous }
        clipboard.image = UIImage(cgImage: try XCTUnwrap(Self.sampleImage().cgImage), scale: 1, orientation: .right)
        let paste = #selector(UIResponderStandardEditActions.paste(_:))
        editor.isEditable = false
        XCTAssertFalse(editor.canPerformAction(paste, withSender: nil))
        editor.paste(nil)
        XCTAssertFalse(stream.model.isAttachingImage)
        editor.isEditable = true
        XCTAssertTrue(editor.canPerformAction(paste, withSender: nil))

        stream.model.beginWaking()
        editor.paste(nil)
        XCTAssertTrue(stream.model.isAttachingImage)
        XCTAssertNoThrow(try composer.inspect().find(text: "Attaching image…"))
        try await Self.until { !stream.model.isAttachingImage }
        XCTAssertNoThrow(try composer.inspect().find(text: "Wait for a live transcript."))
        let wakingRequests = await fixture.server.sessionImageSaves
        XCTAssertTrue(wakingRequests.isEmpty)

        await fixture.server.showTranscript(try fixture.page())
        stream.resume()
        defer { stream.suspend() }
        try await Self.until { stream.isLive }
        editor.paste(nil)
        XCTAssertFalse(stream.model.canSubmit)
        try await Self.until { !stream.model.isAttachingImage }
        XCTAssertNil(stream.model.imageError)
        XCTAssertTrue(stream.model.canSubmit)
        XCTAssertEqual(stream.model.draft, "")
        let requests = await fixture.server.sessionImageSaves
        XCTAssertEqual(requests.count, 1)
        let request = try XCTUnwrap(requests.first)
        XCTAssertEqual(request["session_id"], .string(fixture.sessionID))
        XCTAssertEqual(request["work_id"], .string(fixture.work.id.rawValue))
        XCTAssertEqual(request["machine"], .null)
        guard case .string(let encoded) = request["content_base64"] else {
            return XCTFail("Expected image content")
        }
        let bytes = try XCTUnwrap(Data(base64Encoded: encoded))
        let image = try XCTUnwrap(UIImage(data: bytes))
        XCTAssertEqual(image.imageOrientation, .up)
        XCTAssertLessThan(image.size.width, image.size.height)
        XCTAssertEqual(stream.model.composerDraft.attachments, [
            .image(path: ".lf/scratch/attachments/screenshot-a1b2c3d4.png", byteCount: bytes.count),
        ])
    }

    func testNativeDropAttachesImagesAndLeavesTextDropsToUIKit() async throws {
        let model = SessionChatModel()
        let input = ChatComposerInputIOS(
            text: .constant(""), focusRequest: model.composeFocus, canRecall: false, focusChanged: { _, _ in },
            send: {}, recall: { false }, escape: { _ in false },
            attachImages: { loads in
                model.attachImages(loads, using: { payload in
                    let prepared = try await payload.prepare(maxEncodedBytes: ChatImagePayload.remoteByteLimit)
                    return .image(path: prepared.name, byteCount: prepared.data.count)
                })
            }
        )
        let (window, editor) = try Self.hostEditor(input)
        defer { window.isHidden = true }
        let coordinator = try XCTUnwrap(editor.textDropDelegate)
        let bytes = try XCTUnwrap(Self.sampleImage().pngData())
        let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString).appendingPathExtension("png")
        try bytes.write(to: file)
        defer { try? FileManager.default.removeItem(at: file) }
        let fromFiles = NSItemProvider(item: file.dataRepresentation as NSData, typeIdentifier: UTType.fileURL.identifier)
        fromFiles.suggestedName = "From Files.png"
        let fromBrowser = NSItemProvider(item: bytes as NSData, typeIdentifier: UTType.png.identifier)
        fromBrowser.suggestedName = "From Browser.png"
        let text = NSItemProvider(item: "Text" as NSString, typeIdentifier: UTType.plainText.identifier)

        let textDrop = DropRequest(editor: editor, providers: [text])
        XCTAssertTrue(coordinator.textDroppableView?(editor, proposalForDrop: textDrop) === textDrop.suggestedProposal)
        let images = DropRequest(editor: editor, providers: [fromFiles, text, fromBrowser])
        let proposal = try XCTUnwrap(coordinator.textDroppableView?(editor, proposalForDrop: images))
        XCTAssertEqual(proposal.operation, .copy)
        XCTAssertEqual(proposal.dropPerformer, .delegate)
        XCTAssertEqual(proposal.dropProgressMode, .custom)
        coordinator.textDroppableView?(editor, willPerformDrop: images)
        try await Self.until { !model.isAttachingImage }
        XCTAssertNil(model.imageError)
        XCTAssertEqual(model.composerDraft.attachments, [
            .image(path: "From Files", byteCount: bytes.count),
            .image(path: "From Browser", byteCount: bytes.count),
        ])
    }

    func testGestureGateSeesTranscriptSelectionButNotAComposerSelection() {
        let window = UIView()
        let text = UITextView()
        text.text = "Selectable transcript"
        text.selectedRange = NSRange(location: 0, length: 10)
        window.addSubview(text)

        XCTAssertFalse(ChatTranscriptSelection.isActive(in: window))
        text.isEditable = false
        text.selectedRange = NSRange(location: 0, length: 10)
        XCTAssertTrue(ChatTranscriptSelection.isActive(in: window))
        text.selectedRange = NSRange(location: 0, length: 0)
        XCTAssertFalse(ChatTranscriptSelection.isActive(in: window))
    }

    func testChatTitleReturnsToRootAndOnlyLiveAgentsGetTiles() async throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "scope")
        defer { defaults.set(saved, forKey: "scope") }
        defaults.removeObject(forKey: "scope")
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let root = fixture.root

        let folded = try root.inspect().find(AgentsGrid.self)
        XCTAssertThrowsError(try folded.find(button: fixture.work.title))
        try folded.find(button: "Agents").tap()
        try root.inspect().find(AgentsGrid.self).find(button: fixture.work.title).tap()
        XCTAssertFalse(root.deck.agentsExpanded(at: nil))
        XCTAssertEqual(root.deck.resting, .chat)
        XCTAssertEqual(defaults.string(forKey: "scope"), HeldServer.repository)
        root.deck.drag(deltaX: 300, width: 390)
        root.deck.endDrag(predictedRemainingX: 0, width: 390)
        XCTAssertEqual(root.deck.resting, .list)
        XCTAssertEqual(defaults.string(forKey: "scope"), HeldServer.repository)
        root.deck.rest(on: .chat)
        let workspace = try root.inspect().find(WorkPanelsView.self)
        try workspace.find(button: fixture.work.title).tap()
        XCTAssertEqual(root.deck.resting, .list)
        XCTAssertEqual(defaults.string(forKey: "scope"), "")
        XCTAssertEqual(root.deck.workNavigationRevision, root.deck.agentsJump)
        let fromTitle = try root.inspect().find(AgentsGrid.self)
        XCTAssertNoThrow(try fromTitle.find(button: fixture.work.title))
        try fromTitle.find(button: "Agents").tap()
        XCTAssertThrowsError(try root.inspect().find(AgentsGrid.self).find(button: fixture.work.title))
        fixture.feed.search = "LOO-2"
        XCTAssertTrue(fixture.feed.shown(in: nil).agents.isEmpty)
        root.deck.rest(on: .chat)
        try workspace.find(ViewType.Button.self, where: { try $0.accessibilityIdentifier() == "task-agents" }).tap()
        XCTAssertEqual(fixture.feed.search, "")
        let grid = try root.inspect().find(AgentsGrid.self)
        XCTAssertEqual(try grid.actualView().agents.map(\.primarySession), [fixture.sessionID])
        XCTAssertEqual(try grid.actualView().active, fixture.work.id)
        XCTAssertNoThrow(try grid.find(button: fixture.work.title))
        XCTAssertEqual(root.deck.resting, .list)

        let scene = root.scene(.dark).transaction {
            $0.disablesAnimations = true
            $0.animation = nil
        }
        try await capture(scene, name: "work-chat-agents")
    }

    private func agentsDeck(scope: String? = nil, working: Bool = true) async throws -> MobileDeckView {
        let saved = UserDefaults.standard.string(forKey: "scope")
        addTeardownBlock { UserDefaults.standard.set(saved, forKey: "scope") }
        UserDefaults.standard.set(scope, forKey: "scope")

        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        if !working { await server.nestWork(quiet: true) }
        await server.addTasks(30, working: working)
        let feed = WorkFeed(client: server.client())
        addTeardownBlock { @MainActor in try feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        return MobileDeckView(feed: feed, machineMenu: .fixture)
    }

    func testAgentsJumpScrollsToActiveTile() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (theme, size, index, name) in [
            (ThemeDefinition.light, DynamicTypeSize.large, 17, "Light"),
            (.dark, .large, 17, "Dark"),
            (terracotta, .large, 17, "Terracotta"),
            // At .large, forced draws kept the toolbar shadow changing past 4 s.
            // Unforced sampling avoided the timeout, but 36 of 336 captures differed
            // across runs. Repeated forced draws bring Liquid Glass to the same state.
            // .xLarge settles and keeps two columns with wrapped titles.
            (.light, .xLarge, 30, "last"),
            (.dark, .accessibility3, 17, "large"),
        ] {
            let root = try await agentsDeck(scope: HeldServer.repository)
            let agents = root.feed.shown(in: nil).agents
            let active = try XCTUnwrap(agents.dropFirst(index).first)
            root.deck.select(MobileWork(active))
            let view = root.scene(theme).environment(\.dynamicTypeSize, size)
            let reading = root.feed.reading
            try await capture(view, name: "work-agents-jump-" + name) { window in
                // Mounting the active scene restarts the Work observation. Drive
                // the switcher after that subscription has delivered the fleet.
                try await Self.until {
                    root.feed.reading > reading && root.feed.shown(in: nil).agents.count == agents.count
                }
                let bar = try await Self.mounted(UINavigationBar.self, in: window) { $0.shows("fixture") }
                let workspace = try root.inspect().find(WorkPanelsView.self)
                try workspace.find(ViewType.Button.self, where: { try $0.accessibilityIdentifier() == "task-agents" }).tap()
                XCTAssertEqual(root.deck.workNavigationRevision, root.deck.agentsJump, name)
                let rootBar = try await Self.mounted(UINavigationBar.self, in: window) {
                    $0 !== bar && $0.shows("All repositories")
                }
                let rootNavigation = try XCTUnwrap(rootBar.delegate as? UINavigationController)
                XCTAssertTrue(root.deck.agentsExpanded(at: nil), name)
                let columns = size.isAccessibilitySize ? 1 : 2
                let rows = 1 + (agents.count + columns - 1) / columns
                let target = IndexPath(item: 1 + index / columns, section: 0)
                let list = try await Self.mounted(UICollectionView.self, in: rootNavigation.view) {
                    guard $0.numberOfSections > 0, $0.numberOfItems(inSection: 0) == rows,
                          let presented = $0.layer.presentation() else { return false }
                    let frame = presented.convert(presented.bounds, to: window.layer.presentation())
                    return frame.midX == window.bounds.midX
                }
                XCTAssertGreaterThan(list.contentOffset.y, 0, name)
                let row = try XCTUnwrap(list.cellForItem(at: target),
                                       "\(name): expected \(target), visible \(list.indexPathsForVisibleItems), offset \(list.contentOffset)")
                let viewport = list.bounds.inset(by: list.adjustedContentInset)
                XCTAssertTrue(viewport.contains(row.center))
                if index < agents.count - 1 {
                    XCTAssertEqual(row.center.y, viewport.midY, accuracy: row.bounds.height / 2)
                }
            }
        }
    }

    func testJumpWithoutAnActiveTileScrollsOnlyIfThereIsAnAgentsHeading() async throws {
        for working in [true, false] {
            let root = try await agentsDeck(working: working)
            root.feed.filter = working ? .working : .idle
            let fleet = root.feed.shown(in: nil).agents.map(\.id)
            XCTAssertEqual(fleet.isEmpty, !working)
            let idle = try XCTUnwrap(root.feed.row(WorkId(HeldServer.task(3))))
            root.deck.select(MobileWork(idle))
            XCTAssertEqual(root.deck.resting, .companion)
            let reading = root.feed.reading
            try await capture(root.scene(.light), name: working ? "work-agents-heading" : "work-no-agents") { window in
                // The scene restarts Work observation on mount. Use its live reading.
                let bar = try await Self.mounted(UINavigationBar.self, in: window) {
                    $0.shows("All repositories") && root.feed.reading > reading
                        && root.feed.shown(in: nil).agents.map(\.id) == fleet
                }
                let navigation = try XCTUnwrap(bar.delegate as? UINavigationController)
                let first = IndexPath(item: 0, section: 0)
                let list = try await Self.mounted(UICollectionView.self, in: navigation.view) {
                    $0.indexPathsForVisibleItems.contains(first)
                }
                list.setContentOffset(CGPoint(x: 0, y: 700), animated: false)
                list.layoutIfNeeded()
                XCTAssertFalse(list.indexPathsForVisibleItems.contains(first))
                let offset = list.contentOffset.y
                let workspace = try root.inspect().find(WorkPanelsView.self).actualView()
                workspace.showAgents()
                if working { XCTAssertEqual(root.deck.workNavigationRevision, root.deck.agentsJump) }
                let arrived = try await Self.mounted(UINavigationBar.self, in: window) {
                    (working ? $0 !== bar : $0 === bar) && $0.shows("All repositories")
                }
                let controller = try XCTUnwrap(arrived.delegate as? UINavigationController)
                try await Self.mounted(UICollectionView.self, in: controller.view) { rows in
                    guard let presented = rows.layer.presentation() else { return false }
                    let frame = presented.convert(presented.bounds, to: window.layer.presentation())
                    guard abs(frame.midX - window.bounds.midX) < 1 else { return false }
                    guard working else { return true }
                    let expandedRows = 1 + (fleet.count + 1) / 2
                    return rows.numberOfSections > 0 && rows.numberOfItems(inSection: 0) == expandedRows
                        && rows.indexPathsForVisibleItems.contains(first)
                }
                if !working { XCTAssertEqual(list.contentOffset.y, offset) }
            }
        }
    }

    func testParentStepsInAndAFilteredParentOpensItsWork() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())",
                                    openChildren: [0: 1], leadingRepository: ("studio", ["Release notes"]))
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let repository = WorkId("repo_leading")
        let project = WorkId("project_delivery")
        XCTAssertEqual(feed.shown(in: repository).rows.map(\.id), [project])
        XCTAssertEqual(feed.shown(in: project).rows.map(\.title), ["Release notes"])
        XCTAssertTrue(feed.shown(in: project).agents.isEmpty)
        var opened: MobileWork?
        var scope: WorkId?
        let list = WorkListView(feed: feed, machineMenu: .fixture, open: { opened = $0 },
                                scope: repository, active: nil, agentsExpanded: .constant(false), stepIn: { scope = $0 })
        let row = try XCTUnwrap(feed.row(project))
        try list.link(row).inspect().find(button: row.title).tap()
        XCTAssertEqual(scope, project)
        XCTAssertNil(opened)

        feed.search = row.title
        let result = try XCTUnwrap(feed.shown(in: repository).rows.first)
        try list.link(result).inspect().find(button: row.title).tap()
        XCTAssertEqual(opened?.id, project)

        feed.search = ""
        feed.filter = .working
        let live = try XCTUnwrap(feed.shown(in: nil).rows.first)
        let results = WorkListView(feed: feed, machineMenu: .fixture, open: { opened = $0 },
                                   scope: nil, active: nil, agentsExpanded: .constant(false),
                                   stepIn: { _ in XCTFail("A filtered row stepped in") })
        try results.link(live).inspect().find(button: live.title).tap()
        XCTAssertEqual(opened?.id, live.id)
    }

    func testAgentWithoutAStatusWordLeavesTheMarkEmpty() throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        var fields = HeldServer.execution(1, status: "working", session: nil, workspace: nil, sentence: "Review")
        fields["status_word"] = NSNull()
        let report = try JSONDecoder().decode(WorkExecution.self, from: JSONSerialization.data(withJSONObject: fields))
        let row = MobileWorkRow(id: report.workId, title: "Review", placements: [.init(machine: "mini", execution: report)])
        let grid = AgentsGrid(agents: [row], columns: 1, feed: WorkFeed(client: server.client()),
                              expanded: .constant(true), active: nil, open: { _ in })
        let tile = try grid.inspect().find(button: row.title)
        _ = try tile.find(text: "Status unavailable")
        XCTAssertEqual(try tile.find(StatusDot.self).actualView().mark, .none)
    }

    func testPendingPauseAcrossThemes() async throws {
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())", run: "running")
        await server.showLocalAndRemoteAgents()
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(1))))
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        root.deck.select(MobileWork(row))
        try root.inspect().find(WorkPanelsView.self).find(button: "Pause").tap()
        let workspace = try root.inspect().find(WorkPanelsView.self)
        XCTAssertTrue(try workspace.find(button: "Pause").isDisabled())
        XCTAssertTrue(try workspace.find(button: "Interrupt step").isDisabled())

        let list = WorkListView(feed: feed, machineMenu: .fixture, open: { _ in },
                                scope: WorkId(HeldServer.repository), active: row.id,
                                agentsExpanded: .constant(true), stepIn: { _ in })
        let tile = try list.inspect().find(AgentsGrid.self).find(button: row.title)
        _ = try tile.find(text: "Pausing…")
        _ = try tile.find(text: "Codex · gpt-6.2-sol")
        XCTAssertEqual(try tile.find(StatusDot.self).actualView().mark, .none)
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            try await capture(NavigationStack { list }.scene(theme), name: "work-pausing-\(theme.name)", width: 375)
        }
    }

    func testWorkScopesAcrossThemes() async throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "scope")
        defer { defaults.set(saved, forKey: "scope") }
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for (scene, theme, scope) in [
            ("root", ThemeDefinition.light, ""), ("quiet", .dark, ""),
            ("agents", .light, ""), ("agents", .dark, ""), ("agents", terracotta, ""),
            ("repository", terracotta, HeldServer.repository),
            ("nested", .dark, HeldServer.task(5)), ("waiting", .light, HeldServer.repository),
            ("large", terracotta, HeldServer.task(5))
        ] {
            defaults.set(scope, forKey: "scope")
            let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
            await server.nestWork(quiet: scene == "quiet")
            if scene == "agents" { await server.showLocalAndRemoteAgents() }
            let feed = WorkFeed(client: server.client())
            defer { try? feed.forget() }
            if scene == "waiting" { feed.filter = .waiting }
            let root = MobileDeckView(feed: feed, machineMenu: .fixture)
            root.deck.homePage = .work
            let view = root.scene(theme)
                .environment(\.dynamicTypeSize, scene == "large" ? .accessibility3 : .large)
            let name = scene == "agents" ? "work-agents-" + theme.name : "work-" + scene
            try await capture(view, name: name, width: 375) { window in
                try await Self.until { feed.reading > 0 }
                if scene == "agents" {
                    let active = try XCTUnwrap(feed.shown(in: nil).agents.first)
                    root.deck.select(MobileWork(active))
                    root.deck.rest(on: .list)
                    root.deck.setAgentsExpanded(true, at: nil)
                }
                let expected = scope.isEmpty ? "All repositories" : scope == HeldServer.repository ? "loopflow" : "LOO-1270"
                try await Self.mounted(UINavigationBar.self, in: window) { $0.shows(expected) }
                let shown = feed.shown(in: scope.isEmpty ? nil : WorkId(scope))
                XCTAssertEqual(shown.agents.isEmpty, scene == "quiet", name)
                if scene == "agents" {
                    let grid = try root.inspect().find(AgentsGrid.self)
                    let local = try grid.find(button: "Session input study")
                    _ = try local.find(text: "Codex · gpt-6.2-sol")
                    XCTAssertThrowsError(try local.find(text: "studio"))
                    let remote = try grid.find(button: "Check the release")
                    _ = try remote.find(text: "Claude")
                    _ = try remote.find(text: "Mini")
                    XCTAssertThrowsError(try grid.find(button: "Review a change"))
                }
                if scene == "waiting" { XCTAssertEqual(shown.rows.map(\.title), ["LOO-1270"]) }
            }
        }
    }

    func testLinkBeforeWorkListRestoresAncestorsAndBackUpdatesScope() async throws {
        let defaults = UserDefaults.standard
        let saved = defaults.object(forKey: "scope")
        defer { defaults.set(saved, forKey: "scope") }
        defaults.removeObject(forKey: "scope")
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())")
        await server.nestWork()
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let address = "loopflow://loopflow/task/LOO-1"
        let activity = SceneActivity()
        activity.workLink = URL(string: address)
        await server.showWorkLink(.object([
            "label": .string("LOO-1"), "url": .string(address), "markdown": .string(""),
            "fallback_argv": .array([]), "conversation": .string("unknown"), "conversation_reason": .null,
            "target": .object(["kind": .string("task"), "repo_path": .string("/repo"), "task": .string("LOO-1"),
                               "repo_id": .null, "wave": .null, "session": .null, "execution_machine": .null,
                               "task_id": .string(HeldServer.task(1)), "path": .null, "line": .null]),
            "route": .object(["host": .null, "reason": .string("fixture")]),
        ]), url: address)
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        try await capture(root.scene(.light, phase: .inactive).environment(activity), name: "work-linked") { window in
            try await Self.until { root.deck.resting == .chat }
            XCTAssertFalse(feed.loaded)
            await feed.start()
            try await Self.until { feed.reading > 0 }
            root.deck.drag(deltaX: 300, width: 390)
            root.deck.endDrag(predictedRemainingX: 0, width: 390)
            let bar = try await Self.mounted(UINavigationBar.self, in: window) { $0.shows("LOO-1270") }
            let navigation = try XCTUnwrap(bar.delegate as? UINavigationController)
            XCTAssertEqual(bar.items?.compactMap(\.title), ["All repositories", "loopflow", "flow", "LOO-1270"])
            XCTAssertEqual(bar.backItem?.title, "flow")
            navigation.popViewController(animated: true)
            try await Self.until {
                navigation.transitionCoordinator == nil && defaults.string(forKey: "scope") == "project_flow"
            }
            XCTAssertEqual(bar.topItem?.title, "flow")
        }
    }

    func testWorkListScrollsAtLargeText() async throws {
        let titles = (1...8).map { "Review retry handling for webhook delivery after connection loss in region \($0)" }
        let server = try HeldServer(machineID: "home_\(UUID().uuidString.lowercased())",
                                    leadingRepository: ("delivery", titles))
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let list = WorkListView(feed: feed, machineMenu: .fixture, open: { _ in },
                                scope: WorkId("project_delivery"), active: nil, agentsExpanded: .constant(false), stepIn: { _ in })
            .environment(\.dynamicTypeSize, .accessibility3)
        try await capture(list, name: "work-scrolled-large-text") { window in
            let rows = try await Self.mounted(UICollectionView.self, in: window) { !$0.indexPathsForVisibleItems.isEmpty }
            let first = try XCTUnwrap(rows.indexPathsForVisibleItems.min())
            rows.setContentOffset(CGPoint(x: 0, y: rows.bounds.midY), animated: false)
            rows.layoutIfNeeded()
            XCTAssertFalse(rows.indexPathsForVisibleItems.contains(first))
        }
    }

    func testWorkListRecoversCreationAfterFailedReconnectWithoutRetry() async throws {
        let route = ControlRoute()
        let fixture = try await Fixture(route: route)
        let feed = fixture.feed
        let id = fixture.client.machineID
        let request = MobileWorkSubmission(id: UUID(), machineID: id, machineName: "studio",
            repository: WorkId(HeldServer.repository), repositoryName: "fixture",
            request: "Session unavailable", submittedAt: .now)
        defer {
            feed.submissions.discard(request.id)
            fixture.forget()
        }
        let baseline = feed.reading
        ViewHosting.host(view: fixture.root.environment(\.scenePhase, .active))
        defer { ViewHosting.expel() }
        try await Self.until { feed.reading > baseline }
        let send = try feed.submissions.start(request)
        try await Self.until { await !fixture.server.heldWrites.isEmpty }
        await route.point(to: nil)
        await fixture.server.close()
        _ = await send.value
        try await Self.until { await route.failed }
        XCTAssertEqual(feed.submissions.rows.map(\.id), [request.id])

        let returned = try HeldServer(machineID: id)
        await returned.inspectCreation(request.id)
        let previous = feed.reading
        await route.point(to: returned)
        let task = WorkId(HeldServer.task(3))
        try await Self.until { feed.reading > previous && feed.submissions.note(for: task) != nil }
        XCTAssertTrue(feed.submissions.rows.isEmpty)
        let resent = await returned.heldWrites
        XCTAssertTrue(resent.isEmpty)
    }

    func testControlLinkDropHasOneSentenceAcrossTheDeckAndRetryRestoresChat() async throws {
        let route = ControlRoute()
        let fixture = try await Fixture(route: route)
        defer { fixture.forget() }
        let page = try fixture.page(message: "Keep these rows")
        await fixture.server.showTranscript(page)
        let root = fixture.root
        let link = fixture.feed.pendingChanges

        func connectionLines() throws -> [String] {
            try root.inspect().find(ViewType.SafeAreaInset.self).findAll(ViewType.Text.self).compactMap { view in
                guard (try? view.accessibilityIdentifier()) == "mobile-connection-status" else { return nil }
                return try view.string()
            }
        }

        // Hosting an active deck starts a new Work observation. Let its first
        // reading replace the fixture's before disconnecting.
        let baseline = fixture.feed.reading
        ViewHosting.host(view: root.environment(\.scenePhase, .active))
        defer { ViewHosting.expel() }
        try await Self.until { fixture.feed.reading > baseline }
        let workspace = try fixture.openWorkspace()
        let stream = fixture.workChat()
        try await Self.until { stream.isLive }
        XCTAssertEqual(try connectionLines(), [])
        await route.point(to: nil)
        await fixture.server.close()
        try await Self.until { link.link == .blip && !stream.isLive }

        XCTAssertEqual(try connectionLines().count, 1)
        XCTAssertEqual(try connectionLines().first?.hasPrefix("Reconnecting"), true)
        XCTAssertNoThrow(try workspace.inspect().find(text: "Keep these rows"))
        XCTAssertThrowsError(try workspace.inspect().find(text: SessionChatView.staleTitle(for: stream.model)))
        XCTAssertTrue(try workspace.inspect().find(button: "Send").isDisabled())

        workspace.showPanel(.companion)
        XCTAssertEqual(try connectionLines().count, 1)
        workspace.showPanel(.list)
        let asOf = try XCTUnwrap(MobileConnectionLine.asOf(fixture.feed.receivedAt))
        XCTAssertEqual(try connectionLines(), ["Reconnecting · \(asOf)"])
        workspace.showPanel(.chat)
        try workspace.inspect().find(button: fixture.work.title).tap()
        XCTAssertEqual(try connectionLines(), ["Reconnecting · \(asOf)"])

        try await Self.until(for: PendingChanges.awayAfter + .seconds(2)) { link.link == .away }
        XCTAssertEqual(try connectionLines(), ["\(PendingChanges.awayText) · \(asOf)"])
        XCTAssertNil(fixture.feed.notices.current)
        let returned = try HeldServer(machineID: fixture.client.savedMachine.machineID)
        await returned.showTranscript(page)
        await route.point(to: returned)
        try root.inspect().find(ViewType.SafeAreaInset.self).find(button: "Retry").tap()
        try await Self.until { link.link == .connected && stream.isLive }
        XCTAssertEqual(try connectionLines(), [])
        let operations = await returned.terminalOperations
        XCTAssertEqual(operations, [])
    }

    func testOpeningAgentsEndsARawTerminalBeforeItCanTakeTheGrid() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let workspace = try fixture.openWorkspace()
        let menu = try workspace.inspect().find(viewWithAccessibilityIdentifier: "task-metadata-menu")
        try menu.find(button: "Use terminal here").tap()
        try workspace.inspect().find(ViewType.ConfirmationDialog.self).find(button: "Open terminal").tap()
        let terminal = try XCTUnwrap(workspace.terminal.link)

        try workspace.inspect().find(button: fixture.work.title).tap()
        XCTAssertEqual(workspace.deck.resting, .list)
        XCTAssertNil(workspace.terminal.link)
        terminal.fit(columns: 46, rows: 40)
        await terminal.open()
        let operations = await fixture.server.terminalOperations
        XCTAssertEqual(operations, [])
    }

    func testWorkFileAddressRoutesToTheRequestedLine() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let path = "src/changed.swift"
        let address = "loopflow://loopflow/task/LOO-1?path=\(path)&line=2"
        let url = try XCTUnwrap(URL(string: address))
        await fixture.server.showWorkLink(.object([
            "label": .string("LOO-1"), "url": .string(address), "markdown": .string(""),
            "fallback_argv": .array([]), "conversation": .string("unknown"), "conversation_reason": .null,
            "target": .object(["kind": .string("task"), "repo_path": .string("/repo"), "task": .string("LOO-1"),
                               "repo_id": .null, "wave": .null, "session": .null, "execution_machine": .null,
                               "task_id": .string(fixture.work.id.rawValue), "path": .string(path), "line": .integer(2)]),
            "route": .object(["host": .null, "reason": .string("fixture")]),
        ]), url: address)
        try fixture.save(fixture.page(message: "View \(address)."))
        let workspace = try fixture.openWorkspace()
        let chat = try workspace.inspect().find(SessionChatView.self).actualView()
        let links = try chat.inspect().find(text: "View \(address).").attributedString().runs.compactMap(\.link)
        XCTAssertEqual(links, [url])
        await fixture.root.openDeepLink(url)
        XCTAssertEqual(workspace.sheet.top, .file(path: path, line: 2))
        let reads = await fixture.server.fileReads
        XCTAssertTrue(reads.contains { $0.path == path })
    }

    func testChatPullRequestOpensDirectlyWhileTheSameAuthoredURLConfirms() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            try await captureChatPullRequest(theme, authored: false)
            try await captureChatPullRequest(theme, authored: true)
        }
    }

    private func captureChatPullRequest(_ theme: ThemeDefinition, authored: Bool) async throws {
        let known = "https://github.com/team/repo/pull/1"
        let fixture = try await Fixture(pullRequest: known)
        defer { fixture.forget() }
        let target = "https://github.com/team/repo/pull/42"
        let page = try fixture.page(message: "Review #42 or [open the link](\(target)).")
        fixture.save(page)
        await fixture.server.showTranscript(page)
        let workspace = try fixture.openWorkspace()
        let menu = try workspace.inspect().find(viewWithAccessibilityIdentifier: "task-metadata-menu")
        XCTAssertEqual(try menu.find(ViewType.Link.self).url().absoluteString, known)

        var opened: [URL] = []
        let view = fixture.root.scene(theme)
            .environment(\.openURL, OpenURLAction { opened.append($0); return .handled })
        let chat = try view.inspect().find(SessionChatView.self).actualView()
        let reply = try chat.inspect().find(text: "Review #42 or open the link.").attributedString()
        let urls = reply.runs.compactMap(\.link)
        XCTAssertEqual(urls.count, 2)
        let tap = try chat.body.inspect().vStack().environment(\.openURL)
        tap(try XCTUnwrap(urls.first))
        XCTAssertEqual(opened.map(\.absoluteString), [target])
        XCTAssertNil(fixture.feed.notices.current)
        if authored {
            tap(try XCTUnwrap(urls.last))
            XCTAssertEqual(opened.count, 1)
            XCTAssertEqual(fixture.feed.notices.current?.action?.title, "Open link")
        }
        let scene = authored ? "chat-pr-authored" : "chat-pr"
        let stream = fixture.workChat()
        try await capture(view, name: "\(scene)-\(theme.name)", width: 375) { _ in
            try await Self.until { stream.isLive }
        }
    }

    func testNonWebPullRequestIsAbsentFromMenuAndRefusedInChat() async throws {
        let fixture = try await Fixture(pullRequest: "slack://github.com/team/repo/pull/1")
        defer { fixture.forget() }
        try fixture.save(fixture.page(message: "Review #42."))
        let workspace = try fixture.openWorkspace()
        let menu = try workspace.inspect().find(viewWithAccessibilityIdentifier: "task-metadata-menu")
        XCTAssertTrue(menu.findAll(ViewType.Link.self).isEmpty)
        let chat = try workspace.inspect().find(SessionChatView.self).actualView()
        let reply = try chat.inspect().find(text: "Review #42.").attributedString()
        let tap = try chat.body.inspect().vStack().environment(\.openURL)
        tap(try XCTUnwrap(reply.runs.compactMap(\.link).first))
        XCTAssertEqual(fixture.feed.notices.current?.text, "No pull request link is available for #42.")
        XCTAssertNil(fixture.feed.notices.current?.action)
    }

    func testChatLinksRefuseAppsAndConfirmBeforeLeaving() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            try await captureChatLink(theme, confirm: false)
            try await captureChatLink(theme, confirm: true)
        }
    }

    private func captureChatLink(_ theme: ThemeDefinition, confirm: Bool) async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let page = try fixture.page(message: """
            Check [Slack](slack://channel) or [the guide](https://bücher.example/a). See [the parser](src/parser.rs:12).
            """)
        fixture.save(page)
        await fixture.server.showTranscript(page)
        let workspace = try fixture.openWorkspace()
        var opened: [URL] = []
        let view = fixture.root.scene(theme)
            .environment(\.openURL, OpenURLAction { opened.append($0); return .handled })
        let chat = try view.inspect().find(SessionChatView.self).actualView()
        let reply = try chat.inspect().find(text: "Check Slack or the guide. See the parser.").attributedString()
        let urls = reply.runs.compactMap(\.link)
        XCTAssertEqual(urls.count, 3)
        let tap = try chat.body.inspect().vStack().environment(\.openURL)
        let destination = try XCTUnwrap(urls.dropFirst(confirm ? 1 : 0).first)
        tap(destination)
        let notice = try XCTUnwrap(fixture.feed.notices.current)
        let stream = fixture.workChat()
        let scene = confirm ? "confirm" : "refusal"
        try await capture(view, name: "chat-\(scene)-\(theme.name)", width: 375) { _ in
            try await Self.until { stream.isLive }
        }
        XCTAssertTrue(opened.isEmpty)
        if confirm {
            XCTAssertEqual(notice.text, "xn--bcher-kva.example/a")
            XCTAssertEqual(notice.action?.title, "Open link")
            notice.action?.perform()
            XCTAssertEqual(opened, [destination])
        } else {
            XCTAssertEqual(notice.text, "App link blocked · slack://channel")
            XCTAssertNil(notice.action)
        }
        tap(try XCTUnwrap(urls.last))
        XCTAssertEqual(workspace.sheet.top, .fileReference(.init(path: "src/parser.rs", line: 12)))
    }

    func testTranscriptFileLinksOpenADiffOrTheWholeFile() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let unchanged = "\(Fixture.checkout)/src/unchanged.swift"
        let message = "changed.swift:42 and changed.swift:2 and \(unchanged)"
        try fixture.save(fixture.page(message: message, directory: "src"))
        let workspace = try fixture.openWorkspace()
        let sheet = workspace.sheet
        let chat = try workspace.inspect().find(SessionChatView.self).actualView()
        let reply = try chat.inspect().find(text: message)
        let urls = try reply.attributedString().runs.compactMap(\.link)
        XCTAssertEqual(urls.compactMap(MarkdownReference.init(url:)), [
            .file(path: "changed.swift", line: 42),
            .file(path: "changed.swift", line: 2),
            .file(path: unchanged, line: nil),
        ])
        let openURL = try reply.environment(\.openURL)
        let chrome = MobileSheetContainerView(stack: sheet) { _ in EmptyView() }

        try await ViewHosting.host(workspace) {
            openURL(try XCTUnwrap(urls.first))
            let diff = MobileSheetStack.Page.diff(path: "src/changed.swift", line: 42)
            try await Self.until { sheet.top == diff }
            try chrome.inspect().find(button: "Whole file").tap()
            XCTAssertEqual(sheet.pages, [diff, .file(path: "src/changed.swift", line: 42)])
            try chrome.inspect().find(button: "Back").tap()
            XCTAssertEqual(sheet.top, diff)
            try chrome.inspect().find(button: "Close").tap()
            XCTAssertNil(sheet.top)

            openURL(try XCTUnwrap(urls.dropFirst().first))
            try await Self.until { sheet.top == .file(path: "src/changed.swift", line: 2) }
            XCTAssertFalse(sheet.canGoBack)
            try chrome.inspect().find(button: "Close").tap()

            openURL(try XCTUnwrap(urls.last))
            try await Self.until { sheet.top == .file(path: "src/unchanged.swift") }
            XCTAssertEqual(sheet.pages, [.file(path: "src/unchanged.swift")])
        }
        let probes = await fixture.server.fileReads.filter { $0.maxBytes == 0 }
        XCTAssertTrue(probes.isEmpty)
        let terminalOperations = await fixture.server.terminalOperations
        XCTAssertEqual(terminalOperations, [])
    }

    func testRefusedAutoOffersBothCheckoutMatchesAcrossThemes() async throws {
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            await fixture.server.showArchive(foundAt: ["/src/archive-copy", "/src/archive-moved"], source: .live)
            await fixture.feed.refresh()
            await fixture.server.showTranscript(try fixture.page())
            let workspace = try fixture.openWorkspace()
            await fixture.server.refuseNextLaunch(on: fixture.client.machineID)
            try workspace.inspect().find(button: "Turn Auto on").tap()
            try await Self.until { fixture.feed.checkoutCallout(for: fixture.work.id) != nil }
            let callout = try workspace.inspect().find(MissingCheckoutCallout.self)
            XCTAssertNoThrow(try callout.find(text: "/src/archive-copy"))
            XCTAssertNoThrow(try callout.find(text: "/src/archive-moved"))
            try await capture(fixture.root.scene(theme), name: "reconnect-auto-\(theme.name)", width: 375)
        }
    }

    func testMissingCheckoutKeepsTheQuestionAndOneCalloutInWaitingAndChat() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let feed = fixture.feed
        let work = fixture.work.id
        let watch = Task { await feed.ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { feed.ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(feed.ready.readyTarget(for: work))
        let waiting = try fixture.root.inspect().find(MobileReadyView.self).actualView()
        let entry = MobileReadyView.Entry(machine: target.machine, title: fixture.work.title,
            work: try XCTUnwrap(feed.ready.reports[target.machine]?.state?.works.first))
        await fixture.server.showArchive(foundAt: ["/src/moved"], source: .live)
        await feed.refresh()
        await fixture.server.refuseNextLaunch(on: target.machine)
        try waiting.detail(entry).inspect().find(button: "Publish for review").tap()
        try await Self.until { feed.checkoutCallout(for: work) != nil }
        XCTAssertNil(feed.ready.receipt(for: target))
        XCTAssertFalse(try waiting.detail(entry).inspect().find(button: "Publish for review").isDisabled())
        XCTAssertFalse(try waiting.detail(entry).inspect().find(button: "Reconnect").isDisabled())
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        for theme in [ThemeDefinition.light, .dark, terracotta] {
            let detail = NavigationStack { waiting.detail(entry) }
                .environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme)
            try await capture(detail, name: "reconnect-waiting-\(theme.name)", width: 375)
        }
        let workspace = try fixture.openWorkspace()
        XCTAssertEqual(try workspace.inspect().findAll(MissingCheckoutCallout.self).count, 1)
        try workspace.inspect().find(button: "Dismiss").tap()
        XCTAssertThrowsError(try waiting.detail(entry).inspect().find(button: "Reconnect"))
        let answers = await fixture.server.checkpointWrites
        XCTAssertEqual(answers, 1)
    }

    func testOfflineWaitingListDetailAndChatAcrossThemes() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let feed = fixture.feed
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(3))))
        await fixture.server.showQuestion(on: 3)
        let watch = Task { await feed.ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { feed.ready.readyTarget(for: row.id) != nil }
        let target = try XCTUnwrap(feed.ready.readyTarget(for: row.id))
        let waiting = MobileReadyView(feed: feed, visible: true, retry: {}, open: { _ in }, openDeepLink: { _ in })
        func headingLines() throws -> [String] {
            try waiting.inspect().find(MobileListHeading.self).findAll(ViewType.Text.self).map { try $0.string() }
        }

        let live = try XCTUnwrap(feed.ready.reports[target.machine])
        let state = try XCTUnwrap(live.state)
        XCTAssertEqual(try headingLines(), [live.displayName])
        let entry = MobileReadyView.Entry(machine: target.machine, title: row.title,
            work: try XCTUnwrap(state.works.first { $0.workId == row.id }))
        let detail = waiting.detail(entry)
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let themes = [ThemeDefinition.light, .dark, terracotta]

        feed.pendingChanges.linkLost()
        XCTAssertNil(feed.ready.readyTarget(for: row.id))
        let freshness = MachineReport.asOf(state.observedAt)
        XCTAssertEqual(try headingLines(), [live.displayName, freshness])
        XCTAssertEqual(try waiting.inspect().findAll(ViewType.Text.self) { try $0.string() == freshness }.count, 1)

        let offline = try detail.inspect()
        XCTAssertTrue(try offline.find(button: "Publish for review").isDisabled())
        XCTAssertTrue(try offline.find(button: "Keep open").isDisabled())
        XCTAssertNoThrow(try offline.find(text: "Waiting for a live Machine report."))
        for theme in themes {
            try await capture(waiting.scene(theme), name: "offline-waiting-list-\(theme.name)")
            try await capture(NavigationStack { detail }.scene(theme), name: "offline-waiting-detail-\(theme.name)")
        }

        feed.pendingChanges.linkReturned()
        XCTAssertTrue(try detail.inspect().find(button: "Publish for review").isDisabled())
        await fixture.server.showQuestion(on: 3)
        try await Self.until { feed.ready.readyTarget(for: row.id) != nil }
        try detail.inspect().find(button: "Publish for review").tap()
        try await Self.until { feed.ready.receipt(for: target)?.canSubmit == true }
        feed.pendingChanges.linkLost()
        fixture.root.deck.select(MobileWork(row))
        fixture.root.deck.rest(on: .chat)
        let chat = try fixture.root.inspect().find(WorkPanelsView.self).actualView()
        XCTAssertTrue(try chat.inspect().find(button: "Check status").isDisabled())
        for theme in themes {
            try await capture(fixture.root.scene(theme), name: "offline-chat-\(theme.name)")
        }
    }

    func testWaitingRestoresTheAnswerAfterItsLastRowLeaves() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let ready = fixture.feed.ready
        let watch = Task { await ready.follow(fixture.client) }
        defer { watch.cancel() }
        let work = fixture.work.id
        try await Self.until { ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(ready.readyTarget(for: work))
        let waiting = try fixture.root.inspect().find(MobileReadyView.self).actualView()
        let entry = MobileReadyView.Entry(machine: target.machine, title: fixture.work.title,
            work: try XCTUnwrap(ready.reports[target.machine]?.state?.works.first))
        try waiting.detail(entry).inspect().find(button: "Publish for review").tap()
        try await Self.until { ready.receipt(for: target)?.canSubmit == true }
        XCTAssertNoThrow(try waiting.detail(entry).inspect().find(button: "Check status"))
        fixture.feed.invalidate()

        let server = try HeldServer(machineID: fixture.cache.machineID)
        await server.recordAnswer()
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let root = MobileDeckView(feed: feed, machineMenu: .fixture)
        let reply = try XCTUnwrap(feed.ready.receipt(for: target))
        XCTAssertEqual(reply.state, .unconfirmed("continue"))
        try await capture(root.scene(.light), name: "waiting-winner") { _ in
            try await Self.until { feed.ready.loaded && !reply.isPending }
            XCTAssertNil(feed.ready.readyTarget(for: work))
            XCTAssertNoThrow(try root.inspect().find(text: "Recorded answer · Keep open · by Session Chat from studio"))
            XCTAssertNoThrow(try root.inspect().find(text: "You chose Publish for review"))
        }
        XCTAssertTrue(WorkFeed(client: server.client()).ready.receipts.isEmpty)
        try root.inspect().find(MobileCheckpointReceiptView.self).find(button: "Dismiss").tap()
        XCTAssertTrue(feed.ready.receipts.isEmpty)
        let writes = await server.checkpointWrites
        XCTAssertEqual(writes, 0)
    }

    func testWorkWithoutSessionChecksTheOriginalAnswerOfflineAndAfterReturn() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let feed = fixture.feed
        let row = try XCTUnwrap(feed.row(WorkId(HeldServer.task(3))))
        XCTAssertNil(row.primarySession)
        await fixture.server.showQuestion(on: 3)
        let watch = Task { await feed.ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { feed.ready.readyTarget(for: row.id) != nil }
        fixture.root.deck.select(MobileWork(row))
        fixture.root.deck.rest(on: .chat)
        let workspace = try fixture.root.inspect().find(WorkPanelsView.self).actualView()
        try workspace.inspect().find(button: "Publish for review").tap()
        try await Self.until { feed.ready.receipts.first?.canSubmit == true }
        feed.pendingChanges.linkLost()
        XCTAssertTrue(try workspace.inspect().find(button: "Check status").isDisabled())
        XCTAssertThrowsError(try workspace.inspect().find(button: "Publish for review"))
        // The fixture socket still delivers frames while the link is down.
        await fixture.server.recordAnswer(reopenOn: 3)
        try await Self.until {
            let report = feed.ready.reports[fixture.cache.machineID]
            return report?.state?.works.first { $0.workId == row.id }?.checkpoints.first?.generation == 3
        }
        XCTAssertNil(feed.ready.readyTarget(for: row.id))
        feed.pendingChanges.linkReturned()
        XCTAssertNil(feed.ready.readyTarget(for: row.id))
        try workspace.inspect().find(button: "Check status").tap()
        try await Self.until { feed.ready.receipts.first?.isPending == false }
        await fixture.server.showQuestion(on: 3, generation: 3)
        try await Self.until { feed.ready.readyTarget(for: row.id)?.id.generation == 3 }
        XCTAssertNoThrow(try workspace.inspect().find(text: "Publish the revised changes?"))
        XCTAssertNoThrow(try workspace.inspect().find(text: "Recorded answer · Keep open · by Session Chat from studio"))
        fixture.root.deck.select(fixture.work)
        XCTAssertThrowsError(try fixture.root.inspect().find(MobileCheckpointReceiptView.self))
        let writes = await fixture.server.checkpointWrites
        XCTAssertEqual(writes, 1)
    }

    func testCoveredReadOnlyChatDoesNotRetireTheAnswerUntilTheSheetCloses() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let feed = fixture.feed
        let work = fixture.work.id
        let ended = TranscriptSession(interactive: false, title: "Finished review", skill: "review",
            endedAt: UnixSeconds(rawValue: 1_000), agent: nil, modelSwitch: nil)
        let page = try fixture.page(session: ended)
        fixture.save(page)
        await fixture.server.showTranscript(page)
        fixture.root.deck.select(fixture.work)
        let workspace = try fixture.root.inspect().find(WorkPanelsView.self).actualView()
        workspace.sheet.present(.headlessSessions)
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let view = fixture.root.scene(theme)
        try await capture(view, name: "chat-covered") { _ in
            try await Self.until { feed.ready.readyTarget(for: work) != nil }
            let target = try XCTUnwrap(feed.ready.readyTarget(for: work))
            await feed.ready.answer("continue", at: target)
            let reply = try XCTUnwrap(feed.ready.receipt(for: target))
            try await Self.until { reply.canSubmit }
            await fixture.server.recordAnswer(reopenOn: 1)
            try await Self.until { !reply.isPending }
            XCTAssertNoThrow(try workspace.inspect().find(text: "Ended · read-only"))
            XCTAssertThrowsError(try workspace.inspect().find(button: "Publish for review"))
        }
        XCTAssertEqual(WorkFeed(client: fixture.server.client()).ready.receipts.count, 1)
        workspace.sheet.dismissAll()
        let client = fixture.server.client()
        try await capture(view, name: "read-only-winner") { _ in
            try await Self.until { WorkFeed(client: client).ready.receipts.isEmpty }
            XCTAssertNoThrow(try workspace.inspect().find(text: "You chose Publish for review"))
        }
    }

    func testWaitingStorageRetryLoadsTheSavedAttemptWithoutSendingIt() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let ready = fixture.feed.ready
        let work = fixture.work.id
        let watch = Task { await ready.follow(fixture.client) }
        defer { watch.cancel() }
        try await Self.until { ready.readyTarget(for: work) != nil }
        let target = try XCTUnwrap(ready.readyTarget(for: work))
        await ready.answer("continue", at: target)
        let file = fixture.cache.draftDirectory.appending(path: SessionTranscriptCache.File.checkpoints.name)
        let saved = try Data(contentsOf: file)
        fixture.feed.invalidate()
        try fixture.cache.save("unreadable", file: .checkpoints)
        let server = try HeldServer(machineID: fixture.cache.machineID)
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let waiting = MobileReadyView(feed: feed, visible: true, retry: {}, open: { _ in }, openDeepLink: { _ in })
        XCTAssertNoThrow(try waiting.inspect().find(text: XCTUnwrap(feed.ready.warning)))
        try saved.write(to: file)
        try waiting.inspect().find(button: "Retry").tap()
        XCTAssertNil(feed.ready.warning)
        XCTAssertEqual(feed.ready.receipt(for: target)?.state, .unconfirmed("continue"))
        let writes = await server.checkpointWrites
        XCTAssertEqual(writes, 0)
    }

    func testChatKeepsOffscreenWinnerUntilViewedBesideNextGeneration() async throws {
        let fixture = try await Fixture(waiting: true)
        defer { fixture.forget() }
        let root = fixture.root
        root.deck.select(fixture.work)
        let work = fixture.work.id
        let ready = fixture.feed.ready
        let stream = fixture.workChat()
        await fixture.server.showTranscript(try fixture.page())
        try await ViewHosting.host(root.environment(\.scenePhase, .active)) {
            try await Self.until { stream.isLive && ready.readyTarget(for: work) != nil }
            stream.model.draft = "Keep my next edit"
            try root.inspect().find(SessionChatView.self).find(button: "Publish for review").tap()
            try await Self.until { ready.receipts.first?.canSubmit == true }
            root.deck.rest(on: .companion)
            await fixture.server.recordAnswer(reopenOn: 1)
            try await Self.until { ready.receipts.first?.isPending == false }
            XCTAssertEqual(stream.model.draft, "Keep my next edit")
        }
        fixture.feed.invalidate()

        let server = try HeldServer(machineID: fixture.cache.machineID)
        await server.recordAnswer(reopenOn: 1)
        await server.showTranscript(try fixture.page())
        let feed = WorkFeed(client: server.client())
        defer { try? feed.forget() }
        let reply = try XCTUnwrap(feed.ready.receipts.first)
        let deck = MobileDeckView(feed: feed, machineMenu: .fixture)
        deck.deck.select(fixture.work)
        let view = deck.scene(.dark)
        let chat = feed.sessionChats.stream(for: fixture.sessionID, work: fixture.work.id)
        try await capture(view, name: "chat-winner") { _ in
            try await Self.until { chat.isLive && !reply.isPending && feed.ready.readyTarget(for: work)?.id.generation == 3 }
            let panel = try deck.inspect().find(SessionChatView.self)
            XCTAssertNoThrow(try panel.find(text: "Publish the revised changes?"))
            XCTAssertNoThrow(try panel.find(text: "You chose Publish for review"))
            XCTAssertNoThrow(try panel.find(text: "Recorded answer · Keep open · by Session Chat from studio"))
        }
        XCTAssertTrue(WorkFeed(client: server.client()).ready.receipts.isEmpty)
        try deck.inspect().find(MobileCheckpointReceiptView.self).find(button: "Dismiss").tap()
        await server.recordAnswer()
        chat.model.draft = ""
        try await capture(view, name: "chat-resting") { _ in
            try await Self.until { chat.isLive && feed.ready.loaded && feed.ready.readyTarget(for: work) == nil }
            XCTAssertThrowsError(try deck.inspect().find(MobileCheckpointReceiptView.self))
        }
        let writes = await fixture.server.checkpointWrites
        let retries = await server.checkpointWrites
        XCTAssertEqual(writes, 1)
        XCTAssertEqual(retries, 0)
    }

    func testOfflineWorkRestoresTerminalTextWithoutAttaching() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let row = try XCTUnwrap(fixture.feed.shown(in: WorkId(HeldServer.repository)).rows.last)
        XCTAssertNil(row.primarySession)
        let text = String(repeating: "Compare the original response with the saved copy.\n", count: 16) + "Keep the next edit intact."
        let saved = TerminalReplies(cache: fixture.cache, work: row.id)
        let source = try XCTUnwrap(row.workspace)
        let address = TerminalAddress.shell(machine: source.machine, workspace: source.workspace.id,
                                            shellID: RemoteMobileClient.shellID(work: row.id))
        XCTAssertTrue(saved.submit(text, to: address) { _ in })
        fixture.feed.stop()
        fixture.root.deck.select(MobileWork(row))
        fixture.root.deck.rest(on: .chat)
        let workspace = try fixture.root.inspect().find(WorkPanelsView.self).actualView()
        let copy = try workspace.inspect().find(TerminalRecoveryView.self)
        XCTAssertNoThrow(try copy.find(text: "Shell · task-3 · studio"))
        XCTAssertNoThrow(try copy.find(text: text))
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        try await capture(fixture.root.scene(theme, phase: .inactive), name: "offline-shell")
        try copy.find(button: "Dismiss").tap()
        XCTAssertTrue(TerminalReplies(cache: fixture.cache, work: row.id).uncertain.isEmpty)
        let operations = await fixture.server.terminalOperations
        XCTAssertTrue(operations.isEmpty)
    }

    func testRecoveredSteerShowsFullTextBesideNewDraftAfterStorageRetry() async throws {
        for failed in [true, false] {
            let fixture = try await Fixture()
            defer { fixture.forget() }
            let original = "Read the saved replies.\nCheck the last line of the draft.\nKeep this final line visible."
            let pending = PendingSessionSteer(id: UUID().uuidString, body: original, machineID: fixture.cache.machineID,
                sessionID: fixture.sessionID, task: fixture.work.id, failed: failed)
            let next = "Check the logs, too."
            fixture.save(try fixture.page())
            try fixture.cache.save("Unreadable", file: .chat(fixture.sessionID))
            let stream = fixture.workChat()
            let workspace = try fixture.openWorkspace()
            XCTAssertNoThrow(try workspace.inspect().find(text: XCTUnwrap(stream.draftWarning)))
            try fixture.cache.save(SavedChatDraft(text: next, pending: [pending]), file: .chat(fixture.sessionID))
            try workspace.inspect().find(SessionChatContainerView.self).find(button: "Retry").tap()
            XCTAssertNil(stream.draftWarning)
            let chat = try workspace.inspect().find(SessionChatView.self)
            XCTAssertNil(try chat.find(text: original).lineLimit())
            XCTAssertNoThrow(try chat.find(text: failed ? "Steer failed" : "Delivery unconfirmed"))
            XCTAssertEqual(stream.model.draft, next)
            await fixture.server.showTranscript(try fixture.page())
            let view = fixture.root.scene(failed ? .dark : .light)
            try await capture(view, name: failed ? "failed-steer" : "unconfirmed-steer") { _ in
                try await Self.until { stream.isLive }
            }
            stream.model.draft += " Edited."
            stream.persistDraft()
            XCTAssertEqual(try fixture.savedDraft().text, next + " Edited.")
            if failed {
                try workspace.inspect().find(SessionChatView.self).find(button: "Dismiss").tap()
                XCTAssertTrue(try fixture.savedDraft().pending.isEmpty)
                try await capture(view, name: "draft-after-dismiss")
            }
            let writes = await fixture.server.sessionSteers
            XCTAssertTrue(writes.isEmpty)
        }
    }

    func testRestoredSteerResendsFromTheSharedComposerOnlyWhenLive() async throws {
        let fixture = try await Fixture(remoteMachine: "mini")
        defer { fixture.forget() }
        let page = try fixture.page()
        fixture.save(page)
        let pending = try fixture.savePendingSteer()
        let stream = fixture.workChat()
        let workspace = try fixture.openWorkspace()
        let stale = try workspace.inspect().find(SessionChatView.self)
        XCTAssertNoThrow(try stale.find(text: pending.body))
        XCTAssertNoThrow(try stale.find(text: "Delivery unconfirmed"))
        XCTAssertTrue(try stale.find(button: "Resend").isDisabled())

        await fixture.server.showTranscript(page)
        stream.resume()
        try await Self.until { stream.isLive }
        let before = await fixture.server.sessionSteers
        XCTAssertTrue(before.isEmpty)
        try workspace.inspect().find(SessionChatView.self).find(button: "Resend").tap()
        let receiptID = "9d2b7c3e-5a41-4f0e-8c6d-1b2a3c4d5e6f"
        try await Self.until {
            if case .saved(let receipt) = stream.model.submissions.first?.state { return receipt.steerID == receiptID }
            return false
        }
        let writes = await fixture.server.sessionSteers
        XCTAssertEqual(writes.count, 1)
        XCTAssertEqual(writes.first?["idempotency_key"], .string(pending.id))
        XCTAssertEqual(writes.first?["operation"]["work_id"], .string(fixture.work.id.rawValue))
        XCTAssertEqual(writes.first?["operation"]["body"], .string(pending.body))
        let saved = try workspace.inspect().find(SessionChatView.self)
        XCTAssertNoThrow(try saved.find(text: receiptID))
        XCTAssertThrowsError(try saved.find(button: "Resend"))
        XCTAssertTrue(try fixture.savedDraft().pending.isEmpty)
    }

    func testDismissInTheSharedComposerClearsThePersistedSteer() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        _ = try fixture.savePendingSteer()
        let workspace = try fixture.openWorkspace()
        try await ViewHosting.host(workspace.environment(\.scenePhase, .active)) {
            try await Self.until { await fixture.server.subscriptions.contains("session.ls") }
            try workspace.inspect().find(SessionChatView.self).find(button: "Dismiss").tap()
            try await Self.until { (try? fixture.savedDraft().pending.isEmpty) == true }
        }
        XCTAssertThrowsError(try workspace.inspect().find(SessionChatView.self).find(button: "Dismiss"))
        let writes = await fixture.server.sessionSteers
        XCTAssertTrue(writes.isEmpty)
    }

    func testForgettingTheMachineRemovesItsSavedChat() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        try fixture.save(fixture.page())
        let pending = try fixture.savePendingSteer()
        let stream = fixture.workChat()
        stream.model.draft = "An unsent message"
        stream.persistDraft()
        XCTAssertNotNil(fixture.cache.tails.load(fixture.sessionID))
        XCTAssertEqual(try fixture.savedDraft().text, "An unsent message")
        XCTAssertEqual(stream.model.submissions.map(\.id), [pending.id])

        try fixture.feed.forget()
        stream.suspend() // Dismissing the old pane must not recreate its draft.
        XCTAssertTrue(stream.model.submissions.isEmpty)
        XCTAssertTrue(stream.model.draft.isEmpty)
        XCTAssertNil(fixture.cache.tails.load(fixture.sessionID))
        XCTAssertEqual(try fixture.savedDraft(), SavedChatDraft())
        XCTAssertNil(fixture.workChat().model.reading.value)
    }

    func testAnotherMachinesSessionStreamsAndHandsOffWithoutAttaching() async throws {
        let fixture = try await Fixture(remoteMachine: "mini")
        defer { fixture.forget() }
        await fixture.server.showTranscript(try fixture.page(message: "Live from mini"))
        await fixture.server.enableContinuity()
        fixture.feed.sessionChats.setForeground(true)
        let workspace = try fixture.openWorkspace()
        XCTAssertNoThrow(try workspace.inspect().find(button: "Use terminal here"))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))

        do {
            ViewHosting.host(view: workspace.environment(\.scenePhase, .active))
            defer { ViewHosting.expel() }
            let stream = fixture.workChat()
            try await Self.until { stream.isLive }
            XCTAssertNoThrow(try workspace.inspect().find(text: "Live from mini"))
            XCTAssertNoThrow(try workspace.inspect().find(button: "Send"))
            try await Self.until { stream.model.canHandoffReading }
            try workspace.inspect().find(button: "Continue on Mac").tap()
            try await Self.until { stream.model.continuityNotice != nil }
            XCTAssertNoThrow(try workspace.inspect().find(text: "Reading position saved for Mac. This Session keeps running here."))
            let handoffs = await fixture.server.readingHandoffs
            XCTAssertEqual(handoffs.count, 1)
            let handoff = try XCTUnwrap(handoffs.first)
            XCTAssertEqual(handoff["work_id"], .string(fixture.work.id.rawValue))
            XCTAssertEqual(handoff["session_id"], .string(fixture.sessionID))
            XCTAssertEqual(handoff["seat"]["device"], .string("iPhone"))
            let cursor = try XCTUnwrap(stream.model.latestKey)
            XCTAssertEqual(try JSONDecoder().decode(ChatItemKey.self, from: JSONEncoder().encode(handoff["last_read_key"])), cursor)
        }
        let reads = await fixture.server.transcriptSubscriptions
        XCTAssertEqual(reads, [.object([
            "kind": .string("session.transcript"), "session_id": .string(fixture.sessionID),
            "work_id": .string(fixture.work.id.rawValue), "before": .null, "machine": .null,
        ])])
        let terminalOperations = await fixture.server.terminalOperations
        XCTAssertEqual(terminalOperations, [])
    }

    func testWorkSessionPickerBoundsTheMenuButOpensOlderSessionsFromTheFullList() throws {
        func session(_ title: String, interactive: Bool = false, ended: Int64? = nil) -> TaskSession {
            TaskSession(id: title.lowercased(), title: title, interactive: interactive, completedAt: ended)
        }
        let interactive = session("Task chat", interactive: true)
        let running = session("Build")
        let ended = (1...6).map { session("Run \($0)", ended: Int64($0)) }
        let sheet = MobileSheetStack()
        var opened: [String] = []
        let picker = WorkSessionPicker(sessions: [interactive, running] + ended.reversed(),
            sheet: sheet, open: { opened.append($0.id) })
        let menu = try picker.inspect()
        let labels = try menu.findAll(ViewType.Button.self).map { try $0.labelView().text().string() }
        XCTAssertEqual(labels, ["Open Task chat", "Build · Headless"]
            + (2...6).reversed().map { "Run \($0) · Ended" } + ["All Sessions…"])
        try menu.find(button: "Open Task chat").tap()
        XCTAssertEqual(opened, [interactive.id])
        XCTAssertNil(sheet.top)
        try menu.find(button: "Build · Headless").tap()
        XCTAssertEqual(sheet.top, .headlessSession(running))
        try menu.find(button: "Run 6 · Ended").tap()
        XCTAssertEqual(sheet.top, .headlessSession(ended[5]))
        try menu.find(button: "All Sessions…").tap()
        XCTAssertEqual(sheet.top, .headlessSessions)
        let fullList = try HeadlessSessionList(sessions: picker.sessions, sheet: sheet).inspect()
        XCTAssertThrowsError(try fullList.find(button: "Open Task chat"))
        try fullList.find(button: "Run 1 · Ended").tap()
        XCTAssertEqual(sheet.pages, [.headlessSessions, .headlessSession(ended[0])])
        let chrome = MobileSheetContainerView(stack: sheet) { _ in EmptyView() }
        try chrome.inspect().find(button: "Back").tap()
        XCTAssertEqual(sheet.top, .headlessSessions)
        try chrome.inspect().find(button: "Close").tap()
        XCTAssertNil(sheet.top)
    }

    func testHeadlessChatSteersThenBecomesReadOnlyWithoutTakingOverTheTerminal() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let running = TranscriptSession(interactive: false, title: "Task build worker", skill: "implement", endedAt: nil,
            agent: nil, modelSwitch: nil)
        await fixture.server.showTranscript(try fixture.page(message: "Working on it", session: running))
        fixture.feed.sessionChats.setForeground(true)
        let workspace = try fixture.openWorkspace()
        let stream = fixture.workChat()

        try await ViewHosting.host(workspace.environment(\.scenePhase, .active)) {
            try await Self.until { stream.isLive }
            stream.model.draft = "Keep the smaller diff"
            let live = try workspace.inspect()
            XCTAssertNoThrow(try live.find(text: "implement · Task build worker"))
            XCTAssertNoThrow(try live.find(text: "Working on it"))
            XCTAssertThrowsError(try live.find(button: "Use terminal here"))
            XCTAssertThrowsError(try live.find(TerminalView.self))
            try live.find(button: "Steer").tap()

            let steerID = "9d2b7c3e-5a41-4f0e-8c6d-1b2a3c4d5e6f"
            try await Self.until { await fixture.server.subscriptions.contains("steer.get") }
            let receipt = "The worker already received it"
            try await fixture.server.updateDelivery(steer: steerID, session: fixture.sessionID, sentence: receipt)
            try await Self.until {
                if case .saved(let saved) = stream.model.submissions.first?.state { return saved.sentence == receipt }
                return false
            }
            let writes = await fixture.server.sessionSteers
            XCTAssertEqual(writes.count, 1)
            XCTAssertEqual(writes.first?["operation"]["target"]["session_id"], .string(fixture.sessionID))
            XCTAssertEqual(writes.first?["operation"]["body"], .string("Keep the smaller diff"))

            let ended = TranscriptSession(interactive: false, title: running.title, skill: running.skill, endedAt: UnixSeconds(rawValue: 1_000),
                agent: nil, modelSwitch: nil)
            try await fixture.server.updateTranscript(fixture.page(message: "Finished the diff", session: ended))
            try await Self.until { stream.model.session?.isEnded == true }
            let finished = try workspace.inspect()
            XCTAssertNoThrow(try finished.find(text: "Finished the diff"))
            XCTAssertNoThrow(try finished.find(text: "Ended · read-only"))
            XCTAssertNoThrow(try finished.find(text: receipt))
            XCTAssertThrowsError(try finished.find(button: "Steer"))
            XCTAssertThrowsError(try finished.find(button: "Use terminal here"))
            XCTAssertThrowsError(try finished.find(TerminalView.self))
        }
        let operations = await fixture.server.terminalOperations
        XCTAssertEqual(operations, [])
        let reads = await fixture.server.transcriptSubscriptions
        XCTAssertEqual(reads.map { $0["session_id"] }, [.string(fixture.sessionID)])
    }

    func testEndedHeadlessChatReopensFromCacheWithoutATerminal() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let ended = TranscriptSession(interactive: false, title: "Finished review", skill: "review", endedAt: UnixSeconds(rawValue: 1_000),
            agent: nil, modelSwitch: nil)
        try fixture.save(fixture.page(message: "Last recorded reply", session: ended))
        let workspace = try fixture.openWorkspace().inspect()
        XCTAssertNoThrow(try workspace.find(text: "review · Finished review"))
        XCTAssertNoThrow(try workspace.find(text: "Ended · read-only"))
        XCTAssertNoThrow(try workspace.find(text: "Last recorded reply"))
        XCTAssertThrowsError(try workspace.find(button: "Use terminal here"))
    }

    private static func hostEditor(_ view: some View) throws -> (UIWindow, ChatComposerInputIOS.Editor) {
        let controller = UIHostingController(rootView: view)
        let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
        window.rootViewController = controller
        window.isHidden = false
        controller.view.layoutIfNeeded()
        return (window, try XCTUnwrap(controller.view.firstView(ChatComposerInputIOS.Editor.self)))
    }

    private static func sampleImage() -> UIImage {
        let size = CGSize(width: 12, height: 7)
        return UIGraphicsImageRenderer(size: size).image { renderer in
            UIColor.red.setFill()
            renderer.fill(CGRect(origin: .zero, size: size))
        }
    }

    private final class DropRequest: NSObject, UITextDropRequest, UIDropSession {
        let suggestedProposal = UITextDropProposal(operation: .copy)
        let dropPosition: UITextPosition
        let items: [UIDragItem]
        var dropSession: any UIDropSession { self }
        let isSameView = false
        let allowsMoveOperation = false
        let isRestrictedToDraggingApplication = false
        let localDragSession: (any UIDragSession)? = nil
        let progress = Progress()
        var progressIndicatorStyle: UIDropSessionProgressIndicatorStyle = .default

        init(editor: UITextView, providers: [NSItemProvider]) {
            dropPosition = editor.beginningOfDocument
            items = providers.map(UIDragItem.init(itemProvider:))
        }

        func location(in view: UIView) -> CGPoint { .zero }
        func hasItemsConforming(toTypeIdentifiers identifiers: [String]) -> Bool {
            items.contains { item in identifiers.contains(where: item.itemProvider.hasItemConformingToTypeIdentifier) }
        }
        func canLoadObjects(ofClass aClass: any NSItemProviderReading.Type) -> Bool {
            items.contains { $0.itemProvider.canLoadObject(ofClass: aClass) }
        }
        func loadObjects(ofClass aClass: any NSItemProviderReading.Type,
                         completion: @escaping ([any NSItemProviderReading]) -> Void) -> Progress {
            XCTFail("The composer loads each provider directly to preserve order.")
            return progress
        }
    }

    private actor ControlRoute {
        private var server: HeldServer?
        private(set) var failed = false

        func point(to server: HeldServer?) { self.server = server }
        func open() throws -> HeldServer {
            guard let server else {
                failed = true
                throw RegistryQueryError(lost: .disconnected)
            }
            return server
        }
    }

    private struct Fixture {
        static let checkout = "/repo/loopflow.task-fixture"
        let server: HeldServer
        let client: RemoteMobileClient
        let root: MobileDeckView
        let feed: WorkFeed
        let work: MobileWork
        let sessionID: String
        let cache: SessionTranscriptCache

        @MainActor init(remoteMachine: String? = nil, route: ControlRoute? = nil, waiting: Bool = false,
                        pullRequest: String? = nil) async throws {
            let id = "home_\(UUID().uuidString.lowercased())"
            server = try HeldServer(machineID: id, placement: (remoteMachine ?? id, Self.checkout),
                                    run: waiting ? "waiting" : nil, pullRequest: pullRequest)
            if let route {
                await route.point(to: server)
                client = server.client(control: { try await route.open() })
            } else {
                client = server.client()
            }
            feed = WorkFeed(client: client)
            root = MobileDeckView(feed: feed, machineMenu: .fixture)
            if !waiting { try root.inspect().find(button: "Work").tap() }
            cache = SessionTranscriptCache(machineID: id)
            await feed.start()
            do {
                let feed = self.feed
                try await SessionChatTests.until { feed.loaded }
                let row = try XCTUnwrap(feed.shown(in: WorkId(HeldServer.repository)).rows.first)
                work = MobileWork(row)
                sessionID = try XCTUnwrap(row.primarySession)
            } catch {
                try? feed.forget()
                throw error
            }
        }

        @MainActor func workChat() -> SessionTranscriptStream {
            feed.sessionChats.stream(for: sessionID, work: work.id)
        }

        @MainActor func openWorkspace() throws -> WorkPanelsView {
            root.deck.select(work)
            return try root.inspect().find(WorkPanelsView.self).actualView()
        }
        @MainActor func review(_ target: Binding<ViewAddress.Target>) -> MobileReviewView {
            let links = MobileLinks(notices: feed.notices, files: .unavailable("No Workspace yet."),
                                    openWork: { _ in XCTFail() }, leave: { _ in XCTFail() })
            return MobileReviewView(feed: feed, work: WorkId(HeldServer.repository), title: "fixture",
                                    target: target, connectionRetry: 0, openWork: root.deck.select, showChat: { XCTFail() }, links: links)
        }
        @MainActor func forget() { try? feed.forget() }

        func save(_ page: SessionTranscriptPage, receivedAt: Date = .now) {
            cache.tails.save(.init(receivedAt: receivedAt, page: page))
        }

        func savedDraft() throws -> SavedChatDraft {
            try cache.load(SavedChatDraft.self, file: .chat(sessionID)) ?? SavedChatDraft()
        }

        func savePendingSteer() throws -> PendingSessionSteer {
            let pending = PendingSessionSteer(id: UUID().uuidString, body: "An unconfirmed steer",
                machineID: cache.machineID, sessionID: sessionID, task: work.id)
            try cache.save(SavedChatDraft(pending: [pending]), file: .chat(sessionID))
            return pending
        }

        func page(message: String = "Check the retry", directory: String? = nil,
                  session: TranscriptSession? = nil, sessionID: String? = nil) throws -> SessionTranscriptPage {
            let url = try XCTUnwrap(Bundle(for: SessionChatTests.self)
                .url(forResource: "session_transcript_answer", withExtension: "json", subdirectory: "server"))
            let answer = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
            var page = try XCTUnwrap(answer["result"] as? [String: Any])
            var conversation = try XCTUnwrap(page["conversation"] as? [String: Any])
            var content = try XCTUnwrap(conversation["content"] as? [String: Any])
            var ended = try XCTUnwrap((content["turns"] as? [[String: Any]])?.last)
            let items = try XCTUnwrap(ended["items"] as? [[String: Any]])
            var reply = try XCTUnwrap(items.first { ($0["content"] as? [String: Any])?["kind"] as? String == "message" })
            reply["content"] = ["kind": "message", "phase": NSNull(), "body": [
                "text": message, "total_bytes": message.utf8.count, "more": NSNull(),
            ]]
            var pageItems = [reply]
            if let directory {
                var tool = try XCTUnwrap(items.first { ($0["content"] as? [String: Any])?["name"] as? String == "shell" })
                var call = try XCTUnwrap(tool["content"] as? [String: Any])
                call["working_directory"] = directory
                tool["content"] = call
                pageItems.insert(tool, at: 0)
            }
            ended["items"] = pageItems
            content["turns"] = [ended]
            conversation["content"] = content
            page["conversation"] = conversation
            page["session_id"] = sessionID ?? self.sessionID
            if let session { page["session"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(session)) }
            return try JSONDecoder().decode(SessionTranscriptPage.self, from: JSONSerialization.data(withJSONObject: page))
        }
    }
}
