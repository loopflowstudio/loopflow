import Foundation
@testable import Loopflow
@testable import LoopflowMobile
import Testing

/// A Machine whose replies the test hands out one at a time, each to the
/// next write sent, waiting for that write to arrive.
@MainActor
final class HeldMachine {
    private(set) var sent: [String] = []
    private var replies: [CheckedContinuation<Revisions?, any Error>] = []
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func send(_ write: ServedWrite, _ requestID: String) async throws -> Revisions? {
        sent.append(requestID)
        return try await withCheckedThrowingContinuation { reply in
            replies.append(reply)
            if !waiting.isEmpty { waiting.removeFirst().resume() }
        }
    }

    func answer(_ revisions: Revisions?) async {
        await nextReply().resume(returning: revisions)
        await settle()
    }

    func fail(_ error: any Error) async {
        await nextReply().resume(throwing: error)
        await settle()
    }

    private func nextReply() async -> CheckedContinuation<Revisions?, any Error> {
        await nextSend()
        return replies.removeFirst()
    }

    /// Waits until a write is waiting for its reply.
    func nextSend() async {
        if replies.isEmpty { await withCheckedContinuation { waiting.append($0) } }
    }

    /// Lets the change's task run to its next suspension.
    func settle() async {
        for _ in 0..<50 { await Task.yield() }
    }
}

/// A change stays visible until a reading covers the answer or a refusal rolls it back.
@MainActor
struct PendingChangesTests {
    private let machine = HeldMachine()
    private let notices = NoticeCenter()

    private func changes() -> PendingChanges {
        let machine = machine
        return PendingChanges(send: { try await machine.send($0, $1) })
    }

    /// The Tasks whose change a reading at `planning` does not show yet.
    private func hidden(_ changes: PendingChanges, at planning: Int64) -> [String] {
        changes.uncovered(at: at(planning)).compactMap(\.command.task)
    }

    private func at(_ planning: Int64) -> Revisions { Revisions(["planning": planning]) }

    private let work = WorkId("task_11111111111111111111111111111111")

    private func reading(_ planning: Int64) -> Reading<Bool> { .available(true, readAt: at(planning)) }

    private func complete(_ changes: PendingChanges, _ issue: String) {
        changes.make(.complete(task: issue), subject: issue, verb: "completed",
                     write: .workComplete(work: work, children: nil), notices: notices, show: nil)
    }

    @Test func retirementHidesOnlyTheSelectedNoteUntilAReadingOrRefusal() async {
        let changes = changes()
        let id = "mem_11111111111111111111111111111111"
        let previous = at(4)
        changes.read("memory", Reading.available(true, readAt: previous))

        func retire() -> Task<Void, Never> {
            changes.make(.memory(id: id, retiring: true), subject: "Note", verb: "retired",
                         write: .memoryRetire(directory: "/repo", id: id), notices: notices, show: nil)
        }

        let refused = retire()
        #expect(changes.memoryChange(id: id, readAt: previous) == true)
        #expect(changes.memoryChange(id: "other", readAt: previous) == nil)
        await machine.fail(ServerError(code: "invalid", message: "Memory has moved", data: .null))
        await refused.value
        #expect(changes.memoryChange(id: id, readAt: previous) == nil)

        let saved = retire()
        await machine.answer(at(5))
        await saved.value
        #expect(changes.memoryChange(id: id, readAt: previous) == true)
        changes.read("memory", Reading.available(false, readAt: at(5)))
        #expect(changes.memoryChange(id: id, readAt: at(5)) == nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func pauseWaitsForBothPartsOfThePhoneReading(refused: Bool) async throws {
        let changes = changes()
        let answer = try workAnswerRevisions()
        let fence = try #require(answer.domains["planning"])
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let paired = "home_00000000000000000000000000000002"
        let works = AsyncThrowingStream<RawJSON, any Error>.makeStream()
        let machines = AsyncThrowingStream<RawJSON, any Error>.makeStream()
        let saved = SavedReadings(machine: paired, directory: directory)
        let observation = RemoteTaskObservation(saved: saved, machine: paired) { read in
            let feed = read == .machinesState() ? machines : works
            return ServerWatch(updates: feed.stream, checkpoint: { _ in }, cancel: { feed.continuation.finish() })
        }
        defer { observation.close() }
        var readings = observation.readings.makeAsyncIterator()
        func frame(_ body: Any) throws -> RawJSON {
            RawJSON(try JSONSerialization.data(withJSONObject: [
                "answers": NSNull(), "unavailable": NSNull(), "read_at": NSNull(), "body": body,
            ]))
        }
        func fleet(_ planning: Int64) throws -> RawJSON {
            var state = try loadFixture("contract_machine_state.json")
            state["read_at"] = ["planning": planning]
            if planning < fence {
                var rows = try #require(state["works"] as? [[String: Any]])
                var run = try #require(rows[0]["primary_run"] as? [String: Any])
                run["state"] = "running"
                rows[0]["primary_run"] = run
                rows[0]["status"] = "working"
                rows[0]["checkpoints"] = []
                state["works"] = rows
            }
            return try frame([["machine": paired, "label": "Laptop", "reading": ["kind": "live", "value": state]]])
        }
        let fixture = try loadFixture("contract_work.json")
        var list = try #require(fixture["list"] as? [String: Any])
        list["revisions"] = at(fence - 1).domains
        works.continuation.yield(try frame(list))
        machines.continuation.yield(try fleet(fence - 1))
        let initial = try #require(try await readings.next(isolation: MainActor.shared))
        changes.read("tasks", initial)
        let row = try #require(initial.current?.repositories.first?.tasks.first)
        let run = try #require(row.runningRun)
        let id = row.identifier ?? row.id.rawValue
        let pause = changes.make(.pause(task: id), subject: row.title, verb: "paused",
                                 write: .runPause(work: row.id, run: run.status.id, machine: run.machine),
                                 notices: notices, show: nil)
        if refused {
            await machine.fail(ServerError(code: "conflict", message: "Run changed", data: .null, revisions: answer))
        } else {
            await machine.answer(answer)
        }
        await pause.value

        list["revisions"] = answer.domains
        works.continuation.yield(try frame(list))
        let lagging = try #require(try await readings.next(isolation: MainActor.shared))
        changes.read("tasks", lagging)
        #expect(lagging.readAt == at(fence - 1))
        #expect(changes.controlRequest(for: id) == PendingChanges.pausing)
        #expect(changes.apply(to: [row], readAt: lagging.readAt).first?.placements.first?.execution.status == .stopped)

        machines.continuation.yield(try fleet(fence))
        let current = try #require(try await readings.next(isolation: MainActor.shared))
        changes.read("tasks", current)
        #expect(current.readAt == answer)
        #expect(changes.controlRequest(for: id) == nil)
        let reported = try #require(current.current?.repositories.first?.tasks.first)
        #expect(reported.placements.first?.execution.status == .waiting)
        #expect(changes.apply(to: [reported], readAt: current.readAt) == [reported])
    }

    @Test func aRefusedPauseWithoutRevisionsRestoresTheRowImmediately() async throws {
        let changes = changes()
        let state = try JSONDecoder().decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
        let execution = try #require(state.works.first)
        let row = MobileTaskRow(id: execution.workId, title: "Review",
                                placements: [.init(machine: "Laptop", execution: execution)])
        let run = try #require(row.primaryRun)
        changes.read("tasks", reading(4))
        let pause = changes.make(.pause(task: row.id.rawValue), subject: row.title, verb: "paused",
                                 write: .runPause(work: row.id, run: run.status.id, machine: run.machine),
                                 notices: notices, show: nil)
        #expect(changes.apply(to: [row], readAt: at(4)) != [row])
        await machine.fail(ServerError(code: "conflict", message: "Run changed", data: .null))
        await pause.value
        #expect(changes.controlRequest(for: row.id.rawValue) == nil)
        #expect(changes.apply(to: [row], readAt: at(4)) == [row])
    }

    @Test func aChangeWaitsForEveryLiveReadingOfItsMachine() async {
        let changes = changes()
        changes.read("sidebar", reading(4))
        changes.read("board", reading(4))
        changes.make(.abandon(task: "LOO-1"), subject: "LOO-1", verb: "abandoned",
                     write: .workAbandon(work: work), notices: notices, show: nil)
        await machine.answer(Revisions(["planning": 5]))
        changes.read("sidebar", reading(5))
        #expect(changes.changes.count == 1)
        // The board's reading at 4 does not show it yet, the sidebar's at 5 does.
        #expect(hidden(changes, at: 4) == ["LOO-1"])
        #expect(hidden(changes, at: 5).isEmpty)
        changes.ended("board")
        #expect(changes.changes.isEmpty)
    }

    @Test func aRefusalDropsTheChangeAndPostsOneNotice() async {
        let changes = changes()
        var shown = false
        changes.make(.complete(task: "LOO-3"), subject: "LOO-3", verb: "completed",
                     write: .workComplete(work: work, children: nil), notices: notices,
                     show: Notice.Action("Show") { shown = true })
        #expect(changes.uncovered(at: at(4)).map(\.command) == [.complete(task: "LOO-3")])
        await machine.fail(ServerError(code: "conflict", message: "its PR #12 is open", data: .null))
        #expect(changes.changes.isEmpty)
        #expect(notices.current?.text == "LOO-3 couldn't be completed: its PR #12 is open")
        #expect(notices.current?.action?.title == "Show")
        notices.current?.action?.perform()
        #expect(shown)
    }

    @Test func aRefusalWhileOtherWritesMovedTheStoreWaitsForTheReading() async {
        let changes = changes()
        changes.make(.complete(task: "LOO-1"), subject: "LOO-1", verb: "completed",
                     write: .workComplete(work: work, children: nil), notices: notices, show: nil)
        // Another write's planning sync advanced planning while this one failed.
        await machine.fail(ServerError(code: "outcome_unknown", message: "its PR #12 is open", data: .null,
                                       revisions: Revisions(["planning": 6])))
        changes.read("tasks", reading(5))
        #expect(hidden(changes, at: 5) == ["LOO-1"])
        #expect(notices.current?.text == "LOO-1 couldn't be completed: its PR #12 is open")
        changes.read("tasks", reading(6))
        #expect(changes.changes.isEmpty)
    }

    @Test func aRunWaitsForTheFirstPlanningReadingThatCoversIt() async {
        let changes = changes()
        changes.read("tasks", reading(5))
        let start = changes.make(.run(task: "LOO-1"), subject: "LOO-1", verb: "started",
                                 write: .runContinue(work: work), notices: notices, show: nil)
        await machine.answer(at(6))
        await start.value
        #expect(changes.controlRequest(for: "LOO-1") == PendingChanges.starting)
        changes.read("tasks", reading(6))
        #expect(changes.controlRequest(for: "LOO-1") == nil)
    }

    @Test(arguments: [nil, URLError.networkConnectionLost, .notConnectedToInternet, .cannotConnectToHost,
                      .cannotFindHost, .dnsLookupFailed, .timedOut])
    func aLostLinkSendsAgainUnderTheSameRequestID(_ code: URLError.Code?) async throws {
        let changes = changes()
        complete(changes, "LOO-2")
        if let code {
            await machine.fail(URLError(code))
        } else {
            await machine.fail(RegistryQueryError(ServerLink.disconnected))
        }
        // The change sends again only after it marked the link lost.
        await machine.nextSend()
        #expect(changes.link == .blip)
        #expect(changes.acceptsChanges)
        // The answer goes to the second send, under the first one's request ID.
        await machine.answer(Revisions(["planning": 5]))
        #expect(machine.sent.count == 2)
        #expect(Set(machine.sent).count == 1)
        #expect(changes.link == .connected)
        #expect(changes.changes.first?.answer == Revisions(["planning": 5]))
    }

    @Test(arguments: [URLError.cancelled, .badURL, .serverCertificateUntrusted, .userAuthenticationRequired])
    func aURLRefusalDoesNotResend(_ code: URLError.Code) async throws {
        let changes = changes()
        complete(changes, "LOO-2")
        await machine.fail(URLError(code))
        #expect(changes.changes.isEmpty)
        #expect(machine.sent.count == 1)
        #expect(notices.current?.text.contains("couldn't be completed") == true)
    }

    @Test func requestedShowsInTheClickAndARefusalPostsOverIt() async throws {
        let changes = changes()
        changes.request("Keep theirs", subject: "LOO-5", write: .workReopen(work: work), notices: notices)
        #expect(notices.current?.text == "LOO-5 Keep theirs requested")
        await machine.fail(ServerError(code: "conflict", message: "it has no checkout", data: .null))
        #expect(notices.current?.text == "LOO-5 Keep theirs couldn't be requested: it has no checkout")
    }

    @Test func revisionsCoverOnlyWhenEveryDomainIsReached() {
        let answer = Revisions(["planning": 5, "sessions": 2])
        #expect(Revisions(["planning": 5, "sessions": 2, "usage": 1]).covers(answer))
        #expect(!Revisions(["planning": 6]).covers(answer))
        #expect(Revisions([:]).covers(Revisions([:])))
    }

    @Test func aReadingNeverGivesWayToOneReadEarlier() {
        let newer = reading(6)
        #expect(!newer.yields(to: reading(5)))
        #expect(reading(5).yields(to: newer))
        #expect(newer.yields(to: newer.failed("offline")))
    }

    @Test func aNewEventReplacesTheLastAndARefreshedOneRestarts() {
        let center = NoticeCenter()
        center.post(Notice("LOO-5 completed"))
        center.post(Notice("Tasks couldn't be read: offline", key: "task_list"))
        #expect(center.current?.text == "Tasks couldn't be read: offline")
        let posted = center.posted
        center.post(Notice("Tasks couldn't be read: offline", key: "task_list"))
        #expect(center.posted == posted + 1)
        center.clear(key: "task_list")
        #expect(center.current == nil)
    }

    @Test func aReadPostsOnlyWhenItTurnsIntoAFailureOverALiveLink() {
        let center = NoticeCenter()
        center.read("sessions", "Sessions", from: nil, to: "offline", link: .blip)
        #expect(center.current == nil)
        center.read("sessions", "Sessions", from: nil, to: "offline", link: .connected)
        #expect(center.current?.text == "Sessions couldn't be read: offline")
        let posted = center.posted
        center.read("sessions", "Sessions", from: "offline", to: "still offline", link: .connected)
        #expect(center.posted == posted)
        center.read("sessions", "Sessions", from: "still offline", to: nil, link: .connected)
        #expect(center.current == nil)
    }

    @Test func aFailureThatOutlastsALostLinkPostsOnceItReturns() {
        let center = NoticeCenter()
        center.read("sessions", "Sessions", from: nil, to: "offline", link: .away)
        center.read("sessions", "Sessions", from: "offline", to: "offline", link: .away)
        #expect(center.current == nil)
        center.read("sessions", "Sessions", from: "offline", to: "still offline", link: .connected)
        #expect(center.current?.text == "Sessions couldn't be read: still offline")
        let posted = center.posted
        center.read("sessions", "Sessions", from: "still offline", to: "still offline", link: .connected)
        #expect(center.posted == posted)
        center.read("sessions", "Sessions", from: "still offline", to: nil, link: .connected)
        #expect(center.current == nil)
        center.read("sessions", "Sessions", from: nil, to: nil, link: .connected)
        #expect(center.posted == posted)
    }

    @Test func aConditionStandsUnderEventsUntilItEnds() {
        let center = NoticeCenter()
        center.post(Notice("The Machine is away", key: "away", kind: .condition))
        center.post(Notice("LOO-2 couldn't be completed: offline"))
        #expect(center.current?.text == "LOO-2 couldn't be completed: offline")
        center.expire(center.posted)
        #expect(center.current?.text == "The Machine is away")
        center.post(Notice("The Machine is away", key: "away", kind: .condition))
        #expect(center.conditions.count == 1)
        center.clear(key: "away")
        #expect(center.current == nil)
    }
}
