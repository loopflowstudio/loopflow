import Foundation
import Observation

extension SteerReceipt {
    public func chatReceipt(task: String?) -> ChatSteerReceipt {
        ChatSteerReceipt(steerID: steerID, sentence: delivery.sentence, task: task)
    }
}

public struct ChatSteerReceipt: Equatable, Sendable {
    public let steerID: String
    public fileprivate(set) var sentence: String
    /// The route of the saved write, including local steers restored on iPhone.
    public let task: String?

    public init(steerID: String, sentence: String, task: String? = nil) {
        self.steerID = steerID
        self.sentence = sentence
        self.task = task
    }
}

/// Owned by the host for one (Machine, Session), not by the chat pane.
@MainActor
@Observable
public final class SessionChatModel {
    public typealias Steer = @MainActor (_ body: String, _ requestID: String) async throws -> ChatSteerReceipt

    /// The host throws this only when it knows the write did not take effect.
    /// A lost or undecodable reply is not a rejection.
    public struct SteerRejected: Error, Sendable {
        public let reason: String
        public init(_ reason: String) { self.reason = reason }
    }

    public struct Submission: Identifiable, Equatable, Sendable {
        public enum State: Equatable, Sendable {
            case submitting
            case saved(ChatSteerReceipt)
            case unconfirmed(reason: String)
            case failed(reason: String)
        }

        public let id: String
        public let body: String
        public fileprivate(set) var state: State

        fileprivate var receipt: ChatSteerReceipt? {
            guard case .saved(let receipt) = state else { return nil }
            return receipt
        }
    }

    /// The displayed transcript. A served unreadable source also leaves its last usable rows here.
    public private(set) var reading: Reading<ChatTranscript> = .loading
    private(set) var lastReadSucceeded = false
    public private(set) var receivedAt: Date?
    public var density: ChatDensity = .compact {
        didSet { if density != oldValue { projectTimeline() } }
    }
    public var draft = "" {
        didSet {
            if !applyingContinuityDraft, !draft.utf8.elementsEqual(oldValue.utf8) {
                continuityController?.composerChanged()
            }
        }
    }
    public private(set) var submissions: [Submission] = []
    @ObservationIgnored fileprivate weak var delivery: SteerDeliverySubscriptions?
    @ObservationIgnored weak var continuityController: SessionContinuityController?
    @ObservationIgnored private var applyingContinuityDraft = false

    private(set) var timeline = ChatTimelineProjection()
    private(set) var expandedKeys: Set<ChatItemKey> = []
    private var expandedReadKeys: Set<ChatItemKey> = []
    @ObservationIgnored private var presentKeys: Set<ChatItemKey> = []

    public private(set) var isFollowingLatest = true
    private(set) var lastSeenKey: ChatItemKey?

    public init() {}

    /// `receivedAt` dates the value, not a failed attempt to replace it.
    public func apply(_ next: Reading<ChatTranscript>, receivedAt: Date? = nil) {
        if next.isLoading { return }
        let wasAvailable = reading.current != nil
        defer {
            if wasAvailable != (reading.current != nil) { continuityController?.transcriptAvailabilityChanged() }
        }
        lastReadSucceeded = next.current != nil
        if case .unreadable(let reason) = next.value?.source {
            reading = reading.failed(next.failure ?? reason)
            return
        }
        if let reason = next.failure, next.value == nil {
            reading = reading.failed(reason)
            return
        }

        let changed = next.value != reading.value
        reading = next
        if changed || receivedAt != nil { self.receivedAt = receivedAt }
        if changed {
            projectTimeline()
            presentKeys = Set(newestItemsFirst.lazy.map(\.key))
            expandedKeys.formIntersection(presentKeys)
            expandedReadKeys.formIntersection(presentKeys)
            if isFollowingLatest { lastSeenKey = latestKey }
        }
    }

    func replaceDraftFromContinuity(_ text: String) {
        applyingContinuityDraft = true
        draft = text
        applyingContinuityDraft = false
    }

    private func projectTimeline() {
        timeline = ChatTimelineProjection(turns: reading.value?.turns ?? [], density: density)
    }

    func toggleExpanded(_ key: ChatItemKey) {
        guard presentKeys.contains(key) else { return }
        if expandedKeys.remove(key) == nil { expandedKeys.insert(key) }
    }

    func isExpanded(_ cluster: ChatTimelineProjection.ReadCluster) -> Bool {
        cluster.items.contains { expandedReadKeys.contains($0.key) }
    }

    func toggleExpanded(_ cluster: ChatTimelineProjection.ReadCluster) {
        let keys = cluster.items.compactMap { presentKeys.contains($0.key) ? $0.key : nil }
        if isExpanded(cluster) {
            expandedReadKeys.subtract(keys)
        } else {
            expandedReadKeys.formUnion(keys)
        }
    }

    private var newestItemsFirst: some Collection<ChatItem> {
        (reading.value ?? ChatTranscript(source: .noConversation)).newestItemsFirst
    }

    public var latestKey: ChatItemKey? { newestItemsFirst.first?.key }

    public func setFollowingLatest(_ following: Bool) {
        isFollowingLatest = following
        if following { lastSeenKey = latestKey }
    }

    /// Nil when the old anchor is outside the loaded window. We can't know the
    /// count then, even if we can show the way back to the latest item.
    var unreadCount: Int? {
        if isFollowingLatest { return 0 }
        guard let lastSeenKey else { return nil }
        return reading.value?.turns(after: lastSeenKey)?.reduce(0) { $0 + $1.items.count }
    }

    var latestLabel: String? {
        guard !isFollowingLatest else { return nil }
        if let unreadCount, unreadCount > 0 { return "Latest (\(unreadCount) new)" }
        return "Latest"
    }

    var submitLabel: String {
        reading.value?.turns.last?.state == .running ? "Steer" : "Send"
    }

    private var canWrite: Bool {
        lastReadSucceeded && !submissions.contains { $0.state == .submitting }
    }

    var canSubmit: Bool {
        canWrite && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Do not recall an injected request or turn a bounded preview into a draft.
    @discardableResult
    func recallLastPrompt() -> Bool {
        guard draft.isEmpty else { return false }
        for item in newestItemsFirst {
            if case .request(.person, let body) = item.content {
                guard !body.hasMore else { return false }
                draft = body.text
                return true
            }
        }
        return false
    }

    public func submit(using steer: Steer) async {
        guard canSubmit else { return }
        let submission = Submission(id: UUID().uuidString, body: draft, state: .submitting)
        draft = ""
        submissions.append(submission)
        await send(submission, using: steer)
    }

    public func restoreUnconfirmed(id: String, body: String, reason: String) {
        guard !submissions.contains(where: { $0.id == id }) else { return }
        submissions.append(Submission(id: id, body: body, state: .unconfirmed(reason: reason)))
    }

    public func resetComposer() {
        draft = ""
        submissions.removeAll()
        delivery?.refresh()
    }

    func canResend(_ submission: Submission) -> Bool {
        if case .unconfirmed = submission.state { return canWrite }
        return false
    }

    /// Explicit only. Reuse the original request ID so a remembered answer is
    /// returned without another steer. Never requeue it on a transcript update.
    public func resend(_ id: String, using steer: Steer) async {
        guard let index = submissions.firstIndex(where: { $0.id == id }),
              canResend(submissions[index]) else { return }
        let submission = submissions[index]
        submissions[index].state = .submitting
        await send(submission, using: steer)
    }

    public func dismiss(_ id: String) {
        submissions.removeAll { $0.id == id && $0.state != .submitting }
        delivery?.refresh()
    }

    /// Reconcile an unknown outcome with the Machine's receipt for the original request.
    public func apply(_ receipt: ChatSteerReceipt, forRequest requestID: String) {
        guard let index = submissions.firstIndex(where: { $0.id == requestID }),
              case .unconfirmed = submissions[index].state else { return }
        submissions[index].state = .saved(receipt)
        delivery?.refresh()
    }

    /// Replace a saved steer’s delivery sentence with a newer one from the Machine.
    public func apply(_ sentence: String, forSteer steerID: String) {
        guard let index = submissions.firstIndex(where: { $0.receipt?.steerID == steerID }),
              var receipt = submissions[index].receipt else { return }
        receipt.sentence = sentence
        submissions[index].state = .saved(receipt)
    }

    private func send(_ submission: Submission, using steer: Steer) async {
        let state: Submission.State
        do {
            state = .saved(try await steer(submission.body, submission.id))
        } catch let rejection as SteerRejected {
            if case .unconfirmed = submission.state {
                // A rejected resend does not establish what the first attempt did.
                state = .unconfirmed(reason: "Resend rejected. \(rejection.reason)")
            } else {
                state = .failed(reason: rejection.reason)
            }
        } catch {
            state = .unconfirmed(reason: error.localizedDescription)
        }
        guard let index = submissions.firstIndex(where: { $0.id == submission.id }) else { return }
        if case .failed = state, draft.isEmpty { draft = submission.body }
        submissions[index].state = state
        if case .saved = state { delivery?.refresh() }
    }
}

/// Owned by the visible host. Releasing it ends every delivery subscription.
@MainActor
public final class SteerDeliverySubscriptions {
    private let model: SessionChatModel
    private let query: RegistryQuery
    private var readers: [String: Task<Void, Never>] = [:]

    public init(model: SessionChatModel, query: RegistryQuery) {
        self.model = model
        self.query = query
        model.delivery = self
        refresh()
    }

    deinit {
        for reader in readers.values { reader.cancel() }
    }

    public func refresh() {
        let receipts = model.submissions.reversed().lazy.compactMap(\.receipt).prefix(8)
        let wanted = Set(receipts.map(\.steerID))
        for id in readers.keys where !wanted.contains(id) {
            readers.removeValue(forKey: id)?.cancel()
        }
        for receipt in receipts {
            let id = receipt.steerID
            guard readers[id] == nil,
                  let stream = try? query.subscribeSteerDelivery(steerID: id, task: receipt.task) else { continue }
            readers[id] = Task { [weak self] in
                do {
                    for try await bytes in stream.lines {
                        guard !Task.isCancelled else { break }
                        if let frame = try? JSONDecoder().decode(SubscriptionFrame<SteerDelivery>.self, from: bytes),
                           frame.unavailable == nil, let delivery = frame.body {
                            self?.model.apply(delivery.sentence, forSteer: id)
                        }
                    }
                } catch {
                    // The last saved sentence survives a failed stream.
                }
                await stream.cancel()
                if !Task.isCancelled { self?.readers.removeValue(forKey: id) }
            }
        }
    }
}
