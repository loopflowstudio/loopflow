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
        let sessions = session.map { #"[{"id":"\#($0)","title":"Chat","state":"detached","availability":null}]"# } ?? "[]"
        let workspace = #"{"id":"ws_0000000000000000000000000000000\#(number)","work_id":null,"repository":"repo_one","path":"/checkout","branch":"b","base_commit":"c","stack_parent_work_id":null,"stack_parent_branch":null,"pull_request":null,"landing":null,"ci_incident":null,"primary_run_id":null,"ended_at":null}"#
        let word = failed ? "Failed" : status.rawValue.capitalized
        let execution = #"{"work_id":"task_\#(number)","attended":false,"auto":false,"status":"\#(status.rawValue)","failed":\#(failed),"status_word":"\#(word)","primary_run":null,"agent":null,"checkpoints":[],"workspaces":[\#(workspace)],"sessions":\#(sessions),"primary_session_id":null,"sentence":"Running."}"#
        return MobileTaskRow(id: WorkId("task_\(number)"), title: "Task", placements: [
            .init(machine: machine, execution: try JSONDecoder().decode(WorkExecution.self, from: Data(execution.utf8))),
        ])
    }
}
