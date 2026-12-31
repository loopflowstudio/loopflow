#if os(macOS)
import Foundation
import SwiftUI
import Synchronization
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
final class SessionTranscriptStoreTests {
    private let chat = ChatHosts.Host(showing: .chat, covered: false)
    private let directory = URL.temporaryDirectory.appending(path: UUID().uuidString)

    deinit { try? FileManager.default.removeItem(at: directory) }

    @Test(arguments: [false, true])
    func switchingWorkOrSessionRestoresTheChatOffsetAfterRestartingTheRead(switchSession: Bool) async throws {
        // A covered window keeps fresh readings queued until it becomes visible.
        final class VisibleWindow: NSWindow {
            override var occlusionState: NSWindow.OcclusionState { .visible }
        }

        let session = switchSession ? "session_work_companion" : "session_work_fixture"
        let tail = try page(items: (1...75).map { message($0, "Reading passage \($0)") }, sessionID: session)
        let query = registry(serve: { read in
            guard case .sessionTranscript(session, _, _, _) = read else { throw RegistryQueryError("Unexpected read") }
            return ReadOutput(tail)
        })
        try await withLiveFixture(query: query) { workWindow, _ in
            let projection = workWindow.store.projection
            let address = try #require(projection.retainedSessions.first { $0.id == session })
            let place = ViewAddress.Place.work(try #require(projection.work(for: address)))
            let key = workWindow.deck.transcriptKey(for: address, in: projection)
            let model = await workWindow.deck.transcripts.open(key, query: query).model
            workWindow.navigate(to: .init(place: place), focus: .terminal(address))
            let window = VisibleWindow(contentRect: CGRect(x: 0, y: 0, width: 1100, height: 720),
                                       styleMask: .borderless, backing: .buffered, defer: false)
            window.contentView = NSHostingView(rootView: WorkWindowView(window: workWindow))
            defer { window.contentView = nil }

            @MainActor func viewport() -> SessionChatModel.SavedViewport? {
                model.transcriptScroll.scrollView(in: window).flatMap(model.transcriptScroll.viewport)
            }
            try await eventually("live Chat", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.reading.current != nil && model.lastVisibleKey == self.key(75)
            }
            try #require(model.scrollTranscript(for: .pageUp, in: window))
            try await eventually("earlier passage", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.lastVisibleKey != nil && model.lastVisibleKey != model.latestKey
            }
            let original = try #require(viewport())
            let panes = try #require(workWindow.deck.existingPanes(for: place))
            if switchSession {
                panes.show(try #require(projection.chatSessions(for: place).first { $0 != address }))
            } else {
                let other = try #require(projection.waiting.first?.work)
                workWindow.navigate(to: .init(place: .work(other)))
            }
            try await eventually("last Chat host removed", timeout: .seconds(3)) {
                window.layoutIfNeeded()
                return model.reading.current == nil && viewport() == nil
            }
            if switchSession { panes.show(address) }
            else { workWindow.step(.back) }
            try await eventually("same line in refreshed Chat", timeout: .seconds(3), showing: {
                "Expected \(original), got \(String(describing: viewport()))"
            }) {
                window.layoutIfNeeded()
                guard model.reading.current != nil, let current = viewport() else { return false }
                return current.target == original.target && abs(current.deltaY - original.deltaY) <= 0.5
            }
        }
    }

    @Test(arguments: [false, true])
    func sessionLiveTailJoinsTheCanonicalPageInEitherOrder(previewFirst: Bool) async throws {
        let (transcript, pages) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let (preview, frames) = AsyncStream<ServerSubscriptionUpdate>.makeStream()
        let pulls = Mutex(0)
        let cancellations = Mutex(0)
        let query = registry(subscribe: { _ in
            ServerWatch(updates: transcript, checkpoint: { _ in }, cancel: {})
        }, liveTail: { read in
            #expect(read == .sessionLiveTail(session: Self.session, task: Self.task))
            let lines = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>(unfolding: {
                pulls.withLock { $0 += 1 }
                return await preview.first { _ in true }
            })
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: {
                cancellations.withLock { $0 += 1 }
            })
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        defer { store.deactivate(host); pages.finish(); frames.finish() }

        let before = try page(items: [message(1, "Ready")])
        let after = try page(items: [message(1, "Ready"), message(2, "Committed block")])
        func previewFrame(_ lines: [String], after page: Data) throws -> ServerSubscriptionUpdate {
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
        frames.yield(.unavailable(.machine("Machine unreachable")))
        try await eventually { store.model.liveTail == nil }
        #expect(store.model.latestKey == key(2))
        frames.yield(try previewFrame(["Fresh screen output"], after: after))
        try await eventually { store.model.liveTail == ["Fresh screen output"] }
        store.activate(host, as: .init(showing: .chat, covered: true))
        #expect(store.model.liveTail == nil)
        try await eventually { cancellations.withLock { $0 } == 1 }
        #expect(store.model.reading.current != nil)
    }

    @Test func terminalFollowsModelChangesWithoutOpeningTheLiveTail() async throws {
        let (transcript, pages) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let store = makeStore(registry(subscribe: { _ in
            ServerWatch(updates: transcript, checkpoint: { _ in }, cancel: {})
        }, liveTail: { _ in
            Issue.record("TUI requested a second terminal stream for live Chat output")
            return ServerWatch(updates: .init { $0.finish() }, checkpoint: { _ in }, cancel: {})
        }))
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.model.draft = "Keep this draft"
        store.activate(host, as: .init(showing: .terminal, covered: false))
        defer { store.deactivate(host); pages.finish() }
        let before = TranscriptSession(interactive: true, title: "Fixture", skill: nil, endedAt: nil,
                                       agent: .piOpus, modelSwitch: .liveModelSwitch)
        let after = TranscriptSession(interactive: true, title: "Fixture", skill: nil, endedAt: nil,
                                      agent: .piSonnet, modelSwitch: .liveModelSwitch)
        pages.yield(try frame(page(items: [message(1, "Ready")], session: before)))
        try await eventually { store.model.session == before }
        pages.yield(try frame(page(items: [message(1, "Ready")], session: after)))
        try await eventually { store.model.session == after }
        #expect(store.model.draft == "Keep this draft")
    }

    @Test func mountedChatSyncsStagedDropsWithTheirLocalIdentity() async throws {
        let machine = ContinuityMachine()
        let key = SessionTranscriptKey(machineId: nil, sessionId: machine.session, task: machine.route)
        let query = machine.query(transcript: try frame(page(items: [message(1, "Ready")])))
        let registry = SessionTranscriptRegistry(directory: directory)
        let mac = await registry.open(key, query: query)
        let composer = WorkComposer(selection: .work(machine.route))
        try composer.moveDraft(to: mac, appending: "Review")
        let id = try #require(mac.model.draftID)
        #expect(machine.saves.isEmpty)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        mac.activate(host, as: chat)
        defer { mac.deactivate(host) }
        try await eventually { mac.model.isDraftConfirmed }
        #expect(machine.saves == ["Review"])
        try composer.moveDraft(to: mac, appending: "Review")
        #expect(!mac.model.isDraftConfirmed)
        try await eventually { mac.model.isDraftConfirmed }
        #expect(machine.saves == ["Review", "Review\n\nReview"])
        #expect(mac.model.draftID == id)
    }

    @Test(arguments: [false, true], [false, true])
    func relaunchAfterPhoneSendKeepsOnlyLocalChanges(restarted: Bool, edited: Bool) async throws {
        let machine = ContinuityMachine()
        let identity = SessionTranscriptKey(machineId: nil, sessionId: machine.session, task: machine.route)
        let query = machine.query(transcript: try frame(page(items: [message(1, "Before quitting")])))
        let phone = machine.chat("iPhone")
        defer { phone.controller.stop() }
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        let quote = ChatAttachment.quote(text: "Before quitting", source: key(1))
        let original: String
        do {
            let registry = SessionTranscriptRegistry(directory: directory)
            let mac = await registry.open(identity, query: query)
            mac.activate(host, as: chat)
            mac.model.composerDraft = ChatDraft(text: "v1", attachments: [quote])
            original = try #require(mac.model.draftID)
            try await eventually {
                phone.controller.remoteDraft?.id == original && mac.model.isDraftConfirmed
            }
            mac.deactivate(host)
            if edited {
                mac.model.draft = "v2"
                registry.flush()
            }
        }
        try await phone.controller.claimDraft()
        await phone.model.submit { body, request, _ in
            #expect(body == "v1" && request == original)
            try machine.send(request)
            return ChatSteerReceipt(steerID: "saved", sentence: "Saved")
        }
        try await phone.controller.flushDraft()
        if restarted { try machine.restart() }

        let reopened = await SessionTranscriptRegistry(directory: directory).open(identity, query: query)
        let restored = reopened.model
        #expect(restored.draftID == original)
        #expect(restored.composerDraft == ChatDraft(text: edited ? "v2" : "v1", attachments: [quote]))
        reopened.activate(host, as: chat)
        defer { reopened.deactivate(host) }
        try await eventually { restored.continuityNotice != nil }
        #expect(restored.draft == (edited ? "v2" : ""))
        #expect(restored.continuityNotice == (edited ? "An earlier version of this draft was already sent." : "This draft was already sent."))
        #expect(restored.composerDraft.attachments == [quote])
        #expect(restored.draftID != nil && restored.draftID != original)
        if edited { try await eventually { machine.saves.last == "v2" } }
    }

    @Test func relaunchBeforeReceiptHasOnlyTheExactPendingRequest() async throws {
        let identity = SessionTranscriptKey(machineId: "mini", sessionId: Self.session, task: Self.task)
        let original = ChatDraft(text: "Check", attachments: [.paste("a snippet")])
        let offline = registry()
        let query = registry(change: { [directory] write, id in
            #expect(write == .steerSend(target: .session(sessionId: Self.session), body: original.wire,
                                        delivery: .afterTurn, work: Self.task, machine: "mini"))
            let reopened = await SessionTranscriptRegistry(directory: directory).open(identity, query: offline)
            try await MainActor.run {
                #expect(reopened.model.composerDraft.isEmpty)
                #expect(reopened.model.submissions.count == 1)
                let pending = try #require(reopened.model.submissions.first)
                #expect(pending.id == id && pending.body == original.wire && pending.delivery == .afterTurn)
                guard case .unconfirmed = pending.state else { Issue.record("Missing pending request"); return }
                #expect(!reopened.model.canResend(pending))
            }
            throw RegistryQueryError("Receipt lost")
        })
        let store = await SessionTranscriptRegistry(directory: directory).open(identity, query: query)
        store.model.apply(.available(ChatTranscript(source: .read, session: TranscriptSession(
            interactive: false, title: "Fixture", skill: nil, endedAt: nil,
            agent: .init(harness: "pi", model: "test",
                         harnessLabel: "Pi", label: "Pi · test"),
            modelSwitch: nil))))
        store.model.composerDraft = original
        await store.model.submit(delivery: .afterTurn) { try await store.steer(body: $0, requestID: $1, delivery: $2) }
        let submission = try #require(store.model.submissions.first)
        #expect(submission.state == .unconfirmed(reason: "Receipt lost"))
    }

    @Test func unreadableDraftSurvivesBlurAndRetryMergesEditsOnItsOwnRoute() async throws {
        let identity = SessionTranscriptKey(machineId: "mini", sessionId: "../session", task: WorkId("../task"))
        #expect(identity.route == "peer-mini@%2E%2E%2Ftask")
        let files = directory.appending(path: "session-chat-drafts")
        let url = identity.file(in: files)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        let damaged = Data("damaged".utf8)
        try damaged.write(to: url)
        let first = SessionTranscriptRegistry(directory: directory)
        let store = await first.open(identity, query: registry())
        let model = store.model
        model.beginWaking()
        model.draft = "new"
        first.flush()
        #expect(store.draftFile.warning != nil && !model.canSubmit)
        #expect(try Data(contentsOf: url) == damaged)

        try JSONEncoder().encode(SavedChatDraft(id: "old", text: "earlier")).write(to: url)
        store.draftFile.retryStorage()
        #expect(store.draftFile.warning == nil && model.canSubmit)
        model.draft += " edit"
        model.continuityController?.composerBlurred()
        let reopened = SessionTranscriptRegistry(directory: directory)
        let restored = await reopened.open(identity, query: registry())
        #expect(restored.model.draft == "new\n\nearlier edit")
        let local = SessionTranscriptKey(machineId: nil, sessionId: identity.sessionId, task: identity.task)
        let other = await reopened.open(local, query: registry())
        #expect(other.model.draft.isEmpty)
    }

    @Test func chatModeAndReadingPlaceSurviveReloadAndLastHostDeactivation() async throws {
        let identity = SessionTranscriptKey(machineId: nil, sessionId: Self.session, task: Self.task)
        let first = SessionTranscriptRegistry(directory: directory)
        #expect(first.mode(for: identity) == nil)
        first.setMode(.chat, for: identity)
        let (lines, frames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        defer { frames.finish() }
        let query = registry(subscribe: { _ in
            ServerWatch(updates: lines, checkpoint: { _ in }, cancel: {})
        })
        let store = await first.open(identity, query: query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        frames.yield(try frame(page(items: [message(1, "Stop here"), message(2, "Later")])))
        try await eventually { store.model.latestKey == key(2) }
        store.model.lastVisibleKey = key(1)
        store.model.setFollowingLatest(false)
        store.deactivate(host)

        let reopened = SessionTranscriptRegistry(directory: directory)
        #expect(reopened.mode(for: identity) == .chat)
        async let firstWindow = reopened.open(identity, query: query)
        let secondWindow = await reopened.open(identity, query: query)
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
        let (first, initialFrames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let (second, retryFrames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        defer { initialFrames.finish(); retryFrames.finish() }
        let reads = Mutex([first, second])
        let writes = Mutex<[String]>([])
        let receipt = try loadFixtureData("task_steer_receipt.json")
        let store = makeStore(registry(subscribe: { read in
            let frames = if case .sessionTranscript = read { reads.withLock { $0.removeFirst() } }
            else { AsyncThrowingStream<ServerSubscriptionUpdate, any Error> { $0.finish() } }
            return ServerWatch(updates: frames, checkpoint: { _ in }, cancel: {})
        }, change: { write, id in
            #expect(write == .steerSend(target: .session(sessionId: Self.session), body: "After the Machine wakes",
                                           delivery: .afterTurn, work: Self.task))
            writes.withLock { $0.append(id) }
            return ServerAnswer(result: RawJSON(receipt), revisions: nil)
        }))
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat, remote: true)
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
        let (transcript, pages) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let store = makeStore(registry(subscribe: { _ in
            ServerWatch(updates: transcript, checkpoint: { _ in }, cancel: {})
        }))
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat, remote: true)
        defer { store.deactivate(host); pages.finish() }
        #expect(store.model.awaitingFirstLive != nil)
        store.model.draft = "Keep this draft"
        await store.model.submit { _, _, _ in
            Issue.record("Learning the local Machine is not a fresh transcript answer")
            throw RegistryQueryError("Unexpected steer")
        }
        #expect(store.model.submissions.first?.state == .held)

        store.activate(host, as: chat, remote: false)
        #expect(store.model.awaitingFirstLive == nil)
        #expect(store.model.submissions.isEmpty)
        #expect(store.model.draft == "Keep this draft")
        store.retry()
        #expect(store.model.awaitingFirstLive == nil)
    }

    @Test func missingPlaceAndCorruptFileHaveDifferentRecovery() throws {
        let identity = SessionTranscriptKey(machineId: nil, sessionId: "../session", task: WorkId("../task"))
        #expect(identity.route == "task-%2E%2E%2Ftask")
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
        #expect(recovered.mode == nil)
        #expect(recovered.place == nil)
        #expect(!FileManager.default.fileExists(atPath: file.path))
    }

    @Test func onlyUnavailableChatCatchesUpAfterReconnectOrSleep() async throws {
        let (live, frames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let (waking, afterWake) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let subscriptions = Mutex(0)
        let store = makeStore(registry(subscribe: { _ in
            let index = subscriptions.withLock { $0 += 1; return $0 }
            return ServerWatch(updates: index == 1 ? live : waking, checkpoint: { _ in }, cancel: {})
        }))
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        defer { store.deactivate(host); frames.finish(); afterWake.finish() }
        frames.yield(try frame(page(items: [message(1, "Read this")])))
        try await eventually { store.model.latestKey == key(1) }
        store.model.setFollowingLatest(false)
        frames.yield(try frame(page(items: [message(1, "Read this"), message(2, "Live")])))
        try await eventually { store.model.latestKey == key(2) }
        #expect(store.model.lastSeenKey == key(1))
        #expect(store.model.catchUpDigest == nil)

        frames.yield(outage)
        try await eventually { store.model.reading.current == nil }
        #expect(store.model.latestKey == key(2))
        frames.yield(try frame(page(items: [message(2, "Live"), message(3, "Reconnected")])))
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
        let (wire, frames) = AsyncStream<ServerSubscriptionUpdate>.makeStream()
        let pulls = Mutex(0)
        let subscriptions = Mutex(0)
        let store = makeStore(registry(subscribe: { _ in
            subscriptions.withLock { $0 += 1 }
            let lines = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>(unfolding: {
                pulls.withLock { $0 += 1 }
                return await wire.first { _ in true }
            })
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: {})
        }))
        let primary = ChatHosts.ID(pane: UUID(), window: UUID())
        let second = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(primary, as: chat)
        store.activate(second, as: .init(showing: .chat, covered: true))
        defer { store.deactivate(primary); store.deactivate(second); frames.finish() }

        frames.yield(try frame(page(items: [message(1, "Visible despite the covered second host")])))
        try await eventually { store.model.latestKey == key(1) }
        store.model.setFollowingLatest(false)
        store.activate(primary, as: .init(showing: .chat, covered: true))
        frames.yield(try frame(page(items: [message(1, "Read"), message(2, "Intermediate")])))
        frames.yield(try frame(page(items: [message(1, "Read"), message(3, "Newest")])))
        if linkLost {
            frames.yield(outage)
        }
        // The stream asks for another line only after applying or parking each
        // preceding frame. No timing assumption about transcript decoding.
        try await eventually { pulls.withLock { $0 } == (linkLost ? 5 : 4) }
        #expect(store.model.latestKey == key(1))
        #expect(store.model.lastSeenKey == key(1))

        store.activate(second, as: chat)
        #expect(store.model.latestKey == key(3))
        #expect(store.model.lastSeenKey == key(1))
        #expect(store.model.reading.failure == (linkLost ? .machine("Machine unreachable") : nil))
        #expect(subscriptions.withLock { $0 } == 1)

        frames.yield(try frame(page(items: [message(1, "Read"), message(4, "Live again")])))
        try await eventually { store.model.latestKey == key(4) }
        #expect(store.model.reading.current != nil)
        #expect(subscriptions.withLock { $0 } == 1)
    }

    @Test func tailSettlesToolsInPlaceAndPreservesLastGoodReadingAcrossFailures() async throws {
        let (stream, frames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let cancellations = Mutex(0)
        let query = registry(subscribe: { read in
            #expect(read == .sessionTranscript(id: Self.session, task: Self.task, before: nil))
            return ServerWatch(updates: stream, checkpoint: { _ in }, cancel: {
                cancellations.withLock { $0 += 1 }
            })
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        let replacement = ChatHosts.ID(pane: UUID(), window: host.window)
        store.activate(host, as: chat)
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
        store.activate(replacement, as: chat)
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
        try await eventually { store.model.reading.failure == .machine("Bad provider record") }
        #expect(store.model.reading.value == settled)
        #expect(store.model.receivedAt == readAt)
        #expect(store.model.canSubmit)

        frames.yield(outage)
        try await eventually { store.model.reading.failure == .machine("Machine unreachable") }
        #expect(store.model.reading.value == settled)
        #expect(store.model.receivedAt == readAt)
        #expect(!store.model.canSubmit)
        #expect(store.model.draft == "Keep this unsent")

        frames.yield(try frame(page(items: [message(2, "Reconnected")])))
        try await eventually { store.model.reading.current != nil }
        #expect(store.model.canSubmit)

        frames.finish()
        try await eventually { cancellations.withLock { $0 } == 1 }
        #expect(store.model.reading.failure == .sentence("Transcript stream closed"))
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
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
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
                throw ServerError(code: "invalid", failure: .sentence("Reload the transcript."),
                                  data: .object(["reason": .string("cursor_expired")]))
            default: throw RegistryQueryError("Unexpected transcript read")
            }
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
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
        let (stream, frames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let (delivery, deliveryFrames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let answer = try loadFixtureData("task_steer_receipt.json")
        let receipt = try JSONDecoder().decode(SteerReceipt.self, from: answer)
        let reading = try loadSteerReading()
        let delivered = try reading.decode(Steer.self)
        let operations = Mutex<[String]>([])
        let deliveryClosed = Mutex(false)
        let query = registry(subscribe: { read in
            if read == .sessionTranscript(id: Self.session, task: Self.task, before: nil) {
                return ServerWatch(updates: stream, checkpoint: { _ in }, cancel: {})
            }
            #expect(read == .steerGet(steer: receipt.steerID, task: Self.task))
            return ServerWatch(updates: delivery, checkpoint: { _ in }, cancel: {
                deliveryClosed.withLock { $0 = true }
            })
        }, change: { write, id in
            #expect(write == .steerSend(target: .session(sessionId: Self.session), body: "Check the second case",
                                           delivery: .afterTurn, work: Self.task))
            let count = operations.withLock { operations in
                operations.append(id)
                return operations.count
            }
            if count == 1 {
                switch failure {
                case "outcome_unknown", "unknown_code": throw ServerError(code: failure, failure: .sentence("Unknown outcome"), data: .null)
                case "link_lost": throw RegistryQueryError("Connection dropped")
                default: return ServerAnswer(result: RawJSON(Data("null".utf8)), revisions: nil)
                }
            }
            return ServerAnswer(result: RawJSON(answer), revisions: nil)
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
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
        store.model.draft = "Next, check the third case"
        frames.yield(outage)
        try await eventually { store.model.reading.current == nil }
        #expect(!store.model.canResend(submission))
        frames.yield(try frame(page(items: [message(2, "After the lost reply")])))
        try await eventually { store.model.reading.current?.turns.first?.items.first?.key == key(2) }
        #expect(operations.withLock { $0 } == [submission.id])

        #expect(store.model.submissions == [submission])
        #expect(store.model.draft == "Next, check the third case")
        await store.model.resend(submission.id, using: steer)
        #expect(operations.withLock { $0 } == [submission.id, submission.id])
        #expect(store.model.submissions.first?.state == .saved(receipt.chatReceipt(task: Self.task)))

        deliveryFrames.yield(frame(reading.bytes))
        let deliveredReceipt = ChatSteerReceipt(steerID: receipt.steerID, sentence: delivered.sentence, task: Self.task)
        try await eventually { store.model.submissions.first?.state == .saved(deliveredReceipt) }

        var stale = try reading.decode([String: JSONValue].self)
        stale["sentence"] = .string(receipt.delivery.sentence)
        let staleBytes = try JSONEncoder().encode(stale)
        deliveryFrames.yield(.reading(ReadOutput("""
            {"answers":null,"unavailable":"Machine unreachable","body":\(String(decoding: staleBytes, as: UTF8.self)),"read_at":null}
            """)))
        deliveryFrames.yield(frame(Data("null".utf8)))
        deliveryFrames.yield(frame(Data("{}".utf8)))
        deliveryFrames.finish(throwing: RegistryQueryError("Connection dropped"))
        try await eventually { deliveryClosed.withLock { $0 } }
        #expect(store.model.submissions.first?.state == .saved(deliveredReceipt))
        #expect(store.model.draft == "Next, check the third case")
    }

    @Test func onlyTheEightNewestSavedSteersAreWatchedUntilDismissedOrHidden() async throws {
        let watched = Mutex<Set<String>>([])
        let query = registry(subscribe: { read in
            let (lines, output) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            guard case .steerGet(let id, let task, _) = read else {
                return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: { output.finish() })
            }
            #expect(task == Self.task)
            _ = watched.withLock { $0.insert(id) }
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: {
                _ = watched.withLock { $0.remove(id) }
                output.finish()
            })
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        defer { store.deactivate(host) }

        for index in 1...9 {
            let id = "steer-\(index)"
            store.model.restoreSubmission(id: id, body: "Try \(index)", state: .unconfirmed(reason: "Missing receipt"))
            store.model.apply(ChatSteerReceipt(steerID: id, sentence: "Saved \(id)", task: Self.task), forRequest: id)
        }
        let newest = Set((2...9).map { "steer-\($0)" })
        try await eventually { watched.withLock { $0 } == newest }

        store.model.dismiss("steer-9")
        let remaining = Set((1...8).map { "steer-\($0)" })
        try await eventually { watched.withLock { $0 } == remaining }
        store.deactivate(host)
        try await eventually { watched.withLock { $0.isEmpty } }

        store.activate(host, as: chat)
        try await eventually { watched.withLock { $0 } == remaining }
        store.model.resetComposer()
        try await eventually { watched.withLock { $0.isEmpty } }
    }

    @Test(arguments: [nil, "peer"] as [String?])
    func headlessSteerKeepsDeliveryAfterTheTranscriptEndsUnreadable(machine: String?) async throws {
        let (stream, frames) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let (delivery, receipts) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
        let answer = try loadFixtureData("task_steer_receipt.json")
        let saved = try JSONDecoder().decode(SteerReceipt.self, from: answer)
        let reading = try loadSteerReading()
        let delivered = try reading.decode(Steer.self)
        let query = registry(subscribe: { read in
            if read == .sessionTranscript(id: Self.session, task: Self.task, before: nil, machine: machine) {
                return ServerWatch(updates: stream, checkpoint: { _ in }, cancel: { frames.finish() })
            }
            #expect(read == .steerGet(steer: saved.steerID, task: Self.task, machine: machine))
            return ServerWatch(updates: delivery, checkpoint: { _ in }, cancel: { receipts.finish() })
        }, change: { write, _ in
            #expect(write == .steerSend(target: .session(sessionId: Self.session), body: "Check the fixture",
                                           delivery: .immediate, work: Self.task, machine: machine))
            return ServerAnswer(result: RawJSON(answer), revisions: nil)
        })
        let store = makeStore(query, machine: machine)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        defer { store.deactivate(host) }
        frames.yield(try frame(page(items: [message(1, "Implementing")],
                                    session: .init(interactive: false, title: "Worker", skill: "implement", endedAt: nil,
                                                   agent: nil, modelSwitch: nil))))
        try await eventually { store.model.session?.skill == "implement" }
        store.model.draft = "Check the fixture"
        #expect(store.model.canSubmit)
        await store.model.submit { body, id, delivery in
            try await store.steer(body: body, requestID: id, delivery: delivery)
        }
        #expect(store.model.submissions.first?.state == .saved(saved.chatReceipt(task: Self.task)))

        frames.yield(try frame(page(source: ["kind": "unreadable", "reason": "Provider unavailable", "facts": []],
                                    session: .init(interactive: false, title: "Worker", skill: "implement", endedAt: UnixSeconds(rawValue: 42),
                                                   agent: nil, modelSwitch: nil))))
        try await eventually { store.model.session?.endedAt?.rawValue == 42 }
        #expect(store.model.reading.value?.turns.first?.items.first?.key == key(1))
        store.model.draft = "Too late"
        #expect(!store.model.canSubmit)
        receipts.yield(frame(reading.bytes))
        let updated = ChatSteerReceipt(steerID: saved.steerID, sentence: delivered.sentence, task: Self.task)
        try await eventually { store.model.submissions.first?.state == .saved(updated) }
    }

    @Test(arguments: [false, true])
    func knownRejectionRestoresDraftAndDoesNotOfferResend(alreadySent: Bool) async throws {
        let data = try JSONSerialization.data(withJSONObject: [
            "session_id": Self.session, "session": sessionMetadata, "conversation": NSNull(),
        ])
        let query = registry(serve: { _ in ReadOutput(RawJSON(data)) }, change: { _, _ in
            if alreadySent {
                throw ServerError(code: "invalid", failure: .sentence("Conflict"), data: .object(["reason": .string("idempotency_conflict")]))
            }
            throw ServerError(code: "busy", failure: .sentence("The Machine is busy"), data: .null)
        })
        let store = makeStore(query)
        let host = ChatHosts.ID(pane: UUID(), window: UUID())
        store.activate(host, as: chat)
        defer { store.deactivate(host) }
        try await eventually { store.model.reading.current?.source == .noConversation }

        store.model.draft = "Please try this"
        await store.model.submit { try await store.steer(body: $0, requestID: $1, delivery: $2) }
        let submission = try #require(store.model.submissions.first)
        let reason = alreadySent ? "This draft was already sent. Sending it again adds a second message." : "The Machine is busy"
        #expect(submission.state == .failed(reason: reason))
        #expect(store.model.draftID != submission.id)
        #expect(store.model.draft == "Please try this")
        #expect(!store.model.canResend(submission))
    }

    private nonisolated static let session = "session_00000000000000000000000000000001"

    private nonisolated static let task = WorkId("task_00000000000000000000000000000001")

    private func makeStore(_ query: RegistryQuery, machine: String? = nil) -> SessionTranscriptStore {
        let key = SessionTranscriptKey(machineId: machine, sessionId: Self.session, task: Self.task)
        return SessionTranscriptStore(key: key, query: query, draftURL: directory.appending(path: "draft.json"),
                                      review: ReviewComments())
    }

    private func registry(serve: @escaping @Sendable (ServedRead) async throws -> ReadOutput = { _ in throw RegistryQueryError("Unexpected read") },
                          subscribe: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)? = nil,
                          liveTail: (@Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate>)? = nil,
                          change: @escaping @Sendable (ServedWrite, String) async throws -> ServerAnswer = { _, _ in throw RegistryQueryError("Unexpected write") }) -> RegistryQuery {
        let transcriptReads = subscribe.map { subscribe in
            let read: @Sendable (ServedRead) -> ServerWatch<ServerSubscriptionUpdate> = { read in
                if case .sessionLiveTail = read, let liveTail { return liveTail(read) }
                switch read {
                case .sessionContinuity, .sessionLiveTail:
                    return ServerWatch(updates: AsyncThrowingStream { $0.finish() }, checkpoint: { _ in }, cancel: {})
                default:
                    return subscribe(read)
                }
            }
            return read
        }
        return RegistryQuery(serve: serve, change: change, subscribeRead: transcriptReads)
    }

    private var outage: ServerSubscriptionUpdate { .unavailable(.machine("Machine unreachable")) }

    private func frame(_ body: Data) -> ServerSubscriptionUpdate {
        .reading(ReadOutput("{\"answers\":null,\"unavailable\":null,\"body\":\(String(decoding: body, as: UTF8.self)),\"read_at\":null}"))
    }

    private func page(gen: String = "gen", thread: String = "thread", older: String? = nil,
                      source: [String: Any] = ["kind": "read"], items: [[String: Any]] = [],
                      turnStart: Bool = true, session: TranscriptSession? = nil,
                      sessionID: String = SessionTranscriptStoreTests.session) throws -> Data {
        var content = source
        if content["kind"] as? String == "read" {
            content["turns"] = items.isEmpty ? [] : [[
                "key": turnStart ? wireKey(0, gen: gen) as Any : NSNull(), "id": "turn",
                "state": "running", "started_at": NSNull(), "ended_at": NSNull(), "model": NSNull(),
                "usage": NSNull(), "provenance": NSNull(), "items": items,
            ]]
        }
        return try JSONSerialization.data(withJSONObject: [
            "session_id": sessionID,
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
         "agent": NSNull(), "model_switch": NSNull()]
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
         "content": ["kind": "tool", "working_directory": NSNull(), "subject": NSNull(), "status": status, "name": "Read", "effect": "reads", "duration_ms": NSNull(), "exit_code": NSNull(), "input": NSNull(),
                     "output": status == "completed" ? ["text": "contents", "total_bytes": 8, "more": NSNull()] as Any : NSNull()]]
    }
}
#endif
