import Foundation
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkScopeTests {
    @Test func pickerListsLiveScopesAndKeepsTheCurrentSetAsideRepository() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let works = sample.list.works
        let choices = tree.scopeChoices(attended: [], including: nil)
        #expect(choices.prefix(2).map(\.label) == ["studio", "delivery"])
        #expect(choices.prefix(2).map(\.depth) == [0, 1])
        #expect(!choices.contains { $0.work.id == works[0].id || $0.work.id == works[3].id })
        #expect(choices.contains { $0.label == "api (north/api)" })
        let hidden = WorkId("repo_old1")
        #expect(!choices.contains { $0.work.id == hidden })
        let recovered = tree.scopeChoices(attended: [], including: hidden)
        #expect(recovered.contains { $0.work.id == hidden })
        #expect(tree.windowTitle(for: works[2].id) == "studio › delivery")
        #expect(tree.scopeParent(of: works[2].id) == works[1].id)
        #expect(tree.scopeParent(of: works[1].id) == nil)
        #expect(tree.enclosingScope(of: works[3].id) == works[2].id)
    }

    @Test func scopeFollowsWorkspaceAndSessionBindings() throws {
        let sample = try PortfolioFixture(largeCatalog: false)
        let tree = sample.tree
        let wave = sample.list.works[2].id
        let report = try #require(sample.machines["desk"]?.state?.works.first)
        let workspace = try #require(report.workspaces.first)
        let session = try #require(report.sessions.first)
        #expect(tree.scope(wave, contains: .workspace(machineId: "desk", id: workspace.id)))
        #expect(tree.scope(wave, contains: .session(machineId: "desk", id: session.id)))
        #expect(!tree.scope(wave, contains: .session(machineId: "travel", id: session.id)))
        #expect(!tree.scope(wave, contains: .workspace(machineId: "travel", id: workspace.id)))
        #expect(tree.scope(nil, contains: .session(machineId: "travel", id: session.id)))
    }

    @Test func scopedRowsShortcutsAndCrumbsStartBelowTheRoot() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let wave = fixture.list.works[2].id
        let task = fixture.list.works[3].id
        try await withPalette(fixture.snapshot) { store, _ in
            let sidebar = WorkSidebarView(store: store)
            let picker = try sidebar.inspect().find(ViewType.Picker.self)
            try picker.select(value: Optional(wave))
            #expect(store.scope == wave)
            let rows = store.projection.portfolioRows(store.portfolioQuery)
            #expect(rows.map(\.work.title) == ["Sprint", "Stream build logs", "Verify release notes"])
            #expect(rows.allSatisfy { $0.depth == 0 })
            #expect(store.navigationTargets == rows.map { .work($0.id) })
            WorkAction.numbered[1].perform(store)
            #expect(store.canvas == .work(WorkId("working")))
            store.navigate(to: .init(place: .work(task)))
            store.preferences.expandedWork = []
            #expect(store.sidebarEntries.first?.hidesActive == true)
            let header = WorkTopBarView(store: store)
            @MainActor func crumbs() -> [String] {
                guard case .runningHead(let trail, _) = header.location else { return [] }
                return trail.map(\.title)
            }
            #expect(crumbs() == ["Sprint"])
            try sidebar.inspect().find(button: "Open “delivery”").tap()
            #expect(store.canvas == .work(wave))
            #expect(crumbs().isEmpty)
            WorkAction.portfolio.perform(store)
            WorkAction.sidebar.perform(store)
            #expect(crumbs() == ["studio", "delivery"])
            WorkAction.sidebar.perform(store)
            try WorkSidebarHeader(store: store).inspect().find(button: "studio").tap()
            #expect(store.scope == fixture.list.works[1].id)
            #expect(store.canvas == .portfolio)
        }
    }

    @Test func scopeAndPlaceTravelTogetherThroughHistoryAndRecentVisits() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let repo = fixture.list.works[1].id
        let wave = fixture.list.works[2].id
        let task = ViewAddress.Place.work(fixture.list.works[3].id)
        try await withPalette(fixture.snapshot) { store, palette in
            store.setScope(repo)
            WorkAction.back.perform(store)
            #expect(store.scope == nil && store.canvas == .portfolio)
            WorkAction.forward.perform(store)
            #expect(store.scope == repo && store.canvas == .portfolio)
            store.navigate(to: .init(place: task))
            store.setScope(wave)
            #expect(store.canvas == task)
            store.navigate(to: .init(place: .work(repo)))
            #expect(store.scope == repo)
            store.step(.back)
            #expect(store.scope == wave && store.canvas == task)
            store.navigate(to: .init(place: .work(WorkId("repo_101"))))
            #expect(store.scope == nil)
            palette.cycle(1, in: store)
            palette.commit(in: store)
            #expect(store.scope == wave && store.canvas == task)
            let data = try JSONEncoder().encode(store.preferences)
            let saved = try JSONDecoder().decode(DesktopPreferences.self, from: data)
            #expect(saved.visits.current.scope == wave)
            store.setScope(WorkId("repo_102"))
            #expect(store.canvas == .portfolio)
            store.showAllRecords(search: "Orphan plan")
            #expect(store.scope == nil && store.portfolioQuery.records == .allRecords)
            store.step(.back)
            #expect(store.scope == WorkId("repo_102"))
            #expect(store.projection.setAsideMatchLabel(store.portfolioQuery) == nil)
        }
    }

    @Test func crossingBetweenWavesWidensToTheirRepository() async throws {
        try await WorkWindowSnapshotFixture.use(stage: .live) { fixture in
            let store = try #require(fixture.page)
            let tree = store.projection
            let task = try #require(tree.workID(for: store.canvas))
            let wave = try #require(tree.scopeParent(of: task))
            let repo = try #require(tree.scopeParent(of: wave))
            let sibling = try #require(tree.children(of: repo).first { $0.id != wave && tree.isWave($0) })
            let target = try #require(tree.children(of: sibling.id).first)
            store.setScope(wave)
            store.navigate(to: .init(place: .work(target.id)))
            #expect(store.scope == repo && store.canvas == .work(target.id))
            store.step(.back)
            #expect(store.scope == wave && store.canvas == .work(task))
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
