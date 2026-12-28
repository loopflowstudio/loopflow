import Foundation
import Synchronization
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMobile

@MainActor
struct SessionTranscriptStreamTests {
    @Test func reviewNotesFollowWorkUntilThePairingIsInvalidated() throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let first = chats.stream(for: sessionID, task: taskID)
        let second = chats.stream(for: "child", task: taskID)
        let comments = chats.reviewQueues[WorkId(taskID)]
        comments.items = [ReviewComment(pagePath: "plan.html", reference: "Retry")]
        #expect(first.model.review?.items == comments.items)
        #expect(second.model.review?.items == comments.items)
        #expect(chats.preview(for: sessionID, on: "mini").model.review == nil)
        #expect(chats.stream(for: sessionID, task: "other").model.review?.items.isEmpty == true)
        chats.invalidate()
        #expect(chats.reviewQueues[WorkId(taskID)].items.isEmpty)
    }

    @Test func readyOpensAndPagesTheReportedMachineTranscript() async throws {
        let peer = TranscriptPeer(continuity: true, liveTail: true, transcriptMachine: "mini")
        let fixture = try Fixture(peers: [peer])
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let stream = chats.preview(for: sessionID, on: "mini")
        defer { stream.suspend(); peer.close(); fixture.remove() }

        #expect(!stream.showsComposer)
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(page(before: "earlier", items: [item(2, "Checkpoint context")]))
        try await eventually("live transcript", timeout: .seconds(2)) { stream.isLive }
        await peer.answer("earlier", with: try page(items: [item(1, "Earlier context")]))
        await stream.loadEarlier()
        #expect(rows(stream) == ["Earlier context", "Checkpoint context"])

        let operations = await peer.messages.map { $0["operation"] }
        let reads = operations.filter { $0["kind"] == .string("session.transcript") }
        #expect(reads.count == 2)
        #expect(reads.allSatisfy { $0["session_id"] == .string(sessionID) && $0["machine"] == .string("mini") && $0["work_id"] == .null })
        #expect(!operations.contains { $0["kind"] == .string("session.continuity") })
        #expect(!operations.contains { $0["kind"] == .string("session.live_tail") })

        try chats.forget()
        #expect(!stream.isLive)
        stream.resume()
        #expect(stream.model.awaitingFirstLive == nil)
        #expect(fixture.cache.tails.load(sessionID) == nil)
    }

    @Test func modelSwitchUsesTheTaskRouteAndKeepsTheSavedPhoneDraft() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.model.draft = "Send after changing models"
        stream.persistDraft()

        await #expect(throws: RegistryQueryError.self) {
            try await stream.switchAgent("pi:anthropic/sonnet", confirmRestart: false)
        }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(page(items: [item(1, "Ready")]))
        try await eventually("live transcript", timeout: .seconds(2)) { stream.isLive }

        let catalog = try await stream.loadHarnessCatalog(machine: "mini", refresh: true)
        #expect(catalog.harnesses.contains { $0.harness == "pi" && $0.modelSwitch == .liveModelSwitch })
        let session = try #require(stream.model.session)
        await stream.model.switchAgent("pi:anthropic/sonnet", confirmed: false,
                                       session: session, using: stream.switchAgent)
        #expect(stream.model.session?.agent?.model == "anthropic/sonnet")
        #expect(stream.model.switchFeedback == .receipt("Switched to Pi · anthropic/sonnet, same process"))
        #expect(stream.model.draft == "Send after changing models")
        #expect(try fixture.cache.loadDraft(sessionID).text == stream.model.draft)
        let writes = await peer.messages.filter { $0["operation"]["kind"] == .string("session.restart") }
        #expect(writes.count == 1)
    }

    @Test(arguments: [false, true])
    func sessionLiveTailHandsOffInEitherOrderAndOnlyCachesCommittedRows(previewFirst: Bool) async throws {
        let peer = TranscriptPeer(liveTail: true)
        let fixture = try Fixture(peers: [peer])
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let stream = chats.stream(for: sessionID, task: taskID)
        defer { chats.show(deck: nil, sheet: nil); peer.close(); fixture.remove() }
        let before = try page(items: [item(1, "Ready")])
        let after = try page(items: [item(1, "Ready"), item(2, "Committed block")])
        chats.setForeground(true)
        chats.show(deck: stream, sheet: nil, previewSessionID: sessionID)
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(before)
        try await peer.waitForMessages("subscribe", kind: "session.live_tail")
        try await peer.preview(["Committed block"], after: before)
        try await eventually("preview before flush", timeout: .seconds(2)) {
            stream.model.liveTail == ["Committed block"]
        }
        if previewFirst {
            try await peer.preview([], after: after)
            try await peer.preview(["Next block"], after: after)
            try await peer.reading(after)
        } else {
            try await peer.reading(after)
            try await eventually("canonical page replaces preview", timeout: .seconds(2)) {
                rows(stream).last == "Committed block"
            }
            #expect(stream.model.liveTail == nil)
            try await peer.preview(["Committed block"], after: before)
            try await peer.preview(["Next block"], after: after)
        }
        try await eventually("preview follows canonical page", timeout: .seconds(2)) {
            rows(stream).last == "Committed block" && stream.model.liveTail == ["Next block"]
        }
        #expect(fixture.cache.tails.load(sessionID)?.page == after)
        let id = try #require(await peer.liveTailSubscription)
        chats.show(deck: stream, sheet: nil)
        #expect(stream.model.liveTail == nil)
        try await peer.waitForMessages("cancel", id: .string(id))
        #expect(stream.isLive)
    }

    @Test func sessionLiveTailTogglePersistsAndCancelsOnlyThePreview() async throws {
        let peer = TranscriptPeer(liveTail: true)
        let fixture = try Fixture(peers: [peer])
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        let tail = try page(items: [item(1, "Committed")])
        try await peer.reading(tail)
        try await peer.waitForMessages("subscribe", kind: "session.live_tail")
        let watch = try #require(await peer.liveTailSubscription)
        try await peer.preview(["Preview before turning off"], after: tail)
        try await eventually("visible preview", timeout: .seconds(2)) { stream.model.liveTail != nil }

        let toggle = try ChatLiveTailToggle(model: stream.model).inspect().find(ViewType.Toggle.self)
        try #require(try toggle.isOn())
        // Keep the standard preference changed only during this main-actor segment.
        let defaults = UserDefaults.standard
        let key = UserDefaults.chatLiveTailKey
        let saved = defaults.object(forKey: key)
        defer { defaults.set(saved, forKey: key) }
        do {
            defer { defaults.set(saved, forKey: key) }
            try toggle.tap()
            #expect(stream.model.liveTail == nil)
            #expect(defaults.object(forKey: key) as? Bool == false)
            #expect(!SessionChatModel().liveTailEnabled)
            #expect(stream.isLive)
            #expect(rows(stream) == ["Committed"])
        }
        try await peer.waitForMessages("cancel", id: .string(watch))

        if try !toggle.isOn() { try toggle.tap() }
        try await peer.waitForMessages("subscribe", kind: "session.live_tail", count: 2)
        try await peer.preview([], after: tail)
        #expect(stream.model.liveTail == nil)
        try await peer.preview(["Fresh screen output"], after: tail)
        try await eventually("preview after turning on", timeout: .seconds(2)) {
            stream.model.liveTail == ["Fresh screen output"]
        }
    }

    @Test func sessionLiveTailClearsOnReconnectAndWaitsForFreshTranscript() async throws {
        let first = TranscriptPeer(liveTail: true)
        let second = TranscriptPeer(liveTail: true)
        let fixture = try Fixture(peers: [first, second])
        let stream = fixture.stream()
        defer { stream.suspend(); first.close(); second.close(); fixture.remove() }
        stream.resume()
        let tail = try page(items: [item(1, "Committed")])
        try await first.waitForMessages("subscribe", kind: "session.transcript")
        try await first.reading(tail)
        try await first.waitForMessages("subscribe", kind: "session.live_tail")
        try await first.preview(["Preview before disconnect"], after: tail)
        try await eventually("preview before reconnect", timeout: .seconds(2)) { stream.model.liveTail != nil }

        first.close()
        try await second.waitForMessages("subscribe", kind: "session.transcript")
        let checkpoint = try await second.nextCheckpoint()
        #expect(stream.model.liveTail == nil)
        #expect(!stream.isLive)
        #expect(rows(stream) == ["Committed"])
        try await second.reading(tail, answers: checkpoint)
        try await second.waitForMessages("subscribe", kind: "session.live_tail")
        #expect(stream.model.liveTail == nil)
        try await second.preview(["Fresh screen output"], after: tail)
        try await eventually("preview after reconnect", timeout: .seconds(2)) {
            stream.isLive && stream.model.liveTail == ["Fresh screen output"]
        }
    }

    @Test func sessionLiveTailResubscribesWithoutReopeningTheTranscript() async throws {
        let peer = TranscriptPeer(liveTail: true)
        let fixture = try Fixture(peers: [peer])
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        let tail = try page(items: [item(1, "Committed")])
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(tail)
        try await peer.waitForMessages("subscribe", kind: "session.live_tail")
        let first = try #require(await peer.liveTailSubscription)
        try await peer.preview(["Old preview"], after: tail)
        try await eventually("preview before tail failure", timeout: .seconds(2)) { stream.model.liveTail != nil }
        try await peer.failLiveTail()
        try await peer.waitForMessages("subscribe", kind: "session.live_tail", count: 2)
        #expect(await peer.liveTailSubscription != first)
        #expect(stream.isLive && stream.model.liveTail == nil && rows(stream) == ["Committed"])
        try await peer.preview(["New preview"], after: tail)
        try await eventually("preview after tail-only failure", timeout: .seconds(2)) {
            stream.model.liveTail == ["New preview"]
        }
        let transcriptWatches = await peer.messages.filter {
            $0["type"] == .string("subscribe") && $0["operation"]["kind"] == .string("session.transcript")
        }
        #expect(transcriptWatches.count == 1)
    }

    @Test(arguments: [false, true], [false, true])
    func phoneCatchesUpFromTheLastReceivedTailAndClaimsWithoutTerminal(relaunch: Bool, interactive: Bool) async throws {
        let peer = TranscriptPeer(continuity: true)
        let fixture = try Fixture(peers: [peer])
        let first = fixture.stream()
        defer { first.suspend(); peer.close(); fixture.remove() }
        first.resume()
        let read = item(1, "Read on Mac")
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(try page(items: [read], interactive: interactive))
        try await eventually("first tail", timeout: .seconds(2)) { first.isLive && first.model.receivedAt != nil }
        let cursor = try #require(first.model.latestKey)
        let receivedAt = try #require(first.model.receivedAt)
        first.suspend()

        let phone = relaunch ? fixture.stream() : first
        defer { phone.suspend() }
        phone.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript", count: 2)
        try await peer.waitForMessages("subscribe", kind: "session.continuity", count: 2)
        try await peer.handoffFromMac(cursor, after: receivedAt)
        let tail = [read, item(2, "While away")]
        try await peer.reading(try page(items: tail, interactive: interactive))
        try await eventually("phone reads both streams", timeout: .seconds(2)) {
            phone.model.catchUpDigest != nil && phone.model.remoteDraft != nil
        }
        #expect(phone.model.catchUpDigest?.anchor == cursor)
        #expect(phone.model.catchUpDigest?.label.hasSuffix("1 transcript item arrived.") == true)
        #expect(phone.model.continuityScrollTarget == .handoffRule(cursor))
        #expect(phone.model.remoteDraft?.holder.device == "Mac")
        #expect(phone.model.draft.isEmpty)
        await phone.model.claimDraft(from: try #require(phone.model.remoteDraft?.holder))
        #expect(phone.model.draft == "Pick up here")
        #expect(phone.model.remoteDraft == nil)
        phone.persistDraft()
        let claimed = fixture.stream().model
        #expect(claimed.draft == "Pick up here")
        #expect(claimed.draftID == phone.model.draftID)
        #expect(phone.model.isDraftConfirmed)
        #expect(claimed.isDraftConfirmed)
        if !interactive {
            phone.model.lastVisibleKey = phone.model.latestKey
            #expect(phone.model.canHandoffReading)
            try await peer.reading(try page(items: tail, interactive: false, endedAt: 1_000))
            try await eventually("read-only headless Chat", timeout: .seconds(2)) {
                phone.model.session?.isEnded == true
            }
            #expect(phone.model.reading.current != nil)
            #expect(!phone.model.canHandoffReading)
            #expect(!phone.model.canSubmit)
            await phone.model.handoffReading()
            phone.model.draft = "Keep this draft local"
            let continuity = try #require(phone.model.continuityController)
            await #expect(throws: RegistryQueryError.self) { try await continuity.flushDraft() }
            #expect(phone.model.draft == "Keep this draft local")
        }
        let writes = await peer.messages.filter { $0["type"] == .string("request") }
        #expect(writes.map { $0["operation"]["kind"] } == [.string("session.draft.claim")])
        #expect(writes.first?["operation"]["seat"]["device"] == .string("iPhone"))
    }

    @Test func headlessEndStopsWritesEvenWhenProviderRowsAreUnreadable() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.model.draft = "Try the smaller diff"
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        let items = [item(1, "latest")]
        try await peer.reading(try page(items: items, interactive: false))
        try await eventually("running headless Chat", timeout: .seconds(2)) {
            stream.isLive && stream.model.awaitingFirstLive == nil
        }
        #expect(stream.model.canSubmit)
        #expect(stream.model.session?.isHeadless == true)
        await stream.model.submit(using: stream.steer)
        stream.model.draft = "Keep this draft"
        let receivedAt = stream.model.receivedAt

        try await peer.reading(try page(items: items, interactive: false, endedAt: 1_000, unreadable: "Provider busy"))
        try await eventually("recorded end", timeout: .seconds(2)) { stream.model.session?.isEnded == true }
        #expect(stream.isLive)
        #expect(!stream.model.canSubmit)
        #expect(stream.model.reading.failure == "Provider busy")
        #expect(stream.model.receivedAt == receivedAt)
        #expect(rows(stream) == ["latest"])

        try await peer.reading(nil, unavailable: "Store unavailable")
        try await eventually("connection failure", timeout: .seconds(2)) { !stream.isLive }
        #expect(stream.model.session?.isEnded == true)
        #expect(rows(stream) == ["latest"])

        let delivery = try await peer.deliveryReading()
        try await eventually("delivery still updates after end", timeout: .seconds(2)) {
            if case .saved(let receipt) = stream.model.submissions.first?.state { return receipt.sentence == delivery }
            return false
        }
        try await peer.reading(try page(items: items, interactive: false, endedAt: 1_000))
        try await eventually("readable ended tail", timeout: .seconds(2)) { stream.model.reading.current != nil }
        #expect(!stream.model.canSubmit)
        #expect(await peer.steerWrites.count == 1)

        stream.suspend()
        let reopened = fixture.stream()
        #expect(reopened.model.session?.isEnded == true)
        #expect(reopened.model.session?.isHeadless == true)
        #expect(reopened.model.reading.failure != nil)
        #expect(reopened.model.draft == "Keep this draft")
        #expect(!reopened.model.canSubmit)
    }

    @Test(arguments: [true, false])
    func olderPageLimitOnlySuggestsATerminalForInteractiveSessions(interactive: Bool) async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        for index in 1...8 {
            await peer.answer(String(index), with: try page(before: String(index - 1), items: [item(index, "earlier")]))
        }
        stream.resume()
        try await peer.waitForMessages("subscribe")
        try await peer.reading(try page(before: "8", items: [item(9, "latest")], interactive: interactive))
        try await eventually("live tail", timeout: .seconds(2)) { stream.isLive }
        for _ in 0..<9 { await stream.loadEarlier() }

        #expect(rows(stream).count == 9)
        #expect(stream.notice == (interactive
            ? "Eight earlier pages are loaded. Use the terminal for more history."
            : "Eight earlier pages are loaded."))
    }

    @Test func cachedTailStaysStaleUntilLiveAndCanBeForgotten() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let earlier = try page(items: [item(1, "older")])
        let tail = try page(before: "earlier", items: [item(2, "latest")])
        await peer.answer("earlier", with: earlier)
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let stream = chats.stream(for: sessionID, task: taskID)
        defer { chats.show(deck: nil, sheet: nil) }
        stream.model.draft = "unfinished"
        stream.persistDraft()
        chats.setForeground(true)
        chats.show(deck: stream, sheet: nil)
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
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
        try await peer.waitForMessages("subscribe", kind: "session.transcript", count: 2)
        try await peer.reading(tail)
        try await eventually("a live frame enables steer", timeout: .seconds(2)) { restarted.model.canSubmit }

        #expect(chats.stream(for: sessionID, task: taskID) === stream)
        restarted.suspend()
        try chats.forget()
        #expect(fixture.stream().model.reading.isLoading)
        #expect(fixture.stream().model.draft == "")
    }

    @Test func linkRetryBeforeTheFirstReadingKeepsTheHeldMessageUntilTheMachineAnswers() async throws {
        let first = TranscriptPeer()
        let second = TranscriptPeer()
        let fixture = try Fixture(peers: [first, second])
        let stream = fixture.stream()
        defer { stream.suspend(); first.close(); second.close(); fixture.remove() }
        stream.resume()
        try await first.waitForMessages("subscribe", kind: "session.transcript")
        let began = try #require(stream.model.awaitingFirstLive)
        stream.model.draft = "Wait for a live answer"
        await stream.model.submit(using: stream.steer)
        first.close()

        try await second.waitForMessages("subscribe", kind: "session.transcript")
        #expect(try await second.nextCheckpoint() == 0)
        #expect(stream.model.awaitingFirstLive == began)
        #expect(stream.model.submissions.first?.state == .held)
        #expect(await second.steerWrites.isEmpty)

        try await second.reading(nil, unavailable: "Machine offline")
        try await eventually("server outage returns held text", timeout: .seconds(2)) {
            stream.model.reading.failure == "Machine offline"
        }
        #expect(stream.model.awaitingFirstLive == nil)
        #expect(stream.model.draft == "Wait for a live answer")
        try await second.reading(page(items: [item(1, "Ready")]))
        try await eventually("live after outage", timeout: .seconds(2)) { stream.isLive }
        #expect(await second.steerWrites.isEmpty)
    }

    @Test func wakingPhoneKeepsHeldTextAsDraftUntilTheFirstLiveAnswer() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        #expect(stream.model.awaitingFirstLive != nil)
        stream.model.draft = "Held on iPhone"
        await stream.model.submit(using: stream.steer)
        let submission = try #require(stream.model.submissions.first)
        stream.model.draft = "Still editing"
        stream.persistDraft()
        #expect(submission.state == .held)
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: submission.id, text: "Held on iPhone\n\nStill editing"))
        #expect(fixture.stream().model.draft == "Held on iPhone\n\nStill editing")
        #expect(fixture.stream().model.submissions.isEmpty)
        #expect(await peer.steerWrites.isEmpty)

        try await peer.reading(page(items: [item(1, "Back online")]))
        try await eventually("held steer saved", timeout: .seconds(2)) {
            if case .saved = stream.model.submissions.first?.state { return true }
            return false
        }
        try await peer.reading(page(items: [item(2, "Still online")]))
        try await eventually("second live tail", timeout: .seconds(2)) { rows(stream) == ["Still online"] }
        let writes = await peer.steerWrites
        #expect(writes.map { $0["idempotency_key"] } == [.string(submission.id)])
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: stream.model.draftID, text: "Still editing"))
    }

    @Test(arguments: [false, true], ["text", "identical", "attachment"])
    func rejectedSteerSurvivesBesideTheNextDraft(held: Bool, edit: String) async throws {
        let peer = TranscriptPeer()
        await peer.replyToSteer(.deferred)
        let fixture = try Fixture(peers: [peer])
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        let tail = try page(items: [item(1, "Ready")], interactive: !held)
        if !held {
            try await peer.reading(tail)
            try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        }

        let first = edit == "text" ? String(repeating: "Check the logs.\n", count: 200) : "Run the tests"
        let next = switch edit {
        case "identical": ChatDraft(text: first)
        case "attachment": ChatDraft(attachments: [.paste("A second draft")])
        default: ChatDraft(text: "Keep typing")
        }
        stream.model.draft = first
        let send = Task {
            await stream.model.submit(delivery: .afterTurn, using: stream.steer)
        }
        if held {
            await send.value
            stream.model.composerDraft = next
            try await peer.reading(tail)
        }
        try await peer.waitForMessages("request", kind: "steer.send")
        let id = try #require(stream.model.submissions.first?.id)
        if !held { stream.model.composerDraft = next }
        stream.suspend()
        let dispatched = try fixture.cache.loadDraft(sessionID)
        #expect(dispatched.pending.map(\.id) == [id])
        #expect(dispatched.text == next.text)

        try await peer.finishLastSteer(.error("invalid"))
        await send.value
        try await eventually("rejection after closing Chat", timeout: .seconds(2)) {
            if case .failed = stream.model.submissions.first?.state { return true }
            return false
        }
        #expect(stream.model.composerDraft == next)
        let reopened = fixture.stream()
        #expect(reopened.model.composerDraft == next)
        #expect(reopened.model.draftID == stream.model.draftID)
        let failed = try #require(reopened.model.submissions.first)
        #expect(failed.id == id)
        #expect(failed.body == first)
        #expect(failed.delivery == .afterTurn)
        #expect(failed.state == .failed(reason: "fixture invalid"))
        reopened.model.dismiss(id)
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: reopened.model.draftID, text: next.text, attachments: next.attachments))
        #expect(await peer.steerWrites.count == 1)
    }

    @Test func showingAndClosingAChildChatKeepsTheDeckTranscriptLive() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        defer { chats.show(deck: nil, sheet: nil); peer.close(); fixture.remove() }
        await peer.answer("older", with: try page(items: [item(1, "earlier")]))
        let stream = chats.stream(for: sessionID, task: taskID)
        chats.show(deck: stream, sheet: nil)
        chats.setForeground(true)
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(try page(before: "older", items: [item(2, "é", more: "chunk", total: 6)]))
        try await eventually("live tail", timeout: .seconds(2)) { stream.isLive }
        let key = try #require(stream.model.reading.current?.turns.first?.items.first?.key)
        await stream.loadEarlier()
        await stream.loadMore(key)
        #expect(rows(stream) == ["earlier", "é🦊"])
        let reading = try #require(stream.model.reading.current)

        let child = chats.stream(for: "headless-child", task: taskID)
        chats.show(deck: stream, sheet: child)
        try await peer.waitForMessages("subscribe", kind: "session.transcript", count: 2)
        try await peer.reading(try page(session: child.sessionID, items: [item(3, "child")], interactive: false))
        try await eventually("child receives its own transcript", timeout: .seconds(2)) { child.isLive }
        let childSubscription = try await #require(peer.messages.first(where: {
            $0["type"] == .string("subscribe") && $0["operation"]["kind"] == .string("session.transcript") &&
                $0["operation"]["session_id"] == .string(child.sessionID)
        })?["id"])
        #expect(rows(child) == ["child"])
        #expect(stream.isLive)
        #expect(stream.model.reading.current == reading)
        #expect(chats.liveSnippet(for: sessionID) == .live("é🦊"))

        chats.show(deck: stream, sheet: nil)
        try await peer.waitForMessages("cancel", id: childSubscription)
        #expect(!child.isLive)
        #expect(stream.model.reading.current == reading)
        let cachedAt = try #require(child.model.receivedAt)
        #expect(await chats.cachedSnippet(for: child.sessionID) == .cached("child", asOf: cachedAt))
        #expect(await chats.cachedSnippet(for: "never-opened") == .none)
        await stream.loadMore(key) // Already fully expanded.
        let messages = await peer.messages
        #expect(messages.filter { $0["type"] == .string("subscribe") && $0["operation"]["kind"] == .string("session.transcript") &&
            $0["operation"]["session_id"] == .string(sessionID) }.count == 1)
        #expect(messages.filter { $0["operation"]["before"] == .string("older") }.count == 1)
        #expect(messages.filter { $0["operation"]["kind"] == .string("session.transcript.chunk") }.count == 1)

        chats.show(deck: nil, sheet: nil)
        #expect(stream.model.reading.current == nil)
        #expect(rows(stream) == ["é"])

        chats.invalidate()
        #expect(await chats.cachedSnippet(for: child.sessionID) == .none)
        let replacement = SessionChats(client: fixture.client, cache: fixture.cache)
        #expect(await replacement.cachedSnippet(for: child.sessionID) == .cached("child", asOf: cachedAt))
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
        try await first.waitForMessages("subscribe", kind: "session.transcript")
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
        try await second.waitForMessages("subscribe", kind: "session.transcript")
        let resumed = try #require(await second.messages.first { $0["type"] == .string("subscribe") && $0["operation"]["kind"] == .string("session.transcript") })
        #expect(resumed["resume"] != .null)
        let checkpoint = try await second.nextCheckpoint()
        #expect(checkpoint == 0)
        #expect(stream.model.reading.failure == "Reconnecting for a live transcript.")
        #expect(!stream.isLive)
        #expect(!stream.model.canSubmit)
        #expect(rows(stream) == ["working"])
        try await second.reading(tail, answers: checkpoint)
        try await eventually("the checkpoint establishes freshness", timeout: .seconds(2)) { stream.model.canSubmit }
        try await second.reading(try page(items: [item(2, "next")]))
        try await eventually("later frames need no new checkpoint", timeout: .seconds(2)) { rows(stream) == ["next"] }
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
        let tail = try page(items: [item(1, "ready")], interactive: false)
        try await first.waitForMessages("subscribe", kind: "session.transcript")
        try await first.reading(tail)
        try await eventually("first live page", timeout: .seconds(2)) { stream.isLive }
        await first.replyToSteer(.deferred)
        stream.model.draft = "please keep it wide"
        let send = Task {
            await stream.model.submit(delivery: .afterTurn, using: stream.steer)
        }
        try await first.waitForMessages("request", kind: "steer.send")
        stream.model.draft = "next message"
        first.close()
        await send.value
        #expect(try fixture.cache.loadDraft(sessionID).text == "next message")
        guard case .unconfirmed = try #require(stream.model.submissions.first).state else {
            Issue.record("The answer was lost after dispatch")
            return
        }
        let stored = try #require(fixture.cache.loadDraft(sessionID).pending.first)
        #expect(stored.task == taskID)
        let firstWrite = try #require(await first.steerWrites.first)
        #expect(firstWrite["idempotency_key"] == .string(stored.id))
        #expect(firstWrite["operation"] == .object([
            "kind": .string("steer.send"), "work_id": .string(taskID), "machine": .null,
            "target": .object(["kind": .string("session"), "session_id": .string(sessionID)]),
            "body": .string("please keep it wide"), "delivery": .string("after_turn"),
        ]))
        stream.suspend()

        let restarted = fixture.stream()
        defer { restarted.suspend() }
        #expect(restarted.model.draft == "next message")
        let restored = try #require(restarted.model.submissions.first)
        #expect(restored.id == stored.id)
        #expect(restored.body == stored.body)
        #expect(restored.delivery == .afterTurn)
        guard case .unconfirmed = restored.state else {
            Issue.record("An unacknowledged write returns to the composer as unconfirmed")
            return
        }
        await restarted.model.resend(restored.id, using: restarted.steer)
        #expect(await second.steerWrites.isEmpty)
        #expect(restarted.model.submissions == [restored])
        restarted.resume()
        try await second.waitForMessages("subscribe", kind: "session.transcript")
        try await second.reading(tail)
        try await eventually("live after app relaunch", timeout: .seconds(2)) { restarted.model.canResend(restored) }
        #expect(await second.steerWrites.isEmpty)
        await second.replyToSteer(.deferred)
        let retry = Task { await restarted.model.resend(restored.id, using: restarted.steer) }
        try await second.waitForMessages("request", kind: "steer.send")
        restarted.model.draft += " edited during resend"
        try await second.finishLastSteer(.saved)
        await retry.value
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: restarted.model.draftID, text: "next message edited during resend"))
        let resend = try #require(await second.steerWrites.first)
        #expect(resend["idempotency_key"] == firstWrite["idempotency_key"])
        #expect(resend["operation"] == firstWrite["operation"])
        guard case .saved = restarted.model.submissions.first?.state else {
            Issue.record("The resend receipt stays in the composer")
            return
        }
        let sentence = try await second.deliveryReading()
        try await eventually("the restored steer follows delivery", timeout: .seconds(2)) {
            guard case .saved(let receipt) = restarted.model.submissions.first?.state else { return false }
            return receipt.sentence == sentence
        }
        let delivery = try #require(await second.deliverySubscription)
        #expect(delivery["operation"]["work_id"] == .string(taskID))
    }

    @Test func preUpgradeSteerStillResendsAndFollowsDeliveryOnThePairedMachine() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let oldDraft = """
            {"text":"","pending":[{"id":"legacy","body":"Old local steer","machineID":"paired",
            "sessionID":"\(sessionID)","directory":"/original"}]}
            """
        try FileManager.default.createDirectory(at: fixture.cache.draftDirectory, withIntermediateDirectories: true)
        try Data(oldDraft.utf8).write(to: fixture.cache.draftURL(sessionID))
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        let tail = try page(items: [item(1, "ready")])
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(tail)
        try await eventually("live transcript", timeout: .seconds(2)) { stream.isLive }
        #expect(await peer.steerWrites.isEmpty)

        await stream.model.resend("legacy", using: stream.steer)
        let resend = try #require(await peer.steerWrites.first)
        #expect(resend["idempotency_key"] == .string("legacy"))
        #expect(resend["operation"] == .object([
            "kind": .string("steer.send"), "work_id": .null, "machine": .null,
            "target": .object(["kind": .string("session"), "session_id": .string(sessionID)]),
            "body": .string("Old local steer"), "delivery": .string("immediate"),
        ]))
        let sentence = try await peer.deliveryReading()
        try await eventually("delivery of the old local steer", timeout: .seconds(2)) {
            guard case .saved(let receipt) = stream.model.submissions.first?.state else { return false }
            return receipt.sentence == sentence
        }
        let delivery = try #require(await peer.deliverySubscription)
        #expect(delivery["operation"] == .object([
            "kind": .string("steer.get"), "steer_id": .string("11111111-1111-4111-8111-111111111111"), "work_id": .null, "machine": .null,
        ]))
        stream.suspend()
        try await peer.waitForMessages("cancel", id: delivery["id"])
        #expect(await peer.messages.contains { $0["type"] == .string("cancel") && $0["id"] == delivery["id"] })

        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "steer.get", count: 2)
        let resumed = try #require(await peer.deliverySubscription)
        #expect(resumed["id"] != delivery["id"])
        #expect(resumed["operation"] == delivery["operation"])
        try await peer.waitForMessages("subscribe", kind: "session.transcript", count: 2)
        try await peer.failDelivery()
        // Both streams use one link. The following tail confirms the link has
        // processed the delivery failure before we check the retained receipt.
        try await peer.reading(tail)
        try await eventually("live after delivery failure", timeout: .seconds(2)) { stream.isLive }
        #expect(stream.model.submissions.first?.state == .saved(.init(
            steerID: "11111111-1111-4111-8111-111111111111", sentence: sentence)))
    }

    @Test func dismissingARestoredSteerOfflineKeepsTheOtherPendingWrite() throws {
        let fixture = try Fixture(peers: [])
        defer { fixture.remove() }
        let dismissed = PendingSessionSteer(id: "dismissed", body: "don't retry", machineID: fixture.cache.machineID,
                                           sessionID: sessionID, task: taskID)
        let kept = PendingSessionSteer(id: "kept", body: "retry later", machineID: fixture.cache.machineID,
                                       sessionID: sessionID, task: taskID)
        try fixture.cache.save(SavedChatDraft(text: "draft", pending: [dismissed, kept]), file: .chat(sessionID))

        let stream = fixture.stream()
        stream.model.dismiss(dismissed.id)

        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: stream.model.draftID, text: "draft", pending: [kept]))
        #expect(fixture.stream().model.submissions.map(\.id) == [kept.id])
    }

    @Test func exactReceiptRetiresOnlyItsPendingCopyWhileChatIsClosed() throws {
        let fixture = try Fixture(peers: [])
        defer { fixture.remove() }
        let first = PendingSessionSteer(id: "first", body: "same", machineID: fixture.cache.machineID,
                                       sessionID: sessionID, task: taskID)
        let other = PendingSessionSteer(id: "second", body: first.body, machineID: first.machineID,
                                       sessionID: sessionID, task: taskID)
        try fixture.cache.save(SavedChatDraft(pending: [first, other]), file: .chat(sessionID))
        let stream = fixture.stream()
        stream.model.draft = "new draft"
        let receipt = ChatSteerReceipt(steerID: "receipt", sentence: "Saved", task: taskID)
        stream.model.apply(receipt, forRequest: first.id)
        #expect(stream.model.submissions.first?.state == .saved(receipt))
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: stream.model.draftID, text: "new draft", pending: [other]))
    }

    @Test func resendCannotChangeWorkOrRetryARefusal() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let original = PendingSessionSteer(id: "original", body: "retry", machineID: fixture.cache.machineID,
                                          sessionID: sessionID, task: "previous-work", delivery: .afterTurn)
        let failed = PendingSessionSteer(id: "failed", body: "refused", machineID: original.machineID,
                                        sessionID: sessionID, task: taskID, failed: true)
        let saved = SavedChatDraft(id: "active", text: "new draft", pending: [original, failed])
        try fixture.cache.save(saved, file: .chat(sessionID))
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(page(items: [item(1, original.body)]))
        try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        for id in [original.id, failed.id] {
            await stream.model.resend(id, using: stream.steer)
        }
        #expect(await peer.steerWrites.isEmpty)
        guard case .unconfirmed = stream.model.submissions.first?.state else {
            Issue.record("The original request remains unresolved")
            return
        }
        #expect(try fixture.cache.loadDraft(sessionID) == saved)
    }

    @Test(arguments: [true, false])
    func unreadableDraftKeepsTheComposerEditableUntilRetry(waking: Bool) async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        let cache = fixture.cache
        let pending = PendingSessionSteer(id: "saved", body: "check later", machineID: cache.machineID,
                                          sessionID: sessionID, task: taskID)
        if waking {
            try cache.save("unreadable", file: .chat(sessionID))
        } else {
            let foreign = PendingSessionSteer(id: "foreign", body: "other", machineID: "another",
                                             sessionID: sessionID, task: taskID)
            try cache.save(SavedChatDraft(pending: [foreign]), file: .chat(sessionID))
        }
        let file = cache.draftURL(sessionID)
        let bytes = try Data(contentsOf: file)
        let stream = fixture.stream()
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        let tail = try page(items: [item(1, "Ready")])
        if !waking {
            try await peer.reading(tail)
            try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        }
        #expect(stream.draftWarning != nil)
        stream.model.draft = "A"
        #expect(!stream.model.canSubmit)
        await stream.model.submit(using: stream.steer)
        #expect(stream.model.submissions.isEmpty)
        #expect(stream.model.draft == "A")
        stream.model.draft += " B"
        stream.persistDraft()
        if waking {
            try await peer.reading(tail)
            try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        }
        #expect(!stream.model.canSubmit)
        #expect(try Data(contentsOf: file) == bytes)
        let legacy = """
            {"text":"earlier","pending":[{"id":"saved","body":"check later","machineID":"paired",
            "sessionID":"\(sessionID)","task":"\(taskID)"}]}
            """
        try Data(legacy.utf8).write(to: file)
        stream.retryStorage()
        #expect(stream.draftWarning == nil)
        #expect(stream.model.canSubmit)
        #expect(stream.model.draft == "A B\n\nearlier")
        #expect(stream.model.submissions.map(\.id) == [pending.id])
        #expect(try cache.loadDraft(sessionID) == .init(id: stream.model.draftID, text: "A B\n\nearlier", pending: [pending]))
        let reopened = fixture.stream()
        #expect(reopened.model.draft == "A B\n\nearlier")
        #expect(reopened.model.submissions.map(\.id) == [pending.id])
        #expect(await peer.steerWrites.isEmpty)
    }

    @Test(arguments: [true, false])
    func retiringAStreamFencesLateReplies(forget: Bool) async throws {
        let peer = TranscriptPeer()
        await peer.replyToSteer(.deferred)
        let fixture = try Fixture(peers: [peer])
        let chats = SessionChats(client: fixture.client, cache: fixture.cache)
        let stream = chats.stream(for: sessionID, task: taskID)
        defer { stream.suspend(); peer.close(); fixture.remove() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(page(items: [item(1, "Ready")]))
        try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        stream.model.draft = "in flight"
        let send = Task {
            await stream.model.submit(using: stream.steer)
        }
        try await peer.waitForMessages("request", kind: "steer.send")
        stream.model.draft = "second draft"
        let pending = try #require(fixture.cache.loadDraft(sessionID).pending.first)
        let other = SessionTranscriptCache(machineID: "another", support: fixture.cache.support)
        try other.save(SavedChatDraft(text: "other Machine"), file: .chat(sessionID))
        var replacementID: String?
        if forget {
            try chats.forget()
        } else {
            chats.invalidate()
            let replacement = fixture.stream()
            #expect(replacement.model.draft == "second draft")
            #expect(replacement.model.submissions.first?.id == pending.id)
            replacement.model.draft = "replacement draft"
            replacementID = replacement.model.draftID
            replacement.persistDraft()
        }
        try await peer.finishLastSteer(.error("invalid"))
        await send.value
        stream.suspend()
        #expect(stream.model.submissions.isEmpty)
        #expect(stream.model.draft.isEmpty)
        #expect(try other.loadDraft(sessionID).text == "other Machine")
        if forget {
            #expect(!FileManager.default.fileExists(atPath: fixture.cache.draftDirectory.path))
        } else {
            #expect(try fixture.cache.loadDraft(sessionID) == .init(id: replacementID, text: "replacement draft", pending: [pending]))
        }
    }

    @Test func rejectionRestoresDraftButLostReceiptStaysPendingAndFollowsDeliveryAfterResend() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        let tail = try page(items: [item(1, "working")])
        try await peer.reading(tail)
        try await eventually("can steer", timeout: .seconds(2)) { stream.isLive }

        await peer.replyToSteer(.error("invalid"))
        stream.model.draft = "keep my draft"
        await stream.model.submit(using: stream.steer)
        #expect(stream.model.draft == "keep my draft")
        #expect(try fixture.cache.loadDraft(sessionID).text == "keep my draft")
        #expect(try fixture.cache.loadDraft(sessionID).pending.isEmpty)
        guard case .failed = try #require(stream.model.submissions.first).state else {
            Issue.record("Expected definite rejection"); return
        }

        await peer.replyToSteer(.error("outcome_unknown"))
        await stream.model.submit(using: stream.steer)
        let pending = try #require(stream.model.submissions.last)
        guard case .unconfirmed = pending.state else { Issue.record("Expected unknown outcome"); return }
        await peer.replyToSteer(.error("conflict"))
        await stream.model.resend(pending.id, using: stream.steer)
        guard case .unconfirmed = try #require(stream.model.submissions.last).state else {
            Issue.record("A failed resend is not evidence about the first write"); return
        }
        #expect(try fixture.cache.loadDraft(sessionID).pending.first?.id == pending.id)

        await peer.replyToSteer(.saved)
        await stream.model.resend(pending.id, using: stream.steer)
        let writes = await peer.steerWrites
        #expect(writes.suffix(3).allSatisfy { $0["idempotency_key"] == .string(pending.id) })
        #expect(writes.suffix(3).allSatisfy { $0["operation"] == writes.suffix(3).first?["operation"] })
        let sentence = try await peer.deliveryReading()
        try await eventually("new delivery sentence", timeout: .seconds(2)) {
            guard case .saved(let receipt) = stream.model.submissions.last?.state else { return false }
            return receipt.sentence == sentence
        }
        let delivery = try #require(await peer.deliverySubscription)
        stream.model.dismiss(pending.id)
        try await peer.waitForMessages("cancel", id: delivery["id"])
        #expect(await peer.messages.contains { $0["type"] == .string("cancel") && $0["id"] == delivery["id"] })
        #expect(stream.isLive)
    }

    @Test func steerDoesNotLeaveThePhoneIfItsRecoveryRecordCannotBeSaved() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(try page(items: [item(1, "ready")]))
        try await eventually("live", timeout: .seconds(2)) { stream.isLive }
        try FileManager.default.createDirectory(at: fixture.root, withIntermediateDirectories: true)
        try Data().write(to: fixture.cache.support)
        stream.model.draft = "don't lose this"
        await stream.model.submit(using: stream.steer)
        #expect(await peer.steerWrites.isEmpty)
        #expect(stream.model.draft == "don't lose this")
        guard case .failed(let reason) = try #require(stream.model.submissions.first).state else {
            Issue.record("The steer never reached the connection")
            return
        }
        #expect(reason.hasSuffix("Nothing was sent."))
        #expect(stream.draftWarning != nil)
        try FileManager.default.removeItem(at: fixture.cache.support)
        stream.retryStorage()
        #expect(stream.draftWarning == nil)
        #expect(try fixture.cache.loadDraft(sessionID) == .init(id: stream.model.draftID, text: "don't lose this"))
    }

    @Test func dismissCancelsDeliveryEvenWhileTheSubscriptionIsBeingSent() async throws {
        let (registration, release) = AsyncStream<Void>.makeStream()
        let peer = TranscriptPeer(deliveryRegistration: registration)
        let fixture = try Fixture(peers: [peer])
        defer { release.finish(); peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(page(items: [item(1, "ready")]))
        try await eventually("live transcript", timeout: .seconds(2)) { stream.isLive }

        stream.model.draft = "Check the receipt"
        await stream.model.submit(using: stream.steer)
        try await peer.waitForMessages("subscribe", kind: "steer.get")
        let delivery = try #require(await peer.deliverySubscription)
        stream.model.dismiss(try #require(stream.model.submissions.first).id)
        release.finish()
        try await peer.waitForMessages("cancel", id: delivery["id"])
        #expect(await peer.messages.contains { $0["type"] == .string("cancel") && $0["id"] == delivery["id"] })
    }

    @Test func invalidatedCursorDropsHistoryAndRefreshesOnce() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        await peer.answer("older", with: try page(before: "expired", items: [item(1, "old")]))
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(try page(before: "older", items: [item(2, "tail")]))
        try await eventually("tail is ready", timeout: .seconds(2)) { stream.isLive }
        await stream.loadEarlier()
        #expect(rows(stream) == ["old", "tail"])
        await stream.loadEarlier()
        try await peer.waitForMessages("subscribe", kind: "session.transcript", count: 2)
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

    @Test func unreadableProviderIsNotAConnectionFailure() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let stream = fixture.stream()
        defer { stream.suspend() }
        stream.model.draft = "keep writing"
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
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

    @Test func suspendingAfterAnUnreadableFirstFrameDisablesResend() async throws {
        let peer = TranscriptPeer()
        let fixture = try Fixture(peers: [peer])
        defer { peer.close(); fixture.remove() }
        let pending = PendingSessionSteer(id: "pending", body: "retry later", machineID: fixture.cache.machineID,
                                          sessionID: sessionID, task: taskID)
        try fixture.cache.save(SavedChatDraft(pending: [pending]), file: .chat(sessionID))
        let stream = fixture.stream()
        defer { stream.suspend() }
        let restored = try #require(stream.model.submissions.first)
        let pages = try #require(loadFixture("session_transcript.json")["pages"] as? [[String: Any]])
        let unreadable = try JSONDecoder().decode(SessionTranscriptPage.self,
            from: JSONSerialization.data(withJSONObject: pages[3]))
        stream.resume()
        try await peer.waitForMessages("subscribe", kind: "session.transcript")
        try await peer.reading(unreadable)
        try await eventually("live but unreadable", timeout: .seconds(2)) { stream.model.canResend(restored) }
        #expect(stream.model.reading.value == nil)

        stream.suspend()

        #expect(!stream.model.canResend(restored))
        #expect(stream.model.submissions == [restored])
    }

    private func rows(_ stream: SessionTranscriptStream) -> [String] {
        stream.model.reading.value?.turns.flatMap(\.items).compactMap(message) ?? []
    }
}

private let taskID = "task_00000000000000000000000000000001"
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

private func page(session: String = sessionID, generation: String = "gen", before: String? = nil, items: [[String: Any]],
                  interactive: Bool = true, endedAt: Int64? = nil, unreadable: String? = nil) throws -> SessionTranscriptPage {
    let content: [String: Any]
    if let unreadable {
        content = ["kind": "unreadable", "reason": unreadable, "facts": []]
    } else {
        content = ["kind": "read", "turns": [["key": items[0]["key"] as Any,
                   "id": "turn", "state": "running", "started_at": NSNull(), "ended_at": NSNull(),
                   "model": NSNull(), "usage": NSNull(), "provenance": NSNull(), "items": items]]]
    }
    let page: [String: Any] = [
        "session_id": session,
        "session": ["interactive": interactive, "title": "Fixture", "skill": NSNull(), "ended_at": endedAt as Any? ?? NSNull(),
                    "agent": NSNull(), "model_switch": NSNull()],
        "conversation": [
            "harness": "codex", "agent_session_id": "active",
            "retention": ["path": NSNull(), "policy": ["kind": "kept"], "expires_after": NSNull()],
            "window": ["source_gen": generation, "older": before as Any? ?? NSNull(), "trailing_partial": false,
                       "source_bytes": NSNull(), "last_written_at": NSNull()],
            "content": content,
        ],
    ]
    return try JSONDecoder().decode(SessionTranscriptPage.self, from: JSONSerialization.data(withJSONObject: page))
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

    func stream() -> SessionTranscriptStream {
        SessionTranscriptStream(sessionID: sessionID, route: .work(taskID), client: client, cache: cache,
                                review: ReviewComments())
    }
    func remove() { try? FileManager.default.removeItem(at: root) }
}

private actor TranscriptPeer: ServerCarrier {
    enum SteerReply { case saved, error(String), deferred }

    private let responses: AsyncStream<Data>
    private nonisolated let replies: AsyncStream<Data>.Continuation
    private let deliveryRegistration: AsyncStream<Void>?
    private let continuity: Bool
    private let liveTail: Bool
    private let transcriptMachine: String?
    private var subscriptions: [String: String] = [:]
    private var continuitySubscription: String?
    private(set) var liveTailSubscription: String?
    private(set) var messages: [JSONValue] = []
    private var byCursor: [String: SessionTranscriptPage] = [:]
    private var steerReply = SteerReply.saved
    private var absent = false
    private var frames = 0

    init(deliveryRegistration: AsyncStream<Void>? = nil, continuity: Bool = false, liveTail: Bool = false,
         transcriptMachine: String? = nil) {
        self.deliveryRegistration = deliveryRegistration
        self.continuity = continuity
        self.liveTail = liveTail
        self.transcriptMachine = transcriptMachine
        (responses, replies) = AsyncStream.makeStream()
    }
    nonisolated func close() { replies.finish() }
    func receive() async -> Data? { await responses.first { _ in true } }

    var steerWrites: [JSONValue] { messages.filter { $0["operation"]["kind"] == .string("steer.send") } }
    var deliverySubscription: JSONValue? {
        messages.last { $0["type"] == .string("subscribe") && $0["operation"]["kind"] == .string("steer.get") }
    }
    func answer(_ cursor: String, with page: SessionTranscriptPage) { byCursor[cursor] = page }
    func replyToSteer(_ reply: SteerReply) { steerReply = reply }
    func refuseSession() { absent = true }

    func finishLastSteer(_ reply: SteerReply) throws {
        guard case .string(let id) = steerWrites.last?["id"] else { throw RegistryQueryError("Missing steer") }
        switch reply {
        case .saved: try response(id, loadFixture("task_steer_receipt.json"))
        case .error(let code): try refusal(id, code, "fixture \(code)")
        case .deferred: break
        }
    }

    func send(_ bytes: Data) async throws {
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
        case (.string("subscribe"), .string("session.live_tail")):
            #expect(op == .object(["kind": .string("session.live_tail"), "session_id": .string(sessionID),
                                   "work_id": .string(taskID), "machine": .null]))
            guard liveTail else {
                try refusal(id, "invalid", "this server has no operation `session.live_tail`; update the selected installation")
                return
            }
            liveTailSubscription = id
            try response(id, NSNull())
        case (.string("subscribe"), .string("session.continuity")):
            #expect(op["work_id"] == .string(taskID))
            guard continuity else { try refusal(id, "invalid", "Older Machine"); return }
            #expect(op["session_id"] == .string(sessionID))
            continuitySubscription = id
            try response(id, NSNull())
        case (.string("request"), .string("session.draft.claim")) where continuity:
            #expect(op["session_id"] == .string(sessionID) && op["work_id"] == .string(taskID))
            let holder = try JSONSerialization.jsonObject(with: JSONEncoder().encode(op["seat"]))
            try response(id, ["text": "Pick up here", "continuity": ["session_id": sessionID, "handoff": NSNull(),
                "machine_id": NSNull(), "claimed_draft_id": "shared-draft",
                "draft": ["id": "shared-draft", "holder": holder, "char_count": 12, "updated_at": 0, "revision": "phone-draft"]]])
        case (.string("subscribe"), .string("session.transcript")):
            #expect(op["work_id"] == (transcriptMachine == nil ? .string(taskID) : .null))
            if absent { try refusal(id, "not_found", "Session was not found"); return }
            guard case .string(let session) = op["session_id"] else { throw RegistryQueryError("Missing Session ID") }
            #expect(op["before"] == .null)
            subscriptions[session] = id
            try response(id, NSNull())
        case (.string("request"), .string("session.transcript")):
            #expect(op["work_id"] == (transcriptMachine == nil ? .string(taskID) : .null))
            if case .string(let cursor) = op["before"], let page = byCursor[cursor] {
                try response(id, JSONSerialization.jsonObject(with: JSONEncoder().encode(page)))
            } else {
                try refusal(id, "invalid", "cursor_expired")
            }
        case (.string("request"), .string("session.transcript.chunk")):
            #expect(op["work_id"] == .string(taskID))
            #expect(op["session_id"] == .string(sessionID))
            #expect(op["more"] == .string("chunk"))
            try response(id, ["offset": 2, "text": "🦊", "total_bytes": 6, "more": NSNull()])
        case (.string("request"), .string("harness.catalog")):
            #expect(op["work_id"] == .null && op["machine"] == .string("mini") && op["refresh"] == .bool(true))
            try response(id, loadFixture("harness_models.json"))
        case (.string("request"), .string("session.restart")):
            #expect(op["session_id"] == .string(sessionID) && op["work_id"] == .string(taskID) && op["machine"] == .null)
            #expect(op["agent"] == .string("pi:anthropic/sonnet") && op["confirm_restart"] == .bool(false))
            try response(id, ["session_id": sessionID, "outcome": "switched_live",
                              "agent": ["harness": "pi", "model": "anthropic/sonnet",
                                        "harness_label": "Pi", "label": "Pi · anthropic/sonnet"],
                              "receipt": "Switched to Pi · anthropic/sonnet, same process"])
        case (.string("request"), .string("steer.send")):
            try finishLastSteer(steerReply)
        case (.string("subscribe"), .string("steer.get")):
            try response(id, NSNull())
            if let deliveryRegistration {
                for await _ in deliveryRegistration { break }
            }
        case (.string("cancel"), _), (.string("mark"), _):
            break
        default:
            Issue.record("Unexpected Chat operation (no attach or open is allowed): \(msg)")
            try refusal(id, "invalid", "Unexpected operation")
        }
    }

    func waitForMessages(_ type: String, kind: String? = nil, id: JSONValue? = nil, count: Int = 1) async throws {
        let deadline = ContinuousClock.now + .seconds(2)
        while messages.filter({ msg in
            msg["type"] == .string(type) && (kind == nil || msg["operation"]["kind"] == kind.map(JSONValue.string))
                && (id == nil || msg["id"] == id)
        }).count < count {
            try #require(ContinuousClock.now < deadline, "Expected \(count) \(type) \(kind ?? "") message(s)")
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    func nextCheckpoint() async throws -> Int {
        let id = JSONValue.string(try #require(subscriptions[sessionID]))
        try await waitForMessages("mark", id: id)
        return try JSONDecoder().decode(Int.self, from: JSONEncoder().encode(
            #require(messages.first(where: { $0["type"] == .string("mark") && $0["id"] == id })?["mark"])))
    }

    func reading(_ page: SessionTranscriptPage?, unavailable: String? = nil, answers: Int? = nil) throws {
        let result = try page.map { try JSONSerialization.jsonObject(with: JSONEncoder().encode($0)) }
        try reading(id: #require(subscriptions[page?.sessionId ?? sessionID]), body: result, unavailable: unavailable, answers: answers)
    }

    func preview(_ lines: [String], after page: SessionTranscriptPage) throws {
        try reading(id: #require(liveTailSubscription), body: [
            "session_id": sessionID, "lines": lines, "transcript_anchor": #require(page.liveTailAnchor),
        ])
    }

    func failLiveTail() throws {
        try refusal(#require(liveTailSubscription), "unavailable", "Preview holder disconnected")
    }

    func handoffFromMac(_ cursor: ChatItemKey, after receipt: Date) throws {
        let mac = ["id": "other-install", "device": "Mac"]
        let stamp = Int64((receipt.timeIntervalSince1970 * 1000).rounded(.down)) + 1
        let key = try JSONSerialization.jsonObject(with: JSONEncoder().encode(cursor))
        try reading(id: #require(continuitySubscription), body: ["session_id": sessionID, "machine_id": NSNull(), "claimed_draft_id": NSNull(),
            "draft": ["id": "shared-draft", "holder": mac, "char_count": 12, "updated_at": stamp, "revision": "mac-draft"],
            "handoff": ["from": mac, "last_read_key": key, "handed_off_at": stamp]])
    }

    func deliveryReading() async throws -> String {
        try await waitForMessages("subscribe", kind: "steer.get")
        let id = try deliveryID()
        let reading = try loadSteerReading()
        try self.reading(id: id, body: JSONSerialization.jsonObject(with: reading.bytes))
        return try reading.decode(Steer.self).sentence
    }

    func failDelivery() throws {
        let id = try deliveryID()
        try reading(id: id, body: nil, unavailable: "Owner Machine unavailable")
        try refusal(id, "unavailable", "Delivery stream closed")
    }

    private func deliveryID() throws -> String {
        guard case .string(let id) = deliverySubscription?["id"] else {
            throw RegistryQueryError("Missing delivery subscription")
        }
        return id
    }

    private func reading(id: String, body: Any?, unavailable: String? = nil, answers: Int? = nil) throws {
        frames += 1
        try emit([
            "type": "reading", "id": id, "resume": "frame-\(frames)",
            "frame": ["answers": answers as Any? ?? NSNull(), "read_at": NSNull(),
                      "body": body ?? NSNull(), "unavailable": unavailable as Any? ?? NSNull()],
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

private extension SessionTranscriptCache {
    func loadDraft(_ id: String) throws -> SavedChatDraft {
        try load(SavedChatDraft.self, file: .chat(id)) ?? SavedChatDraft()
    }
}
