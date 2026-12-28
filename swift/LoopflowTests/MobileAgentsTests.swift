import Foundation
@testable import Loopflow
@testable import LoopflowDesign
import Testing
@testable import LoopflowMobile

struct MobileAgentsTests {
    @Test func jumpTargetsTheRowContainingTheActiveTileOrTheHeading() throws {
        let agents = try (1...4).map { try row($0, session: nil, machine: "local") }
        #expect(agents.agentJumpTarget(active: "task_3", columns: 2) == .tiles(2))
        #expect(agents.agentJumpTarget(active: "task_4", columns: 2) == .tiles(2))
        #expect(agents.agentJumpTarget(active: "task_4", columns: 1) == .tiles(3))
        #expect(agents.agentJumpTarget(active: "idle", columns: 2) == .heading)
        #expect(agents.agentJumpTarget(active: nil, columns: 2) == .heading)
    }

    @Test func onlyLiveWorkingRowsShowTheStepAgent() throws {
        let attendance = try JSONDecoder().decode(WorkAttendance.self, from: loadFixtureData("contract_work_attendance.json"))
        let execution = attendance.execution
        let live = MobileTaskRow(id: execution.workId, title: "Task",
                                 placements: [.init(machine: "local", execution: execution)])
        #expect(live.agentLabel == "Codex · gpt-6.2-sol")
        #expect(try row(1, session: "chat", machine: "local").agentLabel == nil)

        // A pending pause can change the status before the next Machine reading.
        for status in [WorkExecutionStatus.stopped, .waiting, .idle] {
            var changed = live
            changed.placements[0].execution.status = status
            #expect(changed.agentLabel == nil)
        }
        var cached = live
        cached.placements[0].cachedAt = UnixSeconds(rawValue: 100)
        #expect(cached.agentLabel == nil)
        let unread = MobileTaskRow(id: live.id, title: live.title, placements: live.placements, unread: "Offline")
        #expect(unread.agentLabel == nil)
        var ended = live
        ended.ended = true
        #expect(ended.agentLabel == nil)
    }

    @Test func onlyOtherMachinesHaveLabels() throws {
        let paired = "home_51cb3e82fe2448718f0dc552b17e63bd"
        let local = try row(1, session: "s-local", machine: paired)
        let remote = try row(2, session: "s-remote", machine: "remote")
        let notStarted = try row(3, session: nil, machine: paired)
        let unknown = try row(4, session: "s-unknown", machine: "unlabelled")
        let owner = MobileTaskRow(id: WorkId("owner"), title: "Setup", owner: "remote")
        let rows = [local, notStarted, remote, unknown, owner]
        let labels = rows.map { $0.agentMachineLabel(pairedMachine: paired.uppercased(), labels: ["remote": "Workshop"]) }
        #expect(labels == [nil, nil, "Workshop", "unlabelled", "Workshop"])
    }

    @Test func agentRowsUseTheExecutionMarkAndItsTone() throws {
        let cases: [(WorkExecutionStatus, Bool, StatusDot.Mark, WorkTone?)] = [
            (.waiting, false, .filled(.warning), .warning),
            (.stopped, true, .filled(.failure), .failure),
            (.working, false, .hollow, nil),
            (.stopped, false, .muted, nil),
            (.idle, false, .none, nil),
        ]
        for (state, failed, mark, tone) in cases {
            let task = try row(1, session: nil, machine: "local", status: state, failed: failed)
            let execution = try #require(task.visibleExecution)
            #expect(execution.statusMark == mark)
            #expect(execution.statusMark.tone == tone)
            if state == .idle {
                #expect(task.status == nil)
            } else {
                #expect(task.status?.mark == execution.statusMark)
                #expect(task.status?.tone == tone)
            }
        }
    }

    @Test func pendingAndUnavailableRowsLeaveTheMarkEmpty() throws {
        let live = try row(1, session: nil, machine: "local")
        let unread = MobileTaskRow(id: live.id, title: live.title, placements: live.placements, unread: "Offline")
        let unavailable = try #require(unread.status)
        let pending = TaskRowStatus.pending("Starting")
        let refused = TaskRowStatus.pending("Refused", reason: "Start refused")
        #expect(unavailable.mark == .none)
        #expect(unavailable.tone == nil)
        #expect(pending.mark == .none)
        #expect(pending.tone == nil)
        #expect(refused.mark == .none)
        #expect(refused.tone == .warning)
    }

    @Test func headingCountsEachTileOnceAndSeparatesFailuresFromOtherStops() throws {
        let rows = try [
            row(1, session: nil, machine: "local", status: .stopped),
            row(2, session: "chat", machine: "remote"),
            row(3, session: nil, machine: "remote", status: .stopped, failed: true),
            row(4, session: nil, machine: "local", status: .waiting),
            row(5, session: nil, machine: "local", status: .waiting),
        ]
        let facts = rows.agentStatusFacts
        #expect(rows[2].status?.word == "Failed")
        #expect(rows[2].status?.mark == .filled(.failure))
        #expect(rows[2].status?.tone == .failure)
        #expect(facts.map(\.text) == ["2 waiting", "1 failed", "1 working", "1 stopped"])
        #expect(facts.map(\.tone) == [.warning, .failure, nil, nil])
        #expect([rows[2]].agentStatusFacts.map(\.text) == ["1 failed"])
    }

    @Test func ownerWinsSessionAndWorkspaceSelectionAcrossMachines() throws {
        let remote = try row(1, session: "s-remote", machine: "remote")
        let local = try row(1, session: "s-local", machine: "local")
        let work = MobileTaskRow(id: local.id, title: "Task", owner: "local",
                                 placements: remote.placements + local.placements)
        #expect(work.primarySession == "s-local")
        #expect(work.workspace?.machine == "local")
    }

    private func row(_ number: Int, session: String?, machine: String,
                     status: WorkExecutionStatus = .working, failed: Bool = false) throws -> MobileTaskRow {
        let attendance = try loadFixture("contract_work_attendance.json")
        var fields = try #require(attendance["execution"] as? [String: Any])
        fields["work_id"] = "task_\(number)"
        var workspaces = try #require(fields["workspaces"] as? [[String: Any]])
        workspaces[0]["work_id"] = fields["work_id"]
        fields["workspaces"] = workspaces
        fields["primary_run"] = NSNull()
        fields["agent"] = NSNull()
        fields["sessions"] = session.map {
            [["id": $0, "title": "Chat", "state": "detached", "availability": NSNull()] as [String: Any]]
        } ?? []
        fields.setExecutionStatus(status, failed: failed)
        let execution = try JSONDecoder().decode(WorkExecution.self, from: JSONSerialization.data(withJSONObject: fields))
        return MobileTaskRow(id: execution.workId, title: "Task", placements: [.init(machine: machine, execution: execution)])
    }
}
