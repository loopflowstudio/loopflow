import Foundation
import Synchronization
import Testing
@testable import Loopflow
@testable import LoopflowMobile

@MainActor
struct SessionTranscriptStreamTests {
    @Test func cachedTailStaysStaleUntilLiveAndCanBeForgotten() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let earlier = try page(items: [item(1, "older")])
        let tail = try page(before: "earlier", items: [item(2, "latest")])
        await peer.answer("earlier", with: earlier)
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let stream = chats.stream(for: sessionID)
        defer { chats.select(nil) }
        stream.model.draft = "unfinished"
        stream.persistDraft()
        chats.setForeground(true)
        chats.select(sessionID)
        try await waitForSubscription(peer)
        try await peer.reading(tail)
        try await eventually("live transcript", timeout: .seconds(2)) { stream.isLive }
        await stream.loadEarlier()
        #expect(rows(stream) == ["older", "latest"])
        chats.setForeground(false)
        #expect(rows(stream) == ["latest"])

        let restarted = fixture.stream()
        defer { restarted.suspend() }
        #expect(rows(restarted) == ["latest"])
        #expect(restarted.model.reading.failure != nil)
        #expect(restarted.model.receivedAt == stream.model.receivedAt)
        #expect(restarted.model.draft == "unfinished")
        #expect(!restarted.model.canSubmit)
        restarted.resume()
        try await waitForSubscription(peer, count: 2)
        try await peer.reading(tail)
        try await eventually("a live frame enables steer", timeout: .seconds(2)) { restarted.model.canSubmit }

        #expect(chats.stream(for: sessionID) === stream)
        restarted.suspend()
        try chats.forget()
        #expect(fixture.stream().model.reading.isLoading)
        #expect(fixture.stream().model.draft == "")
    }

    @Test func returningFromAFileKeepsLoadedHistoryUntilChatIsDeselected() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        defer { chats.select(nil); peer.close(); fixture.remove() }
        await peer.answer("older", with: try page(items: [item(1, "earlier")]))
        let stream = chats.stream(for: sessionID)
        chats.select(sessionID)
        chats.setForeground(true)
        try await waitForSubscription(peer)
        try await peer.reading(try page(before: "older", items: [item(2, "é", more: "chunk", total: 6)]))
        try await eventually("live tail", timeout: .seconds(2)) { stream.isLive }
        let key = try #require(stream.model.reading.current?.turns.first?.items.first?.key)
        await stream.loadEarlier()
        await stream.loadMore(key)
        #expect(rows(stream) == ["earlier", "é🦊"])
        let reading = try #require(stream.model.reading.current)

        // Pushing a file does not change the workspace's Session selection.
        chats.select(sessionID)
        #expect(stream.model.reading.current == reading)
        let messages = await peer.messages
        #expect(messages.filter { $0["type"] == .string("subscribe") }.count == 1)
        #expect(messages.filter { $0["operation"]["before"] == .string("older") }.count == 1)
        #expect(messages.filter { $0["operation"]["kind"] == .string("session.transcript.chunk") }.count == 1)

        chats.select(nil)
        #expect(stream.model.reading.current == nil)
        #expect(rows(stream) == ["é"])
    }

    @Test func reconnectAsksForFreshReadingEvenWhenTailIsUnchanged() async throws {
        let first = TranscriptPeer()
        let second = TranscriptPeer()
        let fixture = try Fixture(peers: [first, second])
        defer { first.close(); second.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.model.draft = "keep this"
        stream.resume()
        try await waitForSubscription(first)
        let tail = try page(items: [item(1, "working")])
        try await first.reading(tail)
        try await eventually("first reading", timeout: .seconds(2)) { stream.model.canSubmit }
        try await first.reading(nil, unavailable: "Store unavailable")
        try await eventually("machine failure", timeout: .seconds(2)) { !stream.model.canSubmit }
        #expect(rows(stream) == ["working"])
        #expect(stream.model.reading.failure == "Store unavailable")
        try await first.reading(tail)
        try await eventually("store recovered", timeout: .seconds(2)) { stream.isLive }

        first.close()
        try await waitForSubscription(second)
        let resumed = try #require(await second.messages.first { $0["type"] == .string("subscribe") })
        #expect(resumed["resume"] != .null)
        let checkpoint = try await second.nextCheckpoint()
        #expect(!stream.model.canSubmit)
        #expect(rows(stream) == ["working"])
        try await second.reading(tail, answers: checkpoint)
        try await eventually("the checkpoint establishes freshness", timeout: .seconds(2)) { stream.model.canSubmit }
        #expect(stream.model.draft == "keep this")
        #expect(await second.steerWrites.isEmpty)
    }

    @Test func explicitResendAfterRelaunchReusesOriginalRequestAndNeverAttaches() async throws {
        let first = TranscriptPeer()
        let second = TranscriptPeer()
        let fixture = try Fixture(peers: [first, second])
        defer { first.close(); second.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        let tail = try page(items: [item(1, "ready")])
        try await waitForSubscription(first)
        try await first.reading(tail)
        try await eventually("first live page", timeout: .seconds(2)) { stream.isLive }
        await first.replyToSteer(.disconnect)
        stream.model.draft = "please keep it wide"
        await stream.model.submit { try await stream.steer(body: $0, requestID: $1, directory: "/original/worktree") }
        guard case .unconfirmed = try #require(stream.model.submissions.first).state else {
            Issue.record("The answer was lost after dispatch")
            return
        }
        let stored = try #require(fixture.cache.loadDraft(sessionID).pending.first)
        let firstWrite = try #require(await first.steerWrites.first)
        #expect(firstWrite["request_id"] == .string(stored.id))
        #expect(firstWrite["operation"] == .object([
            "kind": .string("session.steer"), "session": .string(sessionID), "wave": .null,
            "message": .string("please keep it wide"), "directory": .string("/original/worktree"),
        ]))
        stream.suspend()

        let restarted = fixture.stream()
        defer { restarted.suspend() }
        #expect(restarted.restoredUnconfirmed == [stored])
        await restarted.resendRestored(stored.id)
        #expect(await second.steerWrites.isEmpty)
        restarted.resume()
        try await waitForSubscription(second)
        try await second.reading(tail)
        try await eventually("live after app relaunch", timeout: .seconds(2)) { restarted.canResendRestored }
        #expect(await second.steerWrites.isEmpty)
        await restarted.resendRestored(stored.id)
        let resend = try #require(await second.steerWrites.first)
        #expect(resend["request_id"] == firstWrite["request_id"])
        #expect(resend["operation"] == firstWrite["operation"])
        #expect(restarted.restoredUnconfirmed.isEmpty)
        #expect(try fixture.cache.loadDraft(sessionID).pending.isEmpty)
    }

    @Test func rejectionRestoresDraftButLostReceiptStaysPendingAndRefreshesAfterResend() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await waitForSubscription(peer)
        let tail = try page(items: [item(1, "working")])
        try await peer.reading(tail)
        try await eventually("can steer", timeout: .seconds(2)) { stream.isLive }

        await peer.replyToSteer(.error("invalid"))
        stream.model.draft = "keep my draft"
        let steer: SessionChatModel.Steer = { try await stream.steer(body: $0, requestID: $1, directory: "/first") }
        await stream.model.submit(using: steer)
        #expect(stream.model.draft == "keep my draft")
        #expect(try fixture.cache.loadDraft(sessionID).text == "keep my draft")
        #expect(try fixture.cache.loadDraft(sessionID).pending.isEmpty)
        guard case .failed = try #require(stream.model.submissions.first).state else {
            Issue.record("Expected definite rejection"); return
        }

        await peer.replyToSteer(.error("outcome_unknown"))
        await stream.model.submit(using: steer)
        let pending = try #require(stream.model.submissions.last)
        guard case .unconfirmed = pending.state else { Issue.record("Expected unknown outcome"); return }
        await peer.replyToSteer(.error("conflict"))
        await stream.model.resend(pending.id, using: steer)
        guard case .unconfirmed = try #require(stream.model.submissions.last).state else {
            Issue.record("A failed resend is not evidence about the first write"); return
        }
        #expect(try fixture.cache.loadDraft(sessionID).pending.first?.id == pending.id)

        await peer.replyToSteer(.saved)
        await stream.model.resend(pending.id) { try await stream.steer(body: $0, requestID: $1, directory: "/moved") }
        let writes = await peer.steerWrites
        #expect(writes.suffix(3).allSatisfy { $0["request_id"] == .string(pending.id) })
        #expect(writes.suffix(3).allSatisfy { $0["operation"]["directory"] == .string("/first") })
        try await peer.reading(tail)
        try await eventually("new delivery sentence", timeout: .seconds(2)) {
            guard case .saved(let receipt) = stream.model.submissions.last?.state else { return false }
            return receipt.sentence.hasSuffix("read the steer")
        }
    }

    @Test func steerDoesNotLeaveThePhoneIfItsRecoveryRecordCannotBeSaved() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await waitForSubscription(peer)
        try await peer.reading(try page(items: [item(1, "ready")]))
        try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        try FileManager.default.createDirectory(at: fixture.root, withIntermediateDirectories: true)
        try Data().write(to: fixture.cache.support)
        stream.model.draft = "don't lose this"
        await stream.model.submit { try await stream.steer(body: $0, requestID: $1, directory: "/repo") }
        #expect(await peer.steerWrites.isEmpty)
        #expect(stream.model.draft == "don't lose this")
        guard case .failed(let reason) = try #require(stream.model.submissions.first).state else {
            Issue.record("The steer never reached the connection")
            return
        }
        #expect(reason.hasSuffix("Nothing was sent."))
    }

    @Test func invalidatedCursorDropsHistoryAndRefreshesOnce() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        await peer.answer("older", with: try page(before: "expired", items: [item(1, "old")]))
        stream.resume()
        try await waitForSubscription(peer)
        try await peer.reading(try page(before: "older", items: [item(2, "tail")]))
        try await eventually("tail is ready", timeout: .seconds(2)) { stream.isLive }
        await stream.loadEarlier()
        #expect(rows(stream) == ["old", "tail"])
        await stream.loadEarlier()
        try await waitForSubscription(peer, count: 2)
        #expect(rows(stream) == ["tail"])
        #expect(!stream.isLive)
        try await peer.reading(try page(generation: "new", items: [item(2, "new", generation: "new")]))
        try await eventually("replacement tail", timeout: .seconds(2)) { stream.isLive }
        #expect(rows(stream) == ["new"])
        #expect(await peer.messages.filter { $0["operation"]["before"] == .string("expired") }.count == 1)
    }

    @Test func notFoundHasItsOwnSessionState() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        await peer.refuseSession()
        stream.resume()
        try await eventually("missing on this Machine", timeout: .seconds(2)) { stream.sessionMissing }
        #expect(!stream.isLive)
        #expect(stream.model.reading.value == nil)
    }

    @Test func loadMoreReadsOnlyTheItemChunk() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await waitForSubscription(peer)
        try await peer.reading(try page(items: [item(1, "é", more: "chunk", total: 6)]))
        try await eventually("body preview", timeout: .seconds(2)) { stream.isLive }
        let key = try #require(stream.model.reading.current?.turns.first?.items.first?.key)
        await stream.loadMore(key)
        #expect(rows(stream) == ["é🦊"])
        await stream.loadMore(key)
        #expect(await peer.messages.filter { $0["operation"]["kind"] == .string("session.transcript.chunk") }.count == 1)
    }

    @Test func loadedHistoryStopsAtEightWithoutEvictingRows() throws {
        var window = SessionTranscriptAssembler()
        window.replaceTail(try page(before: "8", items: [item(9, "9")]))
        for n in (1...8).reversed() {
            #expect(window.prepend(try page(before: String(n - 1), items: [item(n, String(n))]), before: String(n)))
        }
        #expect(window.atHistoryLimit)
        #expect(!window.prepend(try page(items: [item(0, "0")]), before: "0"))
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == (1...9).map(String.init))
        window.discardHistory()
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == ["9"])
    }

    @Test func unreadableProviderIsNotAConnectionFailure() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.model.draft = "keep writing"
        stream.resume()
        try await waitForSubscription(peer)
        let pages = try #require(loadFixture("session_transcript.json")["pages"] as? [[String: Any]])
        func fixturePage(_ index: Int) throws -> SessionTranscriptPage {
            try JSONDecoder().decode(SessionTranscriptPage.self, from: JSONSerialization.data(withJSONObject: pages[index]))
        }
        try await peer.reading(try fixturePage(0))
        try await eventually("no conversation", timeout: .seconds(2)) { stream.model.reading.current?.source == .noConversation }
        try await peer.reading(try fixturePage(2))
        try await eventually("facts only", timeout: .seconds(2)) {
            if case .factsOnly = stream.model.reading.current?.source { return true }
            return false
        }
        let old = stream.model.reading.current
        try await peer.reading(try fixturePage(3))
        try await eventually("provider unreadable", timeout: .seconds(2)) { stream.model.reading.failure != nil }
        #expect(stream.model.reading.value == old)
        #expect(stream.model.canSubmit)
        #expect(try fixture.cache.loadDraft(sessionID).pending.isEmpty)
    }

    @Test func assemblyStitchesContinuationsButNotDifferentThreadsAndUsesNewerRows() throws {
        var window = SessionTranscriptAssembler()
        window.replaceTail(try page(before: "same", items: [item(2, "updated"), item(3, "tail")], continuation: true))
        #expect(window.prepend(try page(before: "thread", items: [item(1, "first"), item(2, "preview")]), before: "same"))
        #expect(window.prepend(try page(generation: "other", thread: "previous", items: [
            item(1, "previous thread", generation: "other"),
        ]), before: "thread"))
        let turns = try #require(window.transcript).turns
        #expect(turns.count == 2)
        #expect(turns.map { $0.items.compactMap(message) } == [["previous thread"], ["first", "updated", "tail"]])
        #expect(turns[1].key != nil)
        #expect(window.replaceTail(try page(before: "outran", items: [item(90, "later")])))
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == ["later"])
        #expect(window.prepend(try page(items: [item(89, "recent")]), before: "outran"))
        #expect(window.replaceTail(try page(generation: "fork", items: [item(90, "forked", generation: "fork")])))
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == ["forked"])
    }

    @Test func chunkAppendsAtUTF8OffsetAndDoesNotSurviveAChangedPreview() throws {
        var window = SessionTranscriptAssembler()
        window.replaceTail(try page(items: [item(1, "é", more: "chunk", total: 6)]))
        let key = try #require(window.transcript?.turns.first?.items.first?.key)
        let request = try #require(window.more(key))
        let wrong = try chunk(offset: 1)
        #expect(window.append(wrong, for: request) == .invalid)
        let next = try chunk(offset: 2)
        #expect(window.append(next, for: request) == .applied)
        #expect(window.more(key) == nil)
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == ["é🦊"])
        window.replaceTail(try page(items: [item(1, "rewritten")]))
        #expect(window.append(next, for: request) == .stale)
        #expect(window.transcript?.turns.flatMap(\.items).compactMap(message) == ["rewritten"])
    }

    @Test(arguments: [
        ("codex", "command", ChatItem.ToolEffect.runs), ("claude", "Read", .reads),
        ("opencode", "webfetch", .reads), ("pi", "edit", .edits),
        ("agy", "replace_file_content", .edits), ("codex", "mcp__x__write", .other),
    ])
    func toolClassification(harness: String, name: String, effect: ChatItem.ToolEffect) throws {
        let key = ["source_gen": "gen", "record_locator": "1", "part_ordinal": 0] as [String: Any]
        let tool: [String: Any] = ["key": key, "native_id": NSNull(), "at": NSNull(), "content": [
            "kind": "tool", "name": name, "status": "completed", "input": NSNull(), "output": NSNull(),
        ]]
        var window = SessionTranscriptAssembler()
        window.replaceTail(try page(harness: harness, items: [tool]))
        let item = try #require(window.transcript?.turns.first?.items.first)
        guard case .tool(_, let actual, _, _, _, _) = item.content else { Issue.record("Not a tool"); return }
        #expect(actual == effect)
    }

    @Test func receiptMatchesPinnedFixtureAndRequiresNullableFields() throws {
        let raw = try loadFixtureData("task_steer_receipt.json")
        let receipt = try JSONDecoder().decode(MobileSteerReceipt.self, from: raw)
        #expect(receipt.identifier == "MTG-419")
        #expect(receipt.steerID == "11111111-1111-4111-8111-111111111111")
        #expect(receipt.delivery.runsOn?.label == "mini")
        var fields = try loadFixture("task_steer_receipt.json")
        fields.removeValue(forKey: "identifier")
        #expect(throws: DecodingError.self) {
            try JSONDecoder().decode(MobileSteerReceipt.self, from: JSONSerialization.data(withJSONObject: fields))
        }
    }

    private func waitForSubscription(_ peer: TranscriptPeer, count: Int = 1) async throws {
        try await peer.waitForMessages("subscribe", count: count)
    }

    private func rows(_ stream: SessionTranscriptStream) -> [String] {
        stream.model.reading.value?.turns.flatMap(\.items).compactMap(message) ?? []
    }
}

private let sessionID = "session_00000000000000000000000000000001"

private func message(_ item: ChatItem) -> String? {
    if case .message(let body) = item.content { return body.text }
    return nil
}

private func item(_ id: Int, _ text: String, generation: String = "gen", more: String? = nil, total: Int? = nil) -> [String: Any] {
    [
        "key": ["source_gen": generation, "record_locator": String(id), "part_ordinal": 0],
        "native_id": NSNull(), "at": NSNull(),
        "content": ["kind": "message", "phase": NSNull(), "body": [
            "text": text, "total_bytes": total ?? text.utf8.count, "more": more as Any? ?? NSNull(),
        ]],
    ]
}

private func page(generation: String = "gen", thread: String = "active", harness: String = "codex",
                  before: String? = nil, items: [[String: Any]], continuation: Bool = false) throws -> SessionTranscriptPage {
    let page: [String: Any] = [
        "session_id": sessionID, "harness": harness, "agent_session_id": thread,
        "source_state": ["kind": "read"],
        "retention": ["path": NSNull(), "policy": ["kind": "kept"], "expires_after": NSNull()],
        "window": ["source_gen": generation, "older": before as Any? ?? NSNull(), "trailing_partial": false,
                   "source_bytes": NSNull(), "last_written_at": NSNull()],
        "turns": [["key": continuation ? NSNull() : items[0]["key"] as Any,
                   "id": "turn", "state": "running", "started_at": NSNull(), "ended_at": NSNull(),
                   "model": NSNull(), "usage": NSNull(), "continuation": continuation, "items": items]],
    ]
    return try JSONDecoder().decode(SessionTranscriptPage.self, from: JSONSerialization.data(withJSONObject: page))
}

private func chunk(offset: Int) throws -> TranscriptItemChunk {
    try JSONDecoder().decode(TranscriptItemChunk.self,
                             from: Data("{\"offset\":\(offset),\"total_bytes\":6,\"text\":\"🦊\",\"more\":null}".utf8))
}

@MainActor
private struct Fixture {
    let client: RemoteMobileClient
    let cache: SessionTranscriptCache
    let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)

    init(peers: [TranscriptPeer]) throws {
        cache = SessionTranscriptCache(machineID: "paired", caches: root.appending(path: "caches"),
                                       support: root.appending(path: "support"))
        let peers = Mutex(peers[...])
        let endpoint = ServerEndpoint(
            client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
            control: {
                try peers.withLock { peers in
                    guard let peer = peers.popFirst() else { throw RegistryQueryError("Peer offline") }
                    return peer
                }
            },
            ticketed: {
                Issue.record("Chat opened a ticketed connection")
                throw RegistryQueryError("Unexpected ticket")
            })
        let address = try #require(URL(string: "https://machine.invalid"))
        client = RemoteMobileClient(savedMachine: SavedMachine(endpoint: address, machineID: "paired"), endpoint: endpoint,
            openTerminal: { _, _ in
                Issue.record("Chat tried to open a terminal")
                throw RegistryQueryError("Unexpected terminal")
            })
    }

    func stream() -> SessionTranscriptStream { SessionTranscriptStream(sessionID: sessionID, client: client, cache: cache) }
    func remove() { try? FileManager.default.removeItem(at: root) }
}

private actor TranscriptPeer: ServerCarrier {
    enum SteerReply { case saved, error(String), disconnect }

    private let responses: AsyncStream<Data>
    private nonisolated let replies: AsyncStream<Data>.Continuation
    private var subscription: String?
    private(set) var messages: [JSONValue] = []
    private var byCursor: [String: SessionTranscriptPage] = [:]
    private var steerReply = SteerReply.saved
    private var absent = false
    private var frames = 0

    init() { (responses, replies) = AsyncStream.makeStream() }
    nonisolated func close() { replies.finish() }
    func receive() async -> Data? { await responses.first { _ in true } }

    var steerWrites: [JSONValue] { messages.filter { $0["operation"]["kind"] == .string("session.steer") } }
    func answer(_ cursor: String, with page: SessionTranscriptPage) { byCursor[cursor] = page }
    func replyToSteer(_ reply: SteerReply) { steerReply = reply }
    func refuseSession() { absent = true }

    func send(_ bytes: Data) throws {
        let msg = try JSONDecoder().decode(JSONValue.self, from: bytes)
        messages.append(msg)
        if msg["type"] == .string("hello") {
            try emit([
                "type": "welcome", "client_id": "phone", "instance": "fixture", "build": "test",
                "revision": ServerProtocol.revision, "server_revision": ServerProtocol.revision,
                "min_revision": ServerProtocol.minRevision, "executable_sha256": String(repeating: "f", count: 64),
                "machine": ["id": "paired"],
                "limits": ["max_message": 1_048_576, "max_connections": 64, "max_open": 256, "max_retained_bytes": 67_108_864],
            ])
            return
        }
        guard case .string(let id) = msg["id"] else { throw RegistryQueryError("Missing request ID") }
        let op = msg["operation"]
        switch (msg["type"], op["kind"]) {
        case (.string("subscribe"), .string("session.transcript")):
            if absent { try refusal(id, "not_found", "Session was not found"); return }
            #expect(op["id"] == .string(sessionID))
            #expect(op["before"] == .null)
            subscription = id
            try response(id, NSNull())
        case (.string("request"), .string("session.transcript")):
            if case .string(let cursor) = op["before"], let page = byCursor[cursor] {
                try response(id, JSONSerialization.jsonObject(with: JSONEncoder().encode(page)))
            } else {
                try refusal(id, "invalid", "cursor_expired")
            }
        case (.string("request"), .string("session.transcript.chunk")):
            #expect(op["id"] == .string(sessionID))
            #expect(op["more"] == .string("chunk"))
            try response(id, JSONSerialization.jsonObject(with: JSONEncoder().encode(chunk(offset: 2))))
        case (.string("request"), .string("session.steer")):
            switch steerReply {
            case .saved: try response(id, loadFixture("task_steer_receipt.json"))
            case .error(let code): try refusal(id, code, "fixture \(code)")
            case .disconnect: close()
            }
        case (.string("request"), .string("steer.delivery")):
            try response(id, ["sessions": [], "summary": "Session read the steer"])
        case (.string("cancel"), _), (.string("checkpoint"), _):
            break
        default:
            Issue.record("Unexpected Chat operation (no attach or open is allowed): \(msg)")
            try refusal(id, "invalid", "Unexpected operation")
        }
    }

    func waitForMessages(_ type: String, count: Int = 1) async throws {
        let deadline = ContinuousClock.now + .seconds(2)
        while messages.filter({ $0["type"] == .string(type) }).count < count {
            try #require(ContinuousClock.now < deadline, "Expected \(count) \(type) message(s)")
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func nextCheckpoint() async throws -> Int {
        try await waitForMessages("checkpoint")
        return try JSONDecoder().decode(Int.self, from: JSONEncoder().encode(
            #require(messages.first(where: { $0["type"] == .string("checkpoint") })?["checkpoint"])))
    }

    func reading(_ page: SessionTranscriptPage?, unavailable: String? = nil, answers: Int? = nil) throws {
        frames += 1
        let result = try page.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) }
        try emit([
            "type": "reading", "id": try #require(subscription), "checkpoint": "frame-\(frames)",
            "frame": ["answers": answers as Any? ?? NSNull(), "read_at": NSNull(),
                      "body": result ?? NSNull(), "unavailable": unavailable as Any? ?? NSNull()],
        ])
    }

    private func response(_ id: String, _ body: Any) throws {
        try emit(["type": "response", "id": id, "trace_id": "fixture", "revisions": NSNull(), "result": body])
    }

    private func refusal(_ id: String, _ code: String, _ reason: String) throws {
        try emit(["type": "error", "id": id, "code": code, "message": reason, "data": NSNull(), "revisions": NSNull()])
    }

    private func emit(_ msg: [String: Any]) throws {
        replies.yield(try JSONSerialization.data(withJSONObject: msg))
    }
}
