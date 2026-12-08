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
        let created = try await fixture.json(["work", "create", "--title", "Phone review", "--json"])
        let work = WorkId(try #require((created["task"] as? [String: Any])?["id"] as? String))
        let server = LocalServerFixture(fixture.lf)
        do {
            let location = server.location()
            let fleet = try await ServerClient.read(.machinesState(), location: location)
                .decode([MachineReading<MachineState>].self)
            let machine = try #require(fleet.first?.machine)
            let endpoint = ServerEndpoint.unix(path: try await location.path())
            let client = RemoteMobileClient(
                savedMachine: SavedMachine(endpoint: URL(string: "https://phone-fixture.invalid")!, machineID: machine),
                endpoint: ServerEndpoint(
                    client: ServerClientIdentity(kind: "mobile", platform: "ios", name: "Loopflow", version: "test"),
                    control: endpoint.control, ticketed: endpoint.ticketed
                )
            )
            let feed = MobileReadyFeed()
            let notices = NoticeCenter()
            let open = try await ServerClient.change(
                .workOpen(directory: "/", work: work, watching: true),
                requestID: UUID().uuidString, location: location
            ).result.decode(WorkExecution.self)
            #expect(open.watching && open.status != .ready)
            try await withThrowingTaskGroup(of: Void.self) { group in
                group.addTask { await feed.follow(client) }
                defer { group.cancelAll() }
                try await awaitAtlasChange { feed.reports[machine]?.stateReach.isLive == true }
                #expect(feed.reports[machine]?.state?.works.isEmpty == true)

                _ = try await fixture.run([
                    "work", "admit", work.rawValue, "proof", "--from", "review", "--request-id", UUID().uuidString, "--json",
                ])
                try await awaitAtlasChange {
                    feed.titles[work] == "Phone review"
                        && feed.reports[machine]?.state?.works.contains { $0.workId == work && $0.status == .ready } == true
                }
                let stop = try #require(feed.reports[machine]?.state?.works.first(where: { $0.workId == work })?.checkpoints.first)
                let target = try #require(feed.readyTarget(for: work))
                #expect(target.machine == machine && feed.canReply(to: target))

                let phone = MobileCheckpointReply(target: target)
                await phone.submit("continue", notices: notices) { request, target, id in
                    guard case .sending("continue") = phone.receipt else {
                        Issue.record("The phone should show the choice while the write runs")
                        throw CancellationError()
                    }
                    #expect(request.runStepId == stop.runStepId && request.generation == stop.generation)
                    #expect(target.work == work && target.machine == machine && !id.isEmpty)
                    let invalid = CheckpointReplyRequest(runStepId: request.runStepId, generation: request.generation,
                                                         value: "invalid choice")
                    return try await client.reply(invalid, to: target, requestID: id)
                }
                #expect(phone.receipt == nil)
                #expect(notices.current != nil)
                #expect(feed.canReply(to: target))

                #expect(try await client.checkpointOutcome(target) == .waiting)
                await phone.submit("continue", notices: notices) { request, target, id in
                    guard case .accepted = try await client.reply(request, to: target, requestID: id) else {
                        Issue.record("Expected the server to accept the first reply")
                        throw CancellationError()
                    }
                    return try await ReplySend.checkpoint { throw URLError(.networkConnectionLost) }
                }
                #expect(phone.needsReadback)
                await phone.checkStatus(notices: notices, read: client.checkpointOutcome)
                guard case .recorded(let winning) = phone.receipt else {
                    Issue.record("Expected the phone to read the recorded answer: \(notices.current?.text ?? "No refusal")")
                    return
                }
                #expect(winning.answeredBy == .person)
                #expect(winning.answeredFrom == machine)
                #expect(winning.generation == stop.generation && winning.runStepId == stop.runStepId)
                let secondPhone = MobileCheckpointReply(target: target)
                await secondPhone.submit("continue", notices: notices, reply: client.reply)
                guard case .checkpoint(.alreadyAnswered(let earlier)) = secondPhone.receipt else {
                    Issue.record("Expected the second phone to see the winning reply")
                    return
                }
                #expect(earlier == winning)
                try await awaitAtlasChange {
                    feed.reports[machine]?.state?.works.contains { $0.workId == work } == false
                }
                #expect(!feed.canReply(to: target))
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}
#endif
