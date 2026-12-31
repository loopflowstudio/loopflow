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
        scoped.state.agentsExpanded = true
        all.navigate(to: .init(place: .work(wave)))
        all.step(.back)
        #expect(all.scope == nil && all.canvas == .portfolio && all.canStep(.forward))
        #expect(!all.state.agentsExpanded)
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
        #expect(tree.scopePath(for: .work(works[3].id)) == [works[3].id, WorkId("intermediate"), works[2].id, works[1].id])
    }

    @Test func scopeFollowsWorkspaceAndSessionBindings() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let wave = sample.list.works[2].id
        let report = try #require(sample.machines["desk"]?.state?.works.first)
        let workspace = try #require(report.workspaces.first)
        let session = try #require(report.sessions.first)
        let path = [report.workId, WorkId("intermediate"), wave, sample.list.works[1].id]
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
        let index = tree.sidebarEntries(.init())
        #expect(index.prefix(4).map(\.title) == ["studio", "delivery", "api (north/api)", "api (south/api)"])
        #expect(index.allSatisfy { tree.canScope($0.id) && $0.expanded == nil })
        #expect(tree.sidebarAncestor(of: task, in: .init()) == wave)
        #expect(!index.contains { $0.id == WorkId("repo_old1") })
        let walks = tree.entryWalks
        #expect(tree.sidebarAncestor(of: wave, in: .init()) == nil)
        #expect(tree.entryWalks == walks)
        #expect(tree.sidebarEntries(.init(root: repo)).map(\.id) == [wave])
        #expect(tree.sidebarEntries(.init(root: wave, filter: .waiting)).map(\.title) == ["Sprint", "record-run"])
        #expect(tree.sidebarEntries(.init(root: WorkId("repo_offline"))).map(\.title) == ["Held reading"])
    }

    @Test func repositoryIndexFollowsOpenChildrenRegardlessOfTrackerKind() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            var empty = records[2]
            empty["id"] = "empty"
            empty["short_name"] = "empty"
            var tracker = try #require(records[3]["tracker"] as? [String: Any])
            records[2]["kind"] = "task"
            records[2]["tracker"] = tracker
            tracker["kind"] = "project"
            empty["tracker"] = tracker
            records.insert(empty, at: 4)
        }
        let tree = sample.tree
        let repo = sample.list.works[1].id
        let issue = sample.list.works[2].id
        let empty = WorkId("empty")
        #expect(tree.canScope(issue))
        #expect(!tree.canScope(empty))
        let index = tree.sidebarEntries(.init())
        #expect(index[1].id == issue && index[1].execution?.value.status == .waiting)
        #expect(!index.contains { $0.id == empty })
        #expect(!tree.scopeChoices(attended: [], including: nil).contains { $0.id == empty })
        let rows = tree.sidebarEntries(.init(root: repo))
        #expect(rows.map(\.id) == [issue, empty])
        #expect(rows.map(\.expanded) == [false, nil])
    }

    @Test func scopedOutlineKeepsRankDepthAndDirectStatusWhenExpandedOrFiltered() throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            let working = try #require(records.firstIndex { $0["id"] as? String == "working" })
            records[working]["short_name"] = "build"
            records[working]["parent_id"] = "intermediate"
        }
        let tree = sample.tree
        let repo = sample.list.works[1].id
        let delivery = sample.list.works[2].id
        let sprint = WorkId("intermediate")
        let collapsed = tree.sidebarEntries(.init(root: repo, expanded: [delivery]))
        #expect(collapsed.map(\.title) == ["delivery", "Sprint", "Verify release notes"])
        #expect(collapsed.map(\.expanded) == [true, false, nil])
        #expect(collapsed[0].execution == nil)
        #expect(collapsed[1].execution?.value.status == .waiting)
        let expanded = tree.sidebarEntries(.init(root: repo, expanded: [delivery, sprint]))
        #expect(expanded.map(\.title) == ["delivery", "Sprint", "record-run", "build", "Verify release notes"])
        #expect(expanded.map(\.depth) == [0, 1, 2, 2, 1])
        #expect(expanded[1].execution == nil)
        let filtered = tree.sidebarEntries(.init(root: delivery, filter: .working))
        #expect(filtered.map(\.title) == ["Sprint", "build"])
        #expect(filtered.allSatisfy { $0.expanded == nil })
        #expect(filtered.first?.execution == nil)
        #expect(tree.agents(under: sprint).map(\.value.workId) == [sample.list.works[3].id, WorkId("working")])
        #expect(tree.scopeParent(of: sample.list.works[3].id) == sprint)
        #expect(!tree.scopeChoices(attended: [], including: nil).contains { $0.id == sprint })
        let choices = tree.scopeChoices(attended: [], including: sprint)
        #expect(choices.prefix(3).map(\.id) == [repo, delivery, sprint])
        #expect(choices.prefix(3).map(\.depth) == [0, 1, 2])
    }

    @Test func lastChildEndingKeepsExistingScopeButRemovesDisclosureAndNewScopeAction() async throws {
        let sample = try PortfolioFixture(largeCatalog: false) { records in
            records[3]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }
        let sprint = WorkId("intermediate")
        let delivery = sample.list.works[2].id
        try await withPalette(sample.snapshot) { window, _ in
            let tree = window.store.projection
            #expect(!tree.canScope(sprint))
            let query = PortfolioQuery(root: delivery)
            let sidebar = try #require(tree.sidebarEntries(query).first { $0.id == sprint })
            let table = try #require(tree.portfolioRows(query).first { $0.id == sprint })
            #expect(sidebar.expanded == nil && table.expanded == nil)
            #expect(tree.resolvedScope(WorkId("missing"), at: .work(sprint)) == delivery)
            window.setScope(sprint)
            #expect(window.scope == sprint && window.sidebarEntries.isEmpty)
            #expect(tree.windowTitle(for: window.scope) == "studio › delivery › Sprint")
            let choices = tree.scopeChoices(attended: [], including: window.scope)
            #expect(choices[2].id == sprint && choices[2].depth == 2)
            let sections = window.rowMenu(for: .work(sprint)).map { $0.map(\.title) }
            #expect(sections == [["Attend"], ["Open in New Window"], ["Abandon Work…"]])
            #expect(window.store.route(.init(place: .work(sprint))) === window)
            #expect(window.scope == sprint && window.canvas == .work(sprint))
        }
    }

    @Test func agentsUseOnlyTheStrongestLiveReportPerDescendant() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let works = sample.list.works
        let tree = sample.tree
        let agents = tree.agents(under: works[1].id)
        #expect(agents.map(\.value.workId) == [works[3].id, WorkId("failed"), WorkId("working")])
        #expect(agents.map(\.value.status) == [.waiting, .stopped, .working])
        #expect(agents.first { $0.value.failed }?.machine == "desk")
        #expect(tree.agents(under: WorkId("repo_offline")).isEmpty)
        #expect(tree.agents(under: works[0].id).isEmpty)
    }

    @Test func parentShowsItsOwnCheckpointEvenWhenItsChildrenAreIdle() throws {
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
        #expect(tree.agents(under: wave).isEmpty)
        #expect(tree.agents(under: works[1].id).map(\.value.workId) == [wave])
    }

    @Test func sidebarArrowsExpandNestedWorkAndReturnToTheScopeJustLeft() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let repo = fixture.list.works[1].id
        let delivery = fixture.list.works[2].id
        let sprint = WorkId("intermediate")
        try await withPalette(fixture.snapshot) { window, _ in
            let sidebar = WorkSidebarView(window: window)
            window.state.expandedWork = []
            window.sidebarCursor = repo
            _ = sidebar.navigate(.rightArrow, modifiers: [], characters: "")
            #expect(window.scope == repo)
            _ = sidebar.navigate(.rightArrow, modifiers: [], characters: "")
            #expect(window.sidebarCursor == delivery && window.scope == repo)
            _ = sidebar.navigate(.rightArrow, modifiers: [], characters: "")
            #expect(window.sidebarCursor == sprint)
            _ = sidebar.navigate(.rightArrow, modifiers: [], characters: "")
            #expect(window.sidebarEntries.map(\.depth) == [0, 1, 2, 1, 1])
            _ = sidebar.navigate(.rightArrow, modifiers: [], characters: "")
            #expect(window.sidebarCursor == fixture.list.works[3].id)
            _ = sidebar.navigate(.downArrow, modifiers: .command, characters: "")
            #expect(window.scope == repo)
            _ = sidebar.navigate(.leftArrow, modifiers: [], characters: "")
            #expect(window.sidebarCursor == sprint)
            _ = sidebar.navigate(.downArrow, modifiers: [.command, .numericPad], characters: "")
            #expect(window.scope == sprint)
            #expect(WorkAction.scopeUp.perform(window))
            #expect(window.scope == delivery && window.sidebarCursor == sprint)
            _ = sidebar.navigate(.leftArrow, modifiers: [], characters: "")
            #expect(window.scope == delivery && window.sidebarEntries.first?.expanded == false)
            _ = sidebar.navigate(.leftArrow, modifiers: [], characters: "")
            #expect(window.scope == repo && window.sidebarCursor == delivery)
            #expect(WorkAction.scopeUp.perform(window))
            #expect(window.scope == nil && window.sidebarCursor == repo)
            #expect(!WorkAction.scopeUp.perform(window))
        }
    }

    @Test func tableAndCommandNamesFollowScopeEvenWithTheSidebarHidden() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let repo = fixture.list.works[1].id
        try await withPalette(fixture.snapshot) { window, palette in
            let sidebar = WorkSidebarView(window: window)
            let header = WorkTopBarView(window: window)
            @MainActor func checkTitle(_ expected: String) {
                guard case .runningHead(_, let title) = header.location else {
                    Issue.record("Expected the table title")
                    return
                }
                #expect(title == expected)
                palette.open(.search, in: window)
                palette.text = expected
                #expect(palette.rows.contains { $0.title == expected })
                palette.cancel()
            }

            checkTitle("All repositories")
            #expect(throws: (any Error).self) { try sidebar.inspect().find(button: "All Work") }
            #expect(throws: (any Error).self) { try sidebar.inspect().find(button: "Open “All repositories”") }
            window.setScope(repo)
            window.navigate(to: .init(place: .work(repo)))
            try sidebar.inspect().find(button: "All Work").tap()
            checkTitle("All Work")
            window.state.sidebarCollapsed = true
            checkTitle("All Work")
            window.navigate(to: .init(place: .work(repo)))
            try header.inspect().find(button: "All repositories").tap()
            #expect(window.scope == nil && window.canvas == .portfolio)
            checkTitle("All repositories")
        }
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
            #expect(workWindow.sidebarAncestor == WorkId("intermediate"))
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
            let sibling = try #require(tree.children(of: repo).first { $0.id != wave && tree.canScope($0.id) })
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
        let works = sample.list.works
        let visit = WorkVisit(canvas: .work(works[3].id), scope: works[2].id)
        let cold = WorkTreeProjection(works: [], machines: [:])
        #expect(cold.resolvedScope(visit.scope, at: visit.canvas) == nil)
        let ended = try PortfolioFixture(largeCatalog: false) { records in
            records[2]["ended"] = ["at": 1, "reason": "completed"] as [String: Any]
        }.tree
        #expect(ended.resolvedScope(visit.scope, at: visit.canvas) == WorkId("intermediate"))
        #expect(ended.resolvedScope(visit.scope, at: .work(WorkId("working"))) == works[1].id)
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
