import Foundation
import Loopflow
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

@MainActor
final class SessionChatTests: XCTestCase {
    func testCachedChatKeepsItsRowsAndDisablesSendUntilRetryReadsLive() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let page = try fixture.page()
        let receivedAt = Date(timeIntervalSince1970: 1_796_508_000)
        try fixture.save(page, receivedAt: receivedAt)
        let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
        stream.model.draft = "Keep this draft"
        stream.resume()
        try await Self.until { stream.model.reading.failure == "Machine offline" }

        let workspace = fixture.workspace
        let clock = receivedAt.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits))
        XCTAssertNoThrow(try workspace.inspect().find(text: "As of \(clock) · Nothing here says it stopped"))
        XCTAssertNoThrow(try workspace.inspect().find(text: "Check the retry"))
        XCTAssertTrue(try workspace.inspect().find(button: "Send").isDisabled())

        await fixture.server.showTranscript(page)
        try workspace.inspect().find(button: "Retry").tap()
        try await Self.until { stream.isLive }
        XCTAssertThrowsError(try workspace.inspect().find(button: "Retry"))
        XCTAssertFalse(try workspace.inspect().find(button: "Send").isDisabled())
        XCTAssertEqual(stream.model.draft, "Keep this draft")
        let reads = await fixture.server.subscriptions.filter { $0 == "session.transcript" }
        XCTAssertEqual(reads.count, 2)
        let terminalOperations = await fixture.server.terminalOperations
        XCTAssertEqual(terminalOperations, [])
    }

    func testTranscriptFileLinksOpenADiffOrTheWholeFile() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        let changed = "\(Fixture.checkout)/src/changed.swift:42"
        let unchanged = "\(Fixture.checkout)/src/unchanged.swift"
        try fixture.save(fixture.page(message: "\(changed) and \(unchanged)"))
        let container = try fixture.workspace.inspect().find(SessionChatContainerView.self).actualView()
        let chat = try container.inspect().find(SessionChatView.self).actualView()
        let reply = try chat.inspect().find(text: "\(changed) and \(unchanged)").attributedString()
        let urls = reply.runs.compactMap(\.link)
        XCTAssertEqual(urls.compactMap(MarkdownReference.init(url:)), [
            .file(path: "\(Fixture.checkout)/src/changed.swift", line: 42),
            .file(path: unchanged, line: nil),
        ])
        let openURL = try chat.body.inspect().vStack().environment(\.openURL)

        openURL(try XCTUnwrap(urls.first))
        var destination = try container.body.inspect().vStack().navigationDestination()
        let diffRoute = try destination.find(SessionFileReferenceView.self).actualView()
        await diffRoute.load()
        let diff = try diffRoute.inspect().find(TaskDiffView.self).actualView()
        XCTAssertEqual(diff.path, "src/changed.swift")

        try destination.set(isPresented: false)
        openURL(try XCTUnwrap(urls.last))
        destination = try container.body.inspect().vStack().navigationDestination()
        let fileRoute = try destination.find(SessionFileReferenceView.self).actualView()
        await fileRoute.load()
        let file = try fileRoute.inspect().find(TaskFileView.self).actualView()
        XCTAssertEqual(file.path, "src/unchanged.swift")
    }

    func testRestoredSteerResendsFromTheSharedComposerOnlyWhenLive() async throws {
        let fixture = try await Fixture(remoteMachine: "mini")
        defer { fixture.forget() }
        let page = try fixture.page()
        try fixture.save(page)
        let pending = try fixture.savePendingSteer(directory: "/original/checkout")
        let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
        let workspace = fixture.workspace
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
        XCTAssertEqual(writes.first?["request_id"], .string(pending.id))
        XCTAssertEqual(writes.first?["operation"]["task"], .string(fixture.task.id))
        XCTAssertEqual(writes.first?["operation"]["directory"], .string(pending.directory))
        XCTAssertEqual(writes.first?["operation"]["message"], .string(pending.body))
        let saved = try workspace.inspect().find(SessionChatView.self)
        XCTAssertNoThrow(try saved.find(text: receiptID))
        XCTAssertThrowsError(try saved.find(button: "Resend"))
        XCTAssertTrue(try fixture.cache.loadDraft(fixture.sessionID).pending.isEmpty)
    }

    func testDismissInTheSharedComposerClearsThePersistedSteer() async throws {
        let fixture = try await Fixture()
        defer { fixture.forget() }
        _ = try fixture.savePendingSteer()
        let workspace = fixture.workspace
        try await ViewHosting.host(workspace.environment(\.scenePhase, .active)) {
            try await Self.until { await fixture.server.subscriptions.contains("task.get") }
            try workspace.inspect().find(SessionChatView.self).find(button: "Dismiss").tap()
            try await Self.until { (try? fixture.cache.loadDraft(fixture.sessionID).pending.isEmpty) == true }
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
        let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
        stream.model.draft = "An unsent message"
        stream.persistDraft()
        XCTAssertNotNil(fixture.cache.loadTail(fixture.sessionID))
        XCTAssertEqual(try fixture.cache.loadDraft(fixture.sessionID).text, "An unsent message")
        XCTAssertEqual(stream.model.submissions.map(\.id), [pending.id])

        try fixture.feed.forget()
        stream.suspend() // Dismissing the old pane must not recreate its draft.
        XCTAssertTrue(stream.model.submissions.isEmpty)
        XCTAssertTrue(stream.model.draft.isEmpty)
        XCTAssertNil(fixture.cache.loadTail(fixture.sessionID))
        XCTAssertEqual(try fixture.cache.loadDraft(fixture.sessionID), SessionTranscriptCache.Draft())
        XCTAssertNil(fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id).model.reading.value)
    }

    func testAnotherMachinesSessionStreamsAndHandsOffWithoutAttaching() async throws {
        let fixture = try await Fixture(remoteMachine: "mini")
        defer { fixture.forget() }
        await fixture.server.showTranscript(try fixture.page(message: "Live from mini"))
        await fixture.server.enableContinuity()
        fixture.feed.sessionChats.setForeground(true)
        let workspace = fixture.workspace
        XCTAssertNoThrow(try workspace.inspect().find(button: "Use terminal here"))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))

        try await ViewHosting.host(workspace.environment(\.scenePhase, .active)) {
            let stream = fixture.feed.sessionChats.stream(for: fixture.sessionID, task: fixture.task.id)
            try await Self.until { stream.isLive }
            XCTAssertNoThrow(try workspace.inspect().find(text: "Live from mini"))
            XCTAssertNoThrow(try workspace.inspect().find(text: "Steer Session"))
            try await Self.until { stream.model.canHandoffReading }
            try workspace.inspect().find(button: "Continue on Mac").tap()
            try await Self.until {
                (try? workspace.inspect().find(text: "Reading position saved for Mac. This Session keeps running here.")) != nil
            }
            let handoffs = await fixture.server.readingHandoffs
            XCTAssertEqual(handoffs.count, 1)
            let handoff = try XCTUnwrap(handoffs.first)
            XCTAssertEqual(handoff["task"], .string(fixture.task.id))
            XCTAssertEqual(handoff["session"], .string(fixture.sessionID))
            XCTAssertEqual(handoff["seat"]["device"], .string("iPhone"))
            let cursor = try XCTUnwrap(stream.model.latestKey)
            XCTAssertEqual(try JSONDecoder().decode(ChatItemKey.self, from: JSONEncoder().encode(handoff["last_read_key"])), cursor)
        }
        let reads = await fixture.server.transcriptSubscriptions
        XCTAssertEqual(reads, [.object([
            "kind": .string("session.transcript"), "id": .string(fixture.sessionID),
            "task": .string(fixture.task.id), "before": .null,
        ])])
        let terminalOperations = await fixture.server.terminalOperations
        XCTAssertEqual(terminalOperations, [])
    }

    private static func until(_ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(5)
        while await !condition() {
            guard ContinuousClock.now < deadline else {
                throw RegistryQueryError("Expected the Machine reading to arrive")
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    private struct Fixture {
        static let checkout = "/repo/loopflow.task-fixture"
        let server: HeldServer
        let client: RemoteMobileClient
        let feed: TaskFeed
        let task: MobileTask
        let sessionID: String
        let cache: SessionTranscriptCache

        @MainActor init(remoteMachine: String? = nil) async throws {
            let id = "home_\(UUID().uuidString.lowercased())"
            server = try HeldServer(machineID: id, placement: .init(machineID: remoteMachine ?? id, cwd: Self.checkout))
            client = server.client()
            feed = TaskFeed(client: client, notices: NoticeCenter())
            cache = SessionTranscriptCache(machineID: id)
            await feed.start()
            do {
                let feed = self.feed
                try await SessionChatTests.until { feed.loaded }
                let row = try XCTUnwrap(feed.shownRepositories.first?.tasks.first)
                task = MobileTask(row)
                sessionID = try XCTUnwrap(row.primarySession)
            } catch {
                try? feed.forget()
                throw error
            }
        }

        @MainActor var workspace: TaskWorkspaceView { TaskWorkspaceView(client: client, feed: feed, task: task) }
        @MainActor func forget() { try? feed.forget() }

        func save(_ page: SessionTranscriptPage, receivedAt: Date = .now) throws {
            let tail = SessionTranscriptCache.Tail(receivedAt: receivedAt, page: page)
            try cache.saveTail(JSONEncoder().encode(tail), sessionID: sessionID)
        }

        func savePendingSteer(directory: String = Fixture.checkout) throws -> PendingSessionSteer {
            let pending = PendingSessionSteer(id: UUID().uuidString, body: "An unconfirmed steer",
                machineID: cache.machineID, sessionID: sessionID, task: task.id, directory: directory)
            try cache.saveDraft(.init(pending: [pending]), sessionID: sessionID)
            return pending
        }

        func page(message: String = "Check the retry") throws -> SessionTranscriptPage {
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
            ended["items"] = [reply]
            content["turns"] = [ended]
            conversation["content"] = content
            page["conversation"] = conversation
            page["session_id"] = sessionID
            return try JSONDecoder().decode(SessionTranscriptPage.self, from: JSONSerialization.data(withJSONObject: page))
        }
    }
}
