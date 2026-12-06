#if os(macOS)
import Foundation
import Synchronization
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SessionTranscriptStoreTests {
    @Test func tailSettlesToolsInPlaceAndPreservesLastGoodReadingAcrossFailures() async throws {
        let (stream, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let cancellations = Mutex(0)
        let query = registry(subscribe: { read in
            #expect(read == .sessionTranscript(id: Self.session, before: nil))
            return LineSubscription(lines: stream, checkpoint: { _ in }, cancel: {
                cancellations.withLock { $0 += 1 }
            }, unreadable: { nil })
        })
        let store = makeStore(query)
        let host = UUID()
        let replacement = UUID()
        store.activate(host)
        defer {
            store.deactivate(host)
            store.deactivate(replacement)
            frames.finish()
        }

        frames.yield(try frame(page(items: [tool("pending")])))
        try await eventually { store.model.reading.current != nil }
        let pending = try #require(store.model.reading.value?.turns.first?.items.first)
        #expect(pending.content == .tool(name: "Read", effect: .reads, status: .pending,
                                        input: nil, output: nil, duration: nil))
        store.model.toggleExpanded(pending.key)
        store.model.draft = "Keep this unsent"

        // A new pane can mount before the old one disappears. The remaining
        // host keeps this same subscription, not just the last-good rows.
        store.activate(replacement)
        store.deactivate(host)
        #expect(cancellations.withLock { $0 } == 0)

        frames.yield(try frame(page(items: [tool("completed"), message(2, "Done")])))
        try await eventually { store.model.reading.value?.turns.first?.items.count == 2 }
        let settled = try #require(store.model.reading.current)
        #expect(settled.turns.first?.items.first?.key == pending.key)
        #expect(settled.turns.first?.items.first?.content == .tool(name: "Read", effect: .reads, status: .completed,
                                                                 input: nil, output: ChatText("contents"), duration: nil))
        #expect(store.model.expandedKeys == [pending.key])
        let readAt = try #require(store.model.receivedAt)

        frames.yield(try frame(page(source: ["kind": "unreadable", "reason": "Bad provider record", "facts": []])))
        try await eventually { store.model.reading.failure == "Bad provider record" }
        #expect(store.model.reading.value == settled)
        #expect(store.model.receivedAt == readAt)
        #expect(store.model.canSubmit)

        frames.yield(Data(#"{"answers":null,"unavailable":"Machine unreachable","body":null,"read_at":null}"#.utf8))
        try await eventually { store.model.reading.failure == "Machine unreachable" }
        #expect(store.model.reading.value == settled)
        #expect(store.model.receivedAt == readAt)
        #expect(!store.model.canSubmit)
        #expect(store.model.draft == "Keep this unsent")

        frames.yield(try frame(page(items: [message(2, "Reconnected")])))
        try await eventually { store.model.reading.current != nil }
        #expect(store.model.canSubmit)

        frames.finish()
        try await eventually { cancellations.withLock { $0 } == 1 }
        #expect(store.model.reading.failure == "Transcript stream closed")
        #expect(!store.model.canSubmit)
    }

    @Test func loadsEarlierContinuationsAndUTF8ChunksThroughTheRegistryQuery() async throws {
        let tail = try page(older: "before-location-2", items: [message(2, "🦊", totalBytes: 9, more: "first")], turnStart: false)
        let earlier = try page(older: "previous-thread", items: [message(1, "An earlier message")])
        let prior = try page(gen: "gen_old", thread: "older-thread", items: [message(8, "On an earlier thread", gen: "gen_old")])
        let reads = Mutex<[ServedRead]>([])
        let query = registry(serve: { read in
            reads.withLock { $0.append(read) }
            switch read {
            case .sessionTranscript(id: Self.session, before: nil): return ReadOutput(RawJSON(tail))
            case .sessionTranscript(id: Self.session, before: "before-location-2"): return ReadOutput(RawJSON(earlier))
            case .sessionTranscript(id: Self.session, before: "previous-thread"): return ReadOutput(RawJSON(prior))
            case .sessionTranscriptChunk(id: Self.session, more: "first"):
                return ReadOutput(#"{"offset":4,"text":"🦊","total_bytes":9,"more":"second"}"#)
            case .sessionTranscriptChunk(id: Self.session, more: "second"):
                return ReadOutput(#"{"offset":8,"text":"!","total_bytes":9,"more":null}"#)
            default: throw RegistryQueryError("Unexpected transcript read")
            }
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }
        try await eventually { store.model.reading.current != nil }
        let tailItem = try #require(store.model.reading.current?.turns.first?.items.first)

        await store.loadEarlier()
        #expect(store.model.reading.current?.turns.count == 1)
        #expect(store.model.reading.current?.turns.first?.items.map(\.key) == [key(1), key(2)])
        #expect(store.model.reading.current?.turns.first?.key == key(0))
        await store.loadEarlier()
        #expect(store.model.reading.current?.turns.map(\.conversation.agentSessionID) == ["older-thread", "thread"])
        #expect(store.model.reading.current?.hasOlder == false)

        await store.loadMore(tailItem.key)
        #expect(store.model.reading.current?.turns.last?.items.last?.content ==
                .message(body: ChatText("🦊🦊", totalBytes: 9, hasMore: true)))
        await store.loadMore(tailItem.key)
        #expect(store.model.reading.current?.turns.last?.items.last?.content == .message(body: ChatText("🦊🦊!")))
        await store.loadMore(tailItem.key)
        #expect(reads.withLock { $0 }.count == 5)
    }

    @Test func bridgesAnOverlappingTailButDoesNotRenderSupersededProviderRows() throws {
        var window = SessionTranscriptWindow()
        window.replaceTail(try decode(page(older: "before-2", items: [tool("pending", at: 2), message(3, "Previous tail")],
                                           turnStart: false)))
        window.prepend(try decode(page(items: [message(1, "Earlier page")])), before: "before-2")
        let loaded = try #require(window.transcript)
        #expect(loaded.turns.first?.items.map(\.key) == [key(1), key(2), key(3)])

        window.replaceTail(try decode(page(older: "before-3", items: [message(3, "Previous tail"), message(4, "Live")],
                                           turnStart: false)))
        #expect(window.transcript?.turns.first?.items.map(\.key) == [key(1), key(2), key(3), key(4)])
        #expect(window.transcript?.hasOlder == false)

        window.replaceTail(try decode(page(older: "gap", items: [message(20, "Tail moved out of range")], turnStart: false)))
        #expect(window.transcript?.turns.first?.items.map(\.key) == [key(20)])
        #expect(window.older == "gap")
        window.prepend(try decode(page(items: [message(19, "Recovered history")])), before: "gap")

        window.replaceTail(try decode(page(gen: "gen_new", older: "new-chain",
                                           items: [message(20, "Different branch", gen: "gen_new")])))
        #expect(window.transcript?.turns.flatMap(\.items).map(\.key) == [key(20, gen: "gen_new")])
        #expect(window.older == "new-chain")
    }

    @Test(arguments: [false, true])
    func expiredCursorRebasesOnceRatherThanRetryingIt(chunk: Bool) async throws {
        let initial = try page(older: chunk ? nil : "invalid",
                               items: [message(2, "Old branch", totalBytes: chunk ? 100 : nil, more: chunk ? "invalid" : nil)])
        let replacement = try page(gen: "new", older: "new-cursor", items: [message(2, "New branch", gen: "new")])
        let reads = Mutex<[ServedRead]>([])
        let query = registry(serve: { read in
            let count = reads.withLock { reads in
                reads.append(read)
                return reads.count
            }
            switch read {
            case .sessionTranscript(id: Self.session, before: nil):
                return ReadOutput(RawJSON(count == 1 ? initial : replacement))
            case .sessionTranscript(id: Self.session, before: "invalid"),
                 .sessionTranscriptChunk(id: Self.session, more: "invalid"):
                throw ServerError(code: "invalid", message: "cursor_expired", data: .null)
            default: throw RegistryQueryError("Unexpected transcript read")
            }
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }
        try await eventually { store.model.reading.current != nil }
        if chunk { await store.loadMore(key(2)) } else { await store.loadEarlier() }
        #expect(store.model.reading.current?.turns.flatMap(\.items).map(\.key) == [key(2, gen: "new")])
        #expect(reads.withLock { $0 } == [
            .sessionTranscript(id: Self.session, before: nil),
            chunk ? .sessionTranscriptChunk(id: Self.session, more: "invalid") : .sessionTranscript(id: Self.session, before: "invalid"),
            .sessionTranscript(id: Self.session, before: nil)
        ])
    }

    @Test(arguments: ["outcome_unknown", "unknown_code", "link_lost", "undecodable"])
    func ambiguousSteerReusesTheOriginalRequestOnlyOnExplicitResend(failure: String) async throws {
        let (stream, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let answer = try loadFixtureData("task_steer_receipt.json")
        let receipt = try JSONDecoder().decode(SteerReceipt.self, from: answer)
        let operations = Mutex<[String]>([])
        let query = registry(subscribe: { _ in
            LineSubscription(lines: stream, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }, change: { write, id in
            #expect(write == .sessionSteer(directory: "/checkout", session: Self.session, wave: nil,
                                           message: "Check the second case"))
            let count = operations.withLock { operations in
                operations.append(id)
                return operations.count
            }
            if count == 1 {
                switch failure {
                case "outcome_unknown", "unknown_code": throw ServerError(code: failure, message: "Unknown outcome", data: .null)
                case "link_lost": throw RegistryQueryError("Connection dropped")
                default: return ServerAnswer(result: RawJSON(Data("null".utf8)), revisions: nil)
                }
            }
            return ServerAnswer(result: RawJSON(answer), revisions: nil)
        }, operate: { operation in
            guard case .steerDelivery(let steer) = operation else { throw RegistryQueryError("Unexpected operation") }
            #expect(steer == receipt.steerID)
            return RawJSON(try loadFixtureData("steer_readers.json"))
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer {
            store.deactivate(host)
            frames.finish()
        }
        frames.yield(try frame(page(items: [message(1, "Before the steer")])))
        try await eventually { store.model.reading.current != nil }

        store.model.draft = "Check the second case"
        let steer: SessionChatModel.Steer = store.steer
        await store.model.submit(using: steer)
        let submission = try #require(store.model.submissions.first)
        guard case .unconfirmed = submission.state else {
            Issue.record("An ambiguous write was not marked unconfirmed")
            return
        }
        #expect(store.model.draft.isEmpty)
        frames.yield(try frame(page(items: [message(2, "After the lost reply")])))
        try await eventually { store.model.reading.current?.turns.first?.items.first?.key == key(2) }
        #expect(operations.withLock { $0 } == [submission.id])

        await store.model.resend(submission.id, using: steer)
        #expect(operations.withLock { $0 } == [submission.id, submission.id])
        #expect(store.model.submissions.first?.state == .saved(receipt.chatReceipt))

        frames.yield(try frame(page(items: [message(3, "Read")])))
        let delivered = ChatSteerReceipt(steerID: receipt.steerID, sentence: "Session read the steer")
        try await eventually { store.model.submissions.first?.state == .saved(delivered) }
    }

    @Test func knownRejectionRestoresDraftAndDoesNotOfferResend() async throws {
        let data = try page(source: ["kind": "no_conversation"])
        let query = registry(serve: { _ in ReadOutput(RawJSON(data)) }, change: { _, _ in
            throw ServerError(code: "busy", message: "The Machine is busy", data: .null)
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }
        try await eventually { store.model.reading.current?.source == .noConversation }

        store.model.draft = "Please try this"
        await store.model.submit { try await store.steer(body: $0, requestID: $1) }
        let submission = try #require(store.model.submissions.first)
        #expect(submission.state == .failed(reason: "The Machine is busy"))
        #expect(store.model.draft == "Please try this")
        #expect(!store.model.canResend(submission))
    }

    private nonisolated static let session = "session_00000000000000000000000000000001"

    private func makeStore(_ query: RegistryQuery) -> SessionTranscriptStore {
        SessionTranscriptStore(sessionID: Self.session, directory: "/checkout", query: query)
    }

    private func registry(serve: (@Sendable (ServedRead) async throws -> ReadOutput)? = nil,
                          subscribe: (@Sendable (ServedRead) -> LineSubscription)? = nil,
                          change: (@Sendable (ServedWrite, String) async throws -> ServerAnswer)? = nil,
                          operate: (@Sendable (ServerOperation) async throws -> RawJSON)? = nil) -> RegistryQuery {
        RegistryQuery(serve: serve, change: change, operate: operate, subscribeRead: subscribe) { _, _ in
            throw RegistryQueryError("Unexpected CLI invocation")
        }
    }

    private func frame(_ body: Data) -> Data {
        Data("{\"answers\":null,\"unavailable\":null,\"body\":\(String(decoding: body, as: UTF8.self)),\"read_at\":null}".utf8)
    }

    private func decode(_ data: Data) throws -> SessionTranscriptPage {
        try JSONDecoder().decode(SessionTranscriptPage.self, from: data)
    }

    private func page(gen: String = "gen", thread: String = "thread", older: String? = nil,
                      source: [String: Any] = ["kind": "read"], items: [[String: Any]] = [],
                      turnStart: Bool = true) throws -> Data {
        try JSONSerialization.data(withJSONObject: [
            "session_id": Self.session, "harness": "claude", "agent_session_id": thread,
            "source_state": source,
            "retention": ["path": NSNull(), "policy": ["kind": "kept"], "expires_after": NSNull()],
            "window": ["source_gen": gen, "older": older as Any? ?? NSNull(), "trailing_partial": false,
                       "source_bytes": NSNull(), "last_written_at": NSNull()],
            "turns": items.isEmpty ? [] : [[
                "key": turnStart ? wireKey(0, gen: gen) as Any : NSNull(), "id": "turn",
                "state": "running", "started_at": NSNull(), "ended_at": NSNull(), "model": NSNull(),
                "usage": NSNull(), "continuation": !turnStart, "items": items,
            ]],
        ])
    }

    private func wireKey(_ index: Int, gen: String) -> [String: Any] {
        ["source_gen": gen, "record_locator": String(index), "part_ordinal": 0]
    }

    private func key(_ index: Int, gen: String = "gen") -> ChatItemKey {
        ChatItemKey(sourceGen: gen, recordLocator: String(index), partOrdinal: 0)
    }

    private func message(_ index: Int, _ text: String, gen: String = "gen", totalBytes: Int? = nil,
                         more: String? = nil) -> [String: Any] {
        ["key": wireKey(index, gen: gen), "native_id": NSNull(), "at": NSNull(),
         "content": ["kind": "message", "phase": NSNull(), "body": [
            "text": text, "total_bytes": totalBytes ?? text.utf8.count, "more": more as Any? ?? NSNull(),
         ]]]
    }

    private func tool(_ status: String, at index: Int = 1) -> [String: Any] {
        ["key": wireKey(index, gen: "gen"), "native_id": NSNull(), "at": NSNull(),
         "content": ["kind": "tool", "status": status, "name": "Read", "input": NSNull(),
                     "output": status == "completed" ? ["text": "contents", "total_bytes": 8, "more": NSNull()] as Any : NSNull()]]
    }
}
#endif
