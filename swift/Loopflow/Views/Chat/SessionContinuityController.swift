import Foundation
import Observation

/// One Chat's continuity on the same Machine route as its transcript.
@MainActor
@Observable
public final class SessionContinuityController {
    public let seat: ContinuitySeat
    public private(set) var continuity: SessionContinuity?
    public private(set) var isTransferring = false

    public var remoteDraft: SessionDraft? {
        guard let draft = continuity?.draft, draft.holder.id != seat.id else { return nil }
        return draft
    }

    public var isAvailable: Bool {
        continuity != nil && model?.reading.current != nil
    }

    private weak var model: SessionChatModel?
    private let query: RegistryQuery
    private let session: String
    private let route: String?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var scheduled: Task<Void, Never>?
    @ObservationIgnored private var saving: Task<Void, any Error>?
    @ObservationIgnored private var transcriptBeforeWatch: Date?
    @ObservationIgnored private var receivedBaseline = false
    @ObservationIgnored private var readingRevision = 0
    @ObservationIgnored private var editRevision = 0
    @ObservationIgnored private var confirmedDraft: (revision: String, edit: Int)?
    @ObservationIgnored private var dirty: Bool
    @ObservationIgnored private var heldDraft = false
    @ObservationIgnored private var recoveryAttempted = false

    public convenience init(model: SessionChatModel, query: RegistryQuery, session: String, task: String?, device: String) {
        let key = "session-continuity-seat-\(device)"
        let defaults = UserDefaults.standard
        let id = defaults.string(forKey: key) ?? UUID().uuidString
        defaults.set(id, forKey: key)
        self.init(model: model, query: query, session: session, task: task, seat: ContinuitySeat(id: id, device: device))
    }

    public init(model: SessionChatModel, query: RegistryQuery, session: String, task: String?, seat: ContinuitySeat) {
        self.model = model
        self.query = query
        self.session = session
        self.route = task
        self.seat = seat
        self.dirty = !model.draft.isEmpty
        model.continuityController = self
    }

    deinit {
        reader?.cancel()
        scheduled?.cancel()
    }

    public func start() {
        guard reader == nil, let stream = try? query.subscribeSessionContinuity(session: session, task: route) else { return }
        // Start before the host applies its first fresh tail. The two watches
        // may deliver in either order, so their current timestamps can't race.
        transcriptBeforeWatch = model?.receivedAt
        receivedBaseline = false
        reader = Task { [weak self] in
            do {
                for try await bytes in stream.lines {
                    guard !Task.isCancelled else { break }
                    let frame = try JSONDecoder().decode(SubscriptionFrame<SessionContinuity>.self, from: bytes)
                    self?.receive(frame.unavailable == nil ? frame.body : nil)
                }
            } catch {
                // Older servers do not recognize this read. Transcript and
                // steer use their own streams and keep working.
            }
            if !Task.isCancelled {
                self?.receive(nil)
                self?.reader = nil
            }
            await stream.cancel()
        }
    }

    public func stop() {
        reader?.cancel()
        reader = nil
        receive(nil)
    }

    /// Blur or handoff can send a pending edit without waiting for the debounce.
    public func flushDraft() async throws {
        try await savePendingDraft()
    }

    func composerBlurred() {
        guard remoteDraft == nil else { return }
        Task { [weak self] in try? await self?.flushDraft() }
    }

    private func savePendingDraft(duringHandoff: Bool = false) async throws {
        scheduled?.cancel()
        scheduled = nil
        while let saving { try await saving.value }
        guard duringHandoff || !isTransferring else { return }
        guard dirty, let model else { return }
        try requireAvailable()
        // An empty local composer doesn't clear the other seat's draft.
        if remoteDraft != nil, model.draft.isEmpty { return }

        let text = model.draft
        let edit = editRevision
        let reading = readingRevision
        let save = Task { [weak self, query, session, route, seat] in
            defer { self?.saving = nil }
            let reply = try await query.setSessionDraft(session: session, task: route, seat: seat, text: text)
            guard let self else { return }
            confirmedDraft = reply.draft.map { ($0.revision, edit) }
            if editRevision == edit { dirty = false }
            if readingRevision == reading { receive(reply) }
            // The watch can report the transfer before the save reply arrives.
            clearClaimedDraft()
        }
        saving = save
        try await save.value
    }

    /// Called only after the composer has authorized replacing its local text.
    public func claimDraft() async throws {
        guard remoteDraft != nil, !isTransferring else { return }
        try await claim()
    }

    public func handoffReading(at key: ChatItemKey) async throws {
        try requireAvailable()
        guard !isTransferring else { return }
        isTransferring = true
        defer { endTransfer() }
        if !heldDraft, model?.draft.isEmpty == false { dirty = true }
        try await savePendingDraft(duringHandoff: true)
        try requireAvailable()
        _ = try await query.handoffSessionReading(session: session, task: route, seat: seat, lastReadKey: key)
    }

    func composerChanged() {
        editRevision += 1
        dirty = true
        scheduleSave()
    }

    func transcriptAvailabilityChanged() {
        resumePendingWork()
    }

    private func requireAvailable() throws {
        guard isAvailable else { throw RegistryQueryError("Chat continuity is unavailable") }
    }

    private func receive(_ next: SessionContinuity?) {
        guard next != continuity, next == nil || next?.sessionId == session else { return }
        readingRevision += 1
        let previous = continuity
        continuity = next
        if let next {
            let remoteHandoff = next.handoff.flatMap { $0.from.id == seat.id ? nil : $0 }
            let shouldFollow = remoteHandoff.map { handoff in
                receivedBaseline || transcriptBeforeWatch.map { handoff.recordedAt > $0 } ?? true
            } ?? false
            model?.applyReadingHandoff(remoteHandoff, follow: shouldFollow)
            receivedBaseline = true
            let ownsDraft = next.draft?.holder.id == seat.id
            clearClaimedDraft()
            heldDraft = ownsDraft
            if !ownsDraft { recoveryAttempted = false }
        }
        // A handoff or a same-seat metadata echo must not restart a debounce.
        if previous?.draft?.holder.id != next?.draft?.holder.id || (previous == nil) != (next == nil) {
            resumePendingWork()
        }
    }

    private func clearClaimedDraft() {
        guard let confirmedDraft, confirmedDraft.edit == editRevision,
              confirmedDraft.revision == continuity?.claimedDraftRevision else { return }
        model?.replaceDraftFromContinuity("")
        self.confirmedDraft = nil
        editRevision += 1
        dirty = false
    }

    private func scheduleSave() {
        scheduled?.cancel()
        scheduled = nil
        guard dirty, isAvailable, remoteDraft == nil, !isTransferring, let model else { return }
        let delay: Duration = model.draft.isEmpty ? .zero : .milliseconds(400)
        scheduled = Task { [weak self] in
            if delay > .zero { try? await Task.sleep(for: delay) }
            guard !Task.isCancelled else { return }
            self?.scheduled = nil
            // Keep an unanswered edit local. Resume, blur, or the next edit
            // can send it. Never spin on a conflict or resend on every frame.
            try? await self?.flushDraft()
        }
    }

    private func resumePendingWork() {
        if canRecoverClaim {
            Task { [weak self] in
                guard let self, canRecoverClaim else { return }
                recoveryAttempted = true
                try? await claim()
            }
        } else {
            scheduleSave()
        }
    }

    private var canRecoverClaim: Bool {
        isAvailable && heldDraft && model?.draft.isEmpty == true && !dirty && !recoveryAttempted && !isTransferring
    }

    private func claim() async throws {
        try requireAvailable()
        isTransferring = true
        scheduled?.cancel()
        scheduled = nil
        defer { endTransfer() }
        if let saving { _ = try? await saving.value }
        try requireAvailable()
        let edit = editRevision
        let reading = readingRevision
        let reply = try await query.claimSessionDraft(session: session, task: route, seat: seat)
        if readingRevision == reading { receive(reply.continuity) }
        // Don't clobber typing that happened after Continue here, or install
        // the reply after a newer observation shows another seat took it.
        if editRevision == edit, heldDraft {
            model?.replaceDraftFromContinuity(reply.text)
            confirmedDraft = reply.continuity.draft.map { ($0.revision, edit) }
            dirty = false
        }
    }

    private func endTransfer() {
        isTransferring = false
        resumePendingWork()
    }
}
