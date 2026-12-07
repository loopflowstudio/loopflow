import Foundation
import Loopflow
import Testing
@testable import LoopflowMobile

struct SessionOverviewTests {
    @Test func usesTheListPopulationAndDoesNotInventMissingSnippetsOrLabels() throws {
        let local = try row("local", repository: "one", session: "s-local", machine: "paired")
        let remote = try row("remote", repository: "one", session: "s-remote", machine: "remote")
        let notStarted = try row("no-chat", repository: "one", session: nil, machine: nil)
        let unknown = try row("unknown", repository: "two", session: "s-unknown", machine: "unlabelled")
        let repositories = [
            RepositoryTasks(repository: "one", path: "/one", tasks: [local, notStarted, remote]),
            RepositoryTasks(repository: "two", path: "/two", tasks: [unknown]),
        ]
        let receipt = Date(timeIntervalSince1970: 123)
        let cards = SessionOverviewProjection.cards(repositories: repositories, repository: "", pairedMachine: "paired",
            labels: ["remote": "Workshop"], snippets: ["s-local": .live("Working now"), "s-remote": .cached("Earlier", asOf: receipt)])
        #expect(cards.map(\.row) == [local, remote, unknown])
        #expect(cards.map(\.machine) == [nil, "Workshop", "unlabelled"])
        #expect(cards.map(\.snippet) == [.live("Working now"), .cached("Earlier", asOf: receipt), .none])

        let scoped = SessionOverviewProjection.cards(repositories: repositories, repository: "two", pairedMachine: "paired", labels: [:])
        #expect(scoped.map(\.row) == [unknown])
    }

    private func row(_ id: String, repository: String, session: String?, machine: String?) throws -> WorkViewPlan.Content {
        try JSONDecoder().decode(WorkViewPlan.Content.self, from: JSONSerialization.data(withJSONObject: [
            "work": ["repository": repository, "kind": "task", "id": id], "title": id, "states": ["working"],
            "identifier": NSNull(), "location": machine.map { ["machine_id": $0, "cwd": "/checkout"] as Any } ?? NSNull(),
            "argv": NSNull(), "unavailable": [], "working_group": NSNull(), "graph_step": "review",
            "primary_session": session as Any? ?? NSNull(), "open_children": NSNull(),
        ]))
    }
}
