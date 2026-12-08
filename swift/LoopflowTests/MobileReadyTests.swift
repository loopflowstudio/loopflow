import Foundation
import Loopflow
import Testing
@testable import LoopflowMobile
#if os(macOS)
@testable import LoopflowMac
#endif

@MainActor
struct MobileReadyTests {
    @Test func cachedAndUnreachableReportsKeepTheCheckpointWithoutEnablingReply() throws {
        let original = try loadFixtureData("contract_machine_state.json")
        var body = try #require(JSONSerialization.jsonObject(with: original) as? [String: Any])
        var works = try #require(body["works"] as? [[String: Any]])
        var checkpoints = try #require(works[0]["checkpoints"] as? [[String: Any]])
        checkpoints[0]["addressee"] = ["kind": "person"]
        works[0]["checkpoints"] = checkpoints
        works[0]["status"] = "ready"
        body["works"] = works
        let state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
        let execution = try #require(state.works.first)
        let stop = try #require(execution.checkpoints.first)
        let feed = MobileReadyFeed()
        let machine = "mini"

        feed.apply([MachineReading(machine: machine, label: "Mini", reading: .live(value: state))])
        #expect(feed.canReply(to: stop, work: execution.workId, machine: machine))
        feed.apply([MachineReading(machine: machine, label: "Mini", reading: .cached(at: state.observedAt, value: state))])
        #expect(feed.reports[machine]?.stateReach == .cached(at: state.observedAt))
        #expect(!feed.canReply(to: stop, work: execution.workId, machine: machine))

        feed.apply([MachineReading(machine: machine, label: "Mini",
                                   reading: .unreachable(lastSeenAt: nil, reason: "offline"))])
        #expect(feed.reports[machine]?.state == state)
        #expect(feed.reports[machine]?.stateReach.freshness(observedAt: state.observedAt)
            == "\(MachineReport.asOf(state.observedAt)) · unreachable: offline")
        #expect(!feed.canReply(to: stop, work: execution.workId, machine: machine))

        feed.apply([MachineReading(machine: machine, label: "Mini", reading: .live(value: state))])
        feed.markCached()
        #expect(feed.reports[machine]?.stateReach == .cached(at: nil))
        #expect(feed.reports[machine]?.state == state)
        #expect(!feed.canReply(to: stop, work: execution.workId, machine: machine))
        feed.apply([])
        #expect(feed.reports.isEmpty)
    }

    #if os(macOS)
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
                #expect(feed.canReply(to: stop, work: work, machine: machine))

                let phone = MobileCheckpointReply(checkpoint: stop, work: work)
                phone.draft = "invalid choice"
                await phone.submit(phone.draft, notices: notices) { request, target, id in
                    guard case .sending("invalid choice") = phone.receipt else {
                        Issue.record("The phone should show the draft while the write runs")
                        throw CancellationError()
                    }
                    #expect(phone.draft.isEmpty)
                    #expect(request.runStepId == stop.runStepId && request.generation == stop.generation)
                    #expect(target == work && !id.isEmpty)
                    return try await client.reply(request, work: target, requestID: id)
                }
                try #require(phone.draft == "invalid choice", "\(notices.current?.text ?? "No refusal")")
                #expect(phone.receipt == nil)
                #expect(notices.current != nil)
                #expect(feed.canReply(to: stop, work: work, machine: machine))

                let secondPhone = MobileCheckpointReply(checkpoint: stop, work: work)
                secondPhone.draft = "continue"
                await phone.submit("continue", client: client, notices: notices)
                guard case .checkpoint(.accepted(let winning)) = phone.receipt else {
                    Issue.record("Expected the phone to receive the accepted reply: \(notices.current?.text ?? "No refusal")")
                    return
                }
                #expect(winning.answeredBy == .person)
                #expect(winning.answeredFrom == machine)
                #expect(winning.generation == stop.generation && winning.runStepId == stop.runStepId)
                await secondPhone.submit(secondPhone.draft, client: client, notices: notices)
                guard case .checkpoint(.alreadyAnswered(let earlier)) = secondPhone.receipt else {
                    Issue.record("Expected the second phone to see the winning reply")
                    return
                }
                #expect(earlier == winning)
                #expect(secondPhone.draft == "continue")
                try await awaitAtlasChange {
                    feed.reports[machine]?.state?.works.contains { $0.workId == work } == false
                }
                #expect(!feed.canReply(to: stop, work: work, machine: machine))
            }
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
    #endif
}
