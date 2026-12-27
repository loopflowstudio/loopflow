import Foundation
@testable import Loopflow
import Testing
@testable import LoopflowMobile

struct SessionOverviewTests {
    @Test func onlyConversationsHaveCardsAndOnlyOtherMachinesHaveLabels() throws {
        let paired = "home_51cb3e82fe2448718f0dc552b17e63bd"
        let local = try row(1, session: "s-local", machine: paired)
        let remote = try row(2, session: "s-remote", machine: "remote")
        let notStarted = try row(3, session: nil, machine: paired)
        let unknown = try row(4, session: "s-unknown", machine: "unlabelled")
        let repositories = [
            RepositoryTasks(repository: "one", name: "one", tasks: [local, notStarted, remote]),
            RepositoryTasks(repository: "two", name: "two", tasks: [unknown]),
        ]
        let cards = SessionOverviewCard.cards(in: repositories, pairedMachine: paired.uppercased(), labels: ["remote": "Workshop"])
        #expect(cards.map(\.row) == [local, remote, unknown])
        #expect(cards.map(\.sessionID) == ["s-local", "s-remote", "s-unknown"])
        #expect(cards.map(\.machine) == [nil, "Workshop", "unlabelled"])
    }

    private func row(_ number: Int, session: String?, machine: String) throws -> MobileTaskRow {
        let sessions = session.map { #"[{"id":"\#($0)","title":"Chat","state":"detached","availability":null}]"# } ?? "[]"
        let workspace = #"{"id":"ws_0000000000000000000000000000000\#(number)","work_id":null,"repository":"repo_one","path":"/checkout","branch":"b","base_commit":"c","stack_parent_work_id":null,"stack_parent_branch":null,"pull_request":null,"landing":null,"ci_incident":null,"primary_run_id":null,"ended_at":null}"#
        let execution = #"{"work_id":"task_\#(number)","attended":false,"auto":false,"status":"idle","failed":false,"primary_run":null,"agent":null,"checkpoints":[],"workspaces":[\#(workspace)],"sessions":\#(sessions),"primary_session_id":null,"sentence":"Idle."}"#
        return MobileTaskRow(id: WorkId("task_\(number)"), title: "Task", placements: [
            .init(machine: machine, execution: try JSONDecoder().decode(WorkExecution.self, from: Data(execution.utf8))),
        ])
    }
}
