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
            return MachineReading<MachineState>(machine: id, label: report.name,
                reading: report.stateReach.isLive ? .live(value: state) : .cached(at: state.observedAt, value: state))
        }
        return MobileWorkTree(works: list.works, fleet: FleetState(machines: readings, setAside: setAside))
    }
}

struct MobileWorkTreeTests {
    private func machineState(observedAt: Int64? = nil, edit: (inout [String: Any]) throws -> Void) throws -> MachineState {
        var state = try loadFixture("contract_machine_state.json")
        if let observedAt { state["observed_at"] = observedAt }
        var executions = try #require(state["works"] as? [[String: Any]])
        try edit(&executions[0])
        state["works"] = executions
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
    }

    @Test func turnPatchesStayOnTheSessionMachineEvenWhenWorkLivesElsewhere() throws {
        let owner = try machineState { $0["sessions"] = [] }.works[0]
        let peer = try machineState { $0["workspaces"] = [] }.works[0]
        let session = try #require(peer.sessions.first)
        var row = MobileWorkRow(id: owner.workId, title: "Review", owner: "desk", placements: [
            .init(machine: "desk", execution: owner), .init(machine: "mini", execution: peer)
        ])
        let unbound = WorkspaceAddress(workspace: try #require(session.workspaceId), machine: "mini")
        #expect(row.checkout?.machine == "desk")
        #expect(row.turnCheckout(for: session.id, listed: nil) == unbound)
        #expect(row.turnCheckout(for: "headless", listed: unbound) == unbound)

        let outside = try machineState { execution in
            execution["workspaces"] = []
            var sessions = try #require(execution["sessions"] as? [[String: Any]])
            sessions[0]["workspace_id"] = NSNull()
            execution["sessions"] = sessions
        }.works[0]
        row.placements[1] = .init(machine: "mini", execution: outside)
        #expect(row.turnCheckout(for: session.id, listed: nil) == nil)
        #expect(row.turnCheckout(for: "saved", listed: nil) == row.checkout)
    }

    @Test func unnamedDestinationIsThePairedMachine() throws {
        let sample = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing)
        let state = try #require(sample.machines["away"]?.state)
        let fleet = FleetState(machines: [.init(machine: "away", label: nil, reading: .live(value: state))],
                               setAside: try #require(sample.setAside))
        let tree = MobileWorkTree(works: try #require(sample.work).works, fleet: fleet)
        let destination = try #require(tree.destinations(on: "away"))
        #expect(destination.name == nil)
        #expect(destination.machineName == "the paired Machine")
    }

    @Test func restoredCheckoutMatchesStayVisibleButCannotAuthorizeReconnect() throws {
        let sample = try PortfolioFixture.checkouts(local: .current, peer: .checkoutMissing, foundAt: ["/work/moved"])
        let state = try #require(sample.machines["away"]?.state)
        let repository = try #require(state.repositories.first?.repositoryId)
        let fleet = FleetState(machines: [.init(machine: "away", label: "Away", reading: .live(value: state))],
                               setAside: try #require(sample.setAside))
        let live = MobileWorkTree(works: try #require(sample.work).works, fleet: fleet)
        let restored = live.cached
        #expect(restored.destinations(on: "away")?.live == false)
        #expect(restored.destinations(on: "away")?.machineName == "Away")
        #expect(restored.machines["away"]?.stateReach == .cached)
        #expect(restored.machines["away"]?.registration(repository)?.foundAt == ["/work/moved"])

        #expect(live.destinations(on: "away")?.live == true)
        #expect(live.machines["away"]?.stateReach == .live)
        #expect(live.machines["away"]?.registration(repository)?.foundAt == ["/work/moved"])
    }

    @Test func cachingKeepsOwnerFirstAndOnlyLiveRunsCanBePaused() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            var owner = try #require(records[3]["owner"] as? [String: Any])
            owner["machine_id"] = "desk"
            records[3]["owner"] = owner
            owner["machine_id"] = "away"
            records[4]["owner"] = owner
        }
        let works = sample.list.works
        let desk = try #require(sample.machines["desk"]?.state)
        let peer = try machineState(observedAt: desk.observedAt.rawValue + 60) { execution in
            execution["primary_run"] = ["id": "run_peer", "state": "running", "current_step_id": NSNull()] as [String: Any]
            execution.setExecutionStatus(.working)
            execution["checkpoints"] = []
        }
        let fleet = FleetState(machines: [
            .init(machine: "travel", label: "Travel", reading: .live(value: peer)),
            .init(machine: "desk", label: "Desk", reading: .cached(at: desk.observedAt, value: desk)),
            .init(machine: "mini", label: "Mini", reading: .live(value: peer)),
            .init(machine: "away", label: "Away", reading: .unreachable(lastSeenAt: nil, reason: "Offline")),
        ], setAside: sample.setAside)
        let tree = MobileWorkTree(works: works, fleet: fleet)
        let row = try #require(tree.rows[works[3].id])
        #expect(row.primaryRun?.machine == "desk")
        #expect(row.runningRun?.machine == "travel")
        #expect(row.state == .working)

        let cached = tree.cached
        let saved = try #require(cached.rows[row.id])
        #expect(saved.placements.map(\.machine) == ["desk", "travel", "mini"])
        #expect(saved.placements.map(\.cachedAt) == [desk.observedAt, peer.observedAt, peer.observedAt])
        #expect(saved.primaryRun?.status == row.primaryRun?.status)
        #expect(saved.runningRun == nil)
        #expect(saved.state == nil)
        #expect(saved.unread == MachineReport.asOf(peer.observedAt))
        #expect(cached.rows[works[4].id]?.unread == "Offline")
        #expect(cached.machines == tree.machines.mapValues(\.cached))
        #expect(cached.cached == cached)
    }

    @Test(arguments: [WorkExecutionStatus.waiting, .working, .stopped], [false, true])
    func reviewMarksOnlyPagesWithAWaitingStop(status: WorkExecutionStatus, sharedPage: Bool) throws {
        let machine = try machineState { execution in
            execution.setExecutionStatus(status)
            let session = try #require((execution["checkpoints"] as? [[String: Any]])?.first)
            var person = session
            person["stop_id"] = "stop_person"
            person["run_step_id"] = "step_person"
            person["addressee"] = ["kind": "person"]
            var sessionOnly = session
            sessionOnly["stop_id"] = "stop_session"
            sessionOnly["run_step_id"] = "step_session"
            sessionOnly["page_path"] = ".lf/scratch/session.html"
            execution["checkpoints"] = sharedPage ? [person, session, sessionOnly] : [person, sessionOnly]
        }
        let execution = try #require(machine.works.first)
        var review = ReviewCheckpoints()
        review.add(from: execution, machine: "desk", title: nil)
        #expect(Set(review.pages.map(\.path)) == [".lf/scratch/review.html", ".lf/scratch/session.html"])
        let page = try #require(review.pages.first { $0.path == ".lf/scratch/review.html" })
        #expect(review.waiting == (status == .waiting ? [page.id] : []))
        #expect(review.waiting.isEmpty == execution.waitingStops(on: "desk").isEmpty)
    }

    @Test(arguments: [true, false])
    func reviewTargetsOnlyTheLiveWorkspaceHostingTheCheckpoint(hostEnded: Bool) throws {
        let machine = try machineState { execution in
            execution.setExecutionStatus(.waiting)
            var checkpoint = try #require((execution["checkpoints"] as? [[String: Any]])?.first)
            checkpoint["addressee"] = ["kind": "person"]
            execution["checkpoints"] = [checkpoint]
            var host = try #require((execution["workspaces"] as? [[String: Any]])?.first)
            var sibling = host
            sibling["id"] = "ws_sibling"
            sibling["primary_run_id"] = "run_other"
            if hostEnded { host["ended_at"] = 42 }
            execution["workspaces"] = [sibling, host]
        }
        let execution = try #require(machine.works.first)
        let host = try #require(execution.workspaces.last)
        let target = ViewAddress.Target.page(machineId: "desk", workspace: host.id, path: ".lf/scratch/review.html")
        var review = ReviewCheckpoints()
        review.add(from: execution, machine: "desk", title: nil)
        #expect(review.pages.map(\.id) == (hostEnded ? [] : [target]))
        #expect(review.waiting == (hostEnded ? [] : [target]))
    }

    @Test func reviewOwnerRequiresALiveWorkspaceWithinTheReviewScope() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let works = sample.list.works
        let owner = works[3].id
        let machine = try machineState { execution in
            let workspaces = try #require(execution["workspaces"] as? [[String: Any]])
            var ended = workspaces[0]
            ended["id"] = "ws_ended"
            ended["ended_at"] = 42
            execution["workspaces"] = workspaces + [ended]
        }
        let fleet = FleetState(machines: [.init(machine: "desk", label: "Desk", reading: .live(value: machine)),
                                          .init(machine: "away", label: "Away",
                                                reading: .cached(at: machine.observedAt, value: machine))],
                               setAside: sample.setAside)
        let tree = MobileWorkTree(works: works, fleet: fleet)
        let workspace = try #require(machine.works.first?.workspaces.first?.id)
        let address = WorkspaceAddress(workspace: workspace, machine: "desk")
        #expect(tree.reviewOwner(of: address, in: works[1].id) == owner)
        #expect(tree.reviewOwner(of: address, in: owner) == owner)
        #expect(tree.cached.reviewOwner(of: address, in: owner) == nil)
        let live = tree.reviewCheckpoints(in: owner)
        #expect(live.pages.map(\.address) == [address])
        #expect(live.waiting.isEmpty)
        let cached = tree.cached.reviewCheckpoints(in: owner)
        #expect(cached.pages.isEmpty)
        #expect(cached.waiting.isEmpty)
        #expect(tree.reviewOwner(of: address, in: WorkId("working")) == nil)
        #expect(tree.reviewOwner(of: .init(workspace: workspace, machine: "away"), in: owner) == nil)
        #expect(tree.reviewOwner(of: .init(workspace: .init(rawValue: "ws_ended"), machine: "desk"), in: owner) == nil)
    }

    @Test(arguments: [true, false])
    func aRepositoryRunAppearsOnlyAboveTheRepository(hasChildren: Bool) throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let repo = hasChildren ? sample.list.works[1].id : WorkId("repo_101")
        let empty = WorkId("repo_102")
        let machine = try machineState { $0["work_id"] = repo.rawValue }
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
        let cached = tree.cached
        #expect(cached.parentRollup(area)?.open == branch.open)
        #expect(cached.parentRollup(area)?.strongest == nil)
        #expect(cached.agents(under: repo).isEmpty)
        #expect(branch.strongest?.failed == true)
        #expect(tree.agents(under: repo).map(\.id) == [WorkId("failed"), WorkId("working")])
        #expect(tree.parentRollup(WorkId("intermediate")) == nil)
        #expect(MobileWorkRow(id: WorkId("named"), identifier: "LOO-9", title: "Full title", shortName: "short").displayName == "short")
        #expect(MobileWorkRow(id: WorkId("plain"), identifier: "LOO-9", title: "Full title").displayName == "Full title")
    }
}
