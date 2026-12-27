import Foundation
@testable import Loopflow
import Testing
@testable import LoopflowMobile

struct AgentCardTests {
    @Test func liveWorkNeedsNoSessionAndOnlyOtherMachinesHaveLabels() throws {
        let paired = "home_51cb3e82fe2448718f0dc552b17e63bd"
        let local = try row(1, session: "s-local", machine: paired)
        let remote = try row(2, session: "s-remote", machine: "remote")
        let notStarted = try row(3, session: nil, machine: paired)
        let unknown = try row(4, session: "s-unknown", machine: "unlabelled")
        let owner = MobileTaskRow(id: WorkId("owner"), title: "Setup", owner: "remote")
        let rows = [local, notStarted, remote, unknown, owner]
        let cards = AgentCard.cards(for: rows, pairedMachine: paired.uppercased(), labels: ["remote": "Workshop"])
        #expect(cards.map(\.row) == rows)
        #expect(cards[1].row.primarySession == nil)
        #expect(cards[1].row.context == "Running.")
        #expect(cards.map(\.machine) == [nil, nil, "Workshop", "unlabelled", "Workshop"])
    }

    @Test func ownerWinsSessionAndWorkspaceSelectionAcrossMachines() throws {
        let remote = try row(1, session: "s-remote", machine: "remote")
        let local = try row(1, session: "s-local", machine: "local")
        let work = MobileTaskRow(id: local.id, title: "Task", owner: "local",
                                 placements: remote.placements + local.placements)
        #expect(work.primarySession == "s-local")
        #expect(work.workspace?.machine == "local")
    }

    private func row(_ number: Int, session: String?, machine: String) throws -> MobileTaskRow {
        let sessions = session.map { #"[{"id":"\#($0)","title":"Chat","state":"detached","availability":null}]"# } ?? "[]"
        let workspace = #"{"id":"ws_0000000000000000000000000000000\#(number)","work_id":null,"repository":"repo_one","path":"/checkout","branch":"b","base_commit":"c","stack_parent_work_id":null,"stack_parent_branch":null,"pull_request":null,"landing":null,"ci_incident":null,"primary_run_id":null,"ended_at":null}"#
        let execution = #"{"work_id":"task_\#(number)","attended":false,"auto":false,"status":"working","failed":false,"primary_run":null,"agent":null,"checkpoints":[],"workspaces":[\#(workspace)],"sessions":\#(sessions),"primary_session_id":null,"sentence":"Running."}"#
        return MobileTaskRow(id: WorkId("task_\(number)"), title: "Task", placements: [
            .init(machine: machine, execution: try JSONDecoder().decode(WorkExecution.self, from: Data(execution.utf8))),
        ])
    }
}
