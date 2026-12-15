import Foundation
import Observation
import SwiftUI

/// A Task or Session change someone made that the Machine has not shown yet.
/// The client never decides list membership beyond this table; the next
/// reading that covers the change replaces whatever it shows.
public enum PendingCommand: Equatable, Sendable {
    /// Gone from every list; the next row is selected.
    case complete(task: String)
    case abandon(task: String)
    case reopen(task: String)
    case claim(task: String)
    case pause(task: String)
    case auto(task: String, on: Bool)
    case attend(task: String, on: Bool)
    /// The workflow control says the run is starting or the step is stopping;
    /// rows wait for the Machine.
    case run(task: String)
    case interrupt(task: String)
    case unassign(task: String)
    case memory(id: String?, retiring: Bool)

    public var task: String? {
        switch self {
        case .complete(let task), .abandon(let task), .reopen(let task), .claim(let task), .unassign(let task),
             .pause(let task), .auto(let task, _), .attend(let task, _), .run(let task), .interrupt(let task): task
        case .memory: nil
        }
    }
}

/// One Machine's changes shown before its answer, keyed by request ID, and the
/// link to that Machine. Each reading shows a change until it covers the
/// answer. Once every live reading covers it, the change is dropped.
@MainActor
@Observable
public final class PendingChanges {
    /// Sends a write under its request ID and returns the owner's planning revision.
    public typealias Send = @MainActor (ServedWrite, String) async throws -> Revisions?

    public struct Change: Equatable, Sendable {
        public let requestID: String
        public let command: PendingCommand
        /// Complete and Reopen share a delivery order and a row, even if its tracker label changes.
        public let completionWork: WorkId?
        /// The revision to wait for, absent until the Machine answers.
        public fileprivate(set) var answer: Revisions?
    }

    /// The link to the Machine: a blip keeps outstanding changes in memory and
    /// sends them again; away disables change controls until the link returns.
    public enum Link: Equatable, Sendable { case connected, blip, away }

    public static let awayAfter = Duration.seconds(10)
    public static let awayNotice = "machine-away"
    public nonisolated static let awayText = "The Machine is away; showing what was last read"

    public private(set) var changes: [Change] = []
    public private(set) var link = Link.connected
    /// Whether change controls are enabled: not while the Machine is away.
    public var acceptsChanges: Bool { !invalidated && link != .away }

    @ObservationIgnored private let send: Send
    @ObservationIgnored private let describe: ((any Error) -> String)?
    @ObservationIgnored private let transportReportsLink: Bool
    /// Each live subscription's last `read_at`; nil when it had no store.
    @ObservationIgnored private var readings: [String: Revisions?] = [:]
    @ObservationIgnored private var centers: [WeakNoticeCenter] = []
    @ObservationIgnored private var away: Task<Void, Never>?
    @ObservationIgnored private var tails: [WorkId: (id: String, answer: AsyncStream<Bool>)] = [:]
    @ObservationIgnored private var deliveries: [String: Task<Void, Never>] = [:]
    private var invalidated = false

    /// `describe` words a failure that is not the Machine's; by default its description.
    public init(send: @escaping Send, describe: ((any Error) -> String)? = nil, transportReportsLink: Bool = false) {
        self.send = send
        self.describe = describe
        self.transportReportsLink = transportReportsLink
    }

    // MARK: Making changes

    public static let pausing = "Pausing…"
    public static let starting = "Starting…"
    public static let interrupting = "Interrupting…"

    /// The workflow control's change the Machine is settling, or answered with
    /// no reading showing it yet. A second click waits for that reading.
    public func controlRequest(for issue: String) -> String? {
        for change in changes.reversed() where change.command.task == issue {
            switch change.command {
            case .pause: return Self.pausing
            case .run: return Self.starting
            case .interrupt: return Self.interrupting
            default: continue
            }
        }
        return nil
    }

    /// Show `command` on every list now and send `write` under its request ID,
    /// again while the link is lost. A refusal posts a notice and rolls back
    /// immediately unless the Machine returned a planning revision to wait for.
    @discardableResult
    public func make(_ command: PendingCommand, subject: String, verb: String, write: ServedWrite, notices: NoticeCenter,
                     show: Notice.Action?,
                     answered: @escaping @MainActor () async throws -> Void = {},
                     refused: @escaping @MainActor () -> Void = {}) -> Task<Void, Never> {
        let requestID = UUID().uuidString
        guard !invalidated else { return Task {} }
        let work: WorkId? = switch write {
        case .workComplete(let work, _), .workReopen(let work): work
        default: nil
        }
        // Register in tap order. Only the immediate successor consumes this answer.
        let previous = work.flatMap { tails[$0]?.answer }
        let result = work.map { _ in AsyncStream<Bool>.makeStream() }
        if let work, let result { tails[work] = (requestID, result.stream) }
        changes.append(Change(requestID: requestID, command: command, completionWork: work, answer: nil))
        return start(requestID) { [self] in
            @MainActor func release(_ succeeded: Bool) {
                if let work, tails[work]?.id == requestID { tails[work] = nil }
                result?.continuation.yield(succeeded)
                result?.continuation.finish()
            }
            if var predecessor = previous?.makeAsyncIterator(), await predecessor.next() != true {
                recordAnswer(nil, for: requestID)
                release(false)
                return
            }
            let revisions: Revisions?
            do {
                revisions = try await deliver(write, requestID: requestID)
            } catch {
                release(false)
                guard !invalidated else { return }
                let failure = error as? ServerError
                let uncertain = work != nil && (failure?.mayHaveHappened == true || error is CancellationError)
                let text = uncertain
                    ? "The Machine didn’t confirm whether \(subject) was \(verb). Check Work before trying again."
                    : "\(subject) couldn't be \(verb): \(message(for: error))"
                notices.post(Notice(text, key: requestID, action: show))
                refused()
                recordAnswer(failure?.revisions, for: requestID)
                if uncertain || failure?.revisions != nil { try? await answered() }
                return
            }
            release(true)
            guard !invalidated else { return }
            // An earlier answer without revisions may still be refreshing. Its
            // preview must not resurface after this newer one is covered.
            if let work, let index = changes.firstIndex(where: { $0.requestID == requestID }),
               let earlier = changes[..<index].lastIndex(where: { $0.completionWork == work && $0.answer == nil }) {
                changes.remove(at: earlier)
            }
            if let revisions { recordAnswer(revisions, for: requestID) }
            do { try await answered() }
            catch where invalidated { return }
            catch { notices.post(Notice(error.localizedDescription)) }
            // A one-shot transport has no revisions. Keep the preview through its reread.
            if revisions == nil { recordAnswer(nil, for: requestID) }
        }
    }

    @discardableResult
    private func start(_ requestID: String, _ operation: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        let task = Task {
            await operation()
            deliveries[requestID] = nil
        }
        deliveries[requestID] = task
        return task
    }

    /// Forget ends this pairing. Backgrounding only ends its subscriptions.
    public func invalidate() {
        invalidated = true
        away?.cancel()
        for task in deliveries.values { task.cancel() }
        deliveries.removeAll()
        tails.removeAll()
        changes.removeAll()
    }

    /// A request with nothing to show on a row, such as answering a tracker: the
    /// Notice says "LOO-5 Keep theirs requested" in the click and the Machine's
    /// readings show the rest. A refusal posts over it.
    public func request(_ name: String, subject: String, write: ServedWrite, notices: NoticeCenter,
                        answered: @escaping @MainActor () async -> Void = {}) {
        guard !invalidated else { return }
        let requestID = UUID().uuidString
        notices.post(Notice("\(subject) \(name) requested", key: requestID))
        start(requestID) { [self] in
            do {
                _ = try await deliver(write, requestID: requestID)
                if !invalidated { await answered() }
            } catch where invalidated {
                return
            } catch {
                notices.post(Notice("\(subject) \(name) couldn't be requested: \(message(for: error))", key: requestID))
            }
        }
    }

    private func message(for error: any Error) -> String {
        (error as? ServerError)?.message ?? describe?(error) ?? error.localizedDescription
    }

    /// The server remembers keyed answers for one day from execution.
    private func deliver(_ write: ServedWrite, requestID: String) async throws -> Revisions? {
        let expires = ContinuousClock.now + .seconds(24 * 60 * 60)
        var delay = Duration.milliseconds(250)
        while true {
            try Task.checkCancellation()
            guard ContinuousClock.now < expires else {
                throw ServerError(code: "outcome_unknown", message: "The retry window expired", data: .null)
            }
            do {
                let revisions = try await send(write, requestID)
                if !transportReportsLink { linkReturned() }
                return revisions
            } catch let error as ServerError {
                if !transportReportsLink { linkReturned() }
                throw error
            } catch where ServerLink.lostLink(error) && !Task.isCancelled {
                if !transportReportsLink { linkLost() }
                try await Task.sleep(for: delay)
                delay = min(delay * 2, .seconds(4))
            }
        }
    }

    /// The Machine answered: keep the change until a reading covers `revisions`.
    /// An answer without revisions needs no further reading.
    private func recordAnswer(_ revisions: Revisions?, for requestID: String) {
        guard let index = changes.firstIndex(where: { $0.requestID == requestID }) else { return }
        guard let revisions, !revisions.domains.isEmpty else {
            changes.remove(at: index)
            return
        }
        changes[index].answer = revisions
        prune()
    }

    // MARK: The link

    /// `notices` shows this Machine's away condition.
    public func report(to notices: NoticeCenter) {
        centers.removeAll { $0.center == nil || $0.center === notices }
        centers.append(WeakNoticeCenter(center: notices))
        if link == .away { notices.post(Self.awayCondition) }
    }

    /// A write or subscription lost the Machine: a blip, away after ten seconds.
    public func linkLost() {
        guard !invalidated, link == .connected else { return }
        link = .blip
        away = Task { [weak self] in
            try? await Task.sleep(for: Self.awayAfter)
            guard let self, !Task.isCancelled, self.link == .blip else { return }
            self.link = .away
            for center in self.centers.compactMap(\.center) { center.post(Self.awayCondition) }
        }
    }

    /// The Machine answered again.
    public func linkReturned() {
        away?.cancel()
        away = nil
        guard link != .connected else { return }
        if link == .away {
            for center in centers.compactMap(\.center) { center.clear(key: Self.awayNotice) }
        }
        link = .connected
    }

    private static var awayCondition: Notice {
        Notice(awayText, key: awayNotice, kind: .condition)
    }

    // MARK: Readings

    /// `subscription` delivered `reading`.
    public func read<Value>(_ subscription: String, _ reading: Reading<Value>) {
        readings[subscription] = .some(reading.readAt)
        prune()
    }

    /// `subscription` ended; its last reading no longer holds changes back.
    public func ended(_ subscription: String) {
        readings.removeValue(forKey: subscription)
        prune()
    }

    /// The changes a reading at `readAt` does not show yet.
    public func uncovered(at readAt: Revisions?) -> [Change] {
        changes.filter { change in
            guard let answer = change.answer, let readAt else { return true }
            return !readAt.covers(answer)
        }
    }

    /// The entry's pending mutation and whether to hide it while retirement is confirmed.
    public func memoryChange(id: String, readAt: Revisions?) -> Bool? {
        for change in uncovered(at: readAt).reversed() {
            if case .memory(let entry, let retiring) = change.command, entry == id { return retiring }
        }
        return nil
    }

    private func prune() {
        guard !readings.isEmpty else { return }
        changes.removeAll { change in
            guard let answer = change.answer else { return false }
            return readings.values.allSatisfy { readAt in readAt?.covers(answer) ?? false }
        }
    }
}

private struct WeakNoticeCenter {
    weak var center: NoticeCenter?
}
