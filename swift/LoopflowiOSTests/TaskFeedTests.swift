import Foundation
import Loopflow
import SwiftUI
import ViewInspector
import XCTest
@testable import LoopflowiOS
@testable import LoopflowMobile

/// A Machine that speaks the server protocol from memory: it welcomes the phone,
/// answers the Task subscription with `LOO-1`…`LOO-3`, and holds every write
/// unanswered, or refuses it.
actor HeldServer: ServerCarrier {
    private nonisolated let machineID: String
    private let plan: Any
    private var transcripts: [String: SessionTranscriptPage] = [:]
    private var supportsContinuity = false
    private var workLinks: [String: JSONValue] = [:]
    private(set) var fileReads: [String] = []
    private(set) var turnDiffReads: [JSONValue] = []
    private let terminalTicket: Bool
    private var transcriptReaders: [String: String] = [:]
    private var deliveryReaders: [String: String] = [:]
    private var outgoing: [Data] = []
    private var receiving: CheckedContinuation<Data?, any Error>?
    private(set) var writes: [String] = []
    private(set) var sessionSteers: [JSONValue] = []
    private(set) var sessionImageSaves: [JSONValue] = []
    private(set) var terminalOperations: [String] = []
    private(set) var readingHandoffs: [JSONValue] = []
    private(set) var subscriptions: [String] = []
    private(set) var transcriptSubscriptions: [JSONValue] = []
    /// Each write's `children`, `"null"` when it sent none.
    private(set) var children: [String] = []
    private var refusal: String?
    private(set) var expression: String?

    /// `openChildren[i]` open children under `LOO-<i + 1>`.
    init(machineID: String, paused: Bool = false, openChildren: [Int: Int] = [:],
         placement: WorkViewPlan.Location? = nil, terminalTicket: Bool = false) throws {
        self.machineID = machineID
        self.terminalTicket = terminalTicket
        let url = try XCTUnwrap(Bundle(for: TaskFeedTests.self).url(forResource: "task-reading", withExtension: "json"))
        let response = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
        var plan = try XCTUnwrap(response["result"] as? [String: Any])
        var contents = try XCTUnwrap(plan["contents"] as? [[String: Any]])
        for index in contents.indices {
            contents[index]["identifier"] = "LOO-\(index + 1)"
            contents[index]["working_group"] = "active"
            contents[index]["states"] = paused ? ["open", "idle", "working"] : ["open", "working", "idle", "available"]
            contents[index]["open_children"] = openChildren[index] ?? 0
        }
        if let placement {
            contents[0]["location"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(placement))
        }
        plan["contents"] = contents
        self.plan = plan
    }

    func refuse(_ message: String) { refusal = message }
    func showTranscript(_ page: SessionTranscriptPage) { transcripts[page.sessionId] = page }
    func showWorkLink(_ link: JSONValue, url: String) { workLinks[url] = link }
    func enableContinuity() { supportsContinuity = true }

    func updateTranscript(_ page: SessionTranscriptPage) throws {
        showTranscript(page)
        try readTranscript(XCTUnwrap(transcriptReaders[page.sessionId]))
    }

    func updateDelivery(steer: String, session: String, sentence: String) throws {
        reading(try XCTUnwrap(deliveryReaders[steer]), body: [
            "id": steer, "origin_id": "origin_00000000000000000000000000000001",
            "target": ["kind": "session", "session_id": session],
            "body": "Keep the worker on course", "retracted_at": NSNull(), "retractable": false,
            "sentence": sentence, "deliveries": [],
        ])
    }

    @MainActor func client(
        control: (@Sendable () async throws -> any ServerCarrier)? = nil,
        openTerminal: @escaping @MainActor (URL, String) async throws -> any TerminalCarrier = MachineSocket.terminal
    ) -> RemoteMobileClient {
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: control ?? { self }, ticketed: { throw RegistryQueryError("No ticketed reads here") })
        return RemoteMobileClient(
            savedMachine: SavedMachine(endpoint: URL(string: "ws://fixture.invalid")!, machineID: machineID),
            endpoint: endpoint, openTerminal: openTerminal)
    }

    func send(_ message: Data) async throws {
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: message) as? [String: Any])
        let id = json["id"] as? String
        let operation = json["operation"] as? [String: Any]
        let kind = operation?["kind"] as? String ?? ""
        if ["session.attach", "session.open"].contains(kind) {
            terminalOperations.append(kind)
        }
        switch json["type"] as? String {
        case "hello":
            deliver(["type": "welcome", "client_id": "phone", "revision": ServerProtocol.revision,
                     "server_revision": ServerProtocol.revision, "min_revision": ServerProtocol.minRevision,
                     "instance": "fixture", "build": "fixture", "executable_sha256": "fixture",
                     "machine": ["label": "studio", "id": machineID, "route": "local",
                                 "created_at": "2026-11-05T12:00:00Z", "observed_at": "2026-11-05T12:00:00Z"],
                     "limits": ["max_message": 1_048_576, "max_connections": 64, "max_open": 256,
                                "max_retained_bytes": 67_108_864]])
        case "subscribe":
            subscriptions.append(kind)
            switch kind {
            case "view.select":
                expression = operation?["expression"] as? String
                deliver(reading(id, answers: nil))
            case "session.transcript":
                let request = try JSONDecoder().decode(JSONValue.self, from: message)
                transcriptSubscriptions.append(request["operation"])
                let id = try XCTUnwrap(id)
                transcriptReaders[try XCTUnwrap(operation?["session_id"] as? String)] = id
                answer(id, result: NSNull())
                try readTranscript(id)
            case "steer.get":
                deliveryReaders[try XCTUnwrap(operation?["steer_id"] as? String)] = try XCTUnwrap(id)
                answer(id, result: NSNull())
            case "session.continuity" where supportsContinuity:
                let id = try XCTUnwrap(id)
                answer(id, result: NSNull())
                reading(id, body: try emptyContinuity(for: operation))
            default:
                notFound(id)
            }
        case "cancel":
            transcriptReaders = transcriptReaders.filter { $0.value != id }
            deliveryReaders = deliveryReaders.filter { $0.value != id }
        case "mark":
            deliver(reading(id, answers: json["mark"]))
        case "request" where kind == "session.reading.handoff" && supportsContinuity:
            readingHandoffs.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            answer(id, result: try emptyContinuity(for: operation))
        case "request" where kind == "steer.send":
            sessionSteers.append(try JSONDecoder().decode(JSONValue.self, from: message))
            let url = try XCTUnwrap(Bundle(for: TaskFeedTests.self)
                .url(forResource: "steer_sent", withExtension: "json", subdirectory: "server"))
            let receipt = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
            answer(id, result: try XCTUnwrap(receipt["result"]))
        case "request" where kind == "session.image.save":
            sessionImageSaves.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            let bytes = try XCTUnwrap(Data(base64Encoded: XCTUnwrap(operation?["content_base64"] as? String)))
            answer(id, result: ["path": ".lf/scratch/attachments/screenshot-a1b2c3d4.png", "byte_count": bytes.count])
        case "request" where json["idempotency_key"] is String:
            writes.append(try XCTUnwrap(json["idempotency_key"] as? String))
            children.append(operation?["children"] as? String ?? "null")
            if let refusal {
                deliver(["type": "error", "id": id as Any, "code": "conflict", "message": refusal,
                         "data": NSNull(), "revisions": NSNull()])
            }
        case "request" where kind == "session.attach" && terminalTicket:
            answer(id, result: ["ticket": "fixture-attachment", "expires_in_ms": 60_000])
        case "request" where kind == "work.link.resolve":
            let url = try XCTUnwrap(operation?["url"] as? String)
            guard let link = workLinks[url] else { notFound(id); return }
            answer(id, result: try JSONSerialization.jsonObject(with: JSONEncoder().encode([link])))
        case "request" where kind == "desktop.view.get":
            answer(id, result: plan)
        case "request" where kind == "task.file":
            let path = try XCTUnwrap(operation?["path"] as? String)
            fileReads.append(path)
            let content = "First line\nRequested line\nThird line"
            answer(id, result: [
                "issue_identifier": "LOO-1", "task_id": "task_fixture_1", "path": path,
                "state": "text", "content": content, "revision": "revision", "size_bytes": content.utf8.count,
                "recoveries": [], "data": NSNull(), "read_only_reason": NSNull(),
            ])
        case "request" where kind == "session.turn_diffs":
            turnDiffReads.append(try JSONDecoder().decode(JSONValue.self, from: message)["operation"])
            let url = try XCTUnwrap(Bundle(for: TaskFeedTests.self)
                .url(forResource: "session_turn_diffs_answer", withExtension: "json", subdirectory: "server"))
            let response = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any])
            answer(id, result: try XCTUnwrap(response["result"]))
        case "request" where kind == "task.changes":
            answer(id, result: [
                "issue_identifier": "LOO-1", "task_id": "task_fixture_1", "base_commit": "base", "head_commit": "head",
                "commits": [], "files": [["path": "src/changed.swift", "old_path": NSNull(), "committed": true,
                    "staged": false, "unstaged": false, "untracked": false, "changes": 1, "lines": NSNull()]],
                "scratch": [], "scratch_truncated": false,
            ])
        case "request": notFound(id)
        default:
            break
        }
    }

    func receive() async throws -> Data? {
        if !outgoing.isEmpty { return outgoing.removeFirst() }
        return try await withCheckedThrowingContinuation { receiving = $0 }
    }

    func close() async {
        receiving?.resume(returning: nil)
        receiving = nil
    }

    private func emptyContinuity(for operation: [String: Any]?) throws -> [String: Any] {
        ["session_id": try XCTUnwrap(operation?["session_id"] as? String),
         "draft": NSNull(), "handoff": NSNull(), "machine_id": NSNull(), "claimed_draft_revision": NSNull()]
    }

    private func answer(_ id: String?, result: Any) {
        deliver(["type": "response", "id": id as Any, "trace_id": "fixture", "result": result, "revisions": NSNull()])
    }

    private func notFound(_ id: String?) {
        deliver(["type": "error", "id": id as Any, "code": "not_found", "message": "not read here",
                 "data": NSNull(), "revisions": NSNull()])
    }

    private func readTranscript(_ id: String) throws {
        let session = transcriptReaders.first { $0.value == id }?.key
        let page = try session.flatMap { transcripts[$0] }.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) }
        reading(id, body: page, unavailable: page == nil ? "Machine offline" : nil)
    }

    private func reading(_ id: String, body: Any?, unavailable: String? = nil) {
        deliver(["type": "reading", "id": id, "resume": UUID().uuidString,
                 "frame": ["answers": NSNull(), "read_at": NSNull(), "body": body ?? NSNull(),
                           "unavailable": unavailable as Any? ?? NSNull()]])
    }

    private func reading(_ id: String?, answers: Any?) -> [String: Any] {
        ["type": "reading", "id": id as Any, "resume": "fixture",
         "frame": ["answers": answers ?? NSNull(), "unavailable": NSNull(), "body": [plan], "work": NSNull(),
                   "read_at": ["planning": 4]] as [String: Any]]
    }

    private func deliver(_ message: [String: Any]) {
        guard let line = try? JSONSerialization.data(withJSONObject: message) else { return }
        if let receiving {
            self.receiving = nil
            receiving.resume(returning: line)
        } else {
            outgoing.append(line)
        }
    }
}

@MainActor
final class TaskFeedTests: XCTestCase {
    private func identifiers(_ feed: TaskFeed) -> [String] {
        feed.shownRepositories().flatMap(\.tasks).compactMap(\.identifier)
    }

    private func until(_ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while await !condition() {
            guard ContinuousClock.now < deadline else { return XCTFail("condition did not hold in time") }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func testAHeldTaskStaysInWorkingWhileRunIsPending() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID, paused: true)
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { identifiers(feed).count == 3 }
        let expression = await server.expression
        XCTAssertEqual(expression, "kind:task state:working")
        await server.refuse("land is still finishing")
        feed.change(.run(task: "LOO-2"), issue: "LOO-2", verb: "started",
                    write: .taskRun(directory: "/repo", issue: "LOO-2", graph: nil, from: nil, agent: nil,
                                    approve: false, atArrival: nil, decision: nil, reason: nil))
        XCTAssertEqual(feed.pendingChanges.controlRequest(for: "LOO-2"), "Starting…")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
        XCTAssertTrue(feed.shownRepositories().first?.tasks[1].states.contains(.idle) == true)
        try await until { feed.notices.current != nil }
        XCTAssertEqual(feed.shownRepositories().first?.tasks[1].workingGroup, .active)
        XCTAssertEqual(feed.shownRepositories().first?.tasks[1].status?.word, "Idle")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
    }

    func testOpeningAPausedTaskShowsChatWithoutATerminal() async throws {
        let id = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id, paused: true)
        let client = server.client()
        let root = MobileDeckView(client: client, machineTheme: MachineTheme(), onForget: {}, onChangeAddress: {})
        let feed = try root.inspect().find(TaskListView.self).actualView().feed
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let row = try XCTUnwrap(feed.shownRepositories().first?.tasks.first)
        XCTAssertEqual(feed.shownRepositories(in: row.work.repository), feed.shownRepositories())
        XCTAssertTrue(feed.shownRepositories(in: "other-repository").isEmpty)
        try root.inspect().find(button: row.title).tap()
        let workspace = try root.inspect().find(TaskWorkspaceView.self).actualView()
        XCTAssertNoThrow(try workspace.inspect().find(SessionChatView.self))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))

        try workspace.inspect().find(button: "Use terminal here").tap()
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        let confirmation = try workspace.inspect().find(ViewType.ConfirmationDialog.self)
        XCTAssertEqual(try confirmation.title().string(), "Use terminal here?")
        try confirmation.find(button: "Cancel").tap()
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
        let before = await server.terminalOperations
        XCTAssertEqual(before, [])

        try workspace.inspect().find(button: "Use terminal here").tap()
        try workspace.inspect().find(ViewType.ConfirmationDialog.self).find(button: "Open terminal").tap()
        let terminal = try workspace.inspect().find(SessionTerminal.self).actualView()
        XCTAssertEqual(terminal.link.target, .session(try XCTUnwrap(row.primarySession)))
        terminal.link.fit(columns: 46, rows: 40)
        try await until { terminal.link.state == .notRunning }
        let after = await server.terminalOperations
        XCTAssertEqual(after, ["session.attach"])
        terminal.link.close()

        try workspace.inspect().find(button: "Back to Chat").tap()
        XCTAssertNoThrow(try workspace.inspect().find(SessionChatView.self))
        XCTAssertThrowsError(try workspace.inspect().find(TerminalView.self))
    }

    func testTaskRowShowsItsCurrentGraphStep() async throws {
        let id = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: id)
        let client = server.client()
        let feed = TaskFeed(client: client, notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { feed.loaded }
        let task = try XCTUnwrap(feed.shownRepositories().first?.tasks.first)
        let list = TaskListView(client: client, feed: feed, onForget: {}, onChangeAddress: {},
                                open: { _ in }, repository: .constant(""))
        XCTAssertEqual(try list.link(task).inspect().find(text: "review").string(), "review")
    }

    func testCompleteHidesTheRowBeforeTheMachineAnswers() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID)
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { identifiers(feed) == ["LOO-1", "LOO-2", "LOO-3"] }
        feed.complete(feed.shownRepositories()[0].tasks[1]) {}
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-3"], "gone in the swipe")
        XCTAssertEqual(feed.notices.current?.text, "LOO-2 completed")
        XCTAssertEqual(feed.notices.current?.action?.title, "Undo")
        try await until { await server.writes.count == 1 }
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-3"], "still gone while the Machine holds its answer")
        feed.notices.current?.action?.perform()
        try await until { await server.writes.count == 2 }
    }

    func testASwipedParentStaysUntilAskedWhatHappensToItsChildren() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID, openChildren: [1: 3])
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { identifiers(feed) == ["LOO-1", "LOO-2", "LOO-3"] }
        let parent = feed.shownRepositories()[0].tasks[1]
        feed.complete(parent) {}
        XCTAssertEqual(feed.completing?.identifier, "LOO-2")
        XCTAssertEqual(TaskChildPolicy.question(issue: "LOO-2", openChildren: parent.openChildren ?? 0),
                       "Complete LOO-2? 3 children are open")
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"], "the row stays while the dialog asks")
        let unasked = await server.writes
        XCTAssertEqual(unasked, [], "nothing is written before the answer")

        // Completing from the workspace checkmark asks the same question.
        feed.completing = nil
        feed.complete(WorkId("task_fixture_2"), issue: "LOO-2")
        XCTAssertEqual(feed.completing?.identifier, "LOO-2")
        XCTAssertNil(feed.notices.current)
        let stillUnasked = await server.writes
        XCTAssertEqual(stillUnasked, [], "workspace checkmark writes nothing before the answer")

        feed.complete(parent, children: .rehome) {}
        XCTAssertNil(feed.completing)
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-3"])
        try await until { await server.writes.count == 1 }
        let sent = await server.children
        XCTAssertEqual(sent, ["rehome"])
    }

    func testASwipedLeafSendsNoChildren() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID, openChildren: [1: 3])
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { identifiers(feed).count == 3 }
        feed.complete(feed.shownRepositories()[0].tasks[0]) {}
        XCTAssertNil(feed.completing)
        try await until { await server.writes.count == 1 }
        let sent = await server.children
        XCTAssertEqual(sent, ["null"])
    }

    func testARefusedCompleteReturnsTheRowAndItsNoticeShowsTheTask() async throws {
        let machineID = "HOME_\(UUID().uuidString.lowercased())"
        let server = try HeldServer(machineID: machineID)
        await server.refuse("its PR #12 is open")
        let feed = TaskFeed(client: server.client(), notices: NoticeCenter())
        defer { try? feed.forget() }
        await feed.start()
        try await until { identifiers(feed).count == 3 }
        var shown = false
        feed.complete(feed.shownRepositories()[0].tasks[1]) { shown = true }
        try await until { feed.notices.current?.text.contains("couldn't be completed") == true }
        XCTAssertEqual(identifiers(feed), ["LOO-1", "LOO-2", "LOO-3"])
        XCTAssertEqual(feed.notices.current?.text, "LOO-2 couldn't be completed: its PR #12 is open")
        XCTAssertEqual(feed.notices.current?.action?.title, "Show")
        feed.notices.current?.action?.perform()
        XCTAssertTrue(shown)
    }
}
