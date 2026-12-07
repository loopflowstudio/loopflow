@testable import Loopflow
import Testing
@testable import LoopflowMobile

struct SessionOverviewTests {
    @Test func onlyConversationsHaveCardsAndOnlyOtherMachinesHaveLabels() {
        let paired = "home_51cb3e82fe2448718f0dc552b17e63bd"
        let local = row("local", repository: "one", session: "s-local", machine: paired)
        let remote = row("remote", repository: "one", session: "s-remote", machine: "remote")
        let notStarted = row("no-chat", repository: "one", session: nil, machine: nil)
        let unknown = row("unknown", repository: "two", session: "s-unknown", machine: "unlabelled")
        let repositories = [
            RepositoryTasks(repository: "one", path: "/one", tasks: [local, notStarted, remote]),
            RepositoryTasks(repository: "two", path: "/two", tasks: [unknown]),
        ]
        let cards = SessionOverviewCard.cards(in: repositories, pairedMachine: paired.uppercased(), labels: ["remote": "Workshop"])
        #expect(cards.map(\.row) == [local, remote, unknown])
        #expect(cards.map(\.sessionID) == ["s-local", "s-remote", "s-unknown"])
        #expect(cards.map(\.machine) == [nil, "Workshop", "unlabelled"])
    }

    private func row(_ id: String, repository: String, session: String?, machine: String?) -> WorkViewPlan.Content {
        WorkViewPlan.Content(work: .init(repository: repository, kind: .task, id: id), title: id,
            states: [.working], identifier: nil, workingGroup: nil, graphStep: "review", primarySession: session,
            location: machine.map { .init(machineID: $0, cwd: "/checkout") }, argv: nil, unavailable: [], openChildren: nil)
    }
}
