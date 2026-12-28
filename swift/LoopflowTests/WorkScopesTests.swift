import Foundation
import Testing
import Loopflow
@testable import LoopflowMac
@testable import LoopflowMobile

struct WorkScopesTests {
    @Test func onlyPersonalRootIsReplacedByItsChildren() throws {
        let works = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["parent_id"] = NSNull()
        }.list.works
        let empty = WorkScopes(works: [works[0]])
        #expect(empty.personalRoot == works[0].id)
        #expect(empty.topLevel.isEmpty)
        let mixed = WorkScopes(works: [works[0], works[1], works[3]])
        #expect(mixed.topLevel == [works[1].id, works[3].id])
        let area = WorkScopes(works: [works[2], works[4]])
        #expect(area.personalRoot == nil)
        #expect(area.topLevel == [works[2].id])
    }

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
        #expect(summary.rollups[task] == nil)
        #expect(branch.open == 4)
        #expect(branch.waiting == 1 && branch.stopped == 1 && branch.failed == 1)
        #expect(branch.working == 0)
        #expect(branch.staleMachines == ["away": cached])
        #expect(branch.strongest?.workId == task)
        #expect(summary.agents(under: repo).map(\.workId) == [task, WorkId("failed")])
        #expect(summary.agents(under: ended).isEmpty)
        #expect(summary.agents(under: works[0].id).isEmpty)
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
            child["kind"] = "task"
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
    @Test func restoredCheckoutMatchesStayVisibleButCannotAuthorizeReconnect() throws {
        let sample = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing, foundAt: ["/work/moved"])
        let state = try #require(sample.machines["away"]?.state)
        let repository = try #require(state.repositories.first?.repositoryId)
        let fleet = FleetState(machines: [.init(machine: "away", label: "Away", reading: .live(value: state))],
                               setAside: try #require(sample.setAside))
        let restored = MobileWorkTree(works: [], fleet: fleet, restored: true)
        #expect(restored.machineLabels == ["away": "Away"])
        #expect(restored.liveMachines.isEmpty)
        #expect(restored.machines["away"]?.stateReach == .cached(at: state.observedAt))
        #expect(restored.machines["away"]?.registration(repository)?.foundAt == ["/work/moved"])

        let live = MobileWorkTree(works: [], fleet: fleet)
        #expect(live.liveMachines == ["away"])
        #expect(live.machines["away"]?.registration(repository)?.foundAt == ["/work/moved"])
    }

    @Test func reviewOwnerRequiresALiveWorkspaceWithinTheReviewScope() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let works = sample.list.works
        let owner = works[3].id
        var state = try loadFixture("contract_machine_state.json")
        var executions = try #require(state["works"] as? [[String: Any]])
        executions[0]["work_id"] = owner.rawValue
        var workspaces = try #require(executions[0]["workspaces"] as? [[String: Any]])
        workspaces[0]["work_id"] = owner.rawValue
        var ended = workspaces[0]
        ended["id"] = "ws_ended"
        ended["ended_at"] = 42
        executions[0]["workspaces"] = workspaces + [ended]
        state["works"] = executions
        let machine = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
        let fleet = FleetState(machines: [.init(machine: "desk", label: "Desk", reading: .live(value: machine)),
                                          .init(machine: "away", label: "Away",
                                                reading: .cached(at: machine.observedAt, value: machine))],
                               setAside: sample.setAside)
        let tree = MobileWorkTree(works: works, fleet: fleet)
        let workspace = try #require(machine.works.first?.workspaces.first?.id)
        let address = WorkspaceAddress(workspace: workspace, machine: "desk")
        #expect(tree.reviewOwner(of: address, in: works[1].id) == owner)
        #expect(tree.reviewOwner(of: address, in: owner) == owner)
        #expect(tree.reviewOwner(of: address, in: WorkId("working")) == nil)
        #expect(tree.reviewOwner(of: .init(workspace: workspace, machine: "away"), in: owner) == nil)
        #expect(tree.reviewOwner(of: .init(workspace: .init(rawValue: "ws_ended"), machine: "desk"), in: owner) == nil)
    }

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
