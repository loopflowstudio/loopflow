import Foundation
import Observation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct AtlasAttentionTests {
    @Test func alertsFollowHumanBoundariesAndIgnoreBaselinesAndFocusedWork() async throws {
        let fixture = try AtlasFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.label == "Laptop" }?.key)
        let studio = try #require(snapshot.machines.first { $0.value.label == "Studio Mac" }?.key)
        let machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let work = try #require(machines[laptop]?.state?.works.first?.workId)
        let address = AtlasTreeProjection.SessionAddress(machine: studio, id: "session_atlas_fixture")
        let cached = AtlasTreeProjection(works: works, machines: snapshot.machines)
        let ready = AtlasTreeProjection(works: works, machines: machines)
        let prompt = AtlasTreeProjection(works: works, machines: machines, programStatuses: [address: .blocked])
        let stopped = AtlasTreeProjection(works: works, machines: machines, programStatuses: [address: .error])
        let terminalWork = try #require(prompt.work(for: address))
        let headless = AtlasTreeProjection(works: works, machines: machines, programStatuses: [address: .done])

        func changes(_ previous: AtlasTreeProjection, _ next: AtlasTreeProjection, focused: WorkId? = nil) -> [AttentionNotification] {
            AttentionNotificationService.changes(from: previous, to: next, focused: focused)
        }
        #expect(changes(cached, ready).isEmpty)
        #expect(changes(ready, cached).isEmpty)
        #expect(changes(ready, headless).isEmpty)
        #expect(changes(ready, prompt, focused: terminalWork).isEmpty)
        #expect(changes(prompt, prompt).isEmpty)
        #expect(changes(ready, prompt).map(\.sentence) == ["Terminal is waiting for input."])
        #expect(changes(prompt, stopped).map(\.sentence) == ["Terminal reported an error."])

        var running = machines
        var state = try #require(running[laptop]?.state)
        var frame = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var executions = try #require(frame["works"] as? [[String: Any]])
        executions[0]["status"] = "idle"
        frame["works"] = executions
        state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        running[laptop]?.state = state
        let idle = AtlasTreeProjection(works: works, machines: running)
        #expect(changes(idle, ready).filter { $0.work == work }.map(\.sentence) == ["Waiting for review."])

        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "failed"
        executions[0]["primary_run"] = run
        executions[0]["sentence"] = "Implement exited with status 1."
        frame["works"] = executions
        running[laptop]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        let failed = AtlasTreeProjection(works: works, machines: running)
        #expect(changes(idle, failed).map(\.sentence) == ["Implement exited with status 1."])

        run["state"] = "interrupted"
        executions[0]["primary_run"] = run
        executions[0]["status"] = "held"
        executions[0]["sentence"] = "Held here."
        frame["works"] = executions
        running[laptop]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        let held = AtlasTreeProjection(works: works, machines: running)
        #expect(changes(failed, held).isEmpty)
    }

    @Test(.timeLimit(.minutes(1)))
    func storePublishesProjectChangesWhileDeliveryIsWaiting() async throws {
        let fixture = try AtlasFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let suite = "attention-notification-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: directory)
        }
        try seedAtlasCache(await fixture.snapshot(), in: directory)
        defaults.set(true, forKey: AttentionNotificationService.enabledKey)
        let delivery = HoldingDelivery()
        let store = AtlasStore(transport: fixture, directory: directory,
                               attentionNotifications: .init(delivery: delivery, defaults: defaults))
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitAtlasChange { store.machines.values.allSatisfy { $0.stateReach.isLive } }
            let studio = try #require(store.machines.first { $0.value.label == "Studio Mac" }?.key)
            let address = AtlasTreeProjection.SessionAddress(machine: studio, id: "session_atlas_fixture")
            let work = try #require(store.projection.work(for: address))

            await store.observeProgramStatuses([address: .blocked])
            defer { delivery.release() }
            try await awaitAtlasChange { delivery.notice != nil }
            let notification = try #require(delivery.notice)
            #expect(notification.work == work)
            #expect(notification.sentence == "Terminal is waiting for input.")
            #expect(store.projection.attention[work]?.first?.value == .prompt(session: address))
            await store.observeProgramStatuses([address: .working])
            #expect(store.projection.attention[work] == nil)
        }
    }
}

@MainActor @Observable
private final class HoldingDelivery: NotificationDelivering {
    private(set) var notice: AttentionNotification?
    @ObservationIgnored private var held: CheckedContinuation<Void, Never>?

    func deliver(_ notification: AttentionNotification) async {
        notice = notification
        await withCheckedContinuation { held = $0 }
    }

    func release() {
        held?.resume()
        held = nil
    }
}
