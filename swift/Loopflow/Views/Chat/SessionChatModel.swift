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
    public typealias Steer = @MainActor (_ body: String, _ requestID: String, _ delivery: SteerDeliveryMode) async throws -> ChatSteerReceipt
    public typealias SwitchModel = @MainActor (_ agent: String, _ confirmRestart: Bool) async throws -> SessionSwitchResult

    enum SwitchFeedback: Equatable {
        case receipt(String)
        case failure(String)
    }

    struct HeldCheckpointAnswer {
        let request: CheckpointReplyRequest
        let label: String
    }

    /// The host throws this only when it knows the write did not take effect.
    /// A lost or undecodable reply is not a rejection.
    public struct SteerRejected: Error, Sendable {
        public let reason: String
        public init(_ reason: String) { self.reason = reason }
    }

    public struct Submission: Identifiable, Equatable, Sendable {
        public enum State: Equatable, Sendable {
            case held
            case submitting
            case saved(ChatSteerReceipt)
            case unconfirmed(reason: String)
            case failed(reason: String)
        }

        public let id: String
        fileprivate(set) var delivery: SteerDeliveryMode
        let draft: ChatDraft
        public var body: String { draft.wire }
        public fileprivate(set) var state: State
        fileprivate var lineNotes: [ReviewComment] = []
        fileprivate var savedAt: Date?

        fileprivate var receipt: ChatSteerReceipt? {
            guard case .saved(let receipt) = state else { return nil }
            return receipt
        }
    }

    /// The displayed transcript. A served unreadable source also leaves its last usable rows here.
    public private(set) var reading: Reading<ChatTranscript> = .loading
    /// A live answer can update Session metadata even when its provider rows are unreadable.
    public private(set) var session: TranscriptSession?
    private(set) var switchingAgent = false
    private(set) var switchFeedback: SwitchFeedback?
    @ObservationIgnored private var switchReceiptExpiry: Task<Void, Never>?
    private(set) var lastReadSucceeded = false
    public private(set) var receivedAt: Date?
    public private(set) var awaitingFirstLive: Date?
    @ObservationIgnored private var heldSteer: Steer?
    let checkpointNotices = NoticeCenter()
    private(set) var checkpointSending = false
    private var checkpointAttempt: CheckpointReplyRequest?
    private(set) var mobileCheckpointReply: MobileCheckpointReply?
    private var steerInsteadOf: Checkpoint?
    private var pendingCheckpoint: (answer: HeldCheckpointAnswer, reply: SessionChatActions.CheckpointReply)?
    var heldCheckpoint: HeldCheckpointAnswer? { pendingCheckpoint?.answer }
    private(set) var confirmedSubmissionID: String?
    var activity: ChatActivity = .grouped {
        didSet { if activity != oldValue { projectTimeline() } }
    }
    var composerDraft = ChatDraft() {
        didSet {
            if !composerDraft.text.utf8.elementsEqual(oldValue.text.utf8) {
                imageError = nil
                if !applyingContinuityDraft { continuityController?.composerChanged() }
            }
        }
    }
    private(set) var imageError: String?
    private var imageImports: [Task<Void, Never>] = []
    var isAttachingImage: Bool { !imageImports.isEmpty }
    private(set) var shellError: String?
    private var shellTask: Task<Void, Never>?

    var isRunningShell: Bool { shellTask != nil }
    var shellCommand: String? {
        guard draft.hasPrefix("!") else { return nil }
        let command = draft.dropFirst()
        return command.allSatisfy(\.isWhitespace) ? "" : String(command)
    }
    /// Plain text shared with mobile persistence and continuity. Attachments stay local.
    public var draft: String {
        get { composerDraft.text }
        set { composerDraft.text = newValue }
    }
    private(set) var stash: ChatDraft?
    public private(set) var submissions: [Submission] = []
    private var heldSubmission: Submission? { submissions.first { $0.state == .held } }

    /// A held message remains an unsent draft on disk until its write begins.
    public var draftTextForPersistence: String {
        guard let heldSubmission else { return draft }
        return ChatDraft.join(heldSubmission.body, draft)
    }
    @ObservationIgnored fileprivate weak var delivery: SteerDeliverySubscriptions?
    weak var continuityController: SessionContinuityController?
    @ObservationIgnored weak var liveTailController: SessionLiveTailController?
    var liveTailEnabled = UserDefaults.standard.showsChatLiveTail {
        didSet {
            guard oldValue != liveTailEnabled else { return }
            let defaults = UserDefaults.standard
            if defaults.showsChatLiveTail != liveTailEnabled {
                defaults.set(liveTailEnabled, forKey: UserDefaults.chatLiveTailKey)
            }
            if !liveTailEnabled { liveTail = nil }
            liveTailController?.refresh()
        }
    }
    var liveTail: [String]?
    @ObservationIgnored private var applyingContinuityDraft = false

    private(set) var readingHandoff: SessionReadingHandoff?
    public private(set) var catchUpDigest: ChatCatchUpDigest?
    @ObservationIgnored private var away: AwayCursor?
    private(set) var continuityNotice: String?
    var lastVisibleKey: ChatItemKey? {
        didSet { if oldValue != lastVisibleKey { reportReadingPlace() } }
    }
    var restoringPlace: ChatItemKey?
    @ObservationIgnored var chatViewport: (offset: CGFloat, contentSize: CGSize)?
    @ObservationIgnored var tuiEntry: (offset: Int, atBottom: Bool)?
    @ObservationIgnored private var localReadingSavedAt: Date?
    @ObservationIgnored private var readingPlaceChanged: ((ChatItemKey?) -> Void)?
    private var followHandoff = false
    private var followDigest = false

    private(set) var timeline = ChatTimelineProjection()
    private(set) var timelineRevision = UUID()
    private(set) var disclosureRevision = UUID()
    private(set) var expandedKeys: Set<ChatItemKey> = []
    private var expandedWorkKeys: Set<ChatItemKey> = []
    @ObservationIgnored private var presentKeys: Set<ChatItemKey> = []

    private(set) var find: ChatFindState?
    private(set) var findFocus = UUID()
    @ObservationIgnored var findPasteboardChange: Int?
    private(set) var composeFocus = UUID()
    private(set) var commandListOpen = false
    private(set) var focusedTurn: ChatItemKey?
    private(set) var flashedQuote: ChatItemKey?
    var citation: ChatCitationSelection?
    public var hasReadingOverlay: Bool { commandListOpen || find != nil }
    public var acceptsFindShortcuts: Bool { !commandListOpen }
    @ObservationIgnored let transcriptScroll = TranscriptScroll()
    public private(set) var isFollowingLatest = true
    private(set) var latestJump = UUID()
    private(set) var lastSeenKey: ChatItemKey?

    public init() {}

    public func beginWaking(at date: Date = .now) {
        awaitingFirstLive = date
    }

    public func stopWaitingForMachine() {
        awaitingFirstLive = nil
        if let heldSubmission { dismiss(heldSubmission.id) }
    }

    /// Called only for a fresh answer from the Session's route, including an
    /// answer whose provider history is unreadable.
    public func machineAnswered(_ page: SessionTranscriptPage) {
        if let pending = pendingCheckpoint {
            cancelHeldCheckpoint()
            if page.session.isEndedHeadless {
                checkpointNotices.post(Notice("The Session ended before your held answer was sent."))
            } else {
                checkpointAttempt = pending.answer.request
                checkpointSending = true
                Task { await sendCheckpoint(pending.answer, held: true, using: pending.reply) }
            }
        }
        guard awaitingFirstLive != nil else { return }
        awaitingFirstLive = nil
        guard heldSteer != nil, let heldSubmission else { return }
        if page.session.isEndedHeadless {
            dismiss(heldSubmission.id)
            return
        }
        let busy = page.session.isHeadless || page.conversation?.readTurns.last?.state == .running
        let id = heldSubmission.id
        Task { [weak self] in await self?.sendHeld(id, busy: busy) }
    }

    func openCheckpoint(_ checkpoint: Checkpoint?) -> Checkpoint? {
        guard acceptsSubmission, let checkpoint, checkpoint.addressee == .person,
              checkpoint.answer == nil else { return nil }
        if checkpointAttempt?.runStepId == checkpoint.runStepId,
           checkpointAttempt?.generation == checkpoint.generation, !checkpointSending {
            return nil
        }
        return checkpoint
    }

    func isSteeringInstead(of checkpoint: Checkpoint) -> Bool {
        steerInsteadOf?.runStepId == checkpoint.runStepId && steerInsteadOf?.generation == checkpoint.generation
    }

    func openReadyCheckpoint(_ target: ReadyCheckpointTarget?) -> Checkpoint? {
        guard let target else { return nil }
        if let reply = mobileCheckpointReply {
            if reply.needsReadback || target.matches(reply.target) && reply.receipt != nil { return nil }
            if case .sending = reply.receipt { return nil }
        }
        return openCheckpoint(target.checkpoint)
    }

    func answerReadyCheckpoint(_ target: ReadyCheckpointTarget, option: CheckpointOption, connected: Bool,
                               using submit: MobileCheckpointReply.Submit) async {
        guard connected, lastReadSucceeded, awaitingFirstLive == nil, openReadyCheckpoint(target) != nil else { return }
        let reply = MobileCheckpointReply(target: target)
        mobileCheckpointReply = reply
        checkpointNotices.dismiss()
        await reply.submit(option.value, notices: checkpointNotices, reply: submit)
    }

    func steerInstead(of checkpoint: Checkpoint?) {
        steerInsteadOf = checkpoint
    }

    public func stageDraft(_ text: String, beside checkpoint: Checkpoint?) {
        if draft != text { draft = ChatDraft.join(draft, text) }
        if let checkpoint, checkpoint.addressee == .person, checkpoint.answer == nil {
            steerInstead(of: checkpoint)
        }
    }

    func cancelHeldCheckpoint() {
        pendingCheckpoint = nil
    }

    func answerCheckpoint(_ checkpoint: Checkpoint, option: CheckpointOption, connected: Bool,
                          using reply: @escaping SessionChatActions.CheckpointReply) async {
        guard openCheckpoint(checkpoint) != nil, pendingCheckpoint == nil, !checkpointSending,
              checkpoint.options.contains(option) else { return }
        checkpointNotices.dismiss()
        let request = CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation,
                                             value: option.value)
        let answer = HeldCheckpointAnswer(request: request, label: option.label)
        if !connected || awaitingFirstLive != nil {
            pendingCheckpoint = (answer, reply)
        } else {
            checkpointAttempt = request
            checkpointSending = true
            await sendCheckpoint(answer, held: false, using: reply)
        }
    }

    private func sendCheckpoint(_ answer: HeldCheckpointAnswer, held: Bool,
                                using reply: SessionChatActions.CheckpointReply) async {
        defer { checkpointSending = false }
        let sender = ReplySend()
        var stale = false
        let refused = await sender.send(answer.label, notices: checkpointNotices) { requestID in
            do {
                return .checkpoint(try await reply(answer.request, requestID))
            } catch let error as ServerError where held && (error.code == .conflict || error.code == .notFound) {
                // A live Ready report can omit the Work once a checkpoint is
                // settled. Only the CAS reading can name a winner.
                stale = true
                throw RegistryQueryError("Your held answer was not applied. Generation \(answer.request.generation) is no longer waiting.")
            }
        }
        if case .checkpoint(.alreadyAnswered(let winner)) = sender.receipt,
           winner.runStepId == answer.request.runStepId, winner.generation == answer.request.generation {
            let lead = held ? "Your held answer was not applied. " : ""
            let answerer = switch winner.answeredBy {
            case .person: "A person"
            case .session(let id): "Session \(id)"
            }
            checkpointNotices.post(Notice("\(lead)\(answerer) settled generation \(winner.generation) from \(winner.answeredFrom)."))
        } else if case .unconfirmed = sender.receipt {
            checkpointNotices.post(Notice("Reply unconfirmed · \(answer.label)"))
        } else if refused && !stale {
            checkpointAttempt = nil
        }
    }

    private func sendHeld(_ id: String, busy: Bool) async {
        guard awaitingFirstLive == nil, let steer = heldSteer,
              let index = submissions.firstIndex(where: { $0.id == id && $0.state == .held }) else { return }
        heldSteer = nil
        if !busy { submissions[index].delivery = .immediate }
        let held = submissions[index]
        submissions[index].state = .submitting
        await send(held, using: steer)
    }

    func switchAgent(_ agent: String, label: String, confirmed: Bool, session shown: TranscriptSession,
                     using write: SwitchModel) async {
        guard !switchingAgent else { return }
        switchingAgent = true
        dismissSwitchFeedback()
        defer { switchingAgent = false }
        do {
            let result = try await write(agent, confirmed)
            let current = session ?? shown
            let capability: ModelSwitchCapability?
            switch result.outcome {
            case .alreadyActive, .afterTurn: capability = current.modelSwitch
            case .switchedLive: capability = .liveModelSwitch
            case .restarted:
                let matches = current.harness == result.harness && current.model == result.model
                capability = (matches ? current.modelSwitch : nil) ?? .restartRequired
            case .updatedForNextStart: capability = nil
            }
            if result.outcome != .afterTurn {
                session = TranscriptSession(interactive: current.interactive, title: current.title,
                                            skill: current.skill, endedAt: current.endedAt, harness: result.harness,
                                            model: result.model, modelSwitch: capability)
            }
            let sentence: String?
            switch result.outcome {
            case .switchedLive:
                sentence = "Switched to \(label) · same process, draft kept"
            case .restarted:
                sentence = "Restarted with \(label) · transcript & draft kept"
            case .afterTurn, .updatedForNextStart:
                sentence = result.receipt.map { $0.prefix(1).uppercased() + $0.dropFirst() }
            case .alreadyActive: sentence = nil
            }
            if let sentence {
                switchFeedback = .receipt(sentence)
                switchReceiptExpiry = Task { [weak self] in
                    do { try await Task.sleep(for: .milliseconds(3_600)) } catch { return }
                    self?.switchFeedback = nil
                }
            }
        } catch {
            switchFeedback = .failure(error.localizedDescription)
        }
    }

    func dismissSwitchFeedback() {
        switchReceiptExpiry?.cancel()
        switchFeedback = nil
    }

    /// Seed a gap from a cached tail when Chat opens without a live reading.
    public func markTranscriptGap(since: Date) {
        guard away == nil, reading.value?.source == .read, let latestKey else { return }
        away = AwayCursor(key: latestKey, since: since)
    }

    /// `receivedAt` dates the value, not a failed attempt to replace it.
    public func apply(_ next: Reading<ChatTranscript>, receivedAt: Date? = nil) {
        if next.isLoading { return }
        let wasAvailable = reading.current != nil
        defer {
            liveTailController?.refresh()
            if wasAvailable, reading.current == nil { markTranscriptGap(since: .now) }
            if wasAvailable != (reading.current != nil) { continuityController?.resumePendingWork() }
        }
        if let metadata = next.value?.session, next.failure == nil || session == nil {
            session = metadata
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
        if let receivedAt { self.receivedAt = receivedAt }
        if changed {
            presentKeys = Set(next.value?.turns.lazy.flatMap(\.items).map(\.key) ?? [])
            projectTimeline()
            expandedKeys.formIntersection(presentKeys)
            expandedWorkKeys.formIntersection(presentKeys)
            if let flashedQuote, !presentKeys.contains(flashedQuote) { self.flashedQuote = nil }
            if let citation, !presentKeys.contains(citation.source) { self.citation = nil }
            if isFollowingLatest { lastSeenKey = latestKey }
        }
        if let away, let receivedAt, let live = next.current {
            self.away = nil
            setCatchUpDigest(ChatCatchUpDigest.compute(after: away, in: live, now: receivedAt))
        }
    }

    public func applyExpandedContent(_ next: Reading<ChatTranscript>) {
        disclosureRevision = UUID()
        apply(next)
    }

    func replaceDraftFromContinuity(_ text: String) {
        applyingContinuityDraft = true
        draft = text
        applyingContinuityDraft = false
    }

    var remoteDraft: SessionDraft? {
        guard continuityController?.isAvailable == true else { return nil }
        return continuityController?.remoteDraft
    }

    var handoffDestination: String? {
        guard let controller = continuityController, controller.isAvailable else { return nil }
        return controller.seat.device == "Mac" ? "iPhone" : "Mac"
    }

    public var canHandoffReading: Bool {
        guard handoffDestination != nil, continuityController?.isTransferring == false,
              let lastVisibleKey else { return false }
        return presentKeys.contains(lastVisibleKey)
    }

    public func handoffReading() async {
        guard canHandoffReading, let key = lastVisibleKey, let destination = handoffDestination,
              let controller = continuityController else { return }
        do {
            try await controller.handoffReading(at: key)
            continuityNotice = "Reading position saved for \(destination). This Session keeps running here."
        } catch {
            continuityNotice = "Reading handoff not confirmed. \(error.localizedDescription)"
        }
    }

    func claimDraft(from holder: ContinuitySeat) async {
        guard remoteDraft?.holder == holder, let controller = continuityController else { return }
        do {
            try await controller.claimDraft()
        } catch {
            continuityNotice = "Draft transfer not confirmed. \(error.localizedDescription)"
        }
    }

    func dismissContinuityNotice() { continuityNotice = nil }

    /// A detached place is the same item key a handoff would carry.
    public func restoreReadingPlace(_ place: ChatItemKey?, savedAt: Date,
                                    onChange: @escaping (ChatItemKey?) -> Void) {
        readingPlaceChanged = onChange
        localReadingSavedAt = savedAt
        restoringPlace = place
        if let place {
            lastSeenKey = place
            isFollowingLatest = false
        }
    }

    private func reportReadingPlace() {
        if isFollowingLatest {
            readingPlaceChanged?(nil)
        } else if let key = restoringPlace ?? lastVisibleKey ?? lastSeenKey {
            readingPlaceChanged?(key)
        }
    }

    func applyReadingHandoff(_ handoff: SessionReadingHandoff?, follow: Bool) {
        guard handoff != readingHandoff else { return }
        readingHandoff = handoff
        followHandoff = follow && handoff.map { $0.recordedAt > (localReadingSavedAt ?? .distantPast) } == true
        if followHandoff, restoringPlace != nil {
            restoringPlace = handoff?.lastReadKey
            lastSeenKey = restoringPlace
        }
        projectTimeline()
    }

    public func setCatchUpDigest(_ digest: ChatCatchUpDigest?) {
        guard digest != catchUpDigest else { return }
        catchUpDigest = digest
        followDigest = digest != nil
        projectTimeline()
    }

    var continuityScrollTarget: ChatTimelineProjection.Row.ID? {
        // Handoffs and gap digests resolve against the fresh tail. A saved
        // reading place can already point into the cached rows.
        let live = reading.current != nil
        if live, followHandoff, let key = readingHandoff?.lastReadKey, timeline.indexByID[.handoffRule(key)] != nil {
            return .handoffRule(key)
        }
        if let restoringPlace {
            return timeline.rowContaining(restoringPlace)?.id
        }
        if live, followDigest, let key = catchUpDigest?.anchor, timeline.indexByID[.catchUpDigest(key)] != nil {
            return .catchUpDigest(key)
        }
        return nil
    }

    func followContinuity(to target: ChatTimelineProjection.Row.ID) {
        guard target == continuityScrollTarget else { return }
        switch target {
        case .handoffRule(let key):
            followHandoff = false
            lastSeenKey = key
        case .catchUpDigest(let key):
            lastSeenKey = presentKeys.contains(key) ? key : nil
        case .item:
            guard let restoringPlace else { return }
            lastSeenKey = restoringPlace
        default: return
        }
        // Persist the target until the scroll view reports its new visible rows.
        lastVisibleKey = lastSeenKey
        restoringPlace = nil
        followDigest = false
        isFollowingLatest = false
        reportReadingPlace()
    }

    private func projectTimeline() {
        timeline = ChatTimelineProjection(turns: reading.value?.turns ?? [], activity: activity,
                                          handoff: readingHandoff, digest: catchUpDigest)
        timelineRevision = UUID()
        if let focusedTurn, timeline.anchor(for: focusedTurn) == nil { self.focusedTurn = nil }
    }

    func toggleExpanded(_ key: ChatItemKey) {
        guard presentKeys.contains(key) else { return }
        disclose {
            if expandedKeys.remove(key) == nil { expandedKeys.insert(key) }
        }
    }

    func isExpanded(_ burst: ChatTimelineProjection.WorkBurst) -> Bool {
        burst.items.contains { expandedWorkKeys.contains($0.key) || find?.reveals($0.key) == true }
    }

    func isExpanded(_ key: ChatItemKey) -> Bool {
        expandedKeys.contains(key) || find?.reveals(key) == true
    }

    func toggleExpanded(_ burst: ChatTimelineProjection.WorkBurst) {
        let keys = burst.items.compactMap { presentKeys.contains($0.key) ? $0.key : nil }
        disclose {
            if keys.contains(where: expandedWorkKeys.contains) {
                expandedWorkKeys.subtract(keys)
            } else {
                expandedWorkKeys.formUnion(keys)
            }
        }
    }

    private func disclose(_ update: () -> Void) {
        setFollowingLatest(false)
        disclosureRevision = UUID()
        update()
    }

    private var newestItemsFirst: some Collection<ChatItem> {
        timeline.turns.reversed().lazy.flatMap { $0.items.reversed() }
    }

    public var latestKey: ChatItemKey? { newestItemsFirst.first?.key }

    var restoreStash: (() -> Void)? {
        guard stash != nil else { return nil }
        return { self.toggleStash() }
    }

    public func toggleStash() {
        let previous = stash
        stash = composerDraft.isEmpty ? nil : composerDraft
        composerDraft = previous ?? ChatDraft()
    }

    func removeAttachment(at index: Int) {
        composerDraft.attachments.remove(at: index)
    }

    /// Keep pending imports with the draft when its editor unmounts.
    func attachImages(_ images: @autoclosure () -> [ChatImagePayload.Load], using attach: SessionChatActions.AttachImage?) {
        guard let attach else {
            imageError = "Image paste needs a Session checkout."
            return
        }
        let loads = images()
        guard !loads.isEmpty else { return }
        let earlier = imageImports.last
        let task = Task { [weak self] in
            await earlier?.value
            guard self != nil, !Task.isCancelled else { return }
            self?.imageError = nil
            for load in loads {
                do {
                    let payload = try await load()
                    guard self != nil, !Task.isCancelled else { return }
                    let attachment = try await attach(payload)
                    guard !Task.isCancelled else { return }
                    self?.composerDraft.attachments.append(attachment)
                } catch {
                    guard !Task.isCancelled else { return }
                    self?.imageError = error.localizedDescription
                }
            }
            self?.imageImports.removeFirst()
        }
        imageImports.append(task)
    }

    func runShell(using run: @escaping SessionChatActions.RunShell) {
        guard shellTask == nil, let command = shellCommand, !command.isEmpty else { return }
        let original = draft
        shellError = nil
        shellTask = Task { [weak self] in
            defer { self?.shellTask = nil }
            do {
                try Task.checkCancellation()
                let attachment = try await run(command)
                try Task.checkCancellation()
                guard let self else { return }
                if draft == original { draft = "" }
                composerDraft.attachments.append(attachment)
            } catch {
                if !Task.isCancelled { self?.shellError = error.localizedDescription }
            }
        }
    }

    func cancelShell() { shellTask?.cancel() }

    public func openFind() {
        if find == nil { find = ChatFindState() }
        findFocus = UUID()
    }

    func closeFind() { find = nil }
    func queryFind(_ query: String) { find?.query = query }
    func stepFind(_ direction: Int) { find?.step(direction) }

    func refreshFind(referencePrefixes: Set<String>) async {
        guard let query = find?.query, !query.isEmpty else { return }
        let revision = timelineRevision
        let rows = timeline.rows
        let transcript = reading.value
        let scan = Task.detached(priority: .userInitiated) {
            ChatFindState.scan(query, rows: rows, transcript: transcript, referencePrefixes: referencePrefixes)
        }
        let result = await withTaskCancellationHandler { await scan.value } onCancel: { scan.cancel() }
        guard !Task.isCancelled, find?.query == query, timelineRevision == revision else { return }
        find?.receive(result)
    }

    public func openCommandList() { commandListOpen = true }
    func closeCommandList() {
        commandListOpen = false
        if find != nil { findFocus = UUID() }
    }

    public func focusComposer() { composeFocus = UUID() }

    public func focusTurn(_ direction: Int) {
        let anchors = timeline.turnAnchors
        guard let last = anchors.indices.last else { return }
        let index = anchors.firstIndex { $0.itemKey == focusedTurn }
            .map { min(max($0 + direction, 0), last) } ?? last
        setFollowingLatest(false)
        focusedTurn = anchors[index].itemKey
    }

    private var focusedAnchor: ChatTimelineProjection.Row? {
        focusedTurn.flatMap(timeline.anchor(for:))
    }

    public func toggleFocusedTurnDisclosures() {
        guard let index = focusedAnchor?.turnIndex else { return }
        var items: Set<ChatItemKey> = []
        var bursts: [ChatTimelineProjection.WorkBurst] = []
        func collect(_ item: ChatItem, inBurst: Bool = false) {
            switch item.content {
            case .thought where !inBurst && activity != .full: items.insert(item.key)
            case .tool(_, _, let status, _, let input, let output, _)
                where status != .failed && (input != nil || output != nil):
                items.insert(item.key)
            default: break
            }
        }
        for row in timeline.rows where row.turnIndex == index {
            switch row.content {
            case .seam, .handoffRule, .catchUpDigest: break
            case .item(let item): collect(item)
            case .work(let burst):
                bursts.append(burst)
                for item in burst.items { collect(item, inBurst: true) }
            }
        }
        let workKeys = Set(bursts.flatMap { $0.items.map(\.key) })
        let allOpen = items.isSubset(of: expandedKeys)
            && bursts.allSatisfy { $0.items.contains { expandedWorkKeys.contains($0.key) } }
        disclose {
            if allOpen {
                expandedKeys.subtract(items)
                expandedWorkKeys.subtract(workKeys)
            } else {
                expandedKeys.formUnion(items)
                expandedWorkKeys.formUnion(workKeys)
            }
        }
    }

    public var focusedTurnMarkdown: String? {
        focusedAnchor.map { timeline.turns[$0.turnIndex].markdown }
    }

    public func citeFocusedTurn() {
        if let focusedAnchor {
            cite(turn: timeline.turns[focusedAnchor.turnIndex])
        } else if let turn = timeline.turns.last(where: { $0.items.contains(where: \.isAgentMessage) }) {
            cite(turn: turn)
        }
    }

    func cite(turn: ChatTurn) {
        let messages = turn.items.filter(\.isAgentMessage)
        guard let key = messages.first?.key else { return }
        let text = messages.compactMap { item -> String? in
            guard case .message(let body) = item.content else { return nil }
            return body.hasMore ? body.text + "\n\n\(body.omittedBytes) bytes not loaded" : body.text
        }.joined(separator: "\n\n")
        cite(text, source: key)
    }

    func cite(_ text: String, source: ChatItemKey) {
        guard presentKeys.contains(source), !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        composerDraft.attachments.append(.quote(text: text, source: source))
    }

    func canJumpToQuote(_ key: ChatItemKey) -> Bool { timeline.indexByID[.item(key)] != nil }

    func flashQuote(_ key: ChatItemKey) { flashedQuote = key }
    func clearQuoteFlash() { flashedQuote = nil }

    public func jumpToLatest() {
        focusedTurn = nil
        setFollowingLatest(true)
        latestJump = UUID()
    }

    /// The view inserts the transient editor layers in the same order as they overlap.
    @discardableResult
    func handleEscape(
        dismissCompletion: () -> Bool = { false },
        leaveComposer: () -> Bool = { false }
    ) -> Bool {
        if commandListOpen { closeCommandList(); return true }
        if dismissCompletion() { return true }
        if find != nil { closeFind(); return true }
        if citation != nil { citation = nil; return true }
        if leaveComposer() { return true }
        if focusedTurn != nil { focusedTurn = nil; return true }
        return false
    }

    /// In AppKit, the reading responder can be a native selection field editor.
    public func dismissReadingLayer() -> Bool { handleEscape() }

    public func setFollowingLatest(_ following: Bool) {
        restoringPlace = nil
        chatViewport = nil
        isFollowingLatest = following
        if following { lastSeenKey = latestKey }
        reportReadingPlace()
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

    var isBusy: Bool {
        session?.isHeadless == true || reading.value?.turns.last?.state == .running
    }

    func submitLabel(busyMode: SteerDeliveryMode = .immediate) -> String {
        if awaitingFirstLive != nil { return "Hold" }
        return isBusy ? busyMode.label : "Send"
    }

    private var acceptsSubmission: Bool {
        session?.isEndedHeadless != true && !submissions.contains { $0.state == .submitting || $0.state == .held }
    }

    var canSubmit: Bool { canSubmit(including: nil) }

    func canSubmit(including comments: ReviewComments?) -> Bool {
        acceptsSubmission && (awaitingFirstLive != nil || lastReadSucceeded)
            && (composerDraft.hasContent || comments?.items.isEmpty == false) && !isAttachingImage
    }

    /// Do not recall an injected request or turn a bounded preview into a draft.
    @discardableResult
    func recallLastPrompt() -> Bool {
        guard composerDraft.isEmpty else { return false }
        for submission in submissions.reversed() where submission.draft.hasContent {
            switch submission.state {
            case .held, .failed: continue
            case .submitting, .saved, .unconfirmed:
                composerDraft = submission.draft
                return true
            }
        }
        for item in newestItemsFirst {
            if case .request(.person, let body) = item.content {
                guard !body.hasMore else { return false }
                draft = body.text
                return true
            }
        }
        return false
    }

    public func submit(delivery: SteerDeliveryMode = .immediate, including comments: ReviewComments? = nil,
                       using steer: @escaping Steer) async {
        guard canSubmit(including: comments) else { return }
        var draft = composerDraft
        let lineNotes = comments?.items.filter { $0.original != nil } ?? []
        comments?.insert { note in
            draft.text = ChatDraft.join(draft.text, note)
            return true
        }
        imageError = nil
        let hold = awaitingFirstLive != nil
        let submission = Submission(id: UUID().uuidString, delivery: hold || isBusy ? delivery : .immediate,
                                    draft: draft, state: hold ? .held : .submitting, lineNotes: lineNotes)
        composerDraft = ChatDraft()
        submissions.append(submission)
        if hold { heldSteer = steer }
        else { await send(submission, using: steer) }
    }

    public var sentLineNotes: [(ReviewComment, Date)] {
        submissions.flatMap { submission in
            guard let date = submission.savedAt else { return [(ReviewComment, Date)]() }
            return submission.lineNotes.map { ($0, date) }
        }
    }

    public func restoreUnconfirmed(id: String, body: String, reason: String, delivery: SteerDeliveryMode = .immediate) {
        guard !submissions.contains(where: { $0.id == id }) else { return }
        submissions.append(Submission(id: id, delivery: delivery, draft: ChatDraft(text: body),
                                      state: .unconfirmed(reason: reason)))
    }

    public func resetComposer() {
        cancelShell()
        shellError = nil
        imageImports.forEach { $0.cancel() }
        imageImports.removeAll()
        imageError = nil
        composerDraft = ChatDraft()
        stash = nil
        heldSteer = nil
        submissions.removeAll()
        delivery?.refresh()
    }

    func canResend(_ submission: Submission) -> Bool {
        if case .unconfirmed = submission.state { return acceptsSubmission && awaitingFirstLive == nil && lastReadSucceeded }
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
        if let heldSubmission, heldSubmission.id == id {
            heldSteer = nil
            composerDraft.prepend(heldSubmission.draft)
        }
        submissions.removeAll { $0.id == id && $0.state != .submitting }
        delivery?.refresh()
    }

    /// Reconcile an unknown outcome with the Machine's receipt for the original request.
    public func apply(_ receipt: ChatSteerReceipt, forRequest requestID: String) {
        guard let index = submissions.firstIndex(where: { $0.id == requestID }),
              case .unconfirmed = submissions[index].state else { return }
        submissions[index].state = .saved(receipt)
        submissions[index].savedAt = .now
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
            state = .saved(try await steer(submission.body, submission.id, submission.delivery))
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
        if case .failed = state, submission.state == .held || composerDraft.isEmpty {
            composerDraft.prepend(submission.draft)
        }
        submissions[index].state = state
        if case .saved = state {
            submissions[index].savedAt = .now
            confirmedSubmissionID = submission.id
            delivery?.refresh()
        }
    }
}

/// Owned by the visible host. Releasing it ends every delivery subscription.
@MainActor
public final class SteerDeliverySubscriptions {
    private let model: SessionChatModel
    private let query: RegistryQuery
    private let machine: String?
    private var readers: [String: Task<Void, Never>] = [:]

    public init(model: SessionChatModel, query: RegistryQuery, machine: String? = nil) {
        self.model = model
        self.query = query
        self.machine = machine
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
                  let stream = try? query.subscribeSteer(steerID: id, task: receipt.task, machine: machine) else { continue }
            readers[id] = Task { [weak self] in
                do {
                    for try await bytes in stream.lines {
                        guard !Task.isCancelled else { break }
                        if let frame = try? JSONDecoder().decode(SubscriptionFrame<Steer>.self, from: bytes),
                           frame.unavailable == nil, let steer = frame.body {
                            self?.model.apply(steer.sentence, forSteer: id)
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
