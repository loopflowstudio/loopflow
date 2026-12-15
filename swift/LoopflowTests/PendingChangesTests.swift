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

    @discardableResult
    private func complete(_ changes: PendingChanges, _ issue: String = "LOO-2",
                          children: TaskChildPolicy? = nil, show: Notice.Action? = nil,
                          answered: @escaping @MainActor () async -> Void = {}) -> Task<Void, Never> {
        changes.make(.complete(task: issue), subject: issue, verb: "completed",
                     write: .workComplete(work: work, children: children), notices: notices,
                     show: show, answered: answered)
    }

    private func undo(_ changes: PendingChanges, _ issue: String = "LOO-2") -> Task<Void, Never> {
        changes.make(.reopen(task: issue), subject: issue, verb: "reopened",
                     write: .workReopen(work: work), notices: notices, show: nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func completeThenUndo(commitBeforeDrop: Bool) async throws {
        let complete = ServedWrite.workComplete(work: work, children: .rehome)
        let reopen = ServedWrite.workReopen(work: work)
        var row = MobileTaskRow(id: work, identifier: "LOO-2", title: "Review")
        var saved: [String: Revisions] = [:]
        var writes: [ServedWrite] = []
        var keys: [String] = []
        let changes = PendingChanges { write, key in
            writes.append(write)
            keys.append(key)
            let first = writes.count == 1
            if let revision = saved[key] { return revision }
            if !first || commitBeforeDrop {
                row.ended = write == complete
                saved[key] = at(5 + Int64(saved.count))
            }
            if first { return try await machine.send(write, key) }
            return saved[key]
        }
        changes.read("tasks", reading(4))
        let submit = self.complete(changes, children: .rehome)
        await machine.nextSend()
        #expect(changes.apply(to: [row], readAt: at(4))[0].ended)
        let reopenTask = undo(changes)
        #expect(!changes.apply(to: [row], readAt: at(4))[0].ended)
        await machine.fail(URLError(.networkConnectionLost))
        await submit.value
        await reopenTask.value

        try #require(writes == [complete, complete, reopen])
        #expect(keys[0] == keys[1])
        #expect(keys[1] != keys[2])
        #expect(!row.ended)
        #expect(!PendingChanges(send: machine.send).apply(to: [row], readAt: at(6))[0].ended)

        var delayed = row
        delayed.ended = true
        changes.read("tasks", reading(5))
        #expect(!changes.apply(to: [delayed], readAt: at(5))[0].ended)
        changes.read("tasks", reading(6))
        #expect(changes.changes.isEmpty)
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

    @Test func forgettingQueuedReadingsTreatsMachineIDsAsOpaque() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        let files = FileManager.default
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? files.removeItem(at: directory) }
        let first = SavedReadings(machine: "home/one", directory: directory)
        let second = SavedReadings(machine: "home%2Fone", directory: directory)
        first.save(Data([1]), .works)
        second.save(Data([2]), .works)
        #expect(first.load(.works) == Data([1]))
        first.save(Data([3]), .machines)
        try first.forget()
        #expect(first.load(.works) == nil)
        #expect(first.load(.machines) == nil)
        #expect(second.load(.works) == Data([2]))
        try second.forget()
        #expect(try files.contentsOfDirectory(atPath: directory.path).isEmpty)
    }

    enum PauseReply: CaseIterable {
        case accepted, refused, refusedAfterPlanningAdvanced
    }

    @Test(.timeLimit(.minutes(1)), arguments: PauseReply.allCases)
    func pauseRollsBackOrWaitsForBothPartsOfThePhoneReading(reply: PauseReply) async throws {
        let (answer, fence) = try workAnswerRevisions()
        let changes = PendingChanges { _, _ in
            if reply == .accepted { return answer }
            throw ServerError(code: "conflict", message: "Run changed", data: .null,
                              revisions: reply == .refused ? nil : answer)
        }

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
        func nextReading() async throws -> Reading<MobileTaskTree> {
            let reading = try #require(try await readings.next(isolation: MainActor.shared))
            changes.read("tasks", reading)
            return reading
        }

        func frame(_ body: Any) throws -> RawJSON {
            RawJSON(try JSONSerialization.data(withJSONObject: [
                "answers": NSNull(), "unavailable": NSNull(), "read_at": NSNull(), "body": body,
            ]))
        }
        func fleet(_ planning: Int64) throws -> RawJSON {
            var state = try loadFixture("contract_machine_state.json")
            state["read_at"] = at(planning).domains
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
        let initial = try await nextReading()
        let row = try #require(initial.current?.repositories.first?.tasks.first)
        let run = try #require(row.runningRun)
        let id = row.identifier ?? row.id.rawValue
        let pause = changes.make(.pause(task: id), subject: row.title, verb: "paused",
                                 write: .runPause(work: row.id, run: run.status.id, machine: run.machine),
                                 notices: notices, show: nil)
        #expect(changes.apply(to: [row], readAt: initial.readAt).first?.placements.first?.execution.status == .stopped)
        await pause.value
        if reply == .refused {
            #expect(changes.controlRequest(for: id) == nil)
            #expect(changes.apply(to: [row], readAt: initial.readAt) == [row])
            return
        }

        list["revisions"] = answer.domains
        works.continuation.yield(try frame(list))
        let lagging = try await nextReading()
        #expect(lagging.readAt == at(fence - 1))
        #expect(changes.controlRequest(for: id) == PendingChanges.pausing)
        #expect(changes.apply(to: [row], readAt: lagging.readAt).first?.placements.first?.execution.status == .stopped)

        machines.continuation.yield(try fleet(fence))
        let current = try await nextReading()
        #expect(current.readAt == answer)
        #expect(changes.controlRequest(for: id) == nil)
        let reported = try #require(current.current?.repositories.first?.tasks.first)
        #expect(reported.placements.first?.execution.status == .waiting)
        #expect(changes.apply(to: [reported], readAt: current.readAt) == [reported])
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

    @Test(arguments: [false, true])
    func refusedCompleteDropsQueuedUndoEvenWithARevision(advanced: Bool) async {
        let changes = changes()
        changes.read("tasks", reading(4))
        var shown = false
        let submit = complete(changes, "LOO-3", show: Notice.Action("Show") { shown = true })
        let reopenTask = undo(changes, "LOO-3")
        // An unrelated planning change can give even a refusal a revision.
        await machine.fail(ServerError(code: "conflict", message: "its PR #12 is open", data: .null,
                                       revisions: advanced ? at(6) : nil))
        await submit.value
        await reopenTask.value
        #expect(machine.sent.count == 1)
        #expect(hidden(changes, at: 5) == (advanced ? ["LOO-3"] : []))
        #expect(notices.current?.text == "LOO-3 couldn't be completed: its PR #12 is open")
        #expect(notices.current?.action?.title == "Show")
        notices.current?.action?.perform()
        #expect(shown)
        changes.read("tasks", reading(6))
        #expect(changes.changes.isEmpty)
    }

    @Test func unknownCompleteChecksWorkWithoutSendingUndo() async {
        var writes: [ServedWrite] = []
        var refreshed = false
        let changes = PendingChanges { write, _ in
            writes.append(write)
            throw ServerError(code: "outcome_unknown", message: "Answer lost", data: .null)
        }
        let submit = complete(changes, answered: { refreshed = true })
        let reopenTask = undo(changes)
        await submit.value
        await reopenTask.value
        #expect(writes == [.workComplete(work: work, children: nil)])
        #expect(refreshed)
        #expect(changes.changes.isEmpty)
        #expect(notices.current?.text.contains("didn’t confirm") == true)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func undoSettlesWhileTheFirstRefreshIsStillPending(refused: Bool) async {
        let changes = changes()
        let refresh = AsyncStream<Void>.makeStream()
        let submit = complete(changes, answered: { for await _ in refresh.stream {} })
        let reopenTask = undo(changes)
        await machine.answer(nil)
        if refused {
            await machine.fail(ServerError(code: "conflict", message: "Work changed", data: .null))
        } else {
            await machine.answer(at(6))
            changes.read("tasks", reading(6))
        }
        await reopenTask.value
        if refused {
            #expect(changes.changes.map(\.command) == [.complete(task: "LOO-2")])
            #expect(notices.current?.text == "LOO-2 couldn't be reopened: Work changed")
        } else {
            #expect(changes.changes.isEmpty)
        }
        refresh.continuation.finish()
        await submit.value
    }

    @Test(.timeLimit(.minutes(1)))
    func completionUsesWorkIdentityForOrderingAndPreviews() async {
        let other = WorkId("task_22222222222222222222222222222222")
        let rows = [MobileTaskRow(id: work, identifier: "RENAMED", title: "First"),
                    MobileTaskRow(id: other, identifier: "LOO-2", title: "Second")]
        var independent: [ServedWrite] = []
        let changes = PendingChanges { write, key in
            if write == .workComplete(work: work, children: nil) { return try await machine.send(write, key) }
            independent.append(write)
            return at(5)
        }
        complete(changes)
        await machine.nextSend()
        #expect(changes.apply(to: rows, readAt: at(4)).map(\.ended) == [true, false])
        let otherWrite = ServedWrite.workComplete(work: other, children: nil)
        let claim = ServedWrite.workClaim(work: work)
        await changes.make(.complete(task: "LOO-2"), subject: "LOO-2", verb: "completed",
                           write: otherWrite, notices: notices, show: nil).value
        await changes.make(.claim(task: "RENAMED"), subject: "RENAMED", verb: "claimed",
                           write: claim, notices: notices, show: nil).value
        #expect(independent == [otherWrite, claim])
        await machine.answer(at(6))
    }

    @Test func forgetDuringBackoffStopsRetryAndUndo() async {
        let changes = changes()
        let submit = complete(changes)
        let reopenTask = undo(changes)
        await machine.fail(URLError(.networkConnectionLost))
        #expect(changes.link == .blip)
        changes.invalidate()
        await submit.value
        await reopenTask.value
        #expect(machine.sent.count == 1)
        #expect(changes.changes.isEmpty)
        #expect(notices.current == nil)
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
        complete(changes)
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
        complete(changes)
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
