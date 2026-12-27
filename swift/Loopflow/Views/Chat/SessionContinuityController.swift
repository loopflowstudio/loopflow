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
        continuity != nil && model?.isDraftLoaded() == true && model?.reading.current != nil && model?.session?.isEndedHeadless != true
    }

    private weak var model: SessionChatModel?
    private let query: RegistryQuery
    private let session: String
    private let task: String?
    private let machine: String?
    @ObservationIgnored private var reader: Task<Void, Never>?
    @ObservationIgnored private var scheduled: Task<Void, Never>?
    @ObservationIgnored private var saving: Task<Void, any Error>?
    @ObservationIgnored private var transcriptBeforeWatch: Date?
    @ObservationIgnored private var readingRevision = 0
    @ObservationIgnored private var editRevision = 0
    @ObservationIgnored private var dirty: Bool
    // Only an unanswered live claim authorizes pulling text from our own seat.
    @ObservationIgnored private var recoveringClaim: String?

    public convenience init(model: SessionChatModel, query: RegistryQuery, session: String, task: String?, device: String, machine: String? = nil) {
        self.init(model: model, query: query, session: session, task: task, seat: .installation(device: device), machine: machine)
    }

    public init(model: SessionChatModel, query: RegistryQuery, session: String, task: String?, seat: ContinuitySeat, machine: String? = nil) {
        self.model = model
        self.query = query
        self.session = session
        self.task = task
        self.machine = machine
        self.seat = seat
        self.dirty = !model.draft.isEmpty
        model.continuityController = self
    }

    deinit {
        reader?.cancel()
        scheduled?.cancel()
    }

    public func start() {
        guard reader == nil, let stream = try? query.subscribeSessionContinuity(session: session, task: task, machine: machine) else { return }
        // Start before the host applies its first fresh tail. The two watches
        // may deliver in either order, so their current timestamps can't race.
        transcriptBeforeWatch = model?.receivedAt
        reader = Task { [weak self] in
            do {
                for try await frame in stream.updates {
                    guard !Task.isCancelled else { break }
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
            stream.cancel()
        }
    }

    public func stop() {
        reader?.cancel()
        reader = nil
        receive(nil)
    }

    public func flushDraft() async throws {
        scheduled?.cancel()
        scheduled = nil
        while let saving { try await saving.value }
        guard !isTransferring, dirty, let model else { return }
        try requireAvailable()
        guard remoteDraft == nil else { return }

        let text = model.draft
        let id = text.isEmpty ? nil : model.draftID
        let edit = editRevision
        let reading = readingRevision
        let owner = continuity?.machineId ?? machine
        let save = Task { [weak self, query, session, task, seat] in
            defer {
                self?.saving = nil
                self?.reconcileTransfer()
            }
            do {
                let reply = try await query.setSessionDraft(session: session, task: task, seat: seat, text: text,
                                                            draftID: id, machine: owner)
                self?.applySavedDraft(reply, edit: edit, reading: reading)
            } catch let error as ServerError where error.draftAlreadySent {
                self?.draftSent(id)
            }
        }
        saving = save
        try await save.value
    }

    func composerBlurred() {
        model?.draftFile?.flush()
        guard remoteDraft == nil else { return }
        Task { [weak self] in try? await self?.flushDraft() }
    }

    /// Called only after the composer has authorized replacing its local text.
    public func claimDraft() async throws {
        guard let remoteDraft, !isTransferring else { return }
        try await claim(recoverOnFailure: remoteDraft.id)
    }

    public func handoffReading(at key: ChatItemKey) async throws {
        try requireAvailable()
        guard !isTransferring, let model, let origin = continuity else { return }
        isTransferring = true
        defer { isTransferring = false }
        scheduled?.cancel()
        scheduled = nil
        if continuity?.draft?.holder.id != seat.id, !model.draft.isEmpty { dirty = true }
        while let saving { try await saving.value }

        let text = dirty && (remoteDraft == nil || !model.draft.isEmpty) ? model.draft : nil
        let edit = editRevision
        let reading = readingRevision
        let observed = continuity.flatMap { $0.machineId == origin.machineId ? $0 : nil } ?? origin
        let id = text?.isEmpty == false ? model.draftID : nil
        let reply: SessionContinuity
        do {
            reply = try await query.handoffSessionReading(
                session: session, task: task, seat: seat, lastReadKey: key, machine: origin.machineId ?? machine,
                draft: text, draftID: id, expectedDraftRevision: observed.draft?.revision)
        } catch let error as ServerError where error.draftAlreadySent {
            draftSent(id)
            endTransfer()
            throw error
        }
        if text != nil {
            applySavedDraft(reply, edit: edit, reading: reading)
        } else if readingRevision == reading {
            receive(reply)
        }
        // Only resume pending saves after success. A conflict leaves the
        // draft local rather than silently writing it to the Work's new owner.
        endTransfer()
    }

    private func applySavedDraft(_ reply: SessionContinuity, edit: Int, reading: Int) {
        if editRevision == edit {
            model?.confirmedDraftRevision = reply.draft?.revision
            dirty = false
        }
        if readingRevision == reading { receive(reply) }
    }

    func composerChanged() {
        recoveringClaim = nil
        editRevision += 1
        dirty = true
        scheduleSave()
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
                transcriptBeforeWatch.map { handoff.recordedAt > $0 } ?? true
            } ?? false
            model?.applyReadingHandoff(remoteHandoff, follow: shouldFollow)
            transcriptBeforeWatch = nil
        }
        // A handoff or a same-seat metadata echo must not restart a debounce.
        if previous?.draft?.holder.id != next?.draft?.holder.id || (previous == nil) != (next == nil) {
            resumePendingWork()
        } else {
            reconcileTransfer()
        }
    }

    private func reconcileTransfer() {
        // The watch can report a claim before the save reply confirms which edit moved.
        guard isAvailable, saving == nil, !isTransferring, let model, !model.draft.isEmpty else { return }
        if let revision = model.confirmedDraftRevision, revision == continuity?.claimedDraftRevision {
            relinquishDraft(model)
        } else if let remoteDraft, remoteDraft.id == model.draftID {
            relinquishDraft(model)
        }
    }

    private func draftSent(_ id: String?) {
        guard let id, let model, model.draftID == id else { return }
        model.continuityNotice = model.confirmedDraftRevision == nil
            ? "An earlier version of this draft was already sent."
            : "This draft was already sent."
        relinquishDraft(model)
        scheduleSave()
    }

    private func relinquishDraft(_ model: SessionChatModel) {
        var local = model.composerDraft
        if model.confirmedDraftRevision != nil { local.text = "" }
        model.restoreDraft(local, id: nil, revision: nil)
        editRevision += 1
        dirty = !local.text.isEmpty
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

    func resumePendingWork() {
        guard isAvailable, !isTransferring, let model else { return }
        reconcileTransfer()
        guard remoteDraft == nil else { return }
        let shared = continuity?.draft
        if let id = recoveringClaim, shared?.id == id, model.draft.isEmpty {
            scheduled?.cancel()
            recoveringClaim = nil
            Task { [weak self] in
                guard let self, continuity?.draft?.id == id, remoteDraft == nil,
                      self.model?.draft.isEmpty == true, !isTransferring else { return }
                try? await claim(recoverOnFailure: nil)
            }
            return
        }
        if model.draft.isEmpty {
            dirty = dirty || shared != nil
        } else {
            dirty = shared == nil || shared?.id != model.draftID || shared?.revision != model.confirmedDraftRevision
        }
        scheduleSave()
    }

    private func claim(recoverOnFailure id: String?) async throws {
        try requireAvailable()
        isTransferring = true
        scheduled?.cancel()
        scheduled = nil
        defer { endTransfer() }
        if let saving { _ = try? await saving.value }
        try requireAvailable()
        let edit = editRevision
        let reading = readingRevision
        let reply: SessionDraftClaim
        do {
            reply = try await query.claimSessionDraft(session: session, task: task, seat: seat, machine: continuity?.machineId ?? machine)
        } catch {
            if (error as? ServerError)?.isDefiniteRefusal != true, editRevision == edit, model?.draft.isEmpty == true {
                recoveringClaim = id
            }
            throw error
        }
        if readingRevision == reading { receive(reply.continuity) }
        // Don't clobber typing that happened after Continue here, or install
        // the reply after a newer observation shows another seat took it.
        if editRevision == edit, let model, let draft = reply.continuity.draft,
           continuity?.draft == draft, draft.holder.id == seat.id {
            model.restoreDraft(ChatDraft(text: reply.text, attachments: model.composerDraft.attachments),
                               id: draft.id, revision: draft.revision)
            dirty = false
        }
    }

    private func endTransfer() {
        isTransferring = false
        resumePendingWork()
    }
}
