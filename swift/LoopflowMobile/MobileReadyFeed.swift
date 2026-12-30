import Foundation
import Loopflow
import Observation

/// The last Ready report from each registered Machine. The paired server
/// supplies fleet membership and the Ready predicate.
@MainActor @Observable
public final class MobileReadyFeed {
    public let refusals = LaunchRefusals()
    private var latest: [String: MachineReport] = [:]
    private var readingLink: Int?
    private var current: [String: MachineReport]? {
        changes.isCurrent(readingLink) ? latest : nil
    }

    public var reports: [String: MachineReport] {
        current ?? latest.mapValues(\.cached)
    }

    public private(set) var loaded = false
    public private(set) var failure: FailureText?
    public private(set) var titles: [WorkId: String] = [:]

    @ObservationIgnored private var active: UUID?

    @MainActor private final class Entry {
        let reply: CheckpointReply
        // Keep the original question and choice on disk until the result is seen.
        var choice: String
        var presented = false
        var check: Task<Void, Never>?
        var recheck = false

        init(reply: CheckpointReply, choice: String) {
            self.reply = reply
            self.choice = choice
        }
    }

    private struct Saved: Codable {
        struct Attempt: Codable {
            let target: WaitingStop
            let value: String
        }
        let machineID: String
        let attempts: [Attempt]
    }

    private let cache: SessionTranscriptCache
    private let notices: NoticeCenter
    private let changes: PendingChanges
    private let submit: CheckpointReply.Submit
    private let read: CheckpointReply.Read
    private var entries: [Entry] = []
    public var receipts: [CheckpointReply] { entries.map(\.reply) }
    public private(set) var warning: String?
    private var restored = false
    private var invalidated = false

    public convenience init(client: RemoteMobileClient, changes: PendingChanges, notices: NoticeCenter) {
        self.init(cache: client.recoveryCache, notices: notices, changes: changes,
                  submit: client.reply, read: client.checkpointOutcome)
    }

    init(cache: SessionTranscriptCache, notices: NoticeCenter, changes: PendingChanges,
         submit: @escaping CheckpointReply.Submit, read: @escaping CheckpointReply.Read) {
        self.cache = cache
        self.notices = notices
        self.changes = changes
        self.submit = submit
        self.read = read
        changes.whenLinkReturns { [weak self] in self?.checkPending() }
        retryStorage()
    }

    public func retryStorage() {
        guard !invalidated else { return }
        if restored {
            save(entries)
            return
        }
        do {
            if let saved = try cache.load(Saved.self, file: .checkpoints) {
                var ids = Set<WaitingStop.ID>()
                guard saved.machineID == cache.machineID else { throw RegistryQueryError("Different Machine.") }
                entries = try saved.attempts.map { attempt in
                    let target = attempt.target
                    let stop = target.checkpoint
                    guard ids.insert(target.id).inserted, stop.workId == nil || stop.workId == target.work,
                          stop.answer == nil, stop.addressee == .person,
                          stop.options.contains(where: { $0.value == attempt.value }) else {
                        throw RegistryQueryError("Invalid saved checkpoint.")
                    }
                    return Entry(reply: CheckpointReply(target: target, unconfirmed: attempt.value), choice: attempt.value)
                }
            }
            restored = true
            warning = nil
            if current != nil { checkPending() }
        } catch {
            warning = "Couldn’t read saved checkpoint replies. Retry before answering."
        }
    }

    @discardableResult
    private func save(_ next: [Entry]) -> Bool {
        let attempts = next.filter { !$0.presented }.map { Saved.Attempt(target: $0.reply.target, value: $0.choice) }
        do {
            try cache.save(Saved(machineID: cache.machineID, attempts: attempts), file: .checkpoints)
            warning = nil
            return true
        } catch {
            warning = "Couldn’t save checkpoint replies on this phone. Retry to save changes."
            return false
        }
    }

    /// A new tap needs the current options, even when we have a saved copy of this stop.
    public func answer(_ value: String, at target: WaitingStop) async {
        guard canReply(to: target), target.checkpoint.options.contains(where: { $0.value == value }) else { return }
        let reply = receipt(for: target) ?? CheckpointReply(target: target)
        var next = entries.filter { $0.reply !== reply }
        next.append(Entry(reply: reply, choice: value))
        guard save(next) else { return }
        entries = next
        await reply.submit(value, notices: notices, inline: refusals, reply: submit)
        switch reply.state {
        case .ready:
            dismiss(reply)
        case .unconfirmed(let choice):
            guard let entry = entry(for: reply) else { return }
            // A refusal of a second choice cannot retire the earlier attempt.
            if entry.choice != choice {
                entry.choice = choice
                save(entries)
            }
            checkStatus(entry)
        default:
            break
        }
    }

    public func hasRecovery(for work: WorkId) -> Bool {
        warning != nil || entries.contains { $0.reply.target.work == work }
    }

    public func receipt(for target: WaitingStop) -> CheckpointReply? {
        entries.first { $0.reply.target.id == target.id }?.reply
    }

    private func entry(for reply: CheckpointReply) -> Entry? {
        entries.first { $0.reply === reply }
    }

    public func attemptedLabel(for reply: CheckpointReply) -> String? {
        guard let choice = entry(for: reply)?.choice else { return nil }
        return reply.target.checkpoint.options.first { $0.value == choice }?.label
    }

    public func presented(_ reply: CheckpointReply) {
        guard !reply.isPending, let entry = entry(for: reply), !entry.presented else { return }
        entry.check?.cancel()
        entry.presented = true
        save(entries)
    }

    public func dismiss(_ reply: CheckpointReply) {
        guard !reply.isPending else { return }
        presented(reply)
        entries.removeAll { $0.reply === reply }
    }

    public func checkPending() {
        for entry in entries { checkStatus(entry) }
    }

    public func checkStatus(_ reply: CheckpointReply) {
        if let entry = entry(for: reply) { checkStatus(entry) }
    }

    private func checkStatus(_ entry: Entry) {
        guard entry.check == nil, entry.reply.needsReadback, changes.link == .connected else { return }
        entry.check = Task { [weak entry, changes, read, notices] in
            guard let entry else { return }
            defer { entry.check = nil }
            repeat {
                entry.recheck = false
                await entry.reply.checkStatus(notices: notices, read: read)
            } while entry.recheck && entry.reply.needsReadback && changes.link == .connected
        }
    }

    public func invalidate() {
        invalidated = true
        active = nil
        for entry in entries {
            entry.check?.cancel()
            entry.reply.invalidate()
        }
        entries.removeAll()
        readingLink = nil
        latest.removeAll()
        titles.removeAll()
        warning = nil
    }

    public func follow(_ client: RemoteMobileClient) async {
        guard !invalidated, client.savedMachine.machineID == cache.machineID else { return }
        let id = UUID()
        active = id
        failure = nil
        readingLink = nil
        let watch = client.observeMachines(status: [.waiting])
        let workTitles = Task { await followTitles(client, id: id) }
        defer {
            watch.cancel()
            workTitles.cancel()
            if active == id {
                active = nil
                readingLink = nil
            }
        }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let reason = frame.unavailable {
                    failure = reason
                    readingLink = nil
                } else if let fleet = frame.body {
                    apply(fleet.machines)
                }
            }
            if !Task.isCancelled, active == id { failure = .sentence("Waiting updates ended.") }
        } catch {
            if !Task.isCancelled, active == id { failure = machineConnectionMessage(error) }
        }
    }

    private func followTitles(_ client: RemoteMobileClient, id: UUID) async {
        let watch = client.observeWorkTree()
        defer { watch.cancel() }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let tree = frame.body {
                    titles = Dictionary(tree.works.map { ($0.id, $0.title) }, uniquingKeysWith: { first, _ in first })
                }
            }
        } catch {
            // Fleet reports still identify Work when planning is unavailable.
        }
    }

    func apply(_ rows: [MachineReading<MachineState>]) {
        guard !invalidated else { return }
        let previous = current
        latest = MachineReport.merge(rows, holding: latest)
        readingLink = changes.linkGeneration
        loaded = true
        failure = nil
        for entry in entries where entry.reply.isPending {
            let reply = entry.reply
            if let previous {
                let target = reply.target
                let before = previous[target.machine]
                let after = latest[target.machine]
                let departed = Self.contains(target, in: before) && !Self.contains(target, in: after)
                let returned = before?.stateReach.isLive != true && after?.stateReach.isLive == true
                guard departed || returned else { continue }
            }
            reply.lostConfirmation()
            // A read started before departure can still return waiting.
            if reply.isChecking { entry.recheck = true }
            else { checkStatus(entry) }
        }
    }

    public func canReply(to target: WaitingStop) -> Bool {
        guard restored, Self.contains(target, in: current?[target.machine]) else { return false }
        guard let reply = receipt(for: target) else { return true }
        return reply.canSubmit && reply.target.checkpoint == target.checkpoint
    }

    private static func contains(_ target: WaitingStop, in report: MachineReport?) -> Bool {
        targets(for: target.work, on: target.machine, in: report).contains { $0.checkpoint == target.checkpoint }
    }

    public func readyTarget(for work: WorkId) -> WaitingStop? {
        guard let reports = current else { return nil }
        for machine in reports.keys.sorted() {
            if let target = Self.targets(for: work, on: machine, in: reports[machine]).first { return target }
        }
        return nil
    }

    private static func targets(for work: WorkId, on machine: String, in report: MachineReport?) -> [WaitingStop] {
        guard let report, report.stateReach.isLive,
              let execution = report.state?.works.first(where: { $0.workId == work })
        else { return [] }
        return execution.waitingStops(on: machine).filter { $0.checkpoint.workId == nil || $0.checkpoint.workId == work }
    }
}
