#if os(macOS)
import Foundation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkCompanionTests {
    @Test func retainsLayoutComparisonAndViewportForEachPage() async throws {
        let fixture = CheckoutBrowserFixture.self
        let deck = WorkSessionDeckStore(query: fixture.query())
        let selection = WorkPageSelection.work(fixture.work)
        let companion = deck.companion(for: selection)
        companion.follow(fixture.checkout)
        companion.layout = .session
        companion.splitRatio = 0.75
        let turn = WorkChangeRange.turn(before: "abc", after: "def")

        let narrow: CGFloat = 620
        companion.open(.changes(turn), splitWidth: narrow)
        let sizing = SplitSizing(extent: narrow, firstMinimum: 240, secondMinimum: 240)
        let width = narrow * (1 - companion.splitRatio) - sizing.divider / 2
        #expect(companion.layout == .both)
        #expect(abs(width - (narrow - 240 - sizing.divider)) < 0.01)
        #expect(companion.view == .changes(turn))
        let request = try #require(companion.changes.request)
        companion.changes.noteScroll(125, for: request)
        companion.changes.reload()
        #expect(companion.changes.scrollOffset == 125)
        companion.open(.changes(.branch), splitWidth: 1_000)
        #expect(companion.changes.scrollOffset == 0)
        companion.open(.changes(turn), splitWidth: 1_000)
        #expect(companion.changes.scrollOffset == 125)
        companion.changes.noteScroll(0, for: request)
        #expect(companion.changes.scrollOffset == 125)

        companion.layout = .session
        let ratio = companion.splitRatio
        let other = deck.companion(for: .work(WorkId("other")))
        #expect(other.layout == .both)
        #expect(other.view == .page)
        let returned = deck.companion(for: selection)
        #expect(returned.view == .changes(turn))
        #expect(returned.layout == .session)
        #expect(returned.splitRatio == ratio)
    }

    @Test func resolvesTheCheckoutFromThePageAndIgnoresCachedReports() throws {
        let data = try loadFixtureData("contract_machine_state.json")
        let state = try JSONDecoder().decode(MachineState.self, from: data)
        let execution = try #require(state.works.first)
        let work = execution.workId
        let workspace = try #require(execution.workspaces.first).id
        let session = try #require(execution.sessions.first).id

        var first = MachineReport(label: "Laptop", state: state)
        first.stateReach = .live
        var owner = MachineReport(label: "Studio", state: state)
        owner.stateReach = .live
        let contract = try loadFixture("contract_work.json")
        let list = try #require(contract["list"] as? [String: Any])
        let rows = try #require(list["works"] as? [[String: Any]])
        var row = try #require(rows.first { $0["id"] as? String == work.rawValue })
        row["owner"] = ["machine_id": "studio", "person": "Owner", "person_id": NSNull(), "person_key": NSNull()]
        let node = try JSONDecoder().decode(Work.self, from: JSONSerialization.data(withJSONObject: row))

        let projection = WorkTreeProjection(works: [node], machines: ["laptop": first, "studio": owner])
        let preferred = WorkCheckout(machine: "studio", workspace: workspace, work: work)
        let alternate = WorkCheckout(machine: "laptop", workspace: workspace, work: work)
        #expect(projection.checkout(for: .work(work)) == preferred)
        #expect(projection.checkout(for: .session(machineId: "laptop", id: session)) == preferred)
        #expect(projection.checkout(for: .session(machineId: "studio", id: session)) == preferred)
        #expect(projection.checkout(for: .workspace(machineId: "laptop", id: workspace)) == alternate)
        let unbound = try #require(state.unboundWorkspaces.first)
        #expect(projection.checkout(for: .workspace(machineId: "laptop", id: unbound.id)) == nil)
        let unboundSession = try #require(state.unboundSessions.first)
        #expect(projection.checkout(for: .session(machineId: "laptop", id: unboundSession.id)) == nil)
        #expect(projection.checkout(for: .work(WorkId("unstarted"))) == nil)

        owner.stateReach = .cached(at: nil)
        let offline = WorkTreeProjection(works: [node], machines: ["laptop": first, "studio": owner])
        #expect(offline.checkout(for: .work(work)) == alternate)
        #expect(offline.checkout(for: .workspace(machineId: "studio", id: workspace)) == nil)
    }

    @Test func readsBranchAndTurnChangesAndFetchesOnlyTheRequestedPatch() async throws {
        let fixture = CheckoutBrowserFixture.self
        let calls = CheckoutReadLog()
        let turn = WorkChangeRange.turn(before: String(repeating: "a", count: 40), after: String(repeating: "b", count: 40))
        let companion = fixture.companion(.changes(.branch), query: fixture.query { await calls.append($0) })
        let changes = companion.changes
        let branch = try #require(changes.request)
        await changes.readChanges(branch)
        await changes.readChanges(branch)
        #expect(changes.listing.current?.map(\.path) == [fixture.path, "README.md"])
        #expect(changes.patches.isEmpty)
        await changes.readPatch(fixture.path, for: branch)
        let branchPatch = try #require(changes.patches[fixture.path]?.current)
        #expect(branchPatch.after == nil)
        #expect(branchPatch.file?.lines.filter { $0.kind == .added }.count == 2)

        companion.show(.changes(turn))
        let request = try #require(changes.request)
        #expect(changes.patches.isEmpty)
        await changes.readChanges(request)
        await changes.readPatch(fixture.path, for: request)
        let turnPatch = try #require(changes.patches[fixture.path]?.current)
        #expect(turnPatch.before == turn.base)
        #expect(turnPatch.after == turn.head)
        #expect(await calls.reads == [
            .workChanges(work: fixture.work, base: "parent", head: nil, machine: fixture.machine),
            .workDiff(work: fixture.work, path: fixture.path, base: "parent", head: nil, draft: nil, machine: fixture.machine),
            .workChanges(work: fixture.work, base: turn.base, head: turn.head, machine: fixture.machine),
            .workDiff(work: fixture.work, path: fixture.path, base: turn.base, head: turn.head, draft: nil, machine: fixture.machine),
        ])
    }

    @Test func dropsPendingReadsWhenChangingCheckoutAndClosesAPageBackToItsPriorView() async throws {
        let (started, signal) = AsyncStream.makeStream(of: Void.self)
        let (released, release) = AsyncStream.makeStream(of: Void.self)
        let fixture = CheckoutBrowserFixture.self
        let turn = WorkChangeRange.turn(before: "abc", after: "def")
        let companion = fixture.companion(.changes(turn), query: fixture.query { read in
            if case .workDiff = read {
                signal.yield(())
                for await _ in released { break }
            }
        })
        companion.show(.reviewPage(path: ".lf/scratch/first.html"))
        companion.show(.reviewPage(path: ".lf/scratch/second.html"))
        companion.closePage()
        #expect(companion.view == .changes(turn))

        let changes = companion.changes
        let request = try #require(changes.request)
        let pending = Task { await changes.readPatch(fixture.path, for: request) }
        defer { pending.cancel(); signal.finish(); release.finish() }
        for await _ in started { break }
        companion.follow(nil)
        #expect(companion.view == .page)
        #expect(companion.files.listingRequest == nil)
        #expect(changes.request == nil)
        companion.follow(fixture.checkout)
        companion.show(.changes(turn))
        release.yield(())
        await pending.value
        #expect(changes.request != request)
        #expect(changes.patches.isEmpty)
    }

    @Test func retriesAFailedPatchWithoutReloadingTheChangesListOrOtherFiles() async throws {
        let fixture = CheckoutBrowserFixture.self
        let calls = CheckoutReadLog()
        let readme = ServedRead.workDiff(work: fixture.work, path: "README.md", base: "parent", head: nil,
                                         draft: nil, machine: fixture.machine)
        let companion = fixture.companion(.changes(.branch), query: fixture.query { read in
            await calls.append(read)
            if read == readme, await calls.reads.filter({ $0 == readme }).count == 1 {
                throw RegistryQueryError("Machine went offline")
            }
        })
        let changes = companion.changes
        let request = try #require(changes.request)
        await changes.readChanges(request)
        await changes.readPatch("README.md", for: request)
        await changes.readPatch(fixture.path, for: request)
        #expect(changes.patches["README.md"]?.failure == "Machine went offline")
        #expect(changes.patches[fixture.path]?.current?.file != nil)

        await changes.retryPatch("README.md", for: request)
        #expect(changes.patches["README.md"]?.current?.file?.path == "README.md")
        #expect(await calls.reads.count == 4)
    }
}
#endif
