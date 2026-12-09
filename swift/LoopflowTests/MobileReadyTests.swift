import Foundation
import Loopflow
import Testing
@testable import LoopflowMobile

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
        #expect(feed.checkpoint(for: execution.workId) == stop)
        feed.apply([MachineReading(machine: machine, label: "Mini", reading: .cached(at: state.observedAt, value: state))])
        #expect(feed.reports[machine]?.stateReach == .cached(at: state.observedAt))
        #expect(!feed.canReply(to: stop, work: execution.workId, machine: machine))
        #expect(feed.checkpoint(for: execution.workId) == stop)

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
        #expect(feed.checkpoint(for: execution.workId) == nil)
    }
}
