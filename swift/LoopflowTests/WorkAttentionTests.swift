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
        let state = try #require(machines[laptop]?.state)
        let work = try #require(state.works.first?.workId)
        let cached = WorkTreeProjection(works: works, machines: snapshot.machines)
        let ready = WorkTreeProjection(works: works, machines: machines)
        #expect(changes(cached, ready).isEmpty)
        #expect(changes(ready, cached).isEmpty)
        #expect(changes(ready, ready).isEmpty)

        var running = machines
        running[laptop]?.state = try state.editingExecution(work) { $0.setExecutionStatus(.idle) }
        let idle = WorkTreeProjection(works: works, machines: running)
        #expect(changes(idle, ready).filter { $0.work == work }.map(\.sentence) == ["Land the checked head?"])
        #expect(changes(idle, ready, focused: work).allSatisfy { $0.work != work })

        running[laptop]?.state = try state.stoppingRun(work, .failed, "Implement exited with status 1.")
        let failed = WorkTreeProjection(works: works, machines: running)
        #expect(changes(idle, failed).map(\.sentence) == ["Implement exited with status 1."])

        running[laptop]?.state = try state.stoppingRun(work, .interrupted, "Held here.")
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
        #expect(changes(cached, waiting).isEmpty)

        machines["desk"]?.stateReach = .live
        let state = try #require(machines["desk"]?.state)
        machines["desk"]?.state = try state.editingExecution(work) { row in
            row.setExecutionStatus(.working)
            row["primary_run"] = ["id": "run_repair", "state": "running", "current_step_id": NSNull()] as [String: Any]
        }
        let repair = WorkTreeProjection(works: fixture.list.works, machines: machines)
        #expect(repair.waitingItems(for: work).isEmpty)
        #expect(changes(waiting, repair).isEmpty)
        #expect(changes(repair, waiting).map(\.sentence) == [sentence])
        #expect(changes(waiting, waiting).isEmpty)
        #expect(changes(repair, waiting, focused: work).isEmpty)
    }

    private func changes(_ previous: WorkTreeProjection, _ next: WorkTreeProjection,
                         focused: WorkId? = nil) -> [AttentionNotification] {
        AttentionNotificationService.changes(from: previous, to: next, focused: focused)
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
        machines[laptop.key]?.state = try original.editingExecution(prior.work) { row in
            let checkpoints = try #require(row["checkpoints"] as? [[String: Any]])
            let first = try #require(checkpoints.first)
            var reissued = first
            let generation = try #require(first["generation"] as? Int)
            reissued["generation"] = generation + 1
            var forSession = first
            forSession["addressee"] = ["kind": "session", "session_id": "session_fixture"]
            forSession["generation"] = generation + 2
            row["checkpoints"] = [first, first, reissued, forSession]
        }
        machines[studio.key]?.state = original
        let current = WorkTreeProjection(works: works, machines: machines)
        #expect(current.waiting.count == 3)
        #expect(Set(current.waiting.map(\.id)).count == 3)
        #expect(current.waiting.allSatisfy { $0.work == prior.work && $0.sentence == prior.sentence })
        #expect(changes(previous, current).map(\.sentence) == [prior.sentence, prior.sentence])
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

            let healthy = try #require(store.machines[studio]?.state)
            let failed = try healthy.stoppingRun(work, .failed, "Implement exited with status 1.")
            await fixture.publishState(.live(value: failed), to: studio)
            defer { delivery.release() }
            try await awaitWorkChange { delivery.notice != nil }
            let notification = try #require(delivery.notice)
            #expect(notification.work == work)
            #expect(notification.sentence == "Implement exited with status 1.")
            await fixture.publishState(.live(value: healthy), to: studio)
            try await awaitWorkChange { store.projection.status(for: work)?.failed == false }
        }
    }
}

private extension MachineState {
    func stoppingRun(_ work: WorkId, _ state: RunState, _ sentence: String) throws -> MachineState {
        try editingExecution(work) { row in
            var run = try #require(row["primary_run"] as? [String: Any])
            run["state"] = state.rawValue
            row["primary_run"] = run
            row.setExecutionStatus(.stopped, failed: state == .failed)
            row["sentence"] = sentence
        }
    }

    func editingExecution(_ work: WorkId, _ edit: (inout [String: Any]) throws -> Void) throws -> MachineState {
        let index = try #require(works.firstIndex { $0.workId == work })
        var frame = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(self)) as? [String: Any])
        var rows = try #require(frame["works"] as? [[String: Any]])
        try edit(&rows[index])
        frame["works"] = rows
        return try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: frame))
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
