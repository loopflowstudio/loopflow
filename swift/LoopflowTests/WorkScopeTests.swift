import Foundation
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
struct WorkScopeTests {
    @Test func twoWindowsKeepTheirOwnVisitsAndDecksAcrossSharedUpdates() async throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let directory = URL.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let store = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        let all = store.window()
        let scoped = store.window(for: WorkWindowID())
        let wave = sample.list.works[2].id
        let task = ViewAddress.Place.work(sample.list.works[3].id)
        scoped.setScope(wave)
        scoped.navigate(to: .init(place: task))
        scoped.state.primarySplitRatio = 0.42
        scoped.state.sidebarCollapsed = true
        scoped.state.crewExpanded = true
        all.navigate(to: .init(place: .work(wave)))
        all.step(.back)
        #expect(all.scope == nil && all.canvas == .portfolio && all.canStep(.forward))
        #expect(!all.state.crewExpanded)
        #expect(!all.state.sidebarCollapsed && all.state.primarySplitRatio == nil)
        #expect(scoped.canvas == task && scoped.scope == wave && !scoped.canStep(.forward))
        #expect(all.deck.surfaces !== scoped.deck.surfaces)
        #expect(all.composer(for: task) !== scoped.composer(for: task))
        #expect(store.window(for: scoped.state.id) === scoped)
        await store.preferences.flush()
        let restored = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        #expect(restored.window(for: all.state.id).state == all.state)
        #expect(restored.window(for: scoped.state.id).state == scoped.state)
    }

    @Test func originWinsThenNarrowestScopeThenMostRecentlyKey() async throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        try await withPalette(sample.snapshot) { all, _ in
            let store = all.store
            let repo = store.window(for: WorkWindowID())
            repo.setScope(sample.list.works[1].id)
            let wave = sample.list.works[2].id
            let first = store.window(for: WorkWindowID())
            first.setScope(wave)
            let second = store.window(for: WorkWindowID())
            second.setScope(wave)
            let outside = store.window(for: WorkWindowID())
            outside.setScope(WorkId("repo_101"))
            let task = ViewAddress(place: .work(sample.list.works[3].id))
            store.becameKey(second)
            store.becameKey(repo)
            #expect(store.route(task, from: all) === all)
            #expect(store.route(task, from: outside) === second)
            #expect(outside.scope == WorkId("repo_101") && outside.canvas == .portfolio)
            #expect(second.canvas == task.place && repo.canvas == .portfolio && first.canvas == .portfolio)
            store.becameKey(first)
            let item = try #require(store.projection.waiting.first)
            outside.openWaiting(item)
            #expect(first.canvas == .work(item.work))
            #expect(first.selectedWaitingItem == item.id && first.visitFocus == .checkpoint)
            #expect(outside.selectedWaitingItem == nil)
            WorkAction.search.perform(outside)
            outside.switcher.text = "Orphan plan"
            outside.switcher.commit(in: outside)
            #expect(all.canvas == .portfolio && all.portfolioSearch == "Orphan plan")
            #expect(all.state.portfolioRecords == .allRecords && outside.portfolioSearch.isEmpty)
            store.close(first)
            store.close(second)
            #expect(store.route(task) === repo)
            store.close(all)
            store.becameKey(outside)
            #expect(store.route(.init(place: .work(WorkId("repo_102")))) === outside)
            #expect(outside.scope == nil)
            outside.step(.back)
            #expect(outside.scope == WorkId("repo_101"))
        }
    }

    @Test func restoreBackToFrontAndCloseWithoutLosingTheLastWindow() async throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let directory = URL.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let store = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        let wave = sample.list.works[2].id
        let task = ViewAddress.Place.work(sample.list.works[3].id)
        var opened: [WorkWindowID] = []
        let all = store.sceneAppeared(store.defaultWindowID) { opened.append($0) }
        store.newWindow(scope: wave, selecting: task)
        let selected = store.sceneAppeared(try #require(opened.first)) { _ in }
        WorkAction.newWindow.perform(selected)
        try #require(opened.count == 2 && opened[0] != opened[1])
        let other = store.sceneAppeared(opened[1]) { _ in }
        #expect(selected.canvas == task && selected.scope == wave && !selected.canStep(.back))
        #expect(other.canvas == .portfolio && other.scope == wave && !other.canStep(.back))
        store.becameKey(other)
        store.becameKey(selected)
        selected.noteScroll(74, on: task)
        store.beginQuit()
        store.close(selected)
        store.close(other)
        store.close(all)
        await store.preferences.flush()

        let restored = WorkStore(transport: transport, directory: directory, snapshot: sample.snapshot)
        var requests: [WorkWindowID] = []
        let front = restored.sceneAppeared(restored.defaultWindowID) { requests.append($0) }
        #expect(front.state == selected.state && front.restoringVisit.scrollOffsetY == 74)
        #expect(requests == [all.state.id, other.state.id, selected.state.id])
        let back = restored.sceneAppeared(all.state.id) { _ in }
        let middle = restored.sceneAppeared(other.state.id) { _ in }
        #expect(requests.count == 3)
        restored.close(middle)
        restored.close(back)
        restored.close(front)
        #expect(restored.openWindows.isEmpty)
        let item = try #require(restored.projection.waiting.first)
        restored.openWaiting(item)
        #expect(requests.last == selected.state.id && requests.count == 4)
        let reopened = restored.sceneAppeared(selected.state.id) { _ in }
        #expect(reopened.scope == wave && reopened.selectedWaitingItem == item.id)
        front.state.sidebarCollapsed = true
        await restored.preferences.flush()
        #expect(DesktopPreferencesStore.load(from: directory).windows == [reopened.state])
    }

    @Test func pickerListsLiveScopesAndKeepsTheCurrentSetAsideRepository() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let works = sample.list.works
        let choices = tree.scopeChoices(attended: [], including: nil)
        #expect(choices.prefix(2).map(\.label) == ["studio", "delivery"])
        #expect(choices.prefix(2).map(\.depth) == [0, 1])
        #expect(!choices.contains { $0.id == works[0].id || $0.id == works[3].id })
        #expect(choices.contains { $0.label == "api (north/api)" })
        let hidden = WorkId("repo_old1")
        #expect(!choices.contains { $0.id == hidden })
        let recovered = tree.scopeChoices(attended: [], including: hidden)
        #expect(recovered.contains { $0.id == hidden })
        #expect(tree.windowTitle(for: works[2].id) == "studio › delivery")
        #expect(tree.scopeParent(of: works[2].id) == works[1].id)
        #expect(tree.scopeParent(of: works[1].id) == nil)
        #expect(tree.scopePath(for: .work(works[3].id)).first == works[2].id)
    }

    @Test func scopeFollowsWorkspaceAndSessionBindings() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let wave = sample.list.works[2].id
        let report = try #require(sample.machines["desk"]?.state?.works.first)
        let workspace = try #require(report.workspaces.first)
        let session = try #require(report.sessions.first)
        let path = [wave, sample.list.works[1].id]
        #expect(tree.scopePath(for: .workspace(machineId: "desk", id: workspace.id)) == path)
        #expect(tree.scopePath(for: .session(machineId: "desk", id: session.id)) == path)
        #expect(tree.scopePath(for: .session(machineId: "travel", id: session.id)).isEmpty)
        #expect(tree.scopePath(for: .workspace(machineId: "travel", id: workspace.id)).isEmpty)
    }

    @Test func sidebarListsOnlyTheNearestBranchesAndMarksOneHiddenSelection() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let works = sample.list.works
        let repo = works[1].id
        let wave = works[2].id
        let task = works[3].id
        let index = tree.sidebarEntries(.init(), active: task)
        #expect(index.prefix(4).map(\.title) == ["studio", "delivery", "api (north/api)", "api (south/api)"])
        #expect(index.allSatisfy { tree.isScope($0.work) })
        #expect(index.filter(\.hidesActive).map(\.id) == [wave])
        #expect(!index.contains { $0.id == WorkId("repo_old1") })
        let walks = tree.entryWalks
        #expect(tree.sidebarEntries(.init(), active: wave).allSatisfy { !$0.hidesActive })
        #expect(tree.entryWalks == walks)
        #expect(tree.sidebarEntries(.init(root: repo)).map(\.id) == [wave])
        #expect(tree.sidebarEntries(.init(root: wave, filter: .waiting)).map(\.title) == ["Sprint", "record-run"])
        #expect(tree.sidebarEntries(.init(root: WorkId("repo_offline"))).map(\.title) == ["Held reading"])
    }

    @Test func nestedWaveAppearsOnceAheadOfTasksEvenWhenItsParentTaskIsCollapsed() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let wave = sample.list.works[2].id
        var records = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(sample.list.works)) as? [[String: Any]])
        let nested = try #require(records.firstIndex { $0["id"] as? String == "working" })
        records[nested]["short_name"] = "build"
        records[nested]["parent_id"] = "intermediate"
        let works = try JSONDecoder().decode([Work].self, from: JSONSerialization.data(withJSONObject: records))
        let tree = WorkTreeProjection(works: works, machines: sample.machines)
        let sprint = WorkId("intermediate")
        let index = tree.sidebarEntries(.init(root: wave))
        #expect(index.map(\.title) == ["build", "Sprint", "Verify release notes"])
        #expect(index[1].expanded == false)
        let expanded = tree.sidebarEntries(.init(root: wave, expanded: [sprint]))
        #expect(expanded.map(\.title) == ["build", "Sprint", "record-run", "Verify release notes"])
        #expect(expanded.map(\.depth) == [0, 0, 1, 0])
        #expect(tree.sidebarEntries(.init(root: wave, filter: .working)).map(\.title) == ["build"])
        #expect(tree.crew(of: wave).map(\.value.workId) == [works[3].id, WorkId("failed"), WorkId("working")])
        #expect(tree.crew(of: sprint).isEmpty)
    }

    @Test func crewIncludesLooseTasksAndUsesOnlyTheStrongestLiveReportPerWork() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        var records = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(sample.list.works)) as? [[String: Any]])
        // Turn the Wave into an ordinary parent Task, leaving the Repository without Waves.
        records[2]["short_name"] = NSNull()
        records[2]["tracker"] = NSNull()
        let works = try JSONDecoder().decode([Work].self, from: JSONSerialization.data(withJSONObject: records))
        let tree = WorkTreeProjection(works: works, machines: sample.machines)
        let crew = tree.crew(of: works[1].id)
        #expect(crew.map(\.value.workId) == [works[3].id, WorkId("failed"), WorkId("working")])
        #expect(crew.map(\.value.status) == [.waiting, .stopped, .working])
        #expect(crew.first { $0.value.failed }?.machine == "desk")
        #expect(tree.crew(of: works[2].id).isEmpty)
        #expect(tree.crew(of: WorkId("repo_offline")).isEmpty)
    }

    @Test func waveShowsItsOwnCheckpointEvenWhenItsChildrenAreIdle() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let works = sample.list.works
        let wave = works[2].id
        var machine = try #require(sample.machines["desk"])
        var state = try loadFixture("contract_machine_state.json")
        var report = try #require((state["works"] as? [[String: Any]])?.first)
        report["work_id"] = wave.rawValue
        state["works"] = [report]
        machine.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
        let tree = WorkTreeProjection(works: works, machines: ["desk": machine])
        let row = try #require(tree.sidebarEntries(.init()).first { $0.id == wave })
        #expect(row.execution?.value.workId == wave)
        #expect(row.execution?.value.status == .waiting)
        #expect(row.activity.statusFacts.map(\.text) == ["1 waiting"])
        #expect(row.activity.statusFacts.first?.tone == .warning)
        #expect(tree.activity(in: wave).waiting == 0)
        #expect(tree.crew(of: wave).isEmpty)
        #expect(tree.crew(of: works[1].id).map(\.value.workId) == [wave])
    }

    @Test func scopedRowsShortcutsAndCrumbsStartBelowTheRoot() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let wave = fixture.list.works[2].id
        let task = fixture.list.works[3].id
        try await withPalette(fixture.snapshot) { workWindow, _ in
            let sidebar = WorkSidebarView(window: workWindow)
            try sidebar.inspect().find(button: "delivery").tap()
            #expect(workWindow.scope == nil && workWindow.canvas == .work(wave))
            let picker = try sidebar.inspect().find(ViewType.Picker.self)
            try picker.select(value: Optional(wave))
            #expect(workWindow.scope == wave)
            let rows = workWindow.store.projection.portfolioRows(workWindow.portfolioQuery)
            #expect(rows.map(\.work.title) == ["Sprint", "Stream build logs", "Verify release notes"])
            #expect(rows.allSatisfy { $0.depth == 0 })
            #expect(workWindow.sidebarEntries.map(\.id) == rows.map(\.id))
            WorkAction.numbered[1].perform(workWindow)
            #expect(workWindow.canvas == .work(WorkId("working")))
            workWindow.navigate(to: .init(place: .work(task)))
            workWindow.state.expandedWork = []
            #expect(workWindow.sidebarEntries.first?.hidesActive == true)
            let header = WorkTopBarView(window: workWindow)
            @MainActor func crumbs() -> [String] {
                guard case .runningHead(let trail, _) = header.location else { return [] }
                return trail.map(\.title)
            }
            #expect(crumbs() == ["Sprint"])
            try sidebar.inspect().find(button: "Open “delivery”").tap()
            #expect(workWindow.canvas == .work(wave))
            #expect(crumbs().isEmpty)
            WorkAction.portfolio.perform(workWindow)
            WorkAction.sidebar.perform(workWindow)
            #expect(crumbs() == ["studio", "delivery"])
            WorkAction.sidebar.perform(workWindow)
            try WorkSidebarHeader(window: workWindow).inspect().find(button: "studio").tap()
            #expect(workWindow.scope == fixture.list.works[1].id)
            #expect(workWindow.canvas == .portfolio)
        }
    }

    @Test func scopeAndPlaceTravelTogetherThroughHistoryAndRecentVisits() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let repo = fixture.list.works[1].id
        let wave = fixture.list.works[2].id
        let task = ViewAddress.Place.work(fixture.list.works[3].id)
        try await withPalette(fixture.snapshot) { workWindow, palette in
            workWindow.setScope(repo)
            WorkAction.back.perform(workWindow)
            #expect(workWindow.scope == nil && workWindow.canvas == .portfolio)
            WorkAction.forward.perform(workWindow)
            #expect(workWindow.scope == repo && workWindow.canvas == .portfolio)
            workWindow.navigate(to: .init(place: task))
            workWindow.setScope(wave)
            #expect(workWindow.canvas == task)
            workWindow.navigate(to: .init(place: .work(repo)))
            #expect(workWindow.scope == repo)
            workWindow.step(.back)
            #expect(workWindow.scope == wave && workWindow.canvas == task)
            workWindow.navigate(to: .init(place: .work(WorkId("repo_101"))))
            #expect(workWindow.scope == nil)
            palette.cycle(1, in: workWindow)
            palette.commit(in: workWindow)
            #expect(workWindow.scope == wave && workWindow.canvas == task)
            let data = try JSONEncoder().encode(workWindow.state)
            let saved = try JSONDecoder().decode(WorkWindowState.self, from: data)
            #expect(saved.visits.current.scope == wave)
            workWindow.setScope(WorkId("repo_102"))
            #expect(workWindow.canvas == .portfolio)
            workWindow.store.showAllRecords(from: workWindow, search: "Orphan plan")
            #expect(workWindow.scope == nil && workWindow.portfolioQuery.records == .allRecords)
            workWindow.step(.back)
            #expect(workWindow.scope == WorkId("repo_102"))
            #expect(workWindow.store.projection.setAsideMatchLabel(workWindow.portfolioQuery) == nil)
        }
    }

    @Test func crossingBetweenWavesWidensToTheirRepository() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let workWindow = try #require(fixture.page)
            let tree = workWindow.store.projection
            let task = try #require(tree.workID(for: workWindow.canvas))
            let wave = try #require(tree.scopeParent(of: task))
            let repo = try #require(tree.scopeParent(of: wave))
            let sibling = try #require(tree.children(of: repo).first { $0.id != wave && tree.isScope($0) })
            let target = try #require(tree.children(of: sibling.id).first)
            workWindow.setScope(wave)
            workWindow.navigate(to: .init(place: .work(target.id)))
            #expect(workWindow.scope == repo && workWindow.canvas == .work(target.id))
            workWindow.step(.back)
            #expect(workWindow.scope == wave && workWindow.canvas == .work(task))
        }
    }

    @Test func missingAndEndedScopesResolveWithoutRewritingVisits() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        var works = sample.list.works
        let visit = WorkVisit(canvas: .work(works[3].id), scope: works[2].id)
        let cold = WorkTreeProjection(works: [], machines: [:])
        #expect(cold.resolvedScope(visit.scope, at: visit.canvas) == nil)
        let encoded = try JSONEncoder().encode(works[2])
        var wave = try #require(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        wave["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        works[2] = try JSONDecoder().decode(Work.self, from: JSONSerialization.data(withJSONObject: wave))
        let ended = WorkTreeProjection(works: works, machines: [:])
        #expect(ended.resolvedScope(visit.scope, at: visit.canvas) == works[1].id)
        #expect(sample.tree.resolvedScope(visit.scope, at: visit.canvas) == works[2].id)
    }

    @Test func chipsCountMatchingWorkOnceWithoutContextRowsOrSessionStops() throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let tree = fixture.tree
        let wave = fixture.list.works[2].id
        #expect(tree.activity(in: wave).waiting == 1)
        #expect(tree.activity(in: wave).working == 1)
        #expect(tree.activity(in: nil).working == 2)
        #expect(tree.activity(in: fixture.list.works[3].id).waiting == 0)
        for var query in [PortfolioQuery(root: wave), .init(root: wave, machine: "travel"),
                          .init(root: wave, attendedOnly: true), .init(root: wave, search: "Sprint")] {
            let counts = tree.activity(for: query)
            query.filter = .waiting
            #expect(counts.waiting == tree.portfolioRows(query).count { $0.execution != nil })
            query.filter = .working
            #expect(counts.working == tree.portfolioRows(query).count { $0.execution != nil })
        }
        var machine = try #require(fixture.machines["desk"])
        var state = try loadFixture("contract_machine_state.json")
        var reports = try #require(state["works"] as? [[String: Any]])
        reports[0]["workspaces"] = []
        state["works"] = reports
        machine.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
        let delegated = WorkTreeProjection(works: fixture.list.works, machines: ["desk": machine])
        #expect(delegated.rollups[wave]?.waiting == 1)
        #expect(delegated.activity(in: wave).waiting == 0)
        #expect(delegated.portfolioRows(.init(root: wave, filter: .waiting)).isEmpty)
    }
}
