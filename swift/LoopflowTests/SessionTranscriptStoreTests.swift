#if os(macOS)
import Foundation
import Synchronization
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SessionTranscriptStoreTests {
    @Test(arguments: [false, true])
    func sessionLiveTailJoinsTheCanonicalPageInEitherOrder(previewFirst: Bool) async throws {
        let (transcript, pages) = AsyncThrowingStream<Data, any Error>.makeStream()
        let (preview, frames) = AsyncStream<Data>.makeStream()
        let pulls = Mutex(0)
        let cancellations = Mutex(0)
        let query = registry(subscribe: { _ in
            LineSubscription(lines: transcript, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }, liveTail: { read in
            #expect(read == .sessionLiveTail(session: Self.session, task: Self.task))
            let lines = AsyncThrowingStream<Data, any Error>(unfolding: {
                pulls.withLock { $0 += 1 }
                return await preview.first { _ in true }
            })
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {
                cancellations.withLock { $0 += 1 }
            }, unreadable: { nil })
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host); pages.finish(); frames.finish() }

        let before = try page(items: [message(1, "Ready")])
        let after = try page(items: [message(1, "Ready"), message(2, "Committed block")])
        func previewFrame(_ lines: [String], after page: Data) throws -> Data {
            let anchor = try #require(JSONDecoder().decode(SessionTranscriptPage.self, from: page).liveTailAnchor)
            return frame(try JSONSerialization.data(withJSONObject: [
                "session_id": Self.session, "lines": lines, "transcript_anchor": anchor,
            ]))
        }

        pages.yield(frame(before))
        frames.yield(try previewFrame(["Committed block"], after: before))
        try await eventually { store.model.liveTail == ["Committed block"] }
        if previewFirst {
            frames.yield(try previewFrame([], after: after))
            frames.yield(try previewFrame(["Next block"], after: after))
            try await eventually { pulls.withLock { $0 } == 4 }
            #expect(store.model.liveTail == ["Committed block"])
            pages.yield(frame(after))
        } else {
            pages.yield(frame(after))
            try await eventually { store.model.latestKey == key(2) }
            #expect(store.model.liveTail == nil)
            frames.yield(try previewFrame(["Committed block"], after: before))
            try await eventually { pulls.withLock { $0 } == 3 }
            #expect(store.model.liveTail == nil)
            frames.yield(try previewFrame(["Next block"], after: after))
        }
        try await eventually { store.model.latestKey == key(2) && store.model.liveTail == ["Next block"] }
        frames.yield(try previewFrame([], after: after))
        try await eventually { store.model.liveTail == nil }
        #expect(store.model.latestKey == key(2))
        frames.yield(try previewFrame(["Fresh screen output"], after: after))
        try await eventually { store.model.liveTail == ["Fresh screen output"] }
        store.activate(host, as: .covered)
        #expect(store.model.liveTail == nil)
        try await eventually { cancellations.withLock { $0 } == 1 }
        #expect(store.model.reading.current != nil)
    }

    @Test func terminalFollowsModelChangesWithoutOpeningTheLiveTail() async throws {
        let (transcript, pages) = AsyncThrowingStream<Data, any Error>.makeStream()
        let store = makeStore(registry(subscribe: { _ in
            LineSubscription(lines: transcript, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }, liveTail: { _ in
            Issue.record("TUI requested a second terminal stream for live Chat output")
            return LineSubscription(lines: .init { $0.finish() }, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }))
        let host = UUID()
        store.model.draft = "Keep this draft"
        store.activate(host, as: .terminal)
        defer { store.deactivate(host); pages.finish() }
        let before = TranscriptSession(interactive: true, title: "Fixture", skill: nil, endedAt: nil,
                                       harness: "pi", model: "anthropic/opus", modelSwitch: .liveModelSwitch)
        let after = TranscriptSession(interactive: true, title: "Fixture", skill: nil, endedAt: nil,
                                      harness: "pi", model: "anthropic/sonnet", modelSwitch: .liveModelSwitch)
        pages.yield(try frame(page(items: [message(1, "Ready")], session: before)))
        try await eventually { store.model.session == before }
        pages.yield(try frame(page(items: [message(1, "Ready")], session: after)))
        try await eventually { store.model.session == after }
        #expect(store.model.draft == "Keep this draft")
    }

    @Test func chatModeAndReadingPlaceSurviveReloadAndLastHostDeactivation() async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: Self.task),
                                          title: "Task", location: nil, localMachineId: "local")
        let pane = PaneState(content: .session(id: Self.session, location: nil))
        let identity = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let first = SessionTranscriptRegistry(directory: directory)
        #expect(first.mode(for: identity) == .tui)
        first.setMode(.chat, for: identity)
        let (lines, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        defer { frames.finish() }
        let sessions = workspace.sessionStore(repoPath: "/checkout", query: registry(subscribe: { _ in
            LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }))
        let store = await first.open(identity, in: sessions)
        let host = UUID()
        store.activate(host)
        frames.yield(try frame(page(items: [message(1, "Stop here"), message(2, "Later")])))
        try await eventually { store.model.latestKey == key(2) }
        store.model.lastVisibleKey = key(1)
        store.model.setFollowingLatest(false)
        store.deactivate(host)

        let reopened = SessionTranscriptRegistry(directory: directory)
        #expect(reopened.mode(for: identity) == .chat)
        async let firstWindow = reopened.open(identity, in: sessions)
        let secondWindow = await reopened.open(identity, in: sessions)
        let storeFromFirstWindow = await firstWindow
        #expect(storeFromFirstWindow === secondWindow)
        let model = secondWindow.model
        #expect(model.reading.current == nil)
        #expect(model.receivedAt == store.model.receivedAt)
        #expect(model.continuityScrollTarget == .item(key(1)))
        model.followContinuity(to: .item(key(1)))
        #expect(!model.isFollowingLatest)
        #expect(model.lastSeenKey == key(1))
        #expect(model.latestLabel == "Latest (1 new)")
    }

    @Test func remoteWakeRetryKeepsTheHeldMessageAndFirstLiveTailSendsItOnce() async throws {
        let (first, initialFrames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let (second, retryFrames) = AsyncThrowingStream<Data, any Error>.makeStream()
        defer { initialFrames.finish(); retryFrames.finish() }
        let reads = Mutex([first, second])
        let writes = Mutex<[String]>([])
        let receipt = try loadFixtureData("task_steer_receipt.json")
        let store = makeStore(registry(subscribe: { read in
            let frames = if case .sessionTranscript = read { reads.withLock { $0.removeFirst() } }
            else { AsyncThrowingStream<Data, any Error> { $0.finish() } }
            return LineSubscription(lines: frames, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }, change: { write, id in
            #expect(write == .sessionSteer(directory: "/checkout", session: Self.session, wave: nil, task: Self.task,
                                           message: "After the Machine wakes", delivery: .afterTurn))
            writes.withLock { $0.append(id) }
            return ServerAnswer(result: RawJSON(receipt), revisions: nil)
        }))
        let host = UUID()
        store.activate(host, remote: true)
        defer { store.deactivate(host) }
        try await eventually { reads.withLock { $0.count } == 1 }
        let began = try #require(store.model.awaitingFirstLive)
        store.model.draft = "After the Machine wakes"
        await store.model.submit(delivery: .afterTurn) { body, id, delivery in
            try await store.steer(body: body, requestID: id, delivery: delivery)
        }
        let id = try #require(store.model.submissions.first?.id)
        store.retry()
        #expect(try #require(store.model.awaitingFirstLive) > began)
        #expect(store.model.submissions.first?.state == .held)
        #expect(writes.withLock { $0.isEmpty })
        retryFrames.yield(try frame(page(items: [message(1, "Working")])))
        try await eventually { writes.withLock { $0 } == [id] }
        retryFrames.yield(try frame(page(items: [message(2, "Still working")])))
        try await eventually { store.model.latestKey == key(2) }
        #expect(store.model.awaitingFirstLive == nil)
        #expect(writes.withLock { $0 } == [id])
    }

    @Test func resolvingTheLocalMachineClearsWakingWithoutLosingAHeldDraft() async throws {
        let (transcript, pages) = AsyncThrowingStream<Data, any Error>.makeStream()
        let store = makeStore(registry(subscribe: { _ in
            LineSubscription(lines: transcript, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }))
        let host = UUID()
        store.activate(host, remote: true)
        defer { store.deactivate(host); pages.finish() }
        #expect(store.model.awaitingFirstLive != nil)
        store.model.draft = "Keep this draft"
        await store.model.submit { _, _, _ in
            Issue.record("Learning the local Machine is not a fresh transcript answer")
            throw RegistryQueryError("Unexpected steer")
        }
        #expect(store.model.submissions.first?.state == .held)

        store.activate(host, remote: false)
        #expect(store.model.awaitingFirstLive == nil)
        #expect(store.model.submissions.isEmpty)
        #expect(store.model.draft == "Keep this draft")
        store.retry()
        #expect(store.model.awaitingFirstLive == nil)
    }

    @Test func unboundPeerSteerUsesTheResolvedLocalRepository() async throws {
        let receipt = try loadFixtureData("task_steer_receipt.json")
        let query = registry(change: { write, id in
            #expect(write == .sessionSteer(directory: "/local/repository", session: Self.session, wave: nil, task: nil,
                                           message: "Check this", delivery: .immediate, machine: "home_peer"))
            #expect(id == "peer-steer")
            return ServerAnswer(result: RawJSON(receipt), revisions: nil)
        })
        let key = SessionTranscriptKey(machineId: "home_peer", sessionId: Self.session, task: nil)
        let store = SessionTranscriptStore(key: key, directory: "/", query: query)
        _ = try await store.steer(body: "Check this", requestID: "peer-steer", delivery: .immediate,
                                  directoryOverride: "/local/repository")
    }

    @Test func missingPlaceAndCorruptFileHaveDifferentRecovery() throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workspace = SessionsWorkspace(key: .init(repository: "repo", kind: .task, id: "../task"),
                                          title: "Task", location: nil, localMachineId: "local")
        let pane = PaneState(content: .session(id: "../session", location: nil))
        let identity = try #require(SessionTranscriptKey(pane: pane, workspace: workspace))
        let state = SessionChatStateStore(directory: directory, key: identity)
        state.setPlace(key(1))
        state.flush()
        let saved = SessionChatStateStore(directory: directory, key: identity)
        #expect(saved.place == key(1))

        let model = SessionChatModel()
        model.restoreReadingPlace(saved.place, savedAt: saved.savedAt) { _ in }
        let page = try JSONDecoder().decode(SessionTranscriptPage.self, from: page(items: [message(3, "Latest")]))
        var window = SessionTranscriptWindow()
        window.replaceTail(page)
        model.apply(.available(try #require(window.transcript)))
        #expect(model.continuityScrollTarget == nil)
        #expect(model.latestLabel == "Latest")
        #expect(model.unreadCount == nil)

        let route = try #require(FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil).first)
        let file = try #require(FileManager.default.contentsOfDirectory(at: route, includingPropertiesForKeys: nil).first)
        try Data("not JSON".utf8).write(to: file)
        let recovered = SessionChatStateStore(directory: directory, key: identity)
        #expect(recovered.mode == .tui)
        #expect(recovered.place == nil)
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func onlyUnavailableChatCatchesUpAfterReconnectOrSleep() async throws {
        let (live, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let (waking, afterWake) = AsyncThrowingStream<Data, any Error>.makeStream()
        let subscriptions = Mutex(0)
        let reconnect = Mutex<(@Sendable () async -> Void)?>(nil)
        let checkpoint = Mutex<Int?>(nil)
        let store = makeStore(registry(subscribe: { _ in
            let index = subscriptions.withLock { $0 += 1; return $0 }
            return LineSubscription(lines: index == 1 ? live : waking,
                                    checkpoint: { number in checkpoint.withLock { $0 = number } },
                                    cancel: {}, unreadable: { nil }, onReconnect: { notify in
                reconnect.withLock { $0 = notify }
            })
        }))
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host); frames.finish(); afterWake.finish() }
        frames.yield(try frame(page(items: [message(1, "Read this")])))
        try await eventually { store.model.latestKey == key(1) }
        store.model.setFollowingLatest(false)
        frames.yield(try frame(page(items: [message(1, "Read this"), message(2, "Live")])))
        try await eventually { store.model.latestKey == key(2) }
        #expect(store.model.lastSeenKey == key(1))
        #expect(store.model.catchUpDigest == nil)

        let recovered = try frame(page(items: [message(2, "Live"), message(3, "Reconnected")]), answers: 1)
        let notify = try #require(reconnect.withLock { $0 })
        await notify()
        #expect(checkpoint.withLock { $0 } == 1)
        #expect(store.model.reading.current == nil)
        frames.yield(try frame(page(items: [message(99, "Queued before reconnect")])))
        frames.yield(recovered)
        try await eventually { store.model.reading.current != nil }
        #expect(store.model.catchUpDigest?.anchor == key(2))
        #expect(store.model.catchUpDigest?.label.hasSuffix("1 transcript item arrived.") == true)

        store.sleep()
        #expect(store.model.reading.current == nil)
        store.wake()
        afterWake.yield(try frame(page(older: "bounded", items: [message(4, "After sleep")])))
        try await eventually { store.model.latestKey == key(4) }
        #expect(store.model.catchUpDigest?.anchor == key(3))
        #expect(store.model.catchUpDigest?.activity == .outsideWindow)
    }

    @Test(arguments: [false, true])
    func coveredHostsPublishOnlyTheNewestTailWithoutReconnecting(linkLost: Bool) async throws {
        let (wire, frames) = AsyncStream<Data>.makeStream()
        let pulls = Mutex(0)
        let subscriptions = Mutex(0)
        let store = makeStore(registry(subscribe: { _ in
            subscriptions.withLock { $0 += 1 }
            let lines = AsyncThrowingStream<Data, any Error>(unfolding: {
                pulls.withLock { $0 += 1 }
                return await wire.first { _ in true }
            })
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
        }))
        let primary = UUID(), second = UUID()
        store.activate(primary)
        store.activate(second, as: .covered)
        defer { store.deactivate(primary); store.deactivate(second); frames.finish() }

        frames.yield(try frame(page(items: [message(1, "Visible despite the covered second host")])))
        try await eventually { store.model.latestKey == key(1) }
        store.model.setFollowingLatest(false)
        store.activate(primary, as: .covered)
        frames.yield(try frame(page(items: [message(1, "Read"), message(2, "Intermediate")])))
        frames.yield(try frame(page(items: [message(1, "Read"), message(3, "Newest")])))
        if linkLost {
            frames.yield(Data(#"{"answers":null,"unavailable":"Machine unreachable","body":null,"read_at":null}"#.utf8))
        }
        // The stream asks for another line only after applying or parking each
        // preceding frame. No timing assumption about transcript decoding.
        try await eventually { pulls.withLock { $0 } == (linkLost ? 5 : 4) }
        #expect(store.model.latestKey == key(1))
        #expect(store.model.lastSeenKey == key(1))

        store.activate(second)
        #expect(store.model.latestKey == key(3))
        #expect(store.model.lastSeenKey == key(1))
        #expect(store.model.reading.failure == (linkLost ? "Machine unreachable" : nil))
        #expect(subscriptions.withLock { $0 } == 1)

        frames.yield(try frame(page(items: [message(1, "Read"), message(4, "Live again")])))
        try await eventually { store.model.latestKey == key(4) }
        #expect(store.model.reading.current != nil)
        #expect(subscriptions.withLock { $0 } == 1)
    }

    @Test func tailSettlesToolsInPlaceAndPreservesLastGoodReadingAcrossFailures() async throws {
        let (stream, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let cancellations = Mutex(0)
        let query = registry(subscribe: { read in
            #expect(read == .sessionTranscript(id: Self.session, task: Self.task, before: nil))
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
            case .sessionTranscript(id: Self.session, task: Self.task, before: nil, machine: nil): return ReadOutput(RawJSON(tail))
            case .sessionTranscript(id: Self.session, task: Self.task, before: "before-location-2", machine: nil): return ReadOutput(RawJSON(earlier))
            case .sessionTranscript(id: Self.session, task: Self.task, before: "previous-thread", machine: nil): return ReadOutput(RawJSON(prior))
            case .sessionTranscriptChunk(id: Self.session, task: Self.task, more: "first", machine: nil):
                return ReadOutput(#"{"offset":4,"text":"🦊","total_bytes":9,"more":"second"}"#)
            case .sessionTranscriptChunk(id: Self.session, task: Self.task, more: "second", machine: nil):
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
            case .sessionTranscript(id: Self.session, task: Self.task, before: nil, machine: nil):
                return ReadOutput(RawJSON(count == 1 ? initial : replacement))
            case .sessionTranscript(id: Self.session, task: Self.task, before: "invalid", machine: nil),
                 .sessionTranscriptChunk(id: Self.session, task: Self.task, more: "invalid", machine: nil):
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
            .sessionTranscript(id: Self.session, task: Self.task, before: nil, machine: nil),
            chunk ? .sessionTranscriptChunk(id: Self.session, task: Self.task, more: "invalid") : .sessionTranscript(id: Self.session, task: Self.task, before: "invalid", machine: nil),
            .sessionTranscript(id: Self.session, task: Self.task, before: nil)
        ])
    }

    @Test(arguments: ["outcome_unknown", "unknown_code", "link_lost", "undecodable"])
    func ambiguousSteerReusesTheOriginalRequestOnlyOnExplicitResend(failure: String) async throws {
        let (stream, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let (delivery, deliveryFrames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let answer = try loadFixtureData("task_steer_receipt.json")
        let receipt = try JSONDecoder().decode(SteerReceipt.self, from: answer)
        let reading = try loadSteerReading()
        let delivered = try reading.decode(Steer.self)
        let operations = Mutex<[String]>([])
        let deliveryClosed = Mutex(false)
        let query = registry(subscribe: { read in
            if read == .sessionTranscript(id: Self.session, task: Self.task, before: nil) {
                return LineSubscription(lines: stream, checkpoint: { _ in }, cancel: {}, unreadable: { nil })
            }
            #expect(read == .steerGet(steer: receipt.steerID, task: Self.task))
            return LineSubscription(lines: delivery, checkpoint: { _ in }, cancel: {
                deliveryClosed.withLock { $0 = true }
            }, unreadable: { nil })
        }, change: { write, id in
            #expect(write == .sessionSteer(directory: "/checkout", session: Self.session, wave: nil, task: Self.task,
                                           message: "Check the second case", delivery: .afterTurn))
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
        let steer: SessionChatModel.Steer = { body, id, delivery in
            try await store.steer(body: body, requestID: id, delivery: delivery)
        }
        await store.model.submit(delivery: .afterTurn, using: steer)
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
        #expect(store.model.submissions.first?.state == .saved(receipt.chatReceipt(task: Self.task)))

        deliveryFrames.yield(frame(reading.bytes))
        let deliveredReceipt = ChatSteerReceipt(steerID: receipt.steerID, sentence: delivered.sentence, task: Self.task)
        try await eventually { store.model.submissions.first?.state == .saved(deliveredReceipt) }

        var stale = try reading.decode([String: JSONValue].self)
        stale["sentence"] = .string(receipt.delivery.sentence)
        let staleBytes = try JSONEncoder().encode(stale)
        deliveryFrames.yield(Data("""
            {"answers":null,"unavailable":"Machine unreachable","body":\(String(decoding: staleBytes, as: UTF8.self)),"read_at":null}
            """.utf8))
        deliveryFrames.yield(frame(Data("null".utf8)))
        deliveryFrames.yield(frame(Data("{}".utf8)))
        deliveryFrames.finish(throwing: RegistryQueryError("Connection dropped"))
        try await eventually { deliveryClosed.withLock { $0 } }
        #expect(store.model.submissions.first?.state == .saved(deliveredReceipt))
    }

    @Test func onlyTheEightNewestSavedSteersAreWatchedUntilDismissedOrHidden() async throws {
        let watched = Mutex<Set<String>>([])
        let query = registry(subscribe: { read in
            let (lines, output) = AsyncThrowingStream<Data, any Error>.makeStream()
            guard case .steerGet(let id, let task, _) = read else {
                return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: { output.finish() }, unreadable: { nil })
            }
            #expect(task == Self.task)
            _ = watched.withLock { $0.insert(id) }
            return LineSubscription(lines: lines, checkpoint: { _ in }, cancel: {
                _ = watched.withLock { $0.remove(id) }
                output.finish()
            }, unreadable: { nil })
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }

        for index in 1...9 {
            let id = "steer-\(index)"
            store.model.restoreUnconfirmed(id: id, body: "Try \(index)", reason: "Missing receipt")
            store.model.apply(ChatSteerReceipt(steerID: id, sentence: "Saved \(id)", task: Self.task), forRequest: id)
        }
        let newest = Set((2...9).map { "steer-\($0)" })
        try await eventually { watched.withLock { $0 } == newest }

        store.model.dismiss("steer-9")
        let remaining = Set((1...8).map { "steer-\($0)" })
        try await eventually { watched.withLock { $0 } == remaining }
        store.deactivate(host)
        try await eventually { watched.withLock { $0.isEmpty } }

        store.activate(host)
        try await eventually { watched.withLock { $0 } == remaining }
        store.model.resetComposer()
        try await eventually { watched.withLock { $0.isEmpty } }
    }

    @Test(arguments: [nil, "peer"] as [String?])
    func headlessSteerKeepsDeliveryAfterTheTranscriptEndsUnreadable(machine: String?) async throws {
        let (stream, frames) = AsyncThrowingStream<Data, any Error>.makeStream()
        let (delivery, receipts) = AsyncThrowingStream<Data, any Error>.makeStream()
        let answer = try loadFixtureData("task_steer_receipt.json")
        let saved = try JSONDecoder().decode(SteerReceipt.self, from: answer)
        let reading = try loadSteerReading()
        let delivered = try reading.decode(Steer.self)
        let query = registry(subscribe: { read in
            if read == .sessionTranscript(id: Self.session, task: Self.task, before: nil, machine: machine) {
                return LineSubscription(lines: stream, checkpoint: { _ in }, cancel: { frames.finish() }, unreadable: { nil })
            }
            #expect(read == .steerGet(steer: saved.steerID, task: Self.task, machine: machine))
            return LineSubscription(lines: delivery, checkpoint: { _ in }, cancel: { receipts.finish() }, unreadable: { nil })
        }, change: { write, _ in
            #expect(write == .sessionSteer(directory: "/checkout", session: Self.session, wave: nil, task: Self.task,
                                           message: "Check the fixture", delivery: .immediate, machine: machine))
            return ServerAnswer(result: RawJSON(answer), revisions: nil)
        })
        let store = makeStore(query, machine: machine)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }
        frames.yield(try frame(page(items: [message(1, "Implementing")],
                                    session: .init(interactive: false, title: "Worker", skill: "implement", endedAt: nil,
                                                   harness: nil, model: nil, modelSwitch: nil))))
        try await eventually { store.model.session?.skill == "implement" }
        store.model.draft = "Check the fixture"
        #expect(store.model.canSubmit)
        await store.model.submit { body, id, delivery in
            try await store.steer(body: body, requestID: id, delivery: delivery)
        }
        #expect(store.model.submissions.first?.state == .saved(saved.chatReceipt(task: Self.task)))

        frames.yield(try frame(page(source: ["kind": "unreadable", "reason": "Provider unavailable", "facts": []],
                                    session: .init(interactive: false, title: "Worker", skill: "implement", endedAt: UnixSeconds(rawValue: 42),
                                                   harness: nil, model: nil, modelSwitch: nil))))
        try await eventually { store.model.session?.endedAt?.rawValue == 42 }
        #expect(store.model.reading.value?.turns.first?.items.first?.key == key(1))
        store.model.draft = "Too late"
        #expect(!store.model.canSubmit)
        receipts.yield(frame(reading.bytes))
        let updated = ChatSteerReceipt(steerID: saved.steerID, sentence: delivered.sentence, task: Self.task)
        try await eventually { store.model.submissions.first?.state == .saved(updated) }
    }

    @Test func knownRejectionRestoresDraftAndDoesNotOfferResend() async throws {
        let data = try JSONSerialization.data(withJSONObject: [
            "session_id": Self.session, "session": sessionMetadata, "conversation": NSNull(),
        ])
        let query = registry(serve: { _ in ReadOutput(RawJSON(data)) }, change: { _, _ in
            throw ServerError(code: "busy", message: "The Machine is busy", data: .null)
        })
        let store = makeStore(query)
        let host = UUID()
        store.activate(host)
        defer { store.deactivate(host) }
        try await eventually { store.model.reading.current?.source == .noConversation }

        store.model.draft = "Please try this"
        await store.model.submit { try await store.steer(body: $0, requestID: $1, delivery: $2) }
        let submission = try #require(store.model.submissions.first)
        #expect(submission.state == .failed(reason: "The Machine is busy"))
        #expect(store.model.draft == "Please try this")
        #expect(!store.model.canResend(submission))
    }

    private nonisolated static let session = "session_00000000000000000000000000000001"

    private nonisolated static let task = "task_00000000000000000000000000000001"

    private func makeStore(_ query: RegistryQuery, machine: String? = nil) -> SessionTranscriptStore {
        let key = SessionTranscriptKey(machineId: machine, sessionId: Self.session, task: Self.task)
        return SessionTranscriptStore(key: key, directory: "/checkout", query: query)
    }

    private func registry(serve: (@Sendable (ServedRead) async throws -> ReadOutput)? = nil,
                          subscribe: (@Sendable (ServedRead) -> LineSubscription)? = nil,
                          liveTail: (@Sendable (ServedRead) -> LineSubscription)? = nil,
                          change: (@Sendable (ServedWrite, String) async throws -> ServerAnswer)? = nil) -> RegistryQuery {
        let transcriptReads = subscribe.map { subscribe in
            let read: @Sendable (ServedRead) -> LineSubscription = { read in
                if case .sessionLiveTail = read, let liveTail { return liveTail(read) }
                switch read {
                case .sessionContinuity, .sessionLiveTail:
                    return LineSubscription(lines: AsyncThrowingStream { $0.finish() }, checkpoint: { _ in },
                                            cancel: {}, unreadable: { nil })
                default:
                    return subscribe(read)
                }
            }
            return read
        }
        return RegistryQuery(serve: serve, change: change, subscribeRead: transcriptReads) { _, _ in
            throw RegistryQueryError("Unexpected CLI invocation")
        }
    }

    private func frame(_ body: Data, answers: Int? = nil) -> Data {
        Data("{\"answers\":\(answers.map(String.init) ?? "null"),\"unavailable\":null,\"body\":\(String(decoding: body, as: UTF8.self)),\"read_at\":null}".utf8)
    }

    private func page(gen: String = "gen", thread: String = "thread", older: String? = nil,
                      source: [String: Any] = ["kind": "read"], items: [[String: Any]] = [],
                      turnStart: Bool = true, session: TranscriptSession? = nil) throws -> Data {
        var content = source
        if content["kind"] as? String == "read" {
            content["turns"] = items.isEmpty ? [] : [[
                "key": turnStart ? wireKey(0, gen: gen) as Any : NSNull(), "id": "turn",
                "state": "running", "started_at": NSNull(), "ended_at": NSNull(), "model": NSNull(),
                "usage": NSNull(), "provenance": NSNull(), "items": items,
            ]]
        }
        return try JSONSerialization.data(withJSONObject: [
            "session_id": Self.session,
            "session": try session.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) } ?? sessionMetadata,
            "conversation": [
                "harness": "claude", "agent_session_id": thread,
                "retention": ["path": NSNull(), "policy": ["kind": "kept"], "expires_after": NSNull()],
                "window": ["source_gen": gen, "older": older as Any? ?? NSNull(), "trailing_partial": false,
                           "source_bytes": NSNull(), "last_written_at": NSNull()],
                "content": content,
            ],
        ])
    }

    private var sessionMetadata: [String: Any] {
        ["interactive": true, "title": "Fixture", "skill": NSNull(), "ended_at": NSNull(),
         "harness": NSNull(), "model": NSNull(), "model_switch": NSNull()]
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
         "content": ["kind": "tool", "subject": NSNull(), "status": status, "name": "Read", "effect": "reads", "duration_ms": NSNull(), "exit_code": NSNull(), "input": NSNull(),
                     "output": status == "completed" ? ["text": "contents", "total_bytes": 8, "more": NSNull()] as Any : NSNull()]]
    }
}
#endif
