import AppKit
import Foundation
import Testing
import ViewInspector

@testable import Loopflow
@testable import LoopflowDesign
@testable import LoopflowMac

@MainActor
func withPalette(
    _ snapshot: DesktopSnapshotCache.Snapshot,
    localMachineId: String? = nil,
    _ test: (WorkWindow, WorkPaletteController) async throws -> Void
) async throws {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer { try? FileManager.default.removeItem(at: directory) }
    let workWindow = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: snapshot,
                               localMachineId: localMachineId).window()
    try await test(workWindow, workWindow.switcher)
    await workWindow.store.preferences.flush()
}

@MainActor
struct WorkPortfolioTests {
    @Test func queuedCompletionSurvivesNoticeExpiryAndStaysOnItsLeaf() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, deskId: "z-desk", queued: true)
        try await withPalette(fixture.snapshot, localMachineId: "z-desk") { window, _ in
            let tree = window.store.projection
            let parent = WorkId("release")
            window.setScope(parent)
            window.notices.post(Notice("LOO-12 will complete when PR #1979 merges"))
            window.notices.expire(window.notices.posted)
            #expect(window.notices.current == nil)
            let waiting = try #require(window.sidebarEntries.first { $0.title == "Docs" })
            #expect(waiting.ownExecution?.machine == "z-desk")
            #expect(waiting.ownExecution?.completionHelp == "LOO-12 will complete when PR #1979 merges · Desk")
            #expect(waiting.ownExecution?.value.completion?.fact.tone == nil)
            #expect(waiting.state(in: tree, narrow: true) == "Completes on merge")
            let guide = try #require(window.sidebarEntries.first { $0.id == WorkId("guide") })
            #expect(guide.state(in: tree, narrow: true) == "Completion queued")
            let failed = try #require(window.sidebarEntries.first { $0.title == "CLI" })
            #expect(failed.state(in: tree, narrow: false) == "Waiting · Completion failed")
            #expect(failed.ownExecution?.value.completion?.fact.tone == .warning)
            #expect(failed.ownExecution?.value.status == .waiting)
            #expect(failed.ownExecution?.completionHelp?.contains("PR #1980 was closed without merging") == true)
            let area = try #require(tree.scopeParent(of: parent))
            let collapsed = try #require(tree.sidebarEntries(.init(root: area)).first { $0.id == parent })
            #expect(collapsed.execution?.value.completion != nil)
            #expect(collapsed.ownExecution == nil)
            #expect(collapsed.state(in: tree, narrow: true) == "1 waiting")
            #expect(collapsed.activity.waiting == 1 && collapsed.activity.stopped == 0)
            #expect(tree.activity(in: parent).waiting == 1)
            #expect(tree.waitingItems(for: failed.id).map(\.id) == [.completion(machine: "z-desk", work: failed.id)])
        }
    }

    @Test func workflowShowsOneQueuedSentenceEvenWithoutAPrimaryRun() async throws {
        let fixture = try PortfolioFixture(largeCatalog: false, queued: true)
        try await withPalette(fixture.snapshot) { window, _ in
            for id in [WorkId("docs"), WorkId("cli"), WorkId("guide")] {
                let execution = try #require(window.store.projection.status(for: id))
                let completion = try #require(execution.completion)
                let page = try WorkDetailView(window: window, selection: .work(id)).inspect()
                let words = try page.findAll(ViewType.Text.self).map { try $0.string() }
                #expect(words.count { $0 == completion.sentence } == 1)
                #expect(words.contains("View Workflow") == (execution.primaryRun != nil))
            }
        }
    }

    @Test func reusedStateCellOnlyWarnsOnTheFailedCompletionWord() throws {
        let tree = try PortfolioFixture(largeCatalog: false, queued: true).tree
        let completion = try #require(tree.status(for: WorkId("cli"))?.completion)
        let field = NSTextField(labelWithString: "")
        let palette = OutlinerTablePalette(.dark)
        let detail = MetaLine.plainText(["Stopped", completion.word])
        palette.applyDetail(detail, completion: completion, to: field)
        let label = field.attributedStringValue
        #expect(label.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor == NSColor(palette.source.textSecondary))
        #expect(label.attribute(.foregroundColor, at: label.length - 1, effectiveRange: nil) as? NSColor == NSColor(palette.source.warning))
        palette.applyDetail("Working", completion: nil, to: field)
        #expect(field.stringValue == "Working")
        #expect(field.textColor == NSColor(palette.source.textSecondary))
    }

    @Test func portfolioAndSidebarUseTheReportedStatusWord() throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let tree = fixture.tree
        let work = try #require(fixture.list.works.first { $0.id == WorkId("failed") })
        let report = try #require(tree.execution(for: work.id))
        let execution = try WorkFixtureTransport.editing(report.value) { $0["status_word"] = "Xyzzy" }
        let custom = report.withValue(execution)
        let row = WorkTreeProjection.PortfolioRow(work: work, depth: 0, rollup: nil, setAside: [],
                                                  disambiguator: nil, expanded: nil, execution: custom, machine: nil)
        #expect(row.state(in: tree, narrow: false) == "Xyzzy")
        let dot = try sidebarStatus(custom).inspect().find(StatusDot.self)
        #expect(try dot.accessibilityLabel().string().hasPrefix("Xyzzy · "))
    }

    @Test func repositoryLabelsIncludeRecentRepositoriesOnceAndStayOutOfSearch() throws {
        let fixture = try PortfolioFixture(largeCatalog: false)
        let tree = fixture.tree
        let studio = fixture.list.works[1].id
        let current = tree.repositoryLabels(attended: [], alongside: [studio, WorkId("repo_101")])
        #expect(current[studio] == nil)
        #expect(current[WorkId("repo_101")] == "north/api")
        let recent = tree.repositoryLabels(attended: [], alongside: [studio, WorkId("repo_old1")])
        #expect(Set([recent[studio], recent[WorkId("repo_old1")]].compactMap { $0 }).count == 2)
        #expect(tree.portfolioRows(.init(search: "north")).isEmpty)
        #expect(tree.catalog(matching: "north").isEmpty)
    }

    @Test func paletteLabelsCurrentAndRecentRepositoriesWithoutSearchingTheLabels() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot) { workWindow, palette in
            let north = ViewAddress.Place.work(WorkId("repo_101"))
            let south = ViewAddress.Place.work(WorkId("repo_102"))
            #expect(!workWindow.store.projection.hasSearchIndex)
            palette.open(.search, in: workWindow)
            #expect(!workWindow.store.projection.hasSearchIndex)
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
            workWindow.navigate(to: .init(place: south))
            workWindow.navigate(to: .init(place: north))
            for mode in [WorkPaletteController.Mode.held, .picker, .search] {
                palette.open(mode, in: workWindow)
                #expect(palette.rows.prefix(2).map(\.note) == ["north/api", "south/api"])
                palette.cancel()
            }
        }
    }

    @Test func paletteSearchesStaleVisitsOnlyByID() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot) { workWindow, palette in
            let missing = ViewAddress.Place.work(WorkId("gone-123"))
            workWindow.state.visits.record(WorkVisit(canvas: missing))
            palette.open(.search, in: workWindow)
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
            #expect(works == [.work(workWindow.store.projection.catalog[0].id), .work(WorkId("working"))])
        }
    }

    @Test func paletteGroupsSetAsideMatchesEvenWhenPortfolioShowsAllRecords() async throws {
        let fixture = try PortfolioFixture()
        try await withPalette(fixture.snapshot) { workWindow, palette in
            workWindow.state.portfolioRecords = .allRecords
            palette.open(.search, in: workWindow)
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
            #expect(workWindow.store.projection.catalog(matching: "archive").contains { $0.id == WorkId("task_old1") })
        }
    }

    @Test func paletteOpensSetAsideSearchAheadOfFileHits() async throws {
        let fixture = try PortfolioFixture()
        try await withPalette(fixture.snapshot) { workWindow, palette in
            workWindow.drillDown(fixture.list.works[1].id, .working)
            workWindow.navigate(to: .init(place: .work(fixture.list.works[3].id)))
            palette.open(.search, in: workWindow)
            palette.text = " Orphan plan "
            #expect(palette.rows == [.init("30 matches in set-aside records", symbol: "list.bullet", detail: "All records")])
            #expect(palette.highlighted == nil)
            await palette.findFiles(using: RegistryQuery(serve: { _ in
                ReadOutput(#"{"paths":["Orphan plan.md"],"truncated":false}"#)
            }))
            #expect(palette.rows.map(\.title) == ["30 matches in set-aside records", "Orphan plan.md"])
            #expect(palette.message == nil)
            palette.commit(in: workWindow)
            #expect(palette.mode == nil)
            #expect(workWindow.canvas == .portfolio)
            #expect(workWindow.state.portfolioRecords == .allRecords)
            #expect(workWindow.portfolioSearch == "Orphan plan")
            #expect(workWindow.portfolioFilter == .all)
            #expect(workWindow.portfolioFocus == nil)
            #expect(workWindow.store.projection.portfolioRows(workWindow.portfolioQuery).count == 60)
        }
    }

    @Test func paletteKeepsRecentVisitsAndRescuesPendingAttendance() async throws {
        try await withPalette(PortfolioFixture(largeCatalog: false).snapshot, localMachineId: "desk") { workWindow, palette in
            let recent = ViewAddress.Place.work(WorkId("task_old1"))
            workWindow.navigate(to: .init(place: recent))
            workWindow.navigate(to: .init(place: .portfolio))
            palette.open(.held, in: workWindow)
            #expect(palette.highlighted == recent)
            palette.cancel()
            let pending = try #require(workWindow.store.setAttended(true, for: WorkId("task_old2"), notices: workWindow.notices))
            palette.open(.search, in: workWindow)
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
        try await withPalette(snapshot) { workWindow, palette in
            palette.open(.search, in: workWindow)
            palette.text = "repo_test"
            #expect(palette.rows.map(\.title) == ["1 match in set-aside records"])
            #expect(palette.message == nil)
            palette.commit(in: workWindow)
            let rows = workWindow.store.projection.portfolioRows(workWindow.portfolioQuery)
            #expect(rows.first?.setAside.first?.value.sentence == "Temporary checkout at /tmp/test.")
            #expect(!workWindow.canStep(.back))
        }
    }

    @Test func paletteKeepsEveryRepositoryWhenAMachineHasNotReported() async throws {
        var snapshot = try PortfolioFixture().snapshot
        let sentence = "No reading from Travel (unreachable: version mismatch)"
        snapshot.setAside = .unknown(sentence: sentence)
        try await withPalette(snapshot) { workWindow, palette in
            #expect(workWindow.store.projection.unreportedDetail == sentence)
            #expect(workWindow.store.projection.setAsideCount(attended: []) == 0)
            #expect(workWindow.store.projection.portfolioRows(.init()).count == 42)
            palette.open(.search, in: workWindow)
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
        let tree = WorkTreeProjection(list: fixture.list, machines: restored.machines,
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
        let all = tree.portfolioRows(.init(records: .allRecords))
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
        let recovered = tree.portfolioRows(.init(records: .allRecords, search: search.search))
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
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot).window()
        #expect(workWindow.canvas == .portfolio)
        #expect(workWindow.state.expandedWork == [])
        let tree = workWindow.store.projection
        let leaf = fixture.list.works[3]
        #expect(leaf.title.count == 300)
        #expect(leaf.displayName == "record-run")
        let path = tree.branchPath(to: leaf.id).reversed()
        let hits = tree.portfolioRows(.init(search: leaf.id.rawValue))
        #expect(hits.map(\.id) == Array(path) + [leaf.id])
        #expect(hits.map(\.depth) == [0, 1, 2, 3])
        #expect(hits.last?.rollup == nil)
        #expect(tree.portfolioRows(.init(search: "launch sequence")).last?.id == leaf.id)
        #expect(workWindow.state.expandedWork == [])
        for id in path {
            #expect(tree.portfolioRows(workWindow.portfolioQuery).contains { $0.id == id && $0.expanded == false })
            workWindow.toggleBranch(id)
        }
        #expect(tree.portfolioRows(workWindow.portfolioQuery).contains { $0.id == leaf.id })
        let root = try #require(path.first)
        workWindow.toggleBranch(root)
        workWindow.state.portfolioRecords = .allRecords
        #expect(!workWindow.canStep(.back))
        workWindow.noteScroll(123, on: .portfolio)
        workWindow.navigate(to: .init(place: .work(leaf.id)))
        #expect(workWindow.canvas == .work(leaf.id))
        #expect(workWindow.state.expandedWork == Set(path))
        #expect(tree.portfolioRows(workWindow.portfolioQuery).contains { $0.id == leaf.id })
        let primary = try #require(tree.states[leaf.id]?.first?.value.primarySessionId)
        #expect(tree.chatSessions(for: workWindow.canvas).first == .init(machine: "desk", id: primary))
        workWindow.step(.back)
        #expect(workWindow.canvas == .portfolio)
        #expect(workWindow.restoringVisit.scrollOffsetY == 123)
        #expect(workWindow.state.portfolioRecords == .allRecords)
        #expect(workWindow.store.attendedWork.isEmpty)
        await workWindow.store.preferences.flush()
        #expect(DesktopPreferencesStore.load(from: directory).windows.first == workWindow.state)
        #expect(await transport.callCount == 0)
    }

    @Test func countsAndDrillDownUseOneStrongestLiveStatusPerWork() async throws {
        let fixture = try PortfolioFixture()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let workWindow = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: fixture.snapshot).window()
        let tree = workWindow.store.projection
        let studio = try #require(workWindow.sidebarEntries.first)
        let counts = try #require(studio.rollup)
        #expect(counts.open == 2925)
        #expect(counts.waiting == 1 && counts.working == 1 && counts.stopped == 1)
        #expect(studio.execution?.value.status == .waiting)
        #expect(tree.waiting.count == 2)
        #expect(tree.activity(in: nil).waiting == 1)
        let stale = try #require(workWindow.sidebarEntries.first { $0.work.displayName == "offline" }?.rollup)
        #expect(stale.working == 0 && stale.strongest == nil)
        #expect(stale.staleMachines["away"] == fixture.machines["away"]?.state?.observedAt)
        workWindow.drillDown(studio.id, .working)
        let hits = tree.portfolioRows(workWindow.portfolioQuery)
        #expect(hits.map(\.work.displayName) == ["studio", "delivery", "Stream build logs"])
        #expect(workWindow.state.expandedWork == [])
        #expect(workWindow.sidebarEntries.allSatisfy { $0.expanded == nil })
        #expect(tree.portfolioRows(.init(filter: .working)).last?.work.title == "Outside studio")
        #expect(tree.portfolioRows(.init(filter: .idle)).isEmpty)
    }

    @Test func sidebarFiltersAndRecoveryLeaveRoutingAlone() async throws {
        let fixture = try PortfolioFixture(attended: true)
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let transport = try WorkFixtureTransport()
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: fixture.snapshot).window()
        let sidebar = WorkSidebarView(window: workWindow)
        let leaf = fixture.list.works[3]
        let expansion = workWindow.state.expandedWork
        workWindow.state.expandedWork = []
        try sidebar.inspect().find(button: "Attended").tap()
        #expect(workWindow.sidebarEntries.map(\.title) == ["studio", "delivery"])
        workWindow.setScope(fixture.list.works[2].id)
        #expect(workWindow.sidebarEntries.map(\.title) == ["Sprint", "record-run"])
        #expect(workWindow.sidebarEntries.allSatisfy { $0.expanded == nil })
        #expect(workWindow.state.expandedWork == [])
        try sidebar.inspect().find(button: "record-run").tap()
        #expect(workWindow.canvas == .work(leaf.id))
        #expect(workWindow.state.expandedWork == expansion)
        workWindow.setScope(nil)
        workWindow.drillDown(leaf.id, .working)
        workWindow.portfolioSearch = "impossible"
        try sidebar.inspect().find(button: "34 set aside").tap()
        #expect(workWindow.canvas == .portfolio)
        #expect(!workWindow.portfolioQuery.filtered)
        #expect(workWindow.portfolioQuery.records == .allRecords)
        #expect(workWindow.sidebarQuery.records == .repositories)
        #expect(workWindow.store.attendedWork == [leaf.id])
        await workWindow.store.preferences.flush()
        #expect(DesktopPreferencesStore.load(from: directory).windows.first?.sidebarFilter.attendedOnly == true)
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
        #expect(store.projection.activity(in: nil).waiting == 0)
        #expect(store.attendanceHelp(child) == "Attend · Its checkpoints come to you on this Mac. Its conversation can answer for unattended Work beneath it.")
        #expect(store.attendanceHelp(area) == "Unattend · Checkpoints still come to you. This conversation stops waking automatically.")
        #expect(store.attendanceHelp(WorkId("working")) == "Unattend · delivery’s conversation can answer its checkpoints while open on this Mac. Otherwise they come to you.")
        #expect(store.attendanceHelp(WorkId("failed")) == store.attendanceHelp(area))
    }

    @Test func unattendNeedsEveryAttendingMachineOnline() async throws {
        var snapshot = try PortfolioFixture(conductor: true, largeCatalog: false).snapshot
        let work = WorkId("failed")
        // Travel attends live. Studio holds a cached copy of the same attendance.
        let state = try #require(snapshot.machines["travel"]?.state)
        for name in ["Studio", nil] {
            snapshot.machines["studio"] = MachineReport(name: name, state: state)
            try await withPalette(snapshot, localMachineId: "desk") { window, _ in
                #expect(!window.canChangeAttendance(work))
                #expect(window.store.attendanceHelp(work) == "Unattend · \(name ?? "Another Machine") is offline.")
                #expect(window.store.canApply(.abandon, to: work))
            }
        }
    }

    @Test func expansionSeedsOnlyOnceAfterTheFirstMachineReport() throws {
        let fixture = try PortfolioFixture(attended: true)
        var state = WorkWindowState()
        state.seedExpansion(in: WorkTreeProjection(list: fixture.list, machines: [:]))
        #expect(state.expandedWork == nil)
        state.seedExpansion(in: fixture.tree)
        #expect(state.expandedWork?.contains(WorkId("intermediate")) == true)
        state.expandedWork = []
        let data = try JSONEncoder().encode(state)
        var restored = try JSONDecoder().decode(WorkWindowState.self, from: data)
        restored.seedExpansion(in: fixture.tree)
        #expect(restored.expandedWork == [])
    }
}

struct PortfolioFixture {
    struct Checkout: Sendable {
        let standing: RegistrationStanding
        let launchable: Bool
        let sentence: @Sendable (String) -> String

        static let current = Self(standing: .current, launchable: true) { "Checkout at \($0)." }
        static let unreadable = Self(standing: .current, launchable: false) { "Checkout unreadable at \($0)." }
        static let temporary = Self(standing: .temporary, launchable: true) { "Temporary checkout at \($0)." }
        static let checkoutMissing = Self(standing: .checkoutMissing, launchable: false) { "Checkout missing at \($0)." }
        static let unlisted = Self(standing: .notSelected, launchable: true) { "Not in the manual list (\($0))." }
        static let removed = Self(standing: .notSelected, launchable: false) { "Removed from Repositories (\($0))." }

        func fields(at path: String, foundAt: [String] = []) -> [String: Any] {
            let paths = standing == .checkoutMissing ? foundAt : []
            var text = sentence(path)
            if !paths.isEmpty { text += " Found at \(paths.joined(separator: " and "))." }
            return ["path": path, "found_at": paths, "standing": standing.rawValue,
                    "launchable": launchable, "sentence": text]
        }
    }

    let list: WorkList
    let machines: [String: MachineReport]
    let setAside: SetAside
    var snapshot: DesktopSnapshotCache.Snapshot { .init(work: list, machines: machines, setAside: setAside) }
    var tree: WorkTreeProjection { WorkTreeProjection(list: list, machines: machines, setAside: setAside) }

    init(attended: Bool = false, conductor: Bool = false, largeCatalog: Bool = true,
         deskId: String = "desk", stoppedRun: RunState? = nil, studioCheckout: Checkout = .unlisted,
         foundAt: [String] = [], queued: Bool = false,
         editWorks: (inout [[String: Any]]) throws -> Void = { _ in }) throws {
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
        let earlier = try #require(registrations.first { $0["standing"] as? String == "earlier_id" })
        let unlisted = try #require(registrations.first { $0["standing"] as? String == "not_selected" })
        var records: [Fields] = []
        func add(_ id: String, _ title: String, to parent: String) {
            var item = nodes[0]
            item["id"] = id
            item["kind"] = "task"
            item["parent_id"] = parent
            item["title"] = title
            nodes.append(item)
        }
        func repository(_ id: String, _ name: String, _ registration: Fields, remote: String? = nil) {
            add(id, name, to: root)
            nodes[nodes.count - 1]["kind"] = "repository"
            nodes[nodes.count - 1]["repository"] = ["remote_url": remote as Any? ?? NSNull()]
            var record = registration
            record["repository_id"] = id
            records.append(record)
        }
        nodes[3]["title"] = "Launch sequence" + String(repeating: "x", count: 285)
        nodes[3]["parent_id"] = "intermediate"
        add("intermediate", "Sprint", to: area)
        if queued {
            add("release", "Release", to: area)
            add("docs", "Docs", to: "release")
            add("cli", "CLI", to: "release")
            add("guide", "Publish the migration guide", to: "release")
        }
        add("working", "Stream build logs", to: area)
        add("failed", "Verify release notes", to: area)
        repository("repo_101", "api", Checkout.current.fields(at: "/src/api"), remote: "git@example.com:north/api.git")
        repository("repo_102", "api", Checkout.current.fields(at: "/src/api"), remote: "https://example.com/south/api.git")
        repository("repo_one", "local", Checkout.current.fields(at: "/first/local"))
        repository("repo_two", "local", Checkout.current.fields(at: "/second/local"))
        repository("repo_offline", "offline", Checkout.checkoutMissing.fields(at: "/src/offline"))
        add("stale", "Held reading", to: "repo_offline")
        repository("repo_test", "test", Checkout.temporary.fields(at: "/tmp/test"))
        add("notes", "Notes", to: root)
        add("outside", "Outside studio", to: "notes")
        var hidden: [WorkId] = []
        for i in 1...(largeCatalog ? 30 : 3) {
            let id = "repo_temp\(i)"
            hidden.append(WorkId(id))
            repository(id, "archive \(i)", i == 2 ? unlisted : Checkout.checkoutMissing.fields(at: "/tmp/\(i)"))
            add("task_old\(i)", "Orphan plan \(i)", to: id)
            if i == 1 {
                nodes[nodes.count - 1]["tracker"] = [
                    "provider": "linear", "kind": "issue", "external_id": "issue-913",
                    "identifier": "LOO-913", "url": NSNull(),
                ] as Fields
            }
        }
        for i in 1...(largeCatalog ? 4 : 1) {
            hidden.append(WorkId("repo_old\(i)"))
            repository("repo_old\(i)", "studio", earlier)
        }
        setAside = .known(repositories: hidden)
        while largeCatalog && nodes.count < 3000 { add("plan\(nodes.count)", "Planned work", to: area) }
        try editWorks(&nodes)
        body["works"] = nodes
        body["routes"] = Dictionary(uniqueKeysWithValues: try nodes.map { node in
            let id = try #require(node["id"] as? String)
            return (id, id == "stale" ? "away" : deskId)
        })
        list = try JSONDecoder().decode(WorkList.self, from: JSONSerialization.data(withJSONObject: body))

        var waiting = try #require((state["works"] as? [Fields])?.first)
        waiting["attended"] = attended
        var checkpoints = try #require(waiting["checkpoints"] as? [Fields])
        if !conductor { checkpoints[0]["addressee"] = ["kind": "person"] }
        waiting["checkpoints"] = checkpoints
        func execution(_ id: String, _ status: WorkExecutionStatus, failed: Bool = false) -> Fields {
            var report = waiting
            report["work_id"] = id
            report.setExecutionStatus(status, failed: failed)
            report["attended"] = false
            report["sessions"] = []
            report["checkpoints"] = []
            report["workspaces"] = []
            report["primary_run"] = NSNull()
            report["agent"] = NSNull()
            report["primary_session_id"] = NSNull()
            return report
        }
        func machine(_ name: String, _ registrations: [Fields], _ executions: [Fields]) throws -> MachineReport {
            state["works"] = executions
            state["repositories"] = registrations
            let reading = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: state))
            var report = MachineReport(name: name, state: reading)
            report.stateReach = .live
            return report
        }
        var app = studioCheckout.fields(at: "/src/app", foundAt: foundAt)
        app["repository_id"] = studio
        records.append(app)
        var test = Checkout.current.fields(at: "/src/test")
        test["repository_id"] = "repo_test"
        var away = try machine("Away", [test], [execution("stale", .working)])
        away.stateReach = .unreachable(lastSeenAt: nil, reason: "Offline")
        var working = execution("working", .working)
        var remote = execution("failed", .working)
        var desk: [Fields] = []
        if conductor {
            var parent = execution(area, .idle)
            parent["attended"] = true
            parent["primary_session_id"] = waiting["primary_session_id"]
            parent["sessions"] = waiting["sessions"]
            desk.append(parent)
            waiting["sessions"] = []
            waiting["primary_session_id"] = NSNull()
            waiting["workspaces"] = []
            waiting.setExecutionStatus(.working)
            working["attended"] = true
            // Delivery's primary Session on Desk cannot accept checkpoints on Travel.
            remote["attended"] = true
        }
        var stopped = execution("failed", .stopped, failed: stoppedRun == nil || stoppedRun == .failed)
        if let stoppedRun {
            stopped["primary_run"] = ["id": "run_verify", "state": stoppedRun.rawValue, "current_step_id": NSNull()] as Fields
            stopped["sentence"] = stoppedRun == .failed ? "Release failed at verify." : "Release stopped at verify."
        }
        var travel = [remote, execution("outside", .working)]
        if queued {
            let data = try loadFixtureData("contract_work_executions.json")
            let rows = try #require(JSONSerialization.jsonObject(with: data) as? [Fields])
            for (id, status) in [("docs", "waiting"), ("cli", "failed")] {
                var row = try #require(rows.first { ($0["completion"] as? Fields)?["status"] as? String == status })
                row["work_id"] = id
                desk.append(row)
            }
            var guide = execution("guide", .idle)
            let sentence = "Completion is queued. Finish now: lf work complete guide"
            guide["completion"] = ["status": "waiting", "word": "Completion queued", "sentence": sentence]
            guide["sentence"] = sentence
            desk.append(guide)
            travel.append(execution("docs", .idle))
        }
        desk += [waiting, working, stopped]
        machines = [
            deskId: try machine("Desk", records, desk),
            "travel": try machine("Travel", [], travel),
            "away": away,
        ]
    }
}
