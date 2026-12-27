import Foundation
import Testing
import Loopflow
@testable import LoopflowMac
@testable import LoopflowMobile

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
        #expect(scopes.subtree(of: works[2].id).isEmpty)
        #expect(scopes.subtree(of: works[3].id).isEmpty)
        #expect(scopes.scopePath(repo) == [repo])
        #expect(scopes.scopePath(works[2].id) == [WorkId("intermediate"), works[3].id, works[2].id])
    }

    @Test func summaryKeepsOpenDescendantsAcrossEndedBranchesAndSeparatesCachedReadings() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }
        let works = sample.list.works
        let repo = works[1].id
        let ended = works[2].id
        let task = works[3].id
        let scopes = WorkScopes(works: works + [works[3]])
        let tree = sample.tree
        let cached = UnixSeconds(rawValue: 42)
        let summary: WorkScopes.Summary<WorkExecution> = scopes.summarize { id in
            #expect(id != works[0].id && id != ended)
            if id == WorkId("working") { return .lastKnown(["away": cached]) }
            return tree.execution(for: id).map { .live($0.value) }
        }
        let branch = try #require(summary.rollups[repo])
        #expect(branch.open == 4)
        #expect(branch.waiting == 1 && branch.stopped == 1 && branch.failed == 1)
        #expect(branch.working == 0)
        #expect(branch.staleMachines == ["away": cached])
        #expect(branch.strongest?.workId == task)
        #expect(summary.activeAgents(under: repo).map(\.workId) == [task, WorkId("failed")])
        #expect(summary.activeAgents(under: ended).isEmpty)
        #expect(summary.activeAgents(under: works[0].id).isEmpty)
        #expect(scopes.descendants(of: repo).count == 5)
    }

    @Test func mobileAndDesktopAgreeOnParentsAndLiveDescendants() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { works in
            var project = works[2]
            project["tracker"] = ["provider": "linear", "kind": "project", "external_id": "project",
                                  "identifier": "delivery", "url": NSNull()] as [String: Any]
            works[2] = project
            project["id"] = "empty"
            project["parent_id"] = works[1]["id"]
            works.append(project)
            var child = works[0]
            child["id"] = "subtask"
            child["parent_id"] = works[3]["id"]
            works.append(child)
            child["id"] = "ended"
            child["parent_id"] = "empty"
            child["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
            works.append(child)
        }
        let desktop = sample.tree
        let mobile = try sample.mobileTree()
        for id in mobile.rows.keys {
            let stepsIn = mobile.parentRollup(id) != nil
            #expect(stepsIn == desktop.canScope(id))
            #expect(mobile.agents(under: id).map(\.id) == desktop.agents(under: id).map(\.value.workId))
        }
        let task = sample.list.works[3].id
        #expect(mobile.scopes.canScope(task))
        #expect(!mobile.scopes.canScope(WorkId("empty")))
        #expect(mobile.agents(under: nil).map(\.id) == [task, WorkId("failed"), WorkId("working")])
        #expect(mobile.rows[WorkId("task_old1")] == nil)
        #expect(mobile.rows[WorkId("outside")] == nil)
    }
}

private extension PortfolioFixture {
    func mobileTree() throws -> MobileWorkTree {
        let readings = try machines.map { id, report in
            let state = try #require(report.state)
            return MachineReading<MachineState>(machine: id, label: report.label,
                reading: report.stateReach.isLive ? .live(value: state) : .cached(at: state.observedAt, value: state))
        }
        return MobileWorkTree(works: list.works, fleet: FleetState(machines: readings, setAside: setAside))
    }
}

struct MobileWorkTreeTests {
    @Test(arguments: [true, false])
    func aRepositoryRunAppearsOnlyAboveTheRepository(hasChildren: Bool) throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let repo = hasChildren ? sample.list.works[1].id : WorkId("repo_101")
        let empty = WorkId("repo_102")
        var state = try loadFixture("contract_machine_state.json")
        var executions = try #require(state["works"] as? [[String: Any]])
        executions[0]["work_id"] = repo.rawValue
        state["works"] = executions
        let machine = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
        let fleet = FleetState(machines: [.init(machine: "desk", label: "Desk", reading: .live(value: machine))],
                               setAside: sample.setAside)
        let tree = MobileWorkTree(works: sample.list.works, fleet: fleet)
        #expect(tree.agents(under: nil).map(\.id) == [repo])
        #expect(tree.agents(under: repo).isEmpty)
        #expect(tree.parentRollup(repo)?.strongest?.workId == repo)
        let summary: WorkScopes.Summary<WorkExecution> = tree.scopes.summarize(under: [repo, empty]) { id in
            machine.works.first { $0.workId == id }.map { .live($0) }
        }
        #expect(summary.activeAgents(under: nil).map(\.workId) == [repo])
        #expect(summary.activeAgents(under: repo).isEmpty)
        if hasChildren {
            #expect(summary.rollups[repo]?.strongest?.workId == repo)
        } else {
            #expect(summary.rollups.isEmpty)
        }
        #expect(tree.parentRollup(repo)?.waiting == 1)
        #expect(tree.parentRollup(empty) == MobileWorkTree.Rollup())
        let hidden = FleetState(machines: fleet.machines, setAside: .known(repositories: [repo]))
        let withoutRepo = MobileWorkTree(works: sample.list.works, fleet: hidden)
        #expect(withoutRepo.agents(under: nil).isEmpty)
        #expect(withoutRepo.rows(in: repo).isEmpty)
        #expect(withoutRepo.descendants(of: repo).isEmpty)
        #expect(withoutRepo.parentRollup(repo) == nil)
    }

    @Test func scopeRowsKeepTreeOrderAndRollUpOpenDescendants() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }
        let tree = try sample.mobileTree()
        let repo = sample.list.works[1].id
        let area = sample.list.works[2].id
        #expect(tree.rows(in: nil).first?.repository == repo)
        #expect(tree.rows(in: repo).map(\.id) == [area])
        #expect(tree.rows(in: area).map(\.id) == [WorkId("intermediate"), WorkId("working"), WorkId("failed")])
        #expect(tree.descendants(of: area).filter { $0.belongs(to: .done) }.map(\.id) == [sample.list.works[3].id])
        #expect(tree.rows[WorkId("working")]?.repository == repo)
        let branch = try #require(tree.parentRollup(area))
        #expect(branch.open == 3)
        #expect(branch.strongest?.failed == true)
        #expect(tree.agents(under: repo).map(\.id) == [WorkId("failed"), WorkId("working")])
        #expect(tree.parentRollup(WorkId("intermediate")) == nil)
        #expect(MobileTaskRow(id: WorkId("named"), identifier: "LOO-9", title: "Full title", shortName: "short").displayName == "short")
        #expect(MobileTaskRow(id: WorkId("plain"), identifier: "LOO-9", title: "Full title").displayName == "Full title")
    }
}
