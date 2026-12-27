import Testing
import Loopflow

struct WorkScopesTests {
    @Test func stackStartsAtRepositoryAndRestoresAnEmptiedScope() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }
        let works = sample.list.works
        let scopes = WorkScopes(works: works)
        let repo = works[1].id
        let delivery = works[2].id
        let sprint = WorkId("intermediate")
        #expect(scopes.personalRoot == works[0].id)
        #expect(scopes.topLevel.first == repo)
        #expect(scopes.children[delivery] == [sprint, WorkId("working"), WorkId("failed")])
        #expect(scopes.scopePath(nil).isEmpty)
        #expect(scopes.scopePath(sprint) == [repo, delivery, sprint])
        #expect(!scopes.canScope(sprint))
        #expect(scopes.resolvedScope(sprint, at: works[3].id) == sprint)
        #expect(scopes.nearestScope(of: works[3].id) == delivery)
        #expect(scopes.scopeParent(of: repo) == nil)
        #expect(scopes.canScope(WorkId("repo_101")))
    }

    @Test func missingAncestorsAndCyclesDoNotInventBackDestinations() throws {
        let works = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["parent_id"] = records[3]["id"]
        }.list.works
        let scopes = WorkScopes(works: Array(works.dropFirst()))
        let repo = works[1].id
        #expect(scopes.topLevel.contains(repo))
        #expect(scopes.scopePath(repo) == [repo])
        #expect(scopes.scopePath(works[2].id) == [WorkId("intermediate"), works[3].id, works[2].id])
    }
}
