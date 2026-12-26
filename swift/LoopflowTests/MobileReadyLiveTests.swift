#if os(macOS)
import Foundation
import Loopflow
import Testing
@testable import LoopflowMobile
@testable import LoopflowMac

extension MobileReadyTests {
    @Test(.timeLimit(.minutes(1)))
    func phoneReadyReceivesAndAnswersAnExactCheckpoint() async throws {
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        try Data("- breakpoint: review\n- breakpoint: verify\n".utf8)
            .write(to: fixture.repo.appending(path: ".lf/graphs/proof.yaml"))
        _ = try await fixture.run(["commit", "-am", "Wait again after review"], executable: "/usr/bin/git")
        let created = try await fixture.json(["work", "create", "--title", "Phone review", "--json"])
        let work = WorkId(try #require((created["task"] as? [String: Any])?["id"] as? String))
        let server = LocalServerFixture(fixture.lf)
        do {
            let location = server.location()
            let fleet = try await ServerClient.read(.machinesState(), location: location)
                .decode(FleetState.self)
            let machine = try #require(fleet.machines.first?.machine)
            let endpoint = ServerEndpoint.unix(path: try await location.path())
            let client = RemoteMobileClient(
                savedMachine: SavedMachine(endpoint: URL(string: "https://phone-fixture.invalid")!, machineID: machine),
                endpoint: ServerEndpoint(
                    client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
                    control: endpoint.control, ticketed: endpoint.ticketed
                )
            )
            let notices = NoticeCenter()
            let cache = SessionTranscriptCache(machineID: machine, caches: fixture.root, support: fixture.root)
            let changes = PendingChanges(send: { _, _ in nil })
            var results: [CheckpointReplyResult] = []
            var writes = 0
            let feed = MobileReadyFeed(cache: cache, notices: notices, connected: { changes.link == .connected }, submit: {
                value, target, id in
                writes += 1
                #expect(target.work == work && target.machine == machine && !id.isEmpty)
                if writes == 1 {
                    return try await client.reply("invalid choice", to: target, requestID: id)
                }
                // Race two connections at the same stop. Neither response reaches the phone.
                changes.linkLost()
                async let phone = client.reply(value, to: target, requestID: id)
                async let other = ServerClient.change(
                    .runAnswer(work: work, reply: target.answerRequest(value), machine: machine),
                    requestID: UUID().uuidString, location: location
                ).result.decode(CheckpointReplyResult.self)
                results = try await [phone, other]
                throw URLError(.networkConnectionLost)
            }, read: { _ in
                Issue.record("The disconnected phone tried to read")
                throw CancellationError()
            })
            let open = try await ServerClient.change(
                .workAttend(work: work, attended: true, machine: nil),
                requestID: UUID().uuidString, location: location
            ).result.decode(WorkAttendance.self).execution
            #expect(open.attended && open.status != .waiting)
            _ = try await fixture.run([
                "work", "admit", work.rawValue, "proof", "--from", "review", "--request-id", UUID().uuidString, "--json",
            ])
            let works = try await client.query.works()
            #expect(works.first { $0.id == work }?.title == "Phone review")
            // Admission has committed the first stop before it returns.
            feed.apply(try await client.query.machineStates())
            let target = try #require(feed.readyTarget(for: work))
            #expect(target.machine == machine && feed.canReply(to: target))
            await feed.answer("continue", at: target)
            #expect(feed.receipts.isEmpty && notices.current != nil && feed.canReply(to: target))
            #expect(try await client.checkpointOutcome(target) == .waiting)
            await feed.answer("continue", at: target)
            #expect(feed.receipt(for: target)?.state == .unconfirmed("continue"))
            let winning = try #require(results.compactMap { result -> CheckpointAnswer? in
                if case .accepted(let answer) = result { return answer }
                return nil
            }.first)
            #expect(results.contains(.alreadyAnswered(answer: winning)))
            #expect(winning.answeredBy == .person && winning.answeredFrom == machine)
            #expect(winning.generation == target.id.generation && winning.runStepId == target.id.runStepId)
            feed.invalidate()

            let recoveryNotices = NoticeCenter()
            let restored = MobileReadyFeed(cache: cache, notices: recoveryNotices, connected: { true }, submit: { _, _, _ in
                Issue.record("Recovery must never send an answer")
                throw CancellationError()
            }, read: { saved in
                #expect(saved.id == target.id)
                let outcome = try await client.checkpointOutcome(saved)
                guard case .answered = outcome else {
                    throw RegistryQueryError("The accepted checkpoint answer was missing on readback.")
                }
                return outcome
            })
            let receipt = try #require(restored.receipt(for: target))
            #expect(receipt.target.checkpoint == target.checkpoint)
            // The reply starts a carrier that still has to reach the next stop.
            let watch = client.observe(.machinesState(status: [.waiting]))
            defer { watch.cancel() }
            for try await reading in watch.updates {
                let fleet = try reading.decode(SubscriptionFrame<FleetState>.self)
                if let state = fleet.body { restored.apply(state.machines) }
                if let stop = restored.readyTarget(for: work), stop.id != target.id { break }
            }
            let next = try #require(restored.readyTarget(for: work))
            try #require(next.id != target.id)
            try await awaitWorkChange { !receipt.isPending || recoveryNotices.current != nil }
            #expect(receipt.state == .recorded(winning))
            #expect(restored.canReply(to: next) && !restored.canReply(to: target))
            await restored.answer("continue", at: target)
            #expect(try await client.checkpointOutcome(next) == .waiting)
            let run = try await client.query.runShow(target.checkpoint.runId, work: work, machine: machine)
            #expect(run.steps.map(\.name) == ["review", "verify"])
            #expect(writes == 2)
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}
#endif
