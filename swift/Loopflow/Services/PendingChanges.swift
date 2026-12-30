import Foundation
import Observation

private extension ServedWrite {
    var launchWork: WorkId? {
        switch self {
        case .runContinue(let work, _, _, _, _), .workAuto(let work, true, _, _): work
        default: nil
        }
    }

    // Complete and Reopen share a delivery order, even if the tracker label changes.
    var completionWork: WorkId? {
        switch self {
        case .workComplete(let work, _), .workReopen(let work): work
        default: nil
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
        public let write: ServedWrite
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
    /// A reopened connection can accept writes before its subscriptions catch up.
    public private(set) var linkGeneration = 0
    /// Whether change controls are enabled: not while the Machine is away.
    public var acceptsChanges: Bool { !invalidated && link != .away }

    @ObservationIgnored private let send: Send
    @ObservationIgnored private let describe: ((any Error) -> String)?
    @ObservationIgnored private let transportReportsLink: Bool
    /// Each live subscription's last `read_at`; nil when it had no store.
    @ObservationIgnored private var readings: [String: Revisions?] = [:]
    @ObservationIgnored private var centers: [WeakNoticeCenter] = []
    @ObservationIgnored private var away: Task<Void, Never>?
    @ObservationIgnored private var recoveries: [@MainActor () -> Void] = []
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

    /// Keep Run controls disabled until a reading covers the command.
    public func hasPendingRunControl(for work: WorkId) -> Bool {
        changes.contains { change in
            switch change.write {
            case .runPause(work, _, _, _), .runContinue(work, _, _, _, _): true
            default: false
            }
        }
    }

    /// Preview `write` on every list now and send it under its request ID,
    /// again while the link is lost. A refusal appears inline or as a Notice and rolls back
    /// immediately unless the Machine returned a planning revision to wait for.
    @discardableResult
    public func make(_ write: ServedWrite, subject: String, verb: String, notices: NoticeCenter,
                     show: Notice.Action? = nil, inline refusals: LaunchRefusals? = nil,
                     answered: @escaping @MainActor () async -> Void = {},
                     refused: @escaping @MainActor () -> Void = {}) -> Task<Void, Never> {
        guard !invalidated else { return Task {} }
        let requestID = UUID().uuidString
        let work = write.completionWork
        // Register in tap order. Only the immediate successor consumes this answer.
        let previous = work.flatMap { tails[$0]?.answer }
        let result = work.map { _ in AsyncStream<Bool>.makeStream() }
        if let work, let result { tails[work] = (requestID, result.stream) }
        changes.append(Change(requestID: requestID, write: write, answer: nil))
        let task = Task {
            defer { deliveries[requestID] = nil }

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
                let unconfirmed = failure?.mayHaveHappened == true || error is CancellationError
                let shownInline = write.launchWork.flatMap { refusals?.take(error, for: $0) }
                if shownInline != true {
                    let structured = (error as? any StructuredError)?.failure
                    let lead = unconfirmed ? "\(subject) may not have been \(verb)" : "\(subject) couldn't be \(verb)"
                    let sentence: String? = if let structured {
                        structured.sentence
                    } else if unconfirmed {
                        nil
                    } else {
                        describe?(error) ?? error.localizedDescription
                    }
                    let text = sentence.map { unconfirmed ? "\(lead). \($0)" : "\(lead): \($0)" } ?? lead
                    notices.post(Notice(text, machine: structured?.machine, key: requestID, action: show))
                }
                refused()
                recordAnswer(failure?.revisions, for: requestID)
                if unconfirmed || failure?.revisions != nil { await answered() }
                return
            }
            release(true)
            guard !invalidated else { return }
            if let launch = write.launchWork { refusals?.dismiss(launch) }
            // An earlier answer without revisions may still be refreshing. Its
            // preview must not resurface after this newer one is covered.
            if let work, let index = changes.firstIndex(where: { $0.requestID == requestID }),
               let earlier = changes[..<index].lastIndex(where: { $0.write.completionWork == work && $0.answer == nil }) {
                changes.remove(at: earlier)
            }
            if let revisions { recordAnswer(revisions, for: requestID) }
            await answered()
            // A one-shot transport has no revisions. Keep the preview through its reread.
            if revisions == nil { recordAnswer(nil, for: requestID) }
        }
        deliveries[requestID] = task
        return task
    }

    /// Forget ends this pairing. Backgrounding only ends its subscriptions.
    public func invalidate() {
        invalidated = true
        away?.cancel()
        recoveries.removeAll()
        for task in deliveries.values { task.cancel() }
        deliveries.removeAll()
        tails.removeAll()
        changes.removeAll()
    }

    /// The server remembers keyed answers for one day from execution.
    private func deliver(_ write: ServedWrite, requestID: String) async throws -> Revisions? {
        let expires = ContinuousClock.now + .seconds(24 * 60 * 60)
        var delay = Duration.milliseconds(250)
        while true {
            try Task.checkCancellation()
            guard ContinuousClock.now < expires else {
                throw ServerError(code: "outcome_unknown", failure: .sentence("The retry window expired"), data: .null)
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

    /// Reconnecting alone doesn't refresh a subscription. It needs a reading on this link.
    public func isCurrent(_ readingLink: Int?) -> Bool {
        link == .connected && readingLink == linkGeneration
    }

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

    /// Run after each reconnection, even if the loss and return happen in one render pass.
    public func whenLinkReturns(_ recover: @escaping @MainActor () -> Void) {
        recoveries.append(recover)
    }

    /// The Machine answered again.
    public func linkReturned() {
        away?.cancel()
        away = nil
        guard link != .connected else { return }
        if link == .away {
            for center in centers.compactMap(\.center) { center.clear(key: Self.awayNotice) }
        }
        linkGeneration += 1
        link = .connected
        for recover in recoveries { recover() }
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
            switch change.write {
            case .memoryRetire(_, id): return true
            case .memoryEdit(_, id, _), .memoryPromote(_, id, _): return false
            default: continue
            }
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
