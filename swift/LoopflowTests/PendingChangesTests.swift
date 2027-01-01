import Foundation
@testable import Loopflow
@testable import LoopflowMobile
import Testing

private func response(_ revisions: Revisions?) -> ServerAnswer {
    ServerAnswer(result: RawJSON(Data("null".utf8)), revisions: revisions)
}

/// A Machine whose replies the test hands out one at a time, each to the
/// next write sent, waiting for that write to arrive.
@MainActor
final class HeldMachine {
    private(set) var sent: [String] = []
    private var replies: [CheckedContinuation<ServerAnswer, any Error>] = []
    private var waiting: [CheckedContinuation<Void, Never>] = []

    func send(_ write: ServedWrite, _ requestID: String) async throws -> ServerAnswer {
        sent.append(requestID)
        return try await withCheckedThrowingContinuation { reply in
            replies.append(reply)
            if !waiting.isEmpty { waiting.removeFirst().resume() }
        }
    }

    func answer(_ revisions: Revisions?) async {
        await nextReply().resume(returning: response(revisions))
        await settle()
    }

    func fail(_ error: any Error) async {
        await nextReply().resume(throwing: error)
        await settle()
    }

    private func nextReply() async -> CheckedContinuation<ServerAnswer, any Error> {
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

    private func changes() -> PendingChanges { PendingChanges(send: machine.send) }

    private func at(_ planning: Int64) -> Revisions { Revisions(["planning": planning]) }

    private let work = WorkId("task_11111111111111111111111111111111")

    private func reading(_ planning: Int64) -> Reading<Bool> { .available(true, readAt: at(planning)) }

    @discardableResult
    private func complete(_ changes: PendingChanges, _ issue: String = "LOO-2",
                          children: TaskChildChoice? = nil, show: Notice.Action? = nil,
                          answered: @escaping @MainActor () async -> Void = {}) -> Task<Void, Never> {
        changes.make(.workComplete(work: work, children: children), subject: issue, verb: "completed",
                     notices: notices, show: show, answered: answered)
    }

    private func undo(_ changes: PendingChanges, _ issue: String = "LOO-2") -> Task<Void, Never> {
        changes.make(.workReopen(work: work), subject: issue, verb: "reopened", notices: notices)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func completeThenUndo(commitBeforeDrop: Bool) async throws {
        let choice = TaskChildChoice(policy: .rehome, seen: [WorkId("task_22222222222222222222222222222222")])
        let complete = ServedWrite.workComplete(work: work, children: choice)
        let reopen = ServedWrite.workReopen(work: work)
        var row = MobileWorkRow(id: work, identifier: "LOO-2", title: "Review")
        var saved: [String: Revisions] = [:]
        var writes: [ServedWrite] = []
        var keys: [String] = []
        let changes = PendingChanges { write, key in
            writes.append(write)
            keys.append(key)
            let first = writes.count == 1
            if let revision = saved[key] { return response(revision) }
            if !first || commitBeforeDrop {
                row.ended = write == complete
                saved[key] = at(5 + Int64(saved.count))
            }
            if first { return try await machine.send(write, key) }
            return response(saved[key])
        }
        changes.read("tasks", reading(4), machines: [:])
        let submit = self.complete(changes, children: choice)
        await machine.nextSend()
        #expect(changes.apply(to: [row], readAt: at(4), machines: [:])[0].ended)
        let reopenTask = undo(changes)
        #expect(!changes.apply(to: [row], readAt: at(4), machines: [:])[0].ended)
        await machine.fail(URLError(.networkConnectionLost))
        await submit.value
        await reopenTask.value

        try #require(writes == [complete, complete, reopen])
        #expect(keys[0] == keys[1])
        #expect(keys[1] != keys[2])
        #expect(!row.ended)
        #expect(!PendingChanges(send: machine.send).apply(to: [row], readAt: at(6), machines: [:])[0].ended)

        var delayed = row
        delayed.ended = true
        changes.read("tasks", reading(5), machines: [:])
        #expect(!changes.apply(to: [delayed], readAt: at(5), machines: [:])[0].ended)
        changes.read("tasks", reading(6), machines: [:])
        #expect(changes.changes.isEmpty)
    }

    @Test func queuedCompletionPreviewEndsWhenTheFeedCoversTheAnswer() async throws {
        let result = try #require(RawJSON(loadFixtureData("work_completed.json")).fields()["waiting"])
        let changes = PendingChanges { _, _ in ServerAnswer(result: result, revisions: at(5)) }
        let row = MobileWorkRow(id: work, title: "Review")
        changes.read("tasks", reading(4), machines: [:])
        var receipt: RawJSON?
        await changes.make(.workComplete(work: work, children: nil), subject: "Review", verb: "completed",
                           notices: notices, received: { receipt = $0 }).value
        #expect(receipt == result)
        #expect(changes.apply(to: [row], readAt: at(4), machines: [:])[0].ended)
        changes.read("tasks", reading(5), machines: [:])
        #expect(!changes.apply(to: [row], readAt: at(5), machines: [:])[0].ended)
        #expect(changes.changes.isEmpty)
    }

    @Test func retirementHidesOnlyTheSelectedNoteUntilAReadingOrRefusal() async {
        let changes = changes()
        let id = "mem_11111111111111111111111111111111"
        let repository = WorkId("repo_33333333333333333333333333333333")
        let previous = at(4)
        changes.read("memory", Reading.available(true, readAt: previous), machines: [:])

        func retire() -> Task<Void, Never> {
            changes.make(.memoryRetire(repository: repository, id: id), subject: "Note", verb: "retired", notices: notices)
        }

        let refused = retire()
        #expect(changes.memoryChange(id: id, readAt: previous) == true)
        #expect(changes.memoryChange(id: "other", readAt: previous) == nil)
        await machine.fail(ServerError(code: "invalid", failure: .sentence("Memory has moved"), data: .null))
        await refused.value
        #expect(changes.memoryChange(id: id, readAt: previous) == nil)

        let saved = retire()
        await machine.answer(at(5))
        await saved.value
        #expect(changes.memoryChange(id: id, readAt: previous) == true)
        changes.read("memory", Reading.available(false, readAt: at(5)), machines: [:])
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

    private typealias Updates = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>
    private typealias WorkReadings = AsyncThrowingStream<Reading<MobileWorkTree>, any Error>

    private func observeWork(_ saved: SavedReadings) -> (RemoteWorkObservation, WorkReadings, Updates.Continuation, Updates.Continuation) {
        let works = Updates.makeStream()
        let machines = Updates.makeStream()
        let readings = WorkReadings.makeStream(bufferingPolicy: .bufferingNewest(1))
        let observation = RemoteWorkObservation(saved: saved, observe: { read in
            let feed = read == .machinesState() ? machines : works
            return ServerWatch(updates: feed.stream, checkpoint: { _ in }, cancel: { feed.continuation.finish() })
        }) { result in
            readings.continuation.yield(with: result)
        }
        return (observation, readings.stream, works.continuation, machines.continuation)
    }

    private func frame(_ body: Any) throws -> ServerSubscriptionUpdate {
        .reading(ReadOutput(try JSONSerialization.data(withJSONObject: [
            "answers": NSNull(), "unavailable": NSNull(), "read_at": NSNull(), "body": body,
        ])))
    }

    private func fleetFrame(_ machines: [[String: Any]]) throws -> ServerSubscriptionUpdate {
        let setAside: [String: Any] = ["state": "known", "repositories": [String]()]
        return try frame(["machines": machines, "set_aside": setAside] as [String: Any])
    }

    @Test(.timeLimit(.minutes(1)))
    func cancellingRefreshWhileAwayKeepsTheNextWorkReading() async throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }
        let saved = SavedReadings(machine: "home_fixture", directory: directory)
        let (observation, joined, works, machines) = observeWork(saved)
        defer { observation.close() }
        works.yield(.unavailable(.sentence(LinkLoss.disconnected.sentence)))
        machines.yield(.unavailable(.sentence(LinkLoss.disconnected.sentence)))
        let refresh = Task { try await observation.refresh() }
        refresh.cancel()
        await #expect(throws: CancellationError.self) { try await refresh.value }

        works.yield(try frame(["works": [], "routes": [String: String](), "revisions": ["planning": 5]] as [String: Any]))
        machines.yield(try fleetFrame([]))
        var readings = joined.makeAsyncIterator()
        let resumed = try await readings.next(isolation: MainActor.shared)
        #expect(resumed?.readAt == at(5))
    }

    @Test(arguments: [Int64(2), 100])
    func pinnedWritesWaitOnlyForTheirMachinesLiveRevision(paired: Int64) async {
        let changes = PendingChanges { _, _ in response(at(6)) }
        let mini = "home_00000000000000000000000000000009"
        let pause = ServedWrite.runPause(work: work, run: RunId(rawValue: "run_fixture"), machine: mini)
        let unattend = ServedWrite.workAttend(work: work, attended: false, machine: mini.uppercased())
        changes.read("tasks", reading(paired), machines: ["laptop": at(paired)])
        for write in [pause, unattend] {
            await changes.make(write, subject: "Review", verb: "changed", notices: notices).value
        }
        #expect(changes.hasPendingAttendance(for: work))
        #expect(!changes.hasPendingAttendance(for: WorkId("other")))
        changes.read("tasks", reading(paired), machines: [mini: at(5)])
        #expect(changes.hasPendingAttendance(for: work))
        #expect(changes.hasPendingRunControl(for: work))
        #expect(changes.uncovered(at: at(paired), machines: [mini: at(6)]).isEmpty)
        changes.read("tasks", reading(paired), machines: [mini: at(6)])
        #expect(!changes.hasPendingAttendance(for: work))
        #expect(!changes.hasPendingRunControl(for: work))
    }

    @Test func offlinePeerRefusalCanReportPairedPlanningProgress() async {
        let changes = PendingChanges { _, _ in
            throw ServerError(code: "unavailable", failure: .sentence("Offline"), data: .null, revisions: at(6))
        }
        changes.read("tasks", reading(5), machines: [:])
        await changes.make(.workAttend(work: work, attended: false, machine: "mini"),
                           subject: "Review", verb: "left unattended on Mini", notices: notices).value
        #expect(changes.hasPendingAttendance(for: work))
        changes.read("tasks", reading(6), machines: [:])
        #expect(!changes.hasPendingAttendance(for: work))
    }

    @Test func unpinnedAttendWaitsForTheMachineInTheReceipt() async throws {
        let result = try #require(RawJSON(serverFixture("work_attended")).fields()["result"])
        let receipt = try result.decode(WorkAttendance.self)
        let changes = PendingChanges { _, _ in ServerAnswer(result: result, revisions: at(6)) }
        let row = MobileWorkRow(id: receipt.execution.workId, title: "Review")
        changes.read("tasks", reading(100), machines: [receipt.machineId: at(5)])
        await changes.make(.workAttend(work: row.id, attended: true, machine: nil),
                           subject: row.title, verb: "attended", notices: notices).value
        #expect(changes.hasPendingAttendance(for: row.id))
        #expect(changes.apply(to: [row], readAt: at(100), machines: [receipt.machineId: at(5)])[0].attended)
        changes.read("tasks", reading(100), machines: [receipt.machineId: at(6)])
        #expect(!changes.hasPendingAttendance(for: row.id))
    }

    @Test func oneRefusalRestoresAttendanceWhileTheOtherHolderIsPending() async throws {
        let receipt = try RawJSON(loadFixtureData("contract_work_attendance.json")).decode(WorkAttendance.self)
        let held = try WorkFixtureTransport.editing(receipt.execution) { $0["attended"] = true }
        let row = MobileWorkRow(id: held.workId, title: "Review", owner: "laptop", placements: [
            .init(machine: "mini", execution: held, cachedAt: UnixSeconds(rawValue: 1)),
            .init(machine: "laptop", execution: held),
            .init(machine: "studio", execution: receipt.execution),
        ])
        #expect(row.holders == ["laptop", "mini"])
        let changes = PendingChanges { write, _ in
            if case .workAttend(_, false, "mini") = write {
                throw ServerError(code: "unavailable", failure: .sentence("Offline"), data: .null)
            }
            return response(at(6))
        }
        let tasks = row.holders.map { machine in
            changes.make(.workAttend(work: row.id, attended: false, machine: machine),
                         subject: row.title, verb: "left unattended", notices: notices)
        }
        #expect(!changes.apply(to: [row], readAt: at(5), machines: ["laptop": at(5)])[0].attended)
        for task in tasks { await task.value }
        let preview = changes.apply(to: [row], readAt: at(5), machines: ["laptop": at(5)])[0]
        #expect(preview.attended && preview.holders == ["mini"])
        #expect(changes.hasPendingAttendance(for: row.id))
        changes.read("tasks", reading(5), machines: ["laptop": at(6)])
        #expect(!changes.hasPendingAttendance(for: row.id))
    }

    @Test func pauseOnlyLabelsTheVisibleRun() throws {
        let attendance = try JSONDecoder().decode(WorkAttendance.self, from: loadFixtureData("contract_work_attendance.json"))
        let execution = attendance.execution
        let run = try #require(execution.primaryRun)
        let row = MobileWorkRow(id: execution.workId, title: "Review",
                                placements: [.init(machine: "mini", execution: execution)])
        let pause = ServedWrite.runPause(work: row.id, run: run.id, machine: "mini")
        func preview(_ write: ServedWrite, on source: MobileWorkRow) -> MobileWorkRow {
            let changes = PendingChanges { _, _ in response(nil) }
            changes.make(write, subject: source.title, verb: "changed", notices: notices)
            return changes.apply(to: [source], readAt: nil, machines: [:])[0]
        }

        let predicted = preview(pause, on: row)
        #expect(predicted.status == .pending("Pausing…"))
        #expect(preview(.workComplete(work: row.id, children: nil), on: predicted).status == nil)
        #expect(preview(.runPause(work: row.id, run: run.id, stop: true, machine: "mini"), on: row) == row)
        #expect(preview(.runPause(work: row.id, run: run.id, machine: "studio"), on: row) == row)
        let previous = RunId(rawValue: "run_00000000000040008000000000000002")
        #expect(preview(.runPause(work: row.id, run: previous, machine: "mini"), on: row) == row)

        let waiting = try WorkFixtureTransport.editing(execution) { $0.setExecutionStatus(.waiting) }
        var checkpoint = row
        checkpoint.placements = [.init(machine: "mini", execution: waiting)]
        #expect(preview(pause, on: checkpoint) == checkpoint)
        checkpoint.placements = row.placements + [.init(machine: "studio", execution: waiting)]
        #expect(preview(pause, on: checkpoint) == checkpoint)
    }

    enum PauseReply: CaseIterable {
        case accepted, refused, refusedAfterPlanningAdvanced
    }

    @Test(.timeLimit(.minutes(1)), arguments: PauseReply.allCases)
    func pauseRollsBackOrWaitsForTheRunningMachinesReading(reply: PauseReply) async throws {
        let (answer, fence) = try workAnswerRevisions()
        let changes = PendingChanges { _, _ in
            if reply == .accepted { return response(answer) }
            throw ServerError(code: "conflict", failure: .sentence("Run changed"), data: .null,
                              revisions: reply == .refused ? nil : answer)
        }

        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let paired = "home_00000000000000000000000000000002"
        let saved = SavedReadings(machine: paired, directory: directory)
        let (observation, joined, works, machines) = observeWork(saved)
        defer { observation.close() }
        var readings = joined.makeAsyncIterator()
        func nextReading() async throws -> Reading<MobileWorkTree> {
            let reading = try #require(try await readings.next(isolation: MainActor.shared))
            changes.read("tasks", reading, machines: reading.current?.machineRevisions ?? [:])
            return reading
        }

        func fleet(_ planning: Int64) throws -> ServerSubscriptionUpdate {
            var state = try loadFixture("contract_machine_state.json")
            state["read_at"] = at(planning).domains
            if planning < fence {
                var rows = try #require(state["works"] as? [[String: Any]])
                var run = try #require(rows[0]["primary_run"] as? [String: Any])
                run["state"] = "running"
                rows[0]["primary_run"] = run
                rows[0].setExecutionStatus(.working)
                rows[0]["checkpoints"] = []
                state["works"] = rows
            }
            return try fleetFrame([["machine": paired, "label": "Laptop", "reading": ["kind": "live", "value": state]]])
        }
        let fixture = try loadFixture("contract_work.json")
        var list = try #require(fixture["list"] as? [String: Any])
        list["revisions"] = at(fence - 1).domains
        works.yield(try frame(list))
        machines.yield(try fleet(fence - 1))
        let initial = try await nextReading()
        let row = try #require(initial.current?.agents(under: nil).first)
        let restored = try #require(RemoteWorkObservation.restore(saved)?.value)
        #expect(restored == initial.current?.cached)
        #expect(restored.machineRevisions.isEmpty)
        #expect(restored.agents(under: nil).isEmpty)
        #expect(restored.rows[row.id]?.unread != nil)
        #expect(restored.rows[row.id]?.primarySession == row.primarySession)
        let run = try #require(row.runningRun)
        let pause = changes.make(.runPause(work: row.id, run: run.status.id, machine: run.machine),
                                 subject: row.title, verb: "paused", notices: notices)
        let initialMachines = initial.current?.machineRevisions ?? [:]
        let predicted = try #require(changes.apply(to: [row], readAt: initial.readAt, machines: initialMachines).first)
        #expect(predicted.placements == row.placements)
        #expect(predicted.state == .working)
        #expect(predicted.runningRun?.status == run.status)
        #expect(predicted.status == .pending("Pausing…"))
        let cached = try #require(restored.rows[row.id])
        #expect(changes.apply(to: [cached], readAt: nil, machines: restored.machineRevisions) == [cached])
        await pause.value
        if reply == .refused {
            #expect(!changes.hasPendingRunControl(for: row.id))
            #expect(changes.apply(to: [row], readAt: initial.readAt, machines: initialMachines) == [row])
            return
        }

        list["revisions"] = answer.domains
        works.yield(try frame(list))
        let lagging = try await nextReading()
        #expect(lagging.readAt == at(fence - 1))
        #expect(changes.hasPendingRunControl(for: row.id))
        #expect(changes.apply(to: [row], readAt: lagging.readAt, machines: lagging.current?.machineRevisions ?? [:]) == [predicted])

        machines.yield(try fleet(fence))
        let current = try await nextReading()
        #expect(current.readAt == answer)
        #expect(!changes.hasPendingRunControl(for: row.id))
        let reported = try #require(current.current?.rows[row.id])
        #expect(reported.placements.first?.execution.status == .waiting)
        #expect(changes.apply(to: [reported], readAt: current.readAt, machines: current.current?.machineRevisions ?? [:]) == [reported])
    }

    @Test func aChangeWaitsForEveryLiveReadingOfItsMachine() async {
        let changes = changes()
        changes.read("sidebar", reading(4), machines: [:])
        changes.read("board", reading(4), machines: [:])
        changes.make(.workAbandon(work: work, children: nil), subject: "LOO-1", verb: "abandoned", notices: notices)
        await machine.answer(Revisions(["planning": 5]))
        changes.read("sidebar", reading(5), machines: [:])
        #expect(changes.changes.count == 1)
        // The board's reading at 4 does not show it yet, the sidebar's at 5 does.
        #expect(changes.uncovered(at: at(4), machines: [:]).map(\.write) == [.workAbandon(work: work, children: nil)])
        #expect(changes.uncovered(at: at(5), machines: [:]).isEmpty)
        changes.ended("board")
        #expect(changes.changes.isEmpty)
    }

    @Test(arguments: [false, true])
    func refusedCompleteDropsQueuedUndoEvenWithARevision(advanced: Bool) async {
        let changes = changes()
        changes.read("tasks", reading(4), machines: [:])
        var shown = false
        let submit = complete(changes, "LOO-3", show: Notice.Action("Show") { shown = true })
        let reopenTask = undo(changes, "LOO-3")
        // An unrelated planning change can give even a refusal a revision.
        await machine.fail(ServerError(code: "conflict", failure: .sentence("its PR #12 is open"), data: .null,
                                       revisions: advanced ? at(6) : nil))
        await submit.value
        await reopenTask.value
        #expect(machine.sent.count == 1)
        #expect(changes.uncovered(at: at(5), machines: [:]).map(\.write) == (advanced ? [.workComplete(work: work, children: nil)] : []))
        #expect(notices.current?.text == "LOO-3 couldn't be completed: its PR #12 is open")
        #expect(notices.current?.action?.title == "Show")
        notices.current?.action?.perform()
        #expect(shown)
        changes.read("tasks", reading(6), machines: [:])
        #expect(changes.changes.isEmpty)
    }

    @Test func handledAbandonRefusalRollsBackWithoutPostingOrSendingReopen() async {
        let changes = changes()
        var fallback: Notice?
        let submit = changes.make(.workAbandon(work: work, children: nil), subject: "LOO-2", verb: "abandoned",
                                  notices: notices, refused: { error, notice in
            guard (error as? ServerError)?.openChildren == true else { return false }
            fallback = notice
            return true
        })
        let reopen = undo(changes)
        await machine.fail(ServerError(code: "conflict", failure: .sentence("Children changed."),
                                       data: .object(["reason": .string("open_children")])))
        await submit.value
        await reopen.value
        #expect(fallback?.text == "LOO-2 couldn't be abandoned: Children changed.")
        #expect(notices.current == nil)
        #expect(changes.changes.isEmpty)
        #expect(machine.sent.count == 1)
    }

    @Test(arguments: [false, true])
    func unconfirmedSaveRestoresDraftThenRereads(cancelled: Bool) async {
        let guidance = "The request may have gone through. Inspect the affected work before retrying."
        let diagnostic = "database is locked\n"
        let changes = changes()
        var events: [String] = []
        let submit = changes.make(.memoryAdd(repository: WorkId("repo_demo"), workId: work, body: "Draft"),
                                  subject: "Note", verb: "saved", notices: notices,
                                  answered: { events.append("reread") }, refused: { _, _ in
            events.append("restore")
            return false
        })
        if cancelled {
            await machine.fail(CancellationError())
        } else {
            await machine.fail(ServerError(code: "outcome_unknown", failure: .sentence(guidance, machine: diagnostic),
                                           data: .null))
        }
        await submit.value
        #expect(events == ["restore", "reread"])
        #expect(changes.changes.isEmpty)
        #expect(machine.sent.count == 1)
        #expect(notices.current?.text == (cancelled ? "Note may not have been saved." : "Note may not have been saved. \(guidance)"))
        #expect(notices.current?.machine == (cancelled ? nil : diagnostic))
    }

    @Test func refusalsKeepTheDiagnosticOutOfTheLead() async {
        let changes = changes()
        let diagnostic = "database is locked"
        let reason = "Refresh Work."
        let explained = "LOO-2 couldn't be completed: Refresh Work."
        let refusals: [(any Error, String)] = [
            (ServerError(code: "conflict", failure: .sentence(reason, machine: diagnostic), data: .null), explained),
            (ServerError(code: "unavailable", failure: .machine(diagnostic), data: .null), "LOO-2 couldn't be completed"),
            (RegistryQueryError(reason, machine: diagnostic), explained),
        ]
        for (error, expected) in refusals {
            let submit = complete(changes)
            await machine.fail(error)
            await submit.value
            #expect(notices.current?.text == expected)
            #expect(notices.current?.machine == diagnostic)
        }
    }

    @Test(arguments: ["outcome_unknown", "new_code"])
    func unknownCompleteChecksWorkWithoutSendingUndo(code: String) async {
        var writes: [ServedWrite] = []
        var refreshed = false
        let changes = PendingChanges { write, _ in
            writes.append(write)
            throw ServerError(code: code, failure: .sentence("Answer lost"), data: .null)
        }
        let submit = complete(changes, answered: { refreshed = true })
        let reopenTask = undo(changes)
        await submit.value
        await reopenTask.value
        #expect(writes == [.workComplete(work: work, children: nil)])
        #expect(refreshed)
        #expect(changes.changes.isEmpty)
        #expect(notices.current?.text == "LOO-2 may not have been completed. Answer lost")
        #expect(notices.current?.machine == nil)
    }

    @Test(.timeLimit(.minutes(1)), arguments: [false, true])
    func undoSettlesWhileTheFirstRefreshIsStillPending(refused: Bool) async {
        let changes = changes()
        let refresh = AsyncStream<Void>.makeStream()
        let submit = complete(changes, answered: { for await _ in refresh.stream {} })
        let reopenTask = undo(changes)
        await machine.answer(nil)
        if refused {
            await machine.fail(ServerError(code: "conflict", failure: .sentence("Work changed"), data: .null))
        } else {
            await machine.answer(at(6))
            changes.read("tasks", reading(6), machines: [:])
        }
        await reopenTask.value
        if refused {
            #expect(changes.changes.map(\.write) == [.workComplete(work: work, children: nil)])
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
        let rows = [MobileWorkRow(id: work, identifier: "RENAMED", title: "First"),
                    MobileWorkRow(id: other, identifier: "LOO-2", title: "Second")]
        var independent: [ServedWrite] = []
        let changes = PendingChanges { write, key in
            if write == .workComplete(work: work, children: nil) { return try await machine.send(write, key) }
            independent.append(write)
            return response(at(5))
        }
        complete(changes)
        await machine.nextSend()
        #expect(changes.apply(to: rows, readAt: at(4), machines: [:]).map(\.ended) == [true, false])
        let otherWrite = ServedWrite.workComplete(work: other, children: nil)
        let claim = ServedWrite.workClaim(work: work)
        await changes.make(otherWrite, subject: "LOO-2", verb: "completed", notices: notices).value
        await changes.make(claim, subject: "LOO-2", verb: "claimed", notices: notices).value
        #expect(changes.apply(to: rows, readAt: at(4), machines: [:]).map(\.owned) == [true, false])
        #expect(independent == [otherWrite, claim])
        await machine.answer(at(6))
    }

    @Test func unassignClearsLocalControlsUntilRefreshed() async throws {
        let changes = changes()
        let work = WorkId("repo_studio")
        let result = try #require(RawJSON(serverFixture("work_attended")).fields()["result"])
        let held = try result.decode(WorkAttendance.self).execution
        var row = MobileWorkRow(id: work, identifier: "LOO-2", title: "Second", owner: "Laptop",
                                shortName: "studio", repository: work, openChildren: 3,
                                placements: [.init(machine: "Laptop", execution: held)], unread: "Offline")
        row.auto = true
        let submit = changes.make(.workUnassign(work: work), subject: row.title, verb: "unassigned", notices: notices)
        let preview = changes.apply(to: [row], readAt: at(4), machines: [:])[0]
        #expect(!preview.owned && !preview.auto && !preview.attended)
        #expect(preview.owner == nil && preview.status == nil)
        #expect(preview.displayName == "studio" && preview.openChildren == 3)
        #expect(preview.isRepository && preview.repository == work)
        await machine.answer(at(6))
        await submit.value
    }

    @Test func recoveryRunsOncePerReturnUntilForget() {
        let changes = changes()
        var generations: [Int] = []
        var otherCalls = 0
        changes.whenLinkReturns { [unowned changes] in
            #expect(changes.link == .connected)
            generations.append(changes.linkGeneration)
        }
        changes.whenLinkReturns { otherCalls += 1 }

        for _ in 0..<2 {
            changes.linkLost()
            changes.linkReturned()
            changes.linkReturned()
        }
        changes.linkLost()
        changes.invalidate()
        changes.linkReturned()

        #expect(generations == [1, 2])
        #expect(otherCalls == 2)
    }

    @Test func forgetDuringBackoffStopsRetryAndUndo() async throws {
        var sends = 0
        let changes = PendingChanges { _, _ in
            sends += 1
            throw URLError(.networkConnectionLost)
        }
        let submit = complete(changes)
        let reopenTask = undo(changes)
        try await eventually { changes.link == .blip }
        changes.invalidate()
        await submit.value
        await reopenTask.value
        #expect(sends == 1)
        #expect(changes.changes.isEmpty)
        #expect(notices.current == nil)
    }

    @Test(arguments: [false, true])
    func refusedLaunchRollsBackInlineEvenWithARevision(auto: Bool) async {
        let changes = changes()
        let refusals = LaunchRefusals()
        let write: ServedWrite = auto ? .workAuto(work: work, auto: true, reason: nil, machine: nil)
                                       : .runContinue(work: work, from: "implement")
        let error = missingCheckout(revisions: at(6))
        changes.read("tasks", reading(5), machines: [:])
        var rolledBack = false
        var refreshed = false
        let submit = changes.make(write, subject: "LOO-2", verb: "started", notices: notices, inline: refusals,
                                  answered: { refreshed = true }, refused: { _, _ in
            rolledBack = true
            return false
        })
        await machine.fail(error)
        await submit.value
        #expect(notices.current == nil && refreshed && rolledBack)
        #expect(changes.changes.first?.answer == at(6))
        changes.read("tasks", reading(6), machines: [:])
        #expect(changes.changes.isEmpty)
        #expect(refusals.entries[work]?.refusal == error.checkoutRefusal)
        let retry = changes.make(write, subject: "LOO-2", verb: "started", notices: notices, inline: refusals)
        await machine.answer(nil)
        await retry.value
        #expect(refusals.entries[work]?.refusal == nil)
    }

    @Test func unknownLaunchOutcomeStillPostsANotice() async {
        let refusals = LaunchRefusals()
        let changes = changes()
        let submit = changes.make(.runContinue(work: work), subject: "LOO-2", verb: "started",
                                  notices: notices, inline: refusals)
        let failure = FailureText.sentence("Check the Run.", machine: "Lost reply")
        await machine.fail(ServerError(code: "outcome_unknown", failure: failure, data: missingCheckout().data))
        await submit.value
        #expect(notices.current?.text == "LOO-2 may not have been started. Check the Run.")
        #expect(notices.current?.machine == "Lost reply")
        #expect(refusals.entries[work]?.refusal == nil)
    }

    @Test func aRunWaitsForTheFirstPlanningReadingThatCoversIt() async {
        let changes = changes()
        changes.read("tasks", reading(5), machines: [:])
        let start = changes.make(.runContinue(work: work), subject: "LOO-1", verb: "started", notices: notices)
        await machine.answer(at(6))
        await start.value
        #expect(changes.hasPendingRunControl(for: work))
        changes.read("tasks", reading(6), machines: [:])
        #expect(!changes.hasPendingRunControl(for: work))
    }

    @Test(arguments: [
        RegistryQueryError(lost: .disconnected, machine: "Connection reset by peer"),
        POSIXError(.ECONNRESET),
        URLError(.networkConnectionLost), URLError(.notConnectedToInternet), URLError(.cannotConnectToHost),
        URLError(.cannotFindHost), URLError(.dnsLookupFailed), URLError(.timedOut)
    ] as [any Error])
    func aLostLinkSendsAgainUnderTheSameRequestID(_ error: any Error) async {
        let changes = changes()
        complete(changes)
        await machine.fail(error)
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
        #expect(newer.yields(to: newer.failed(.machine("offline"))))
    }

    @Test(arguments: [nil, "database is locked"] as [String?])
    func noticeHoldRestartsExpiryOnlyForTheCurrentEvent(diagnostic: String?) {
        let first = Notice("Save failed", machine: diagnostic)
        notices.post(first)
        notices.setHeld(true, for: first.id)
        notices.expire(notices.posted)
        #expect(notices.current?.id == first.id)

        let next = Notice("Edit failed", machine: diagnostic)
        notices.post(next)
        let posted = notices.posted
        notices.setHeld(true, for: next.id)
        notices.setHeld(false, for: first.id)
        #expect(notices.posted == posted)
        notices.expire(posted)
        #expect(notices.current?.id == next.id)

        notices.setHeld(false, for: next.id)
        notices.expire(posted)
        #expect(notices.current?.id == next.id)
        notices.expire(notices.posted)
        #expect(notices.current == nil)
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
        let offline = FailureText.sentence("offline", machine: "socket: EOF")
        let stillOffline = FailureText.sentence("still offline")
        center.read("sessions", "Sessions", from: nil, to: offline, link: .blip)
        #expect(center.current == nil)
        center.read("sessions", "Sessions", from: nil, to: offline, link: .connected)
        #expect(center.current?.text == "Sessions couldn't be read: offline")
        #expect(center.current?.machine == "socket: EOF")
        let posted = center.posted
        center.read("sessions", "Sessions", from: offline, to: stillOffline, link: .connected)
        #expect(center.posted == posted)
        center.read("sessions", "Sessions", from: stillOffline, to: nil, link: .connected)
        #expect(center.current == nil)
    }

    @Test func aFailureThatOutlastsALostLinkPostsOnceItReturns() {
        let center = NoticeCenter()
        let offline = FailureText.sentence("offline", machine: "socket: EOF")
        let stillOffline = FailureText.sentence("still offline")
        center.read("sessions", "Sessions", from: nil, to: offline, link: .away)
        center.read("sessions", "Sessions", from: offline, to: offline, link: .away)
        #expect(center.current == nil)
        center.read("sessions", "Sessions", from: offline, to: stillOffline, link: .connected)
        #expect(center.current?.text == "Sessions couldn't be read: still offline")
        let posted = center.posted
        center.read("sessions", "Sessions", from: stillOffline, to: stillOffline, link: .connected)
        #expect(center.posted == posted)
        center.read("sessions", "Sessions", from: stillOffline, to: nil, link: .connected)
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
