import Foundation
import Testing
@testable import Loopflow

@MainActor
struct SessionContinuityControllerTests {
    @Test func aPauseSavesOnlyTheLatestTextAndClaimClearsThePreviousComposer() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }

        let macAttachment = ChatAttachment.paste("Mac-only notes")
        mac.model.composerDraft.attachments.append(macAttachment)
        mac.model.draft = "first"
        mac.model.draft = "Check this 🧑‍🚀"
        #expect(machine.saves.isEmpty)
        try await until { phone.controller.remoteDraft?.holder == mac.controller.seat }
        #expect(machine.saves == ["Check this 🧑‍🚀"])
        #expect(phone.controller.remoteDraft?.charCount == UInt32(mac.model.draft.unicodeScalars.count))
        #expect(phone.model.draft.isEmpty)

        try await phone.controller.claimDraft()
        try await until { mac.model.draft.isEmpty }
        #expect(mac.model.composerDraft.attachments == [macAttachment])
        #expect(phone.model.draft == "Check this 🧑‍🚀")
        #expect(phone.model.composerDraft.attachments.isEmpty)
        #expect(mac.controller.remoteDraft?.holder == phone.controller.seat)
        #expect(machine.saves.count == 1)

        let phoneAttachment = ChatAttachment.paste("iPhone-only notes")
        phone.model.composerDraft.attachments.append(phoneAttachment)
        await phone.model.submit { body, request, _ in
            try machine.send(request)
            #expect(body == phoneAttachment.wire + "\n\nCheck this 🧑‍🚀")
            return ChatSteerReceipt(steerID: "steer", sentence: "Saved")
        }
        try await until { machine.saves.last == "" && mac.controller.remoteDraft == nil }
        #expect(machine.saves == ["Check this 🧑‍🚀", ""])
    }

    @Test func handoffPublishesTheDraftAndReadingKeyInOnePinnedRequest() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        mac.model.draft = "previous"
        try await mac.controller.flushDraft()
        let revision = try #require(mac.controller.continuity?.draft?.revision)
        mac.model.draft = "pending"
        let key = TranscriptItemKey(sourceGen: "a", recordLocator: "line:2", partOrdinal: 1)
        try await mac.controller.handoffReading(at: key)
        try await until { phone.controller.continuity?.handoff?.lastReadKey == key }
        #expect(phone.controller.remoteDraft?.holder == mac.controller.seat)
        #expect(phone.controller.remoteDraft?.charCount == 7)
        #expect(phone.model.draft.isEmpty)
        #expect(machine.saves == ["previous"])
        #expect(machine.handoffDraft == "pending" && machine.handoffExpectedRevision == revision)
    }

    @Test func handoffAfterAWorkMoveKeepsTheLocalDraft() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        defer { mac.controller.stop() }
        try await until { mac.controller.isAvailable }
        mac.model.draft = "Keep this here"
        machine.owner = "new-owner" // No observation of the move has reached Chat yet.
        let key = TranscriptItemKey(sourceGen: "a", recordLocator: "line:2", partOrdinal: 1)
        await #expect {
            try await mac.controller.handoffReading(at: key)
        } throws: { error in
            (error as? ServerError)?.data["reason"] == .string("moved")
        }
        #expect(machine.handoffMachine == "mini")
        #expect(machine.saves.isEmpty && machine.handoffKey == nil)
        #expect(!mac.controller.isTransferring && mac.model.draft == "Keep this here")
    }

    @Test func openingUsesThePreWatchReceiptTimeAndLiveChangesFollowOnlyOnce() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        defer { mac.controller.stop() }
        try await until { mac.controller.isAvailable }
        let key = ChatItemKey(sourceGen: "a", recordLocator: "line:2", partOrdinal: 1)
        let item = ChatItem(key: key, content: .message(body: ChatText("Visible")))
        let turn = ChatTurn(key: key, conversation: ChatConversation(harness: "codex", agentSessionID: "a"),
                            state: .ended, items: [item])
        let transcript = Reading.available(ChatTranscript(source: .read, turns: [turn]))
        try await mac.controller.handoffReading(at: key) // 1.002 seconds
        #expect(mac.model.readingHandoff == nil)

        let opening = machine.chat("iPhone", receivedAt: Date(timeIntervalSince1970: 1.001))
        defer { opening.controller.stop() }
        opening.model.apply(transcript, receivedAt: Date())
        try await until { opening.controller.isAvailable }
        #expect(opening.model.continuityScrollTarget == .handoffRule(key))

        let later = machine.chat("another install", receivedAt: Date())
        defer { later.controller.stop() }
        later.model.apply(transcript)
        try await until { later.controller.isAvailable }
        #expect(later.model.readingHandoff?.lastReadKey == key)
        #expect(later.model.continuityScrollTarget == nil)
        opening.model.followContinuity(to: .handoffRule(key))
        machine.disconnect()
        try await until { !mac.controller.isAvailable && !opening.controller.isAvailable && !later.controller.isAvailable }
        try machine.restart()
        try await until { mac.controller.isAvailable && opening.controller.isAvailable && later.controller.isAvailable }
        #expect(opening.model.continuityScrollTarget == nil)

        try await mac.controller.handoffReading(at: key)
        try await until { later.model.continuityScrollTarget == .handoffRule(key) }
        try await until { opening.model.continuityScrollTarget == .handoffRule(key) }
    }

    @Test func aLostClaimReplyRecoversOnceFromTheNewHolderReading() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        mac.model.draft = "one draft"
        try await mac.controller.flushDraft()
        try await until { phone.controller.remoteDraft != nil }

        machine.loseNextClaim = true
        await #expect(throws: RegistryQueryError.self) { try await phone.controller.claimDraft() }
        try await until { phone.model.draft == "one draft" && mac.model.draft.isEmpty }
        #expect(machine.claims == [phone.controller.seat, phone.controller.seat])
    }

    @Test(arguments: [false, true])
    func unavailableContinuityAndAnEmptyServerNeverClearLocalText(editedWhileAway: Bool) async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        defer { mac.controller.stop() }
        try await until { mac.controller.isAvailable }
        mac.model.draft = "saved before sleep"
        try await mac.controller.flushDraft()
        machine.disconnect()
        try await until { !mac.controller.isAvailable }
        if editedWhileAway {
            mac.model.draft = "edited offline"
            await #expect(throws: RegistryQueryError.self) { try await mac.controller.flushDraft() }
        }
        let local = editedWhileAway ? "edited offline" : "saved before sleep"
        #expect(machine.saves == ["saved before sleep"])
        #expect(mac.model.draft == local)
        try machine.restart()
        try await until { mac.controller.isAvailable }
        #expect(mac.model.draft == local)
        try await mac.controller.flushDraft()
        // The fresh server checks even an unchanged draft against its durable receipts.
        #expect(machine.saves == ["saved before sleep", local])
    }

    enum Outcome: CaseIterable { case cleared, sent, sentThenRestarted }

    @Test(arguments: Outcome.allCases, [false, true])
    func reconnectAfterClaimClearsOnlyTheConfirmedEdit(outcome: Outcome, editedWhileAway: Bool) async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        let claimGate = AsyncStream<Void>.makeStream()
        defer { claimGate.continuation.finish(); mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }

        mac.model.draft = "original"
        try await mac.controller.flushDraft()
        mac.controller.stop()
        if editedWhileAway { mac.model.draft = "new edit" } // Same length, different text.
        try await until { phone.controller.remoteDraft?.holder == mac.controller.seat }
        // Settle the phone's claim observation before testing the Mac's reconnect.
        machine.claimGate = claimGate.stream
        let claim = Task { try await phone.controller.claimDraft() }
        try await until { phone.controller.continuity?.draft?.holder == phone.controller.seat }
        claimGate.continuation.finish()
        try await claim.value
        let id = try #require(mac.model.draftID)
        #expect(phone.model.draftID == id && phone.model.isDraftConfirmed)
        if outcome == .cleared {
            phone.model.draft = ""
        } else {
            await phone.model.submit { body, request, _ in
                #expect(body == "original" && request == id)
                try machine.send(request)
                return ChatSteerReceipt(steerID: "steer", sentence: "Saved")
            }
        }
        try await phone.controller.flushDraft()
        if outcome == .sentThenRestarted { try machine.restart() }

        mac.controller.start()
        try await until { mac.controller.isAvailable }
        try await mac.controller.flushDraft()
        #expect(mac.model.draft == (editedWhileAway ? "new edit" : ""))
        #expect(mac.model.draftID != id)
        let notice = editedWhileAway ? "An earlier version of this draft was already sent." : "This draft was already sent."
        #expect(mac.model.continuityNotice == (outcome == .cleared ? nil : notice))
        if editedWhileAway {
            try await mac.controller.flushDraft()
            #expect(machine.saves.last == "new edit")
        }
    }

    @Test func firstSeatBackAfterRestartKeepsTheDraftUntilClaimedBack() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        defer { mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        mac.model.draft = "shared"
        let id = try #require(mac.model.draftID)
        try await mac.controller.flushDraft()
        mac.controller.stop()
        try await until { phone.controller.remoteDraft?.id == id }
        try await phone.controller.claimDraft()
        phone.controller.stop()
        try machine.restart()
        phone.controller.start()
        try await until { phone.controller.isAvailable }
        try await phone.controller.flushDraft()
        mac.controller.start()
        try await until { mac.controller.remoteDraft?.id == id }
        #expect(mac.model.draft.isEmpty && mac.model.continuityNotice == nil)
        #expect(mac.controller.continuity?.claimedDraftId == nil)
        try await mac.controller.claimDraft()
        try await until { phone.model.draft.isEmpty }
        #expect(mac.model.draft == "shared" && mac.model.draftID == id && mac.model.isDraftConfirmed)
    }

    @Test(arguments: [false, true])
    func restoringHeldClaimKeepsTheClaimersText(relaunch: Bool) async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let url = directory.appending(path: "draft.json")
        defer {
            mac.controller.stop()
            phone.controller.stop()
            try? FileManager.default.removeItem(at: directory)
        }
        let file = ChatDraftFile(url: url, machineID: nil, sessionID: machine.session, model: phone.model)
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        mac.model.draft = "keep me"
        let id = try #require(mac.model.draftID)
        try await mac.controller.flushDraft()
        try await until { phone.controller.remoteDraft?.id == id }
        try await phone.controller.claimDraft()
        phone.model.beginWaking()
        await phone.model.submit { _, _, _ in
            Issue.record("The send should stay held")
            throw RegistryQueryError("offline")
        }
        try await phone.controller.flushDraft()
        file.flush()
        phone.controller.stop()
        let restored = relaunch ? machine.chat("iPhone") : phone
        defer { restored.controller.stop() }
        let storage: ChatDraftFile
        if relaunch {
            storage = ChatDraftFile(url: url, machineID: nil, sessionID: machine.session, model: restored.model)
        } else {
            storage = file
            restored.model.stopWaitingForMachine()
            restored.controller.start()
        }
        #expect(storage.warning == nil && !restored.model.isDraftConfirmed)
        try await until { restored.controller.isAvailable }
        #expect(restored.controller.continuity?.claimedDraftId == id)
        #expect(restored.model.draft == "keep me" && restored.model.draftID != id)
        try await restored.controller.flushDraft()
        #expect(machine.saves.last == "keep me")
    }

    @Test func claimArrivingBeforeTheSaveReplyClearsOnlyAfterConfirmation() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish(); mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        machine.saveGate = gate.stream
        mac.model.draft = "in flight"
        let save = Task { try await mac.controller.flushDraft() }
        try await until { phone.controller.remoteDraft != nil }
        try await phone.controller.claimDraft()
        try await until { mac.controller.remoteDraft?.holder == phone.controller.seat }
        #expect(mac.model.draft == "in flight")

        gate.continuation.finish()
        try await save.value
        #expect(mac.model.draft.isEmpty)
        #expect(machine.saves == ["in flight"])
    }

    @Test func staleTranscriptPausesDraftWritesEvenWithContinuityStillConnected() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        defer { mac.controller.stop() }
        try await until { mac.controller.isAvailable }
        mac.model.apply(mac.model.reading.failed(.machine("No live transcript")))
        mac.model.draft = "local until live"
        await #expect(throws: RegistryQueryError.self) { try await mac.controller.flushDraft() }
        #expect(machine.saves.isEmpty)
        mac.model.apply(.available(ChatTranscript(source: .read)))
        try await until { machine.saves == ["local until live"] }
    }

    @Test func aRelaunchNeverClaimsItsOwnStaleDraft() async throws {
        let machine = ContinuityMachine()
        let first = machine.chat("Mac")
        defer { first.controller.stop() }
        try await until { first.controller.isAvailable }
        first.model.draft = "already cleared locally"
        try await first.controller.flushDraft()
        first.controller.stop()
        let reopened = machine.chat("Mac")
        defer { reopened.controller.stop() }
        try await until { machine.saves.last == "" }
        #expect(machine.claims.isEmpty && reopened.model.draft.isEmpty)
    }

    @Test(arguments: [false, true], [false, true])
    func lateSaveReplyCannotConfirmANewerEdit(claimed: Bool, lost: Bool) async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        let phone = machine.chat("iPhone")
        let gate = AsyncStream<Void>.makeStream()
        defer { gate.continuation.finish(); mac.controller.stop(); phone.controller.stop() }
        try await until { mac.controller.isAvailable && phone.controller.isAvailable }
        mac.model.draft = "v1"
        let id = try #require(mac.model.draftID)
        machine.saveGate = gate.stream
        machine.loseNextSave = lost
        let save = Task { try await mac.controller.flushDraft() }
        try await until { phone.controller.remoteDraft?.id == id }
        let firstRevision = try #require(phone.controller.remoteDraft?.revision)
        mac.model.draft = "v2"
        if claimed {
            try await phone.controller.claimDraft()
            try await until { mac.controller.remoteDraft?.holder == phone.controller.seat }
        }
        gate.continuation.finish()
        if lost {
            await #expect(throws: RegistryQueryError.self) { try await save.value }
        } else {
            try await save.value
        }
        #expect(mac.model.draft == "v2" && !mac.model.isDraftConfirmed)
        #expect((mac.model.draftID != id) == claimed)
        if !claimed {
            try await mac.controller.flushDraft()
            // Both edits share a draft ID. Wait for the watch to deliver v2
            // before claiming so the v2 frame cannot overtake the claim reply.
            try await until {
                guard let remote = phone.controller.remoteDraft else { return false }
                return remote.id == id && remote.revision != firstRevision
            }
            try await phone.controller.claimDraft()
            #expect(phone.model.draft == "v2")
        }
    }

    @Test func handoffRejectingASpentDraftPreservesUnconfirmedText() async throws {
        let machine = ContinuityMachine()
        let mac = machine.chat("Mac")
        defer { mac.controller.stop() }
        try await until { mac.controller.isAvailable }
        mac.model.draft = "edited"
        let id = try #require(mac.model.draftID)
        try machine.send(id)
        let key = ChatItemKey(sourceGen: "a", recordLocator: "line:2", partOrdinal: 1)
        await #expect(throws: ServerError.self) { try await mac.controller.handoffReading(at: key) }
        #expect(mac.model.draftID != id && mac.model.draft == "edited")
        #expect(mac.model.continuityNotice == "An earlier version of this draft was already sent.")
        try await mac.controller.flushDraft()
        #expect(machine.saves == ["edited"])
    }

    private func until(_ ready: () -> Bool) async throws {
        let deadline = ContinuousClock.now + .seconds(3)
        while !ready() {
            try #require(ContinuousClock.now < deadline, "Continuity update did not arrive")
            try await Task.sleep(for: .milliseconds(5))
        }
    }
}

/// Only the control-connection side effects are faked. Requests still traverse
/// RegistryQuery, and watch frames and replies decode through the real contracts.
@MainActor
final class ContinuityMachine {
    let session = "session_00000000000000000000000000000001"
    let route = WorkId("LOO-12")
    private var streams: [AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.Continuation] = []
    private var holder: ContinuitySeat?
    private var draft = ""
    private var draftID: String?
    private var draftRevision = ""
    private var claimedDraftId: String?
    private var handoffSeat: ContinuitySeat?
    private(set) var handoffKey: TranscriptItemKey?
    private(set) var handoffDraft: String?
    private(set) var handoffExpectedRevision: String?
    private(set) var handoffMachine: String?
    var owner = "mini"
    private(set) var saves: [String] = []
    private(set) var claims: [ContinuitySeat] = []
    var saveGate: AsyncStream<Void>?
    var claimGate: AsyncStream<Void>?
    var loseNextClaim = false
    var loseNextSave = false
    private var handedOffAt = 1001
    private var admitted = Set<String>()

    private func checkDraft(_ id: String?, text: String?) throws {
        #expect((id != nil) == (text?.isEmpty == false))
        if let id, admitted.contains(id) {
            throw ServerError(code: "conflict", failure: .sentence("Sent"), data: .object(["reason": .string("draft_sent")]))
        }
    }

    func query(transcript: ServerSubscriptionUpdate? = nil) -> RegistryQuery {
        let read = ServedRead.sessionContinuity(session: session, task: route)
        return RegistryQuery(operate: { operation in
            try await self.operate(operation)
        }, subscribeRead: { operation in
            let stream = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            let watch = ServerWatch(updates: stream.stream, checkpoint: { _ in }, cancel: { stream.continuation.finish() })
            if case .sessionTranscript = operation, let transcript {
                stream.continuation.yield(transcript)
                return watch
            }
            if case .sessionLiveTail = operation { return watch }
            #expect(operation == read)
            Task { @MainActor in
                self.streams.append(stream.continuation)
                do { stream.continuation.yield(try self.frame()) } catch { Issue.record(error) }
            }
            return watch
        })
    }

    func chat(_ device: String, receivedAt: Date? = nil) -> (model: SessionChatModel, controller: SessionContinuityController) {
        let model = SessionChatModel()
        let query = query()
        model.apply(.available(ChatTranscript(source: .read)), receivedAt: receivedAt)
        let controller = SessionContinuityController(model: model, query: query, session: session, task: route,
                                                     seat: ContinuitySeat(id: device, device: device))
        controller.start()
        return (model, controller)
    }

    func disconnect() {
        for stream in streams { stream.yield(.unavailable(.machine("offline"))) }
    }

    func send(_ id: String) throws {
        admitted.insert(id)
        if claimedDraftId == id { claimedDraftId = nil }
        if draftID == id {
            holder = nil
            draftID = nil
            draft = ""
        }
        try publish()
    }

    func restart() throws {
        holder = nil
        draftID = nil
        draft = ""
        claimedDraftId = nil
        try publish()
    }

    private func operate(_ operation: ServerOperation) async throws -> RawJSON {
        switch operation {
        case .sessionDraftSet(let id, let task, let seat, let text, let draftID, _):
            #expect(id == session && task == route)
            try #require(holder == nil || holder == seat)
            try checkDraft(draftID, text: text)
            saves.append(text)
            holder = text.isEmpty ? nil : seat
            self.draftID = draftID
            draft = text
            draftRevision = UUID().uuidString
            try publish()
            let response = RawJSON(try JSONSerialization.data(withJSONObject: body()))
            if let saveGate { for await _ in saveGate {} }
            if loseNextSave {
                loseNextSave = false
                throw RegistryQueryError("Save reply lost")
            }
            return response
        case .sessionDraftClaim(let id, let task, let seat, _):
            #expect(id == session && task == route)
            _ = try #require(holder)
            claims.append(seat)
            if holder != seat {
                claimedDraftId = draftID
                holder = seat
                draftRevision = UUID().uuidString
            }
            try publish()
            if loseNextClaim {
                loseNextClaim = false
                throw RegistryQueryError("Reply lost")
            }
            let response = RawJSON(try JSONSerialization.data(withJSONObject: ["text": draft, "continuity": body()]))
            if let claimGate { for await _ in claimGate {} }
            return response
        case .sessionReadingHandoff(let id, let task, let seat, let key, let machine, let text, let draftID, let expectedRevision):
            #expect(id == session && task == route)
            try checkDraft(draftID, text: text)
            handoffMachine = machine
            guard machine == owner else {
                throw ServerError(code: "conflict", failure: .sentence("Work moved"), data: .object(["reason": .string("moved")]))
            }
            if text != nil || expectedRevision != nil {
                try #require(expectedRevision == (holder == nil ? nil : draftRevision))
            }
            handoffExpectedRevision = expectedRevision
            handoffDraft = text
            if let text {
                holder = text.isEmpty ? nil : seat
                self.draftID = draftID
                draft = text
                draftRevision = UUID().uuidString
            }
            handoffSeat = seat
            handoffKey = key
            handedOffAt += 1
        default:
            Issue.record("Non-continuity operation on the Chat control connection")
            throw RegistryQueryError("Unexpected operation")
        }
        try publish()
        return RawJSON(try JSONSerialization.data(withJSONObject: body()))
    }

    private func body() -> [String: Any] {
        let draft: Any = holder.map {
            ["id": draftID as Any, "holder": ["id": $0.id, "device": $0.device], "char_count": self.draft.unicodeScalars.count,
             "updated_at": 1001, "revision": draftRevision]
        } as Any? ?? NSNull()
        let handoff: Any
        if let key = handoffKey, let seat = handoffSeat {
            handoff = ["from": ["id": seat.id, "device": seat.device], "handed_off_at": handedOffAt, "last_read_key":
                ["source_gen": key.sourceGen, "record_locator": key.recordLocator, "part_ordinal": key.partOrdinal]]
        } else {
            handoff = NSNull()
        }
        return ["session_id": session, "draft": draft, "handoff": handoff,
                "machine_id": owner, "claimed_draft_id": claimedDraftId as Any? ?? NSNull()]
    }

    private func frame() throws -> ServerSubscriptionUpdate {
        .reading(ReadOutput(try JSONSerialization.data(withJSONObject: [
            "answers": NSNull(), "unavailable": NSNull(), "body": body(), "read_at": NSNull(),
        ])))
    }

    private func publish() throws {
        let frame = try frame()
        for stream in streams { stream.yield(frame) }
    }
}
