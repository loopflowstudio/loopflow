import Foundation
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
func withPalette(
    _ snapshot: DesktopSnapshotCache.Snapshot,
    _ test: (WorkStore, WorkPaletteController) async throws -> Void
) async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: snapshot)
    try await test(store, store.switcher)
    await store.flushPreferences()
}

@MainActor
struct WorkPortfolioTests {
    @Test func projectLabelsIncludeRecentProjectsOnceAndStayOutOfSearch() throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let tree = fixture.tree
        let studio = fixture.list.works[1].id
        let current = tree.projectLabels(attended: [], alongside: [studio, WorkId("repo_101")])
        #expect(current[studio] == nil)
        #expect(current[WorkId("repo_101")] == "north/api")
        let recent = tree.projectLabels(attended: [], alongside: [studio, WorkId("repo_old1")])
        #expect(Set([recent[studio], recent[WorkId("repo_old1")]].compactMap { $0 }).count == 2)
        #expect(tree.portfolioRows(.init(search: "north")).isEmpty)
        #expect(tree.catalog(matching: "north").isEmpty)
    }

    @Test func paletteLabelsCurrentAndRecentProjectsWithoutSearchingTheLabels() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot) { store, palette in
            let north = ViewAddress.Place.work(WorkId("repo_101"))
            let south = ViewAddress.Place.work(WorkId("repo_102"))
            #expect(!store.projection.hasSearchIndex)
            palette.open(.search, in: store)
            #expect(!store.projection.hasSearchIndex)
            palette.text = "api"
            #expect(palette.rows.map(\.note) == ["north/api", "south/api"])
            #expect(palette.highlighted == north)
            palette.move(1)
            #expect(palette.highlighted == south)
            for search in ["north", "example.com", "north/api", "Work repo_101"] {
                palette.text = search
                #expect(palette.results.isEmpty)
            }
            palette.text = "loo-12"
            #expect(palette.rows.map(\.title) == ["record-run"])
            palette.cancel()
            store.navigate(to: .init(place: south))
            store.navigate(to: .init(place: north))
            for mode in [WorkPaletteController.Mode.held, .picker, .search] {
                palette.open(mode, in: store)
                #expect(palette.rows.prefix(2).map(\.note) == ["north/api", "south/api"])
                palette.cancel()
            }
        }
    }

    @Test func paletteSearchesStaleVisitsOnlyByID() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot) { store, palette in
            let missing = ViewAddress.Place.work(WorkId("gone-123"))
            store.preferences.visits.record(WorkVisit(canvas: missing))
            palette.open(.search, in: store)
            palette.text = "gone"
            #expect(palette.highlighted == missing)
            #expect(palette.rows == [.init("gone-123", symbol: "doc.text", detail: "Work")])
            palette.text = "lf-GONE1"
            #expect(palette.highlighted == missing)
            palette.text = "one-123"
            #expect(palette.results.isEmpty)
            palette.text = "work"
            let works = palette.results.compactMap { result -> ViewAddress.Place? in
                guard case .visit(let address) = result.destination, case .work = address.place else { return nil }
                return address.place
            }
            #expect(works == [.work(store.projection.catalog[0].id), .work(WorkId("working"))])
        }
    }

    @Test func paletteGroupsSetAsideMatchesEvenWhenPortfolioShowsAllRecords() async throws {
        let fixture = try PortfolioFixture()
        try await withPalette(fixture.snapshot) { store, palette in
            store.preferences.portfolioScope = .allRecords
            palette.open(.search, in: store)
            palette.text = "studio"
            #expect(palette.highlighted == .work(fixture.list.works[1].id))
            #expect(palette.rows.map(\.title) == ["studio", "Outside studio", "4 matches in set-aside records"])
            palette.text = "LOO-913"
            #expect(palette.rows.map(\.title) == ["1 match in set-aside records"])
            palette.text = "archive"
            #expect(palette.rows.map(\.title) == ["60 matches in set-aside records"])
            palette.text = "a"
            #expect(palette.rows.count == 80)
            #expect(!palette.rows.contains { $0.detail == "All records" })
            #expect(store.projection.catalog(matching: "archive").contains { $0.id == WorkId("task_old1") })
        }
    }

    @Test func paletteOpensSetAsideSearchAheadOfFileHits() async throws {
        let fixture = try PortfolioFixture()
        try await withPalette(fixture.snapshot) { store, palette in
            store.drillDown(fixture.list.works[1].id, .working)
            store.navigate(to: .init(place: .work(fixture.list.works[3].id)))
            palette.open(.search, in: store)
            palette.text = " Orphan plan "
            #expect(palette.rows == [.init("30 matches in set-aside records", symbol: "list.bullet", detail: "All records")])
            #expect(palette.highlighted == nil)
            await palette.findFiles(using: RegistryQuery(serve: { _ in
                ReadOutput(#"{"paths":["Orphan plan.md"],"scratch":[],"latest_scratch_page":null,"truncated":false}"#)
            }))
            #expect(palette.rows.map(\.title) == ["30 matches in set-aside records", "Orphan plan.md"])
            #expect(palette.message == nil)
            palette.commit(in: store)
            #expect(palette.mode == nil)
            #expect(store.canvas == .portfolio)
            #expect(store.preferences.portfolioScope == .allRecords)
            #expect(store.portfolioSearch == "Orphan plan")
            #expect(store.portfolioFilter == .all)
            #expect(store.portfolioFocus == nil)
            #expect(store.projection.portfolioRows(store.portfolioQuery).count == 60)
        }
    }

    @Test func paletteKeepsRecentVisitsAndRescuesPendingAttendance() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot) { store, palette in
            let recent = ViewAddress.Place.work(WorkId("task_old1"))
            store.navigate(to: .init(place: recent))
            store.navigate(to: .init(place: .portfolio))
            palette.open(.held, in: store)
            #expect(palette.highlighted == recent)
            palette.cancel()
            let pending = try #require(store.setAttended(true, for: WorkId("task_old2")))
            palette.open(.search, in: store)
            palette.text = "Orphan plan"
            #expect(palette.highlighted == recent)
            #expect(palette.rows.map(\.title) == ["Orphan plan 1", "Orphan plan 2", "2 matches in set-aside records"])
            palette.text = "repo_temp2"
            #expect(palette.highlighted == .work(WorkId("repo_temp2")))
            _ = await pending.value
        }
    }

    @Test func paletteRevealsTheTemporaryCheckoutReason() async throws {
        var snapshot = try PortfolioFixture(largeCatalog: false).snapshot
        snapshot.machines.removeValue(forKey: "away")
        snapshot.setAside = .known(repositories: [WorkId("repo_test")])
        try await withPalette(snapshot) { store, palette in
            palette.open(.search, in: store)
            palette.text = "repo_test"
            #expect(palette.rows.map(\.title) == ["1 match in set-aside records"])
            #expect(palette.message == nil)
            palette.commit(in: store)
            let rows = store.projection.portfolioRows(store.portfolioQuery)
            #expect(rows.first?.setAside.first?.value.sentence == "Temporary checkout at /tmp/test.")
            #expect(!store.canStep(.back))
        }
    }

    @Test func paletteKeepsEveryProjectWhenAMachineHasNotReported() async throws {
        var snapshot = try PortfolioFixture().snapshot
        let sentence = "No reading from Travel (unreachable: version mismatch)"
        snapshot.setAside = .unknown(sentence: sentence)
        try await withPalette(snapshot) { store, palette in
            #expect(store.projection.unreportedDetail == sentence)
            #expect(store.projection.setAsideCount(attended: []) == 0)
            #expect(store.projection.portfolioRows(.init()).count == 42)
            palette.open(.search, in: store)
            palette.text = "studio"
            #expect(palette.rows.map(\.title) == ["studio", "Outside studio", "studio", "studio", "studio", "studio"])
            #expect(Set(palette.rows.compactMap(\.note)).count == 5)
            #expect(palette.rows[1].note == nil)
        }
    }

    @Test func unknownFleetStillPreventsPredictingSetAsideAfterRelaunch() async throws {
        let fixture = try PortfolioFixture()
        let sentence = "No reading from Travel (unreachable: version mismatch)"
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let cache = DesktopSnapshotCache(directory: directory, snapshot: nil)
        try await cache.saveMachines(fixture.machines, setAside: .unknown(sentence: sentence))
        let restored = try #require(DesktopSnapshotCache.load(from: directory))
        let tree = WorkTreeProjection(works: fixture.list.works, machines: restored.machines,
                                      setAside: restored.setAside)
        let checkout = try #require(tree.registrations[WorkId("repo_101")]?.first)
        #expect(tree.unreportedDetail == sentence)
        #expect(tree.setAsideIDs(attended: [], removing: checkout).isEmpty)
        #expect(tree.portfolioRows(.init()).count == 42)
    }

    @Test func chatWorkCompletionSkipsSetAsideSubtreesUntilPendingAttend() throws {
        let tree = try PortfolioFixture(largeCatalog: false).tree
        func tokens(attended: Set<WorkId>) -> [String] {
            SessionChatCompletions.work(matching: "LOO", projection: tree, attended: attended,
                                        pullRequest: nil).candidates.map(\.token)
        }
        #expect(tokens(attended: []) == ["#LOO-12"])
        #expect(tokens(attended: [WorkId("task_old1")]) == ["#LOO-12", "#LOO-913"])
    }

    @Test func allRecordsShowsSetAsideReasonsAndPendingAttendanceRestoresVisibility() throws {
        let fixture = try PortfolioFixture()
        let tree = fixture.tree
        #expect(tree.unreportedDetail == nil)
        #expect(tree.setAsideCount(attended: []) == 34)
        let visible = tree.portfolioRows(.init())
        #expect(visible.map(\.work.displayName) == ["studio", "api", "api", "local", "local", "offline", "test", "Notes"])
        #expect(visible.allSatisfy { $0.depth == 0 })
        #expect(visible.compactMap(\.disambiguator) == ["north/api", "south/api", "first", "second"])
        let all = tree.portfolioRows(.init(scope: .allRecords))
        #expect(all.count == 42)
        let unlisted = try #require(all.first { $0.id == WorkId("repo_temp2") })
        #expect(unlisted.state(in: tree, narrow: false) == "Not in the manual list (/src/other). · Desk")
        let earlier = all.filter { $0.work.displayName == "studio" }
        #expect(Set(earlier.compactMap(\.disambiguator)).count == 5)
        for row in earlier.dropFirst() {
            #expect(row.setAside.first?.value.sentence == "Earlier ID at /src/app. Checkout selects \(visible[0].id.rawValue).")
        }
        let search = PortfolioQuery(search: "Orphan plan")
        #expect(tree.portfolioRows(search).isEmpty)
        #expect(tree.setAsideMatchLabel(search) == "30 matches in set-aside records")
        let recovered = tree.portfolioRows(.init(scope: .allRecords, search: search.search))
        #expect(recovered.count == 60)
        let pending = try #require(recovered.last?.id)
        #expect(tree.setAsideCount(attended: [pending]) == 33)
        #expect(tree.portfolioRows(.init(attendedOnly: true, attended: [pending])).last?.id == pending)
    }

    @Test func deepSelectionRevealsTheExistingConversationWithoutWrites() async throws {
        let fixture = try PortfolioFixture()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let store = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot)
        #expect(store.canvas == .portfolio)
        #expect(store.preferences.expandedWork == [])
        let tree = store.projection
        let leaf = fixture.list.works[3]
        #expect(leaf.title.count == 300)
        #expect(leaf.displayName == "record-run")
        let path = tree.branchPath(to: leaf.id).reversed()
        let hits = tree.portfolioRows(.init(search: leaf.id.rawValue))
        #expect(hits.map(\.id) == Array(path) + [leaf.id])
        #expect(hits.map(\.depth) == [0, 1, 2, 3])
        #expect(hits.last?.rollup == nil)
        #expect(tree.portfolioRows(.init(search: "launch sequence")).last?.id == leaf.id)
        #expect(store.preferences.expandedWork == [])
        for id in path {
            #expect(store.sidebarEntries.contains { $0.id == id && $0.expanded == false })
            store.toggleBranch(id)
        }
        #expect(store.sidebarEntries.contains { $0.id == leaf.id })
        let root = try #require(path.first)
        store.toggleBranch(root)
        store.preferences.portfolioScope = .allRecords
        #expect(!store.canStep(.back))
        store.noteScroll(123, on: .portfolio)
        store.navigate(to: .init(place: .work(leaf.id)))
        #expect(store.canvas == .work(leaf.id))
        #expect(store.preferences.expandedWork == Set(path))
        #expect(store.sidebarEntries.contains { $0.id == leaf.id })
        let primary = try #require(tree.states[leaf.id]?.first?.value.primarySessionId)
        #expect(tree.chatSessions(for: store.canvas).first == .init(machine: "desk", id: primary))
        store.step(.back)
        #expect(store.canvas == .portfolio)
        #expect(store.restoringVisit.scrollOffsetY == 123)
        #expect(store.preferences.portfolioScope == .allRecords)
        #expect(store.attendedWork.isEmpty)
        await store.flushPreferences()
        #expect(DesktopPreferencesStore.load(from: directory) == store.preferences)
        #expect(await transport.callCount == 0)
    }

    @Test func countsAndDrillDownUseOneStrongestLiveStatusPerWork() async throws {
        let fixture = try PortfolioFixture()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: fixture.snapshot)
        let tree = store.projection
        let studio = try #require(store.sidebarEntries.first)
        let counts = try #require(studio.rollup)
        #expect(counts.open == 2925)
        #expect(counts.waiting == 1 && counts.working == 1 && counts.stopped == 1)
        #expect(studio.execution?.value.status == .waiting)
        #expect(tree.waiting.count == 2)
        #expect(tree.waitingWorkCount == 1)
        let stale = try #require(store.sidebarEntries.first { $0.work.displayName == "offline" }?.rollup)
        #expect(stale.working == 0 && stale.strongestExecution == nil)
        #expect(stale.staleMachines["away"] == fixture.machines["away"]?.state?.observedAt)
        store.drillDown(studio.id, .working)
        let hits = tree.portfolioRows(store.portfolioQuery)
        #expect(hits.map(\.work.displayName) == ["studio", "delivery", "Stream build logs"])
        #expect(store.preferences.expandedWork == [])
        #expect(store.sidebarEntries.first?.expanded == false)
        #expect(tree.portfolioRows(.init(filter: .working)).last?.work.title == "Outside studio")
        #expect(tree.portfolioRows(.init(filter: .idle)).isEmpty)
    }

    @Test func sidebarFiltersAndRecoveryLeaveRoutingAlone() async throws {
        let fixture = try PortfolioFixture(attended: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let store = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot)
        let sidebar = WorkSidebarView(store: store)
        let leaf = fixture.list.works[3]
        let expansion = store.preferences.expandedWork
        store.preferences.expandedWork = []
        try sidebar.inspect().find(button: "Attended").tap()
        #expect(store.sidebarEntries.map(\.work.displayName) == ["studio", "delivery", "Sprint", "record-run"])
        #expect(store.sidebarEntries.allSatisfy { $0.expanded == nil })
        #expect(store.preferences.expandedWork == [])
        try sidebar.inspect().find(button: "record-run").tap()
        #expect(store.canvas == .work(leaf.id))
        #expect(store.preferences.expandedWork == expansion)
        store.drillDown(leaf.id, .working)
        store.portfolioSearch = "impossible"
        try sidebar.inspect().find(button: "34 set aside").tap()
        #expect(store.canvas == .portfolio)
        #expect(!store.portfolioQuery.filtered)
        #expect(store.portfolioQuery.scope == .allRecords)
        #expect(store.sidebarQuery.scope == .repositories)
        #expect(store.attendedWork == [leaf.id])
        await store.flushPreferences()
        #expect(DesktopPreferencesStore.load(from: directory).sidebarFilter.attendedOnly)
        #expect(await transport.callCount == 0)
    }

    @Test func bellsExplainTheMachineThatCanAnswerACheckpoint() throws {
        let fixture = try PortfolioFixture(conductor: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: fixture.snapshot, localMachineId: "desk")
        let area = fixture.list.works[2].id
        let child = fixture.list.works[3].id
        let parentSession = try #require(store.projection.states[area]?.first?.value.primarySessionId)
        let stop = try #require(store.projection.states[child]?.first?.value.checkpoints.first)
        #expect(stop.addressee == .session(sessionId: parentSession))
        #expect(store.projection.waitingWorkCount == 0)
        #expect(store.attendanceHelp(child) == "Attend · Its checkpoints come to you on this Mac. Its conversation can answer for unattended Work beneath it.")
        #expect(store.attendanceHelp(area) == "Unattend · Checkpoints still come to you. This conversation stops waking automatically.")
        #expect(store.attendanceHelp(WorkId("working")) == "Unattend · delivery’s conversation can answer its checkpoints while open on this Mac. Otherwise they come to you.")
        #expect(store.attendanceHelp(WorkId("failed")) == store.attendanceHelp(area))
    }

    @Test func savedProjectsScopeOpensRepositories() throws {
        let saved = Data(#"{"portfolioScope":"projects"}"#.utf8)
        let preferences = try JSONDecoder().decode(DesktopPreferences.self, from: saved)
        #expect(preferences.portfolioScope == .repositories)
    }

    @Test func expansionSeedsOnceAndRespectsLegacyCollapsedBranches() throws {
        let fixture = try PortfolioFixture(attended: true)
        let decoder = JSONDecoder()
        let saved = Data(#"{"collapsedWork":["repo_00000000000000000000000000000002"]}"#.utf8)
        var preferences = try decoder.decode(DesktopPreferences.self, from: saved)
        preferences.seedExpansion(in: WorkTreeProjection(works: fixture.list.works, machines: [:]))
        #expect(preferences.expandedWork == nil)
        preferences.seedExpansion(in: fixture.tree)
        #expect(preferences.expandedWork == [fixture.list.works[2].id, WorkId("intermediate")])
        preferences.expandedWork = []
        let data = try JSONEncoder().encode(preferences)
        #expect(!String(decoding: data, as: UTF8.self).contains("collapsedWork"))
        var restored = try decoder.decode(DesktopPreferences.self, from: data)
        restored.seedExpansion(in: fixture.tree)
        #expect(restored.expandedWork == [])
    }
}

struct PortfolioFixture {
    let list: WorkList
    let machines: [String: MachineReport]
    let setAside: SetAside
    var snapshot: DesktopSnapshotCache.Snapshot { .init(work: list, machines: machines, setAside: setAside) }
    var tree: WorkTreeProjection { WorkTreeProjection(works: list.works, machines: machines, setAside: setAside) }

    init(attended: Bool = false, conductor: Bool = false, largeCatalog: Bool = true,
         deskId: String = "desk", stoppedRun: RunState? = nil, studioSelected: Bool = false) throws {
        typealias Fields = [String: Any]
        let work = try loadFixture("contract_work.json")
        var body = try #require(work["list"] as? Fields)
        var nodes = try #require(body["works"] as? [Fields])
        let root = try #require(nodes[0]["id"] as? String)
        let studio = try #require(nodes[1]["id"] as? String)
        let area = try #require(nodes[2]["id"] as? String)
        var state = try loadFixture("contract_machine_state.json")
        state["provider_limits"] = []
        state["disk"] = NSNull()
        state["unbound_workspaces"] = []
        state["unbound_sessions"] = []
        let registrations = try #require(state["repositories"] as? [Fields])
        let unlisted = try #require(registrations.first { $0["standing"] as? String == "not_selected" })
        var records: [Fields] = []
        func add(_ id: String, _ title: String, to parent: String) {
            var item = nodes[0]
            item["id"] = id
            item["parent_id"] = parent
            item["title"] = title
            nodes.append(item)
        }
        func addRepository(_ id: String, _ name: String, registration: Fields, remote: String? = nil) {
            add(id, name, to: root)
            nodes[nodes.count - 1]["repository"] = ["remote_url": remote as Any? ?? NSNull()]
            var record = registration
            record["repository_id"] = id
            records.append(record)
        }
        func project(_ id: String, _ name: String, _ path: String, _ standing: String, remote: String? = nil) {
            let sentence = switch standing {
            case "earlier_id": "Earlier ID at \(path). Checkout selects \(studio)."
            case "checkout_missing": "Checkout missing at \(path)."
            case "temporary": "Temporary checkout at \(path)."
            default: "Checkout at \(path)."
            }
            addRepository(id, name, registration: ["path": path, "standing": standing, "sentence": sentence], remote: remote)
        }
        nodes[3]["title"] = "Launch sequence" + String(repeating: "x", count: 285)
        nodes[3]["parent_id"] = "intermediate"
        add("intermediate", "Sprint", to: area)
        add("working", "Stream build logs", to: area)
        add("failed", "Verify release notes", to: area)
        project("repo_101", "api", "/src/api", "current", remote: "git@example.com:north/api.git")
        project("repo_102", "api", "/src/api", "current", remote: "https://example.com/south/api.git")
        project("repo_one", "local", "/first/local", "current")
        project("repo_two", "local", "/second/local", "current")
        project("repo_offline", "offline", "/src/offline", "checkout_missing")
        add("stale", "Held reading", to: "repo_offline")
        project("repo_test", "test", "/tmp/test", "temporary")
        add("notes", "Notes", to: root)
        add("outside", "Outside studio", to: "notes")
        var hidden: [WorkId] = []
        for i in 1...(largeCatalog ? 30 : 3) {
            hidden.append(WorkId("repo_temp\(i)"))
            if i == 2 {
                addRepository("repo_temp2", "archive 2", registration: unlisted)
            } else {
                project("repo_temp\(i)", "archive \(i)", "/tmp/\(i)", "checkout_missing")
            }
            add("task_old\(i)", "Orphan plan \(i)", to: "repo_temp\(i)")
            if i == 1 {
                nodes[nodes.count - 1]["tracker"] = [
                    "provider": "linear", "kind": "issue", "external_id": "issue-913",
                    "identifier": "LOO-913", "url": NSNull(),
                ] as Fields
            }
        }
        for i in 1...(largeCatalog ? 4 : 1) {
            hidden.append(WorkId("repo_old\(i)"))
            project("repo_old\(i)", "studio", "/src/app", "earlier_id")
        }
        setAside = .known(repositories: hidden)
        while largeCatalog && nodes.count < 3000 { add("plan\(nodes.count)", "Planned work", to: area) }
        body["works"] = nodes
        list = try JSONDecoder().decode(WorkList.self, from: JSONSerialization.data(withJSONObject: body))

        var waiting = try #require((state["works"] as? [Fields])?.first)
        waiting["attended"] = attended
        var checkpoints = try #require(waiting["checkpoints"] as? [Fields])
        if !conductor { checkpoints[0]["addressee"] = ["kind": "person"] }
        waiting["checkpoints"] = checkpoints
        func execution(_ id: String, _ status: String) -> Fields {
            var report = waiting
            report["work_id"] = id
            report["status"] = status
            report["failed"] = status == "stopped"
            report["attended"] = false
            report["sessions"] = []
            report["checkpoints"] = []
            report["workspaces"] = []
            report["primary_run"] = NSNull()
            report["primary_session_id"] = NSNull()
            return report
        }
        func machine(_ name: String, _ registrations: [Fields], _ executions: [Fields]) throws -> MachineReport {
            state["works"] = executions
            state["repositories"] = registrations
            let reading = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
            var report = MachineReport(label: name, state: reading)
            report.stateReach = .live
            return report
        }
        records.append(["repository_id": studio, "path": "/src/app",
                        "standing": studioSelected ? "current" : "not_selected",
                        "sentence": studioSelected ? "Checkout at /src/app." : "Excluded."])
        var away = try machine("Away", [["repository_id": "repo_test", "path": "/src/test", "standing": "current",
                                        "sentence": "Checkout at /src/test."]], [execution("stale", "working")])
        away.stateReach = .unreachable(lastSeenAt: nil, reason: "Offline")
        var working = execution("working", "working")
        var remote = execution("failed", "working")
        var desk: [Fields] = []
        if conductor {
            var parent = execution(area, "idle")
            parent["attended"] = true
            parent["primary_session_id"] = waiting["primary_session_id"]
            parent["sessions"] = waiting["sessions"]
            desk.append(parent)
            waiting["sessions"] = []
            waiting["primary_session_id"] = NSNull()
            waiting["workspaces"] = []
            waiting["status"] = "working"
            working["attended"] = true
            // Delivery's primary Session on Desk cannot accept checkpoints on Travel.
            remote["attended"] = true
        }
        var stopped = execution("failed", "stopped")
        if let stoppedRun {
            stopped["primary_run"] = ["id": "run_verify", "state": stoppedRun.rawValue, "current_step_id": NSNull()] as Fields
            stopped["failed"] = stoppedRun == .failed
            stopped["sentence"] = stoppedRun == .failed ? "Release failed at verify." : "Release stopped at verify."
        }
        desk += [waiting, working, stopped]
        machines = [
            deskId: try machine("Desk", records, desk),
            "travel": try machine("Travel", [], [remote, execution("outside", "working")]),
            "away": away,
        ]
    }
}
