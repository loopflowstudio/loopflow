import Foundation
import Observation

extension SteerReceipt {
    public func chatReceipt(task: WorkId?) -> ChatSteerReceipt {
        ChatSteerReceipt(steerID: steerID, sentence: delivery.sentence, task: task)
    }
}

public struct ChatSteerReceipt: Equatable, Sendable {
    public let steerID: String
    public fileprivate(set) var sentence: String
    /// The route of the saved write, including local steers restored on iPhone.
    public let task: WorkId?

    public init(steerID: String, sentence: String, task: WorkId? = nil) {
        self.steerID = steerID
        self.sentence = sentence
        self.task = task
    }
}

public struct ChatHost: Equatable, Sendable {
    public enum Showing: Sendable { case chat, terminal }

    public let window: UUID
    public let showing: Showing
    public let visible: Bool

    public init(window: UUID, showing: Showing, visible: Bool) {
        self.window = window
        self.showing = showing
        self.visible = visible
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

        fileprivate var receipt: ChatSteerReceipt? {
            guard case .saved(let receipt) = state else { return nil }
            return receipt
        }
    }

    struct SavedViewport {
        let target: ChatTimelineTarget
        let deltaY: CGFloat
    }

    struct TurnPatch: Equatable, Sendable {
        let baseCommit: String
        let headCommit: String?
        let binary: Bool
        let truncated: Bool
        let files: [ReviewFile]

        init(_ snapshot: WorkspaceDiffSnapshot) {
            baseCommit = snapshot.baseCommit
            headCommit = snapshot.headCommit
            binary = snapshot.binary
            truncated = snapshot.truncated
            files = ReviewDiff.parse(snapshot.patch).files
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
    private var steerInsteadOf: Checkpoint?
    private(set) var confirmedSubmissionID: String?
    var activity: ChatActivity = .grouped {
        didSet { if activity != oldValue { projectTimeline() } }
    }
    weak var draftFile: ChatDraftFile?
    var isDraftLoaded: Bool { draftFile?.isLoaded ?? true }
    private(set) var draftID: String?
    private(set) var isDraftConfirmed = false
    private var draftContents = ChatDraft()
    var composerDraft: ChatDraft {
        get { draftContents }
        set {
            let textChanged = !newValue.text.utf8.elementsEqual(draftContents.text.utf8)
            restoreDraft(newValue, id: draftID, confirmed: !textChanged && isDraftConfirmed)
            if textChanged { continuityController?.composerChanged() }
        }
    }
    private(set) var imageError: String?
    private var imageImports: [Task<Void, Never>] = []
    private var savingReviewID: String?
    var isAttachingImage: Bool { savingReviewID != nil || !imageImports.isEmpty }
    private(set) var shellError: String?
    private var shellTask: Task<Void, Never>?

    var isRunningShell: Bool { shellTask != nil }
    var shellCommand: String? {
        guard draft.hasPrefix("!") else { return nil }
        let command = draft.dropFirst()
        return command.allSatisfy(\.isWhitespace) ? "" : String(command)
    }
    /// Only the text travels between seats.
    public var draft: String {
        get { composerDraft.text }
        set { composerDraft.text = newValue }
    }
    private(set) var stash: (id: String, draft: ChatDraft)?
    public private(set) var submissions: [Submission] = []
    private var heldSubmission: Submission? { submissions.first { $0.state == .held } }

    /// A held message remains an unsent draft on disk until its write begins.
    func savedDraft(pending: [PendingSessionSteer]) -> SavedChatDraft {
        let held = heldSubmission
        var value = composerDraft
        if let held { value.prepend(held.draft) }
        return SavedChatDraft(id: held?.id ?? draftID, text: value.text, attachments: value.attachments,
                              confirmed: held == nil && isDraftConfirmed, pending: pending)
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

    private(set) var readingHandoff: SessionReadingHandoff?
    public private(set) var catchUpDigest: ChatCatchUpDigest?
    @ObservationIgnored private var away: AwayCursor?
    var continuityNotice: String?
    var lastVisibleKey: ChatItemKey? {
        didSet { if oldValue != lastVisibleKey { reportReadingPlace() } }
    }
    var pendingRestore: (place: ChatItemKey, viewport: SavedViewport?)?
    @ObservationIgnored var tuiEntry: (offset: Int, atBottom: Bool)?
    @ObservationIgnored private var localReadingSavedAt: Date?
    @ObservationIgnored private var lastReportedPlace: ChatItemKey?
    @ObservationIgnored private var readingPlaceChanged: ((ChatItemKey?) -> Void)?
    private var followHandoff = false
    private var followDigest = false

    private(set) var timeline = ChatTimelineProjection()
    private(set) var timelineRevision = UUID()
    private(set) var disclosureRevision = UUID()
    private(set) var expandedKeys: Set<ChatItemKey> = []
    private var expandedWorkKeys: Set<ChatItemKey> = []
    private(set) var turnDiffs = Reading<[SessionTurnDiff]>.loading
    private(set) var openDiffs: [SessionTurnDiff.ID: Reading<TurnPatch>] = [:]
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
    // Key by pane so a replacement can mount before its predecessor leaves the same window.
    @ObservationIgnored public var hosts: [UUID: ChatHost] = [:]
    @ObservationIgnored let transcriptScroll = TranscriptScroll()
    public private(set) var isFollowingLatest = true
    private(set) var latestJump = UUID()
    private(set) var lastSeenKey: ChatItemKey?

    public let review: ReviewComments?

    public init(review: ReviewComments? = nil) { self.review = review }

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

    func isSteeringInstead(of checkpoint: Checkpoint) -> Bool {
        steerInsteadOf?.runStepId == checkpoint.runStepId && steerInsteadOf?.generation == checkpoint.generation
    }

    func steerInstead(of checkpoint: Checkpoint?) {
        steerInsteadOf = checkpoint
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

    func switchAgent(_ agent: String, confirmed: Bool, session shown: TranscriptSession,
                     using write: SwitchModel) async {
        guard !switchingAgent else { return }
        switchingAgent = true
        dismissSwitchFeedback()
        defer { switchingAgent = false }
        do {
            let result = try await write(agent, confirmed)
            let current = session ?? shown
            func applyAgent(_ capability: ModelSwitchCapability?) {
                session = TranscriptSession(interactive: current.interactive, title: current.title,
                                            skill: current.skill, endedAt: current.endedAt,
                                            agent: result.agent, modelSwitch: capability)
            }
            switch result.outcome {
            case .alreadyActive:
                applyAgent(current.modelSwitch)
                return
            case .switchedLive:
                applyAgent(.liveModelSwitch)
            case .restarted:
                let observed = current.agent == result.agent ? current.modelSwitch : nil
                applyAgent(observed ?? .restartRequired)
            case .updatedForNextStart:
                applyAgent(nil)
            case .afterTurn:
                break
            }
            if let sentence = result.receipt {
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
            reading = reading.failed(next.failure ?? .machine(reason))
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

    /// Claims and local restores install the whole draft without reporting an edit.
    func restoreDraft(_ value: ChatDraft, id: String?, confirmed: Bool) {
        if imageError != nil, !value.text.utf8.elementsEqual(draftContents.text.utf8) { imageError = nil }
        draftContents = value
        draftID = value.isEmpty ? nil : id ?? UUID().uuidString
        isDraftConfirmed = !value.text.isEmpty && confirmed
        draftFile?.scheduleSave()
    }

    func confirmDraft(_ confirmed: Bool) {
        guard confirmed != isDraftConfirmed else { return }
        isDraftConfirmed = confirmed
        draftFile?.scheduleSave()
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
        } catch let error as ServerError where error.draftAlreadySent {
            // Continuity already explained what happened to this draft.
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
        pendingRestore = place.map { ($0, nil) }
        if let place {
            lastSeenKey = place
            isFollowingLatest = false
        }
    }

    /// A tall card can fill the clip. Keep the previous passage for restoration
    /// while handoff still requires an item that's actually visible.
    var detachedReadingPlace: ChatItemKey? {
        guard !isFollowingLatest else { return nil }
        return pendingRestore?.place ?? lastVisibleKey ?? lastReportedPlace ?? lastSeenKey
    }

    private func reportReadingPlace() {
        lastReportedPlace = detachedReadingPlace
        if isFollowingLatest || lastReportedPlace != nil {
            readingPlaceChanged?(lastReportedPlace)
        }
    }

    func applyReadingHandoff(_ handoff: SessionReadingHandoff?, follow: Bool) {
        guard handoff != readingHandoff else { return }
        readingHandoff = handoff
        followHandoff = follow && handoff.map { $0.recordedAt > (localReadingSavedAt ?? .distantPast) } == true
        if followHandoff, let key = handoff?.lastReadKey, let pendingRestore {
            if key != pendingRestore.place { self.pendingRestore = (key, nil) }
            lastSeenKey = key
        }
        projectTimeline()
    }

    public func setCatchUpDigest(_ digest: ChatCatchUpDigest?) {
        guard digest != catchUpDigest else { return }
        catchUpDigest = digest
        followDigest = digest != nil
        projectTimeline()
    }

    // Covered Chat panes still have a mounted scroll view.
    func hasChat(outside window: UUID?) -> Bool {
        hosts.values.contains { $0.window != window && $0.showing == .chat }
    }

    // A window can detach before teardown captures its viewport. On mount,
    // hold the message through the initial tail layout unless another pane owns it.
    func holdReadingPlace(in window: UUID?, viewport: () -> SavedViewport? = { nil }) {
        guard pendingRestore?.viewport == nil, let place = detachedReadingPlace, !hasChat(outside: window) else { return }
        if let saved = viewport() {
            pendingRestore = (place, saved)
        } else if pendingRestore == nil, lastVisibleKey != nil || place != latestKey {
            // Expanding a card before first layout can detach Chat with only an inferred tail.
            pendingRestore = (place, nil)
        }
    }

    func joinTarget(in window: UUID?) -> ChatTimelineProjection.Row.ID? {
        guard let window, hasChat(outside: window), let place = detachedReadingPlace else { return nil }
        return timeline.rowContaining(place)?.id
    }

    var continuityScrollTarget: ChatTimelineProjection.Row.ID? {
        // Handoffs and gap digests resolve against the fresh tail. A saved
        // reading place can already point into the cached rows.
        let live = reading.current != nil
        if live, followHandoff, let key = readingHandoff?.lastReadKey, timeline.indexByID[.handoffRule(key)] != nil {
            return .handoffRule(key)
        }
        if let pendingRestore {
            return timeline.rowContaining(pendingRestore.place)?.id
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
            guard let pendingRestore else { return }
            lastSeenKey = pendingRestore.place
        default: return
        }
        // Persist the target until the scroll view reports its new visible rows.
        lastVisibleKey = lastSeenKey
        pendingRestore = nil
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

    func apply(turnDiffs next: Reading<[SessionTurnDiff]>) {
        guard !next.isLoading else { return }
        let resolved: Reading<[SessionTurnDiff]>
        if let reason = next.failure, next.value == nil {
            resolved = turnDiffs.failed(reason)
        } else {
            resolved = next
        }
        if resolved != turnDiffs { turnDiffs = resolved }

        // An interval outside the loaded transcript page can still be open.
        guard let intervals = next.current, !openDiffs.isEmpty else { return }
        let retained = Set(intervals.map(\.id))
        for id in openDiffs.keys where !retained.contains(id) {
            openDiffs.removeValue(forKey: id)
        }
    }

    func toggleExpanded(_ id: SessionTurnDiff.ID) {
        disclose {
            openDiffs[id] = openDiffs[id] == nil ? .loading : nil
        }
    }

    func apply(_ patch: Reading<TurnPatch>, for id: SessionTurnDiff.ID) {
        guard let existing = openDiffs[id] else { return }
        let resolved = patch.failure.map(existing.failed) ?? patch
        if resolved != existing { openDiffs[id] = resolved }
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
        stash = draftID.map { ($0, composerDraft) }
        let hadText = !draft.isEmpty
        restoreDraft(previous?.draft ?? ChatDraft(), id: previous?.id, confirmed: false)
        if hadText || !draft.isEmpty { continuityController?.composerChanged() }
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
            case .tool(_, _, let status, _, let input, let output, _, _)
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

    func followLatest() {
        focusedTurn = nil
        setFollowingLatest(true)
    }

    public func jumpToLatest() {
        followLatest()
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
        pendingRestore = nil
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

    var acceptsSubmission: Bool {
        session?.isEndedHeadless != true && !submissions.contains { $0.state == .submitting || $0.state == .held }
    }

    var canSubmitLive: Bool { acceptsSubmission && lastReadSucceeded && awaitingFirstLive == nil }

    var canSubmit: Bool {
        isDraftLoaded && acceptsSubmission && (awaitingFirstLive != nil || lastReadSucceeded)
            && (composerDraft.hasContent || review?.items.isEmpty == false) && !isAttachingImage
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

    public func submit(delivery: SteerDeliveryMode = .immediate,
                       attachImage: SessionChatActions.AttachImage? = nil, using steer: @escaping Steer) async {
        guard canSubmit else { return }
        let id = draftID ?? UUID().uuidString
        var draft = composerDraft
        if let review, review.hasComposites {
            savingReviewID = id
            defer { if savingReviewID == id { savingReviewID = nil } }
            do {
                let images = try await review.savedImages(using: attachImage)
                guard savingReviewID == id else { return }
                guard draft == composerDraft else { throw ReviewComments.draftChanged }
                draft.attachments.append(contentsOf: images)
            } catch {
                if savingReviewID == id && !Task.isCancelled { imageError = error.localizedDescription }
                return
            }
        }
        guard canSubmit else { return }
        review?.insert(as: id, route: .message) { note in
            draft.text = ChatDraft.join(draft.text, note)
            return true
        }
        imageError = nil
        let hold = awaitingFirstLive != nil
        let submission = Submission(id: id, delivery: hold || isBusy ? delivery : .immediate,
                                    draft: draft, state: hold ? .held : .submitting)
        composerDraft = ChatDraft()
        submissions.append(submission)
        if hold {
            heldSteer = steer
            draftFile?.flush()
        } else {
            await send(submission, using: steer)
        }
    }

    public func restoreSubmission(id: String, body: String, state: Submission.State, delivery: SteerDeliveryMode = .immediate) {
        guard !submissions.contains(where: { $0.id == id }) else { return }
        submissions.append(Submission(id: id, delivery: delivery, draft: ChatDraft(text: body), state: state))
    }

    public func resetComposer() {
        cancelShell()
        shellError = nil
        imageImports.forEach { $0.cancel() }
        imageImports.removeAll()
        savingReviewID = nil
        imageError = nil
        composerDraft = ChatDraft()
        stash = nil
        heldSteer = nil
        for submission in submissions { review?.forget(submission.id) }
        submissions.removeAll()
        delivery?.refresh()
    }

    func canResend(_ submission: Submission) -> Bool {
        if case .unconfirmed = submission.state { return canSubmitLive }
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
        guard let index = submissions.firstIndex(where: { $0.id == id }), submissions[index].state != .submitting else { return }
        let removed = submissions.remove(at: index)
        review?.forget(id)
        if removed.state == .held {
            heldSteer = nil
            draftID = removed.id
            composerDraft.prepend(removed.draft)
        }
        draftFile?.resolve(id)
        delivery?.refresh()
    }

    /// Reconcile an unknown outcome with the Machine's receipt for the original request.
    public func apply(_ receipt: ChatSteerReceipt, forRequest requestID: String) {
        guard let index = submissions.firstIndex(where: { $0.id == requestID }),
              case .unconfirmed = submissions[index].state else { return }
        submissions[index].state = .saved(receipt)
        review?.confirm(requestID)
        draftFile?.resolve(requestID)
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
        submissions[index].state = state
        switch state {
        case .failed(let reason):
            review?.forget(submission.id)
            let restore = composerDraft.isEmpty
            if restore { composerDraft = submission.draft }
            draftFile?.resolve(submission.id, rejection: restore ? nil : reason)
        case .saved:
            review?.confirm(submission.id)
            confirmedSubmissionID = submission.id
            draftFile?.resolve(submission.id)
            delivery?.refresh()
        default:
            draftFile?.flush()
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
                    for try await frame in stream.updates {
                        guard !Task.isCancelled else { break }
                        if frame.unavailable == nil, let steer = frame.body {
                            self?.model.apply(steer.sentence, forSteer: id)
                        }
                    }
                } catch {
                    // The last saved sentence survives a failed stream.
                }
                stream.cancel()
                if !Task.isCancelled { self?.readers.removeValue(forKey: id) }
            }
        }
    }
}
