import Foundation
import Observation
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct WorkAttentionTests {
    @Test func alertsFollowHumanBoundariesAndIgnoreBaselinesAndFocusedWork() async throws {
        let fixture = try WorkFixtureTransport()
        let snapshot = await fixture.snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" }?.key)
        let machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let work = try #require(machines[laptop]?.state?.works.first?.workId)
        let cached = WorkTreeProjection(works: works, machines: snapshot.machines)
        let ready = WorkTreeProjection(works: works, machines: machines)
        func changes(_ previous: WorkTreeProjection, _ next: WorkTreeProjection, focused: WorkId? = nil) -> [AttentionNotification] {
            AttentionNotificationService.changes(from: previous, to: next, focused: focused)
        }
        #expect(changes(cached, ready).isEmpty)
        #expect(changes(ready, cached).isEmpty)
        #expect(changes(ready, ready).isEmpty)

        var running = machines
        var state = try #require(running[laptop]?.state)
        var frame = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var executions = try #require(frame["works"] as? [[String: Any]])
        executions[0].setExecutionStatus(.idle)
        frame["works"] = executions
        state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        running[laptop]?.state = state
        let idle = WorkTreeProjection(works: works, machines: running)
        #expect(changes(idle, ready).filter { $0.work == work }.map(\.sentence) == ["Land the checked head?"])
        #expect(changes(idle, ready, focused: work).allSatisfy { $0.work != work })

        var run = try #require(executions[0]["primary_run"] as? [String: Any])
        run["state"] = "failed"
        executions[0]["primary_run"] = run
        executions[0].setExecutionStatus(.stopped, failed: true)
        executions[0]["sentence"] = "Implement exited with status 1."
        frame["works"] = executions
        running[laptop]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        let failed = WorkTreeProjection(works: works, machines: running)
        #expect(changes(idle, failed).map(\.sentence) == ["Implement exited with status 1."])

        run["state"] = "interrupted"
        executions[0]["primary_run"] = run
        executions[0].setExecutionStatus(.stopped)
        executions[0]["sentence"] = "Held here."
        frame["works"] = executions
        running[laptop]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        let held = WorkTreeProjection(works: works, machines: running)
        #expect(changes(failed, held).isEmpty)
    }

    @Test func failedCompletionNotifiesOnceWhenItAppearsOrReturnsAfterRepair() throws {
        let fixture = try PortfolioFixture(largeCatalog: false, queued: true)
        let waiting = fixture.tree
        let work = WorkId("cli")
        let sentence = try #require(waiting.status(for: work)?.completion?.sentence)
        var machines = fixture.machines
        machines["desk"]?.stateReach = .cached
        let cached = WorkTreeProjection(works: fixture.list.works, machines: machines)
        #expect(cached.waitingItems(for: work).isEmpty)
        #expect(AttentionNotificationService.changes(from: cached, to: waiting, focused: nil).isEmpty)

        let state = try #require(machines["desk"]?.state)
        var frame = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(state)) as? [String: Any])
        var rows = try #require(frame["works"] as? [[String: Any]])
        let index = try #require(rows.firstIndex { $0["work_id"] as? String == "cli" })
        rows[index].setExecutionStatus(.working)
        rows[index]["primary_run"] = ["id": "run_repair", "state": "running", "current_step_id": NSNull()] as [String: Any]
        frame["works"] = rows
        machines["desk"]?.stateReach = .live
        machines["desk"]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        let repair = WorkTreeProjection(works: fixture.list.works, machines: machines)
        #expect(repair.waitingItems(for: work).isEmpty)
        #expect(AttentionNotificationService.changes(from: waiting, to: repair, focused: nil).isEmpty)
        #expect(AttentionNotificationService.changes(from: repair, to: waiting, focused: nil).map(\.sentence) == [sentence])
        #expect(AttentionNotificationService.changes(from: waiting, to: waiting, focused: nil).isEmpty)
        #expect(AttentionNotificationService.changes(from: repair, to: waiting, focused: work).isEmpty)
    }

    @Test func waitingUsesMachineStepAndGenerationEvenWhenQuestionsMatch() async throws {
        let snapshot = await (try WorkFixtureTransport()).snapshot()
        let works = try #require(snapshot.work?.works)
        let laptop = try #require(snapshot.machines.first { $0.value.name == "Laptop" })
        let studio = try #require(snapshot.machines.first { $0.value.name == "Studio Mac" })
        let original = try #require(laptop.value.state)
        var machines = snapshot.machines.mapValues { report in
            var live = report
            live.stateReach = .live
            return live
        }
        let previous = WorkTreeProjection(works: works, machines: machines)
        let prior = try #require(previous.waiting.first)
        var frame = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(original)) as? [String: Any])
        var executions = try #require(frame["works"] as? [[String: Any]])
        let checkpoints = try #require(executions[0]["checkpoints"] as? [[String: Any]])
        let first = try #require(checkpoints.first)
        var reissued = first
        let generation = try #require(first["generation"] as? Int)
        reissued["generation"] = generation + 1
        var forSession = first
        forSession["addressee"] = ["kind": "session", "session_id": "session_fixture"]
        forSession["generation"] = generation + 2
        executions[0]["checkpoints"] = [first, first, reissued, forSession]
        frame["works"] = executions
        machines[laptop.key]?.state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
        machines[studio.key]?.state = original
        let current = WorkTreeProjection(works: works, machines: machines)
        #expect(current.waiting.count == 3)
        #expect(Set(current.waiting.map(\.id)).count == 3)
        #expect(current.waiting.allSatisfy { $0.work == prior.work && $0.sentence == prior.sentence })
        #expect(AttentionNotificationService.changes(from: previous, to: current, focused: nil).map(\.sentence)
            == [prior.sentence, prior.sentence])
        if let other = current.waiting.first(where: { $0.machine == studio.key }), case .stop(let stop) = other {
            #expect(current.answeringCheckpoint(for: prior.work, selected: stop.id)?.machine == studio.key)
        } else {
            Issue.record("Expected a live checkpoint on Studio Mac")
        }
    }

    @Test(.timeLimit(.minutes(1)))
    func storePublishesProjectChangesWhileDeliveryIsWaiting() async throws {
        let fixture = try WorkFixtureTransport()
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let suite = "attention-notification-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer {
            defaults.removePersistentDomain(forName: suite)
            try? FileManager.default.removeItem(at: directory)
        }
        try seedWorkCache(await fixture.snapshot(), in: directory)
        defaults.set(true, forKey: AttentionNotificationService.enabledKey)
        let delivery = HoldingDelivery()
        let store = WorkStore(transport: fixture, directory: directory,
                               attentionNotifications: .init(delivery: delivery, defaults: defaults))
        try await withThrowingTaskGroup(of: Void.self) { group in
            group.addTask { await store.observe() }
            defer { group.cancelAll() }
            try await awaitWorkChange { store.machines.values.allSatisfy { $0.stateReach.isLive } }
            let studio = try #require(store.machines.first { $0.value.name == "Studio Mac" }?.key)
            let address = WorkTreeProjection.SessionAddress(machine: studio, id: "session_work_fixture")
            let work = try #require(store.projection.work(for: address))

            let reported = try #require(store.machines[studio]?.state)
            var remote = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(reported)) as? [String: Any])
            var executions = try #require(remote["works"] as? [[String: Any]])
            let healthy = remote
            var run = try #require(executions[0]["primary_run"] as? [String: Any])
            run["state"] = "failed"
            executions[0]["primary_run"] = run
            executions[0].setExecutionStatus(.stopped, failed: true)
            executions[0]["sentence"] = "Implement exited with status 1."
            remote["works"] = executions
            func state(_ body: [String: Any]) throws -> MachineState {
                try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
            }

            await fixture.publishState(.live(value: try state(remote)), to: studio)
            defer { delivery.release() }
            try await awaitWorkChange { delivery.notice != nil }
            let notification = try #require(delivery.notice)
            #expect(notification.work == work)
            #expect(notification.sentence == "Implement exited with status 1.")
            await fixture.publishState(.live(value: try state(healthy)), to: studio)
            try await awaitWorkChange { store.projection.status(for: work)?.failed == false }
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
