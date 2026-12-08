import Foundation
import Testing

@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasNavigationTests {
    @Test func needsMeUsesLiveFleetEvidenceAndRollsUpCollapsedBranches() async throws {
        let fixture = try AtlasFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        var machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let laptop = try #require(machines.first { $0.value.label == "Laptop" }?.key)
        let reply = try #require(machines[laptop]?.state?.works.first)
        let failed = try #require(machines[studio]?.state?.works.first)
        let parent = try #require(works.first { $0.id == reply.workId }?.parentId)

        var remote = try #require(machines[studio]?.state)
        var body = try fields(remote)
        var execution = try fields(failed)
        var run = try fields(#require(failed.primaryRun))
        run["state"] = "failed"
        execution["primary_run"] = run
        execution["sentence"] = "Implement exited with status 1."
        execution["status"] = "idle"
        var interrupted = execution
        run["state"] = "interrupted"
        interrupted["primary_run"] = run
        interrupted["work_id"] = works[5].id.rawValue
        interrupted["sentence"] = "Implement was interrupted."
        body["works"] = [execution, interrupted]
        remote = try decode(body)
        machines[studio]?.state = remote

        // This Ready machine report contains a blocked landing and an incident.
        var local = try loadFixture("contract_machine_state.json")
        var rows = try #require(local["works"] as? [[String: Any]])
        rows[0]["checkpoints"] = []
        rows[0]["primary_run"] = NSNull()
        rows[0]["sentence"] = "Required checks did not pass."
        local["works"] = rows
        machines[laptop]?.state = try decode(local)

        let projection = AtlasTreeProjection(works: works, machines: machines)
        #expect(projection.attention[reply.workId]?.map(\.value) == [
            .reply(sentence: "Required checks did not pass."), .stopped(sentence: "Failing checks · contract fixtures"),
        ])
        #expect(projection.attention[failed.workId]?.first?.value == .stopped(sentence: "Implement exited with status 1."))
        #expect(projection.attention[works[5].id]?.first?.value == .stopped(sentence: "Implement was interrupted."))
        let expected: Set<WorkId> = [reply.workId, failed.workId, works[5].id]
        let needsMe = AtlasSidebarFilter(needsMe: true)
        let expanded = projection.sidebarTree(open: [], filter: needsMe, collapsed: [], active: failed.workId)
        #expect(Set(expanded.filter { $0.attention != nil }.map(\.id)) == expected)
        #expect(projection.attention.count == expected.count)
        #expect(expanded.first { $0.id == parent }?.attention == nil)

        let collapsed = projection.sidebarTree(open: [], filter: needsMe, collapsed: [parent], active: failed.workId)
        let group = try #require(collapsed.last)
        #expect(group.id == parent)
        #expect(group.hidesActive)
        #expect(group.attention?.value == .stopped(sentence: "Failing checks · contract fixtures"))

        let stopped = AtlasSidebarFilter(run: .stopped, needsMe: true, machine: studio)
        let filtered = projection.sidebarTree(open: [], filter: stopped, collapsed: [], active: nil)
        #expect(filtered.filter { $0.attention != nil }.map(\.id) == [failed.workId, works[5].id])

        machines[studio]?.stateReach = .unreachable(lastSeenAt: remote.observedAt, reason: "offline")
        let cached = AtlasTreeProjection(works: works, machines: machines)
        #expect(Set(cached.attention.keys) == [reply.workId])
        #expect(cached.sidebarTree(open: [failed.workId], filter: .init(run: .stopped),
                                    collapsed: [], active: nil).isEmpty)
        #expect(cached.sidebarTree(open: [failed.workId], filter: .init(machine: studio),
                                    collapsed: [], active: nil).last?.id == failed.workId)
    }

    @Test(.timeLimit(.minutes(1)))
    func doneLoadsEndedWorkOnDemandAndRestoresSidebarPreferences() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        let store = AtlasStore(transport: fixture, directory: directory)
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }

            try await awaitAtlasChange { store.projection.attention.count == 1 }
            let checkpoint = try #require(store.projection.attention.first)
            #expect(checkpoint.value.first?.value == .reply(sentence: "Waiting for review."))
            #expect(store.navigationTargets.isEmpty)
            store.preferences.sidebarFilter.needsMe = true
            #expect(store.navigationTargets.last == .work(checkpoint.key))
            store.preferences.sidebarFilter.needsMe = false
            store.preferences.sidebarFilter.run = .done
            try await awaitAtlasChange { store.sidebarEntries.last?.work.ended != nil }
            let ended = try #require(store.sidebarEntries.last)
            #expect(ended.work.title == "Retired fixture")
            #expect(!store.isOpen(ended.id))

            let parent = try #require(ended.work.parentId)
            store.toggleSidebarBranch(parent)
            #expect(store.navigationTargets.last == .work(parent))
            let relaunched = AtlasStore(transport: fixture, directory: directory)
            #expect(relaunched.preferences == store.preferences)

            store.preferences.sidebarFilter.run = .any
            try await awaitAtlasChange { store.projection.work(ended.id) == nil }
            #expect(store.navigationTargets.isEmpty)
            #expect(await fixture.workTreeScopes == [false, true, false])
        }
    }

    @Test func olderDesktopPreferencesKeepTheirSelection() throws {
        let old = try JSONDecoder().decode(DesktopPreferences.self, from: Data("""
            {"selection":{"work":{"_0":"task_old"}}}
            """.utf8))
        #expect(old.selection == .work(WorkId("task_old")))
        #expect(old.sidebarFilter == AtlasSidebarFilter())
        #expect(old.collapsedWork.isEmpty)
    }

    private func fields(_ value: some Encodable) throws -> [String: Any] {
        try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(value)) as? [String: Any])
    }

    private func decode<Value: Decodable>(_ fields: [String: Any]) throws -> Value {
        try JSONDecoder().decode(Value.self, from: JSONSerialization.data(withJSONObject: fields))
    }
}
