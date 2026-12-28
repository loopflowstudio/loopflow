import Foundation
@testable import Loopflow
import Testing
@testable import LoopflowMobile

@MainActor
struct MobileReadyTests {
    @Test func workTreeOmitsSetAsideSubtreesUntilStandingIsUnknown() throws {
        let data = try JSONSerialization.data(withJSONObject: #require(loadFixture("contract_work.json")["list"]))
        let works = try JSONDecoder().decode(WorkList.self, from: data).works
        let repository = try #require(works.first { $0.isRepository })
        func tree(_ setAside: SetAside) -> MobileWorkTree {
            MobileWorkTree(works: works, fleet: FleetState(machines: [], setAside: setAside))
        }

        let hidden = tree(.known(repositories: [repository.id]))
        #expect(hidden.repositories.isEmpty)
        #expect(hidden.rows.isEmpty)
        let visible = tree(.unknown(sentence: "No reading from Mini"))
        #expect(visible.repositories == [repository.id])
        #expect(visible.rows(in: repository.id).map(\.displayName) == ["delivery"])
        #expect(tree(.known(repositories: [WorkId("repo_elsewhere")])) == visible)
    }

    @Test func filtersUseLiveExecutionEvenWhenATerminalIsAvailable() throws {
        let state = try JSONDecoder().decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
        let execution = try #require(state.works.first)
        #expect(execution.sessions.first?.availability == .available)
        var row = MobileTaskRow(id: execution.workId, title: "Change", placements: [.init(machine: "mini", execution: execution)])
        for status: WorkExecutionStatus in [.idle, .stopped, .waiting, .working] {
            row.placements[0].execution.status = status
            #expect(WorkStatusFilter.allCases.filter(row.belongs).map(\.rawValue) == ["all", status.rawValue])
        }
        row.placements[0].cachedAt = state.observedAt
        #expect(WorkStatusFilter.allCases.filter(row.belongs) == [.all])
        row.placements = []
        #expect(!row.belongs(to: .idle))
        row.ended = true
        #expect(WorkStatusFilter.allCases.filter(row.belongs) == [.done])
    }

    @Test func cachedAndUnreachableReportsKeepTheCheckpointWithoutEnablingReply() throws {
        let feed = phone()
        let target = try open(feed)
        let machine = target.machine
        let state = try #require(feed.reports[machine]?.state)
        #expect(feed.canReply(to: target))
        #expect(feed.readyTarget(for: target.work)?.id == target.id)
        let cachedAt = UnixSeconds(rawValue: state.observedAt.rawValue - 60)
        feed.apply([MachineReading(machine: machine, label: "Mini", reading: .cached(at: cachedAt, value: state))])
        let cached = try #require(feed.reports[machine])
        #expect(cached.stateReach == .cached(at: cachedAt))
        #expect(cached.freshness == MachineReport.asOf(cachedAt))
        #expect(cached.staleness == cached.freshness)
        #expect(!feed.canReply(to: target))
        #expect(feed.readyTarget(for: target.work) == nil)

        feed.apply([MachineReading(machine: machine, label: "Mini",
                                   reading: .unreachable(lastSeenAt: nil, reason: "offline"))])
        let offline = try #require(feed.reports[machine])
        #expect(offline.state == state)
        #expect(offline.freshness == "\(MachineReport.asOf(state.observedAt)) · unreachable: offline")
        #expect(offline.staleness == offline.freshness)
        #expect(!feed.canReply(to: target))

        feed.apply([])
        #expect(feed.reports.isEmpty)
        #expect(feed.readyTarget(for: target.work) == nil)
    }

    @Test func reconnectWaitsForAReadingEvenWhenTheQuestionHasNotChanged() throws {
        let feed = phone()
        let target = try open(feed)
        let state = try #require(feed.reports[target.machine]?.state)
        #expect(feed.canReply(to: target))

        changes.linkLost()
        #expect(feed.reports[target.machine]?.state == state)
        #expect(feed.reports[target.machine]?.stateReach == .cached(at: state.observedAt))
        #expect(feed.readyTarget(for: target.work) == nil)
        #expect(!feed.canReply(to: target))

        changes.linkReturned()
        #expect(feed.reports[target.machine]?.stateReach == .cached(at: state.observedAt))
        #expect(feed.readyTarget(for: target.work) == nil)
        #expect(!feed.canReply(to: target))

        feed.apply([try live()])
        #expect(feed.reports[target.machine]?.stateReach == .live)
        #expect(feed.reports[target.machine]?.freshness == "live")
        #expect(feed.reports[target.machine]?.staleness == nil)
        #expect(feed.readyTarget(for: target.work)?.id == target.id)
        #expect(feed.canReply(to: target))
    }

    private let root = URL.temporaryDirectory.appending(path: UUID().uuidString)
    private var cache: SessionTranscriptCache { SessionTranscriptCache(machineID: "paired", caches: root, support: root) }
    private let notices = NoticeCenter()
    let changes = PendingChanges(send: { _, _ in nil })

    private func phone(submit: @escaping CheckpointReply.Submit = { _, _, _ in
                           Issue.record("Unexpected run.answer")
                           throw CancellationError()
                       },
                       read: @escaping CheckpointReply.Read = { _ in
                           Issue.record("Unexpected checkpoint.get")
                           throw CancellationError()
                       }) -> MobileReadyFeed {
        MobileReadyFeed(cache: cache, notices: notices, changes: changes, submit: submit, read: read)
    }

    private func live(_ generation: Int = 2, removeLand: Bool = false) throws -> MachineReading<MachineState> {
        var body = try loadFixture("contract_machine_state.json")
        var works = try #require(body["works"] as? [[String: Any]])
        var checkpoints = try #require(works[0]["checkpoints"] as? [[String: Any]])
        checkpoints[0]["addressee"] = ["kind": "person"]
        checkpoints[0]["generation"] = generation
        if removeLand { checkpoints[0]["options"] = [["value": "hold", "label": "Keep open"]] }
        works[0]["checkpoints"] = checkpoints
        body["works"] = works
        let state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
        return MachineReading(machine: "mini", label: "Mini", reading: .live(value: state))
    }

    private func open(_ feed: MobileReadyFeed) throws -> WaitingStop {
        feed.apply([try live()])
        let work = try #require(feed.reports["mini"]?.state?.works.first?.workId)
        return try #require(feed.readyTarget(for: work))
    }

    private func winner(_ target: WaitingStop, generation: UInt64? = nil) throws -> CheckpointAnswer {
        try JSONDecoder().decode(CheckpointAnswer.self, from: Data("""
            {"run_step_id":"\(target.id.runStepId.rawValue)","generation":\(generation ?? target.id.generation),
             "answered_at":10,"answered_value":"hold","answered_from":"Studio",
             "answered_by":{"kind":"session","session_id":"reviewer"}}
            """.utf8))
    }

    @Test func departureDuringWaitingReadChecksAgainOnceAndKeepsTheNewQuestionIndependent() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let (gate, release) = AsyncStream<Void>.makeStream()
        var reads: [WaitingStop.ID] = []
        var sends = 0
        let feed = phone(submit: { _, target, _ in
            sends += 1
            #expect(phone().receipt(for: target)?.state == .unconfirmed("land"))
            throw CancellationError()
        }, read: { target in
            reads.append(target.id)
            if reads.count == 1 {
                for await _ in gate {}
                return .waiting
            }
            return .answered(answer: try winner(target))
        })
        let target = try open(feed)
        #expect(target.id != WaitingStop(machine: "mini", work: WorkId("another"), checkpoint: target.checkpoint).id)
        await feed.answer("land", at: target)
        let receipt = try #require(feed.receipt(for: target))
        try await eventually { reads.count == 1 }
        feed.checkStatus(receipt)
        feed.apply([try live(3)])
        feed.apply([try live(3)])
        let next = try #require(feed.readyTarget(for: target.work))
        #expect(feed.canReply(to: next) && !feed.canReply(to: target))
        await feed.answer("hold", at: target)
        release.finish()
        try await eventually { !receipt.isPending }
        #expect(reads == [target.id, target.id] && sends == 1)
        #expect(receipt.sentence == "Recorded answer · Keep open · by Session reviewer from Studio")
        #expect(feed.receipt(for: next) == nil)

        // The result arrived offscreen. Relaunch with an empty Waiting list.
        feed.invalidate()
        let restored = phone(read: { saved in
            #expect(saved.id == target.id && saved.checkpoint == target.checkpoint)
            return .answered(answer: try winner(saved))
        })
        let original = try #require(restored.receipts.first)
        #expect(original.state == .unconfirmed("land"))
        restored.apply([])
        try await eventually { !original.isPending }
        #expect(restored.attemptedLabel(for: original) == "Land")
        restored.presented(original)
        #expect(restored.attemptedLabel(for: original) == "Land")
        #expect(phone().receipts.isEmpty && restored.receipts.count == 1)
        restored.dismiss(original)
        #expect(restored.receipts.isEmpty)
    }

    @Test func checkoutRefusalSurvivesReceiptDismissalUntilAnExplicitRetry() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let error = missingCheckout()
        var attempts = 0
        let feed = phone(submit: { _, target, _ in
            attempts += 1
            if attempts == 1 { throw error }
            return .accepted(answer: try winner(target))
        })
        let target = try open(feed)
        await feed.answer("hold", at: target)
        #expect(attempts == 1 && feed.canReply(to: target))
        #expect(notices.current == nil && feed.receipts.isEmpty && phone().receipts.isEmpty)
        #expect(feed.refusals.entries[target.work]?.refusal == error.checkoutRefusal)
        await feed.answer("hold", at: target)
        #expect(attempts == 2)
        #expect(feed.refusals.entries[target.work]?.refusal == nil)
    }

    @Test func liveChoiceAfterWaitingDoesNotLetARefusalSettleTheFirstAttempt() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        var sends: [String] = []
        var reads = 0
        let feed = phone(submit: { value, _, _ in
            sends.append(value)
            if sends.count == 2 { throw URLError(.networkConnectionLost) }
            throw ServerError(code: "invalid", message: "Choice refused", data: .null)
        }, read: { target in
            reads += 1
            return reads < 3 ? .waiting : .answered(answer: try winner(target))
        })
        let target = try open(feed)
        changes.linkLost()
        await feed.answer("land", at: target)
        changes.linkReturned()
        feed.apply([try live(removeLand: true)])
        await feed.answer("land", at: target)
        feed.apply([try live()])
        await feed.answer("missing", at: target)
        #expect(sends.isEmpty)
        await feed.answer("land", at: target)
        #expect(notices.current?.text == "Choice refused" && feed.receipts.isEmpty && phone().receipts.isEmpty)
        await feed.answer("land", at: target)
        let reply = try #require(feed.receipt(for: target))
        try await eventually { feed.canReply(to: target) }
        #expect(reply.needsReadback && reply.state == .unconfirmed("land"))
        await feed.answer("hold", at: target)
        try await eventually { reads == 2 }
        #expect(phone().receipts.first?.state == .unconfirmed("land"))
        feed.checkStatus(reply)
        try await eventually { !reply.isPending }
        #expect(feed.attemptedLabel(for: reply) == "Land")
        #expect(sends == ["land", "land", "hold"])
        #expect(try reply.state == .recorded(winner(target)))
    }

    @Test func linkReturnRetriesFailedReadbackWithoutAWaitingReport() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        var reads = 0
        let feed = phone(submit: { _, _, _ in throw URLError(.networkConnectionLost) }, read: { target in
            reads += 1
            if reads == 1 { throw URLError(.notConnectedToInternet) }
            return .answered(answer: try winner(target))
        })
        let target = try open(feed)
        await feed.answer("land", at: target)
        let receipt = try #require(feed.receipt(for: target))
        try await eventually { reads == 1 && !receipt.isChecking }
        #expect(receipt.state == .unconfirmed("land"))

        changes.linkLost()
        changes.linkReturned()
        try await eventually { !receipt.isPending }
        #expect(try receipt.state == .recorded(winner(target)))
        #expect(reads == 2)
    }

    @Test func reconnectReadsWhileWriteIsStalledAndDismissalSurvivesTheLateFailure() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let (gate, release) = AsyncStream<Void>.makeStream()
        let feed = phone(submit: { _, _, _ in
            for await _ in gate {}
            throw CancellationError()
        }, read: { target in .answered(answer: try winner(target)) })
        let target = try open(feed)
        let sending = Task { await feed.answer("land", at: target) }
        try await eventually { feed.receipts.first?.state == .sending("land") }
        changes.linkLost()
        changes.linkReturned()
        feed.apply([try live()])
        let receipt = try #require(feed.receipts.first)
        try await eventually { !receipt.isPending }
        feed.dismiss(receipt)
        release.finish()
        await sending.value
        #expect(try receipt.state == .recorded(winner(target)))
        #expect(feed.receipts.isEmpty && phone().receipts.isEmpty)
    }

    @Test func lateWaitingCannotEraseAnAcceptedAnswer() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let (write, finishWrite) = AsyncStream<Void>.makeStream()
        let (read, finishRead) = AsyncStream<Void>.makeStream()
        let feed = phone(submit: { _, target, _ in
            for await _ in write {}
            return .accepted(answer: try winner(target))
        }, read: { _ in
            for await _ in read {}
            return .waiting
        })
        let target = try open(feed)
        let sending = Task { await feed.answer("hold", at: target) }
        try await eventually { feed.receipts.first?.state == .sending("hold") }
        feed.apply([])
        let receipt = try #require(feed.receipts.first)
        try await eventually { receipt.isChecking }
        finishWrite.finish()
        await sending.value
        finishRead.finish()
        try await eventually { !receipt.isChecking }
        #expect(receipt.sentence == "Answered · Keep open · by Session reviewer from Studio")
        #expect(phone().receipts.first?.state == .unconfirmed("hold"))
        feed.presented(receipt)
        #expect(phone().receipts.isEmpty)
    }

    @Test func aFailedLocalSaveNeverDispatchesTheChoice() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let feed = phone()
        let target = try open(feed)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        try Data().write(to: root.appending(path: "Loopflow"))
        await feed.answer("land", at: target)
        #expect(feed.warning != nil && feed.receipts.isEmpty)
        try FileManager.default.removeItem(at: root.appending(path: "Loopflow"))
        feed.retryStorage()
        #expect(feed.warning == nil && feed.canReply(to: target))
    }

    @Test func mismatchedWriteAndReadKeepThePinUntilAnExactTerminalOutcome() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        var reads = 0
        let feed = phone(submit: { _, target, _ in .accepted(answer: try winner(target, generation: 3)) },
                         read: { target in
            reads += 1
            switch reads {
            case 1: return .answered(answer: try winner(target, generation: 1))
            case 2: throw CancellationError()
            default: return .stale
            }
        })
        let target = try open(feed)
        await feed.answer("hold", at: target)
        let receipt = try #require(feed.receipts.first)
        try await eventually { reads == 1 }
        #expect(receipt.needsReadback)
        feed.checkStatus(receipt)
        try await eventually { reads == 2 }
        feed.dismiss(receipt)
        #expect(phone().receipts.first?.needsReadback == true)
        feed.checkPending()
        try await eventually { receipt.state == .noLongerWaiting }
        feed.presented(receipt)
        #expect(phone().receipts.isEmpty)
    }

    @Test func unreadableOrForeignPinsBlockWritesAndForgetInvalidatesCallbacks() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        try cache.save("corrupt", file: .checkpoints)
        let (gate, release) = AsyncStream<Void>.makeStream()
        var sends = 0
        let feed = phone(submit: { _, _, _ in
            sends += 1
            for await _ in gate {}
            throw ServerError(code: "invalid", message: "Late refusal", data: .null)
        })
        let target = try open(feed)
        await feed.answer("land", at: target)
        #expect(feed.warning != nil && sends == 0)
        #expect(try cache.load(String.self, file: .checkpoints) == "corrupt")
        try cache.forget()
        feed.retryStorage()
        let sending = Task { await feed.answer("land", at: target) }
        try await eventually { sends == 1 }
        let foreign = SessionTranscriptCache(machineID: "../other", caches: root, support: root)
        try FileManager.default.copyItem(at: cache.draftDirectory, to: foreign.draftDirectory)
        let other = MobileReadyFeed(cache: foreign, notices: notices, changes: changes,
                                    submit: { _, _, _ in throw CancellationError() }, read: { _ in .waiting })
        #expect(other.receipts.isEmpty && other.warning != nil)
        feed.invalidate()
        try cache.forget()
        release.finish()
        await sending.value
        #expect(notices.current == nil && feed.receipts.isEmpty)
        #expect(!FileManager.default.fileExists(atPath: cache.draftDirectory.path))
    }
}
