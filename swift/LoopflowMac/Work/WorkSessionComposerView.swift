import LoopflowDesign
import Loopflow
import SwiftUI

struct WorkSteerTarget: Equatable {
    let destination: SteerTarget
    let title: String
    let machine: String?

    init(_ destination: SteerTarget, title: String, machine: String?) {
        self.destination = destination
        self.title = title
        self.machine = machine
    }
}

@MainActor @Observable
final class WorkComposer {
    enum Receipt {
        case sending(String), unconfirmed(String), saved(SteerReceipt), steer(Steer)
    }

    private(set) var receipt: Receipt? {
        didSet { updateBusy() }
    }
    private(set) var draftTarget: WorkSteerTarget?
    private(set) var draft = "" {
        didSet {
            let next = !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            if hasDraft != next { hasDraft = next }
        }
    }
    // Drops append to this revision. Editing or clearing replaces it.
    @ObservationIgnored private var editRevision = 0
    private static let dropSeparator = "\n\n"
    private var steerMachine: String?
    @ObservationIgnored private var forgetReview: (() -> Void)?
    @ObservationIgnored private var retracting = false {
        didSet { updateBusy() }
    }
    private(set) var hasDraft = false
    private(set) var busy = false

    private func updateBusy() {
        let next: Bool
        if case .sending = receipt { next = true }
        else { next = retracting }
        if busy != next { busy = next }
    }

    var steerID: String? {
        switch receipt {
        case .saved(let saved): saved.steerID
        case .steer(let steer): steer.id
        default: nil
        }
    }

    var steer: Steer? {
        if case .steer(let steer) = receipt { return steer }
        return nil
    }

    func edit(_ value: String, to target: WorkSteerTarget) {
        guard value.utf8.count <= WorkDrop.textLimit else { return }
        if value.isEmpty { clear(); return }
        editRevision += 1
        if draftTarget == nil { draftTarget = target }
        draft = value
    }

    func clear() {
        editRevision += 1
        draft = ""
        draftTarget = nil
    }

    private static func stagedText(_ parts: String...) throws -> String {
        let text = parts.filter { !$0.isEmpty }.joined(separator: dropSeparator)
        guard text.utf8.count <= WorkDrop.textLimit else { throw WorkDrop.Failure.tooLarge }
        return text
    }

    func stage(_ text: String, to target: WorkSteerTarget) throws {
        draft = try Self.stagedText(hasDraft ? draft : "", text)
        if draftTarget == nil { draftTarget = target }
    }

    func moveDraft(to transcript: SessionTranscriptStore, appending text: String = "") throws {
        let carry = !busy && hasDraft
        guard carry || !text.isEmpty else { return }
        let model = transcript.model
        model.draft = try Self.stagedText(model.draft, carry ? draft : "", text)
        transcript.draftFile.flush()
        if carry { clear() }
    }

    func recoverDraft(from transcript: SessionTranscriptStore, to target: WorkSteerTarget) {
        guard !busy, !transcript.model.draft.isEmpty else { return }
        do { try stage(transcript.model.draft, to: target) }
        catch { return } // Leave an oversized draft on disk.
        transcript.model.draft = ""
        transcript.draftFile.flush()
    }

    func canSubmit(including comments: ReviewComments?) -> Bool {
        !busy && (hasDraft || comments?.items.isEmpty == false)
    }

    func submit(to window: WorkWindow, target: WorkSteerTarget, delivery: SteerDeliveryMode = .immediate,
                including comments: ReviewComments? = nil) async {
        guard canSubmit(including: comments) else { return }
        let requestID = UUID().uuidString
        if let comments, !comments.items.isEmpty {
            do {
                _ = try await comments.savedImages(using: nil)
                // Stage before draining so the byte limit includes notes and a refusal keeps the entire draft.
                try comments.insert(as: requestID, route: .message) { note in
                    try stage(note, to: target)
                    return true
                }
            } catch {
                window.notices.post(Notice(error.localizedDescription))
                return
            }
        }
        let text = draft
        let revision = editRevision
        let previous = receipt
        receipt = .sending(text)
        do {
            let saved = try await window.store.sendSteer(text, to: target.destination, on: target.machine,
                                                         delivery: delivery, requestID: requestID)
            comments?.confirm(requestID)
            forgetReview = { [weak comments] in comments?.forget(requestID) }
            steerMachine = target.machine ?? (saved.delivery.reached == .owner ? saved.delivery.runsOn?.id : nil)
            receipt = .saved(saved)
        } catch let error as ServerError where error.isDefiniteRefusal {
            comments?.forget(requestID)
            receipt = previous
            window.notices.post(Notice(error.localizedDescription))
            return
        } catch {
            comments?.forget(requestID)
            forgetReview = nil
            receipt = .unconfirmed(text)
        }
        guard editRevision == revision else { return }
        if draft == text { clear() }
        else { edit(String(draft.dropFirst((text + Self.dropSeparator).count)), to: target) }
    }

    func trackSteer(_ id: String, from window: WorkWindow) async {
        do {
            for try await update in await window.store.observeSteer(id, on: steerMachine) {
                guard !Task.isCancelled, steerID == id else { return }
                guard update.id == id else { continue }
                if update.retractedAt != nil {
                    forgetReview?()
                    forgetReview = nil
                }
                receipt = .steer(update)
            }
        } catch {
            if !Task.isCancelled { window.notices.post(Notice(error.localizedDescription)) }
        }
    }

    func retract(through window: WorkWindow) async {
        guard !busy, let steer, steer.retractable, steer.retractedAt == nil else { return }
        retracting = true
        defer { retracting = false }
        do {
            if case .claimed = try await window.store.retractSteer(steer.id, on: steerMachine) {
                window.notices.post(Notice("A Session already read this steer."))
            }
        } catch {
            window.notices.post(Notice(error.localizedDescription))
        }
    }
}

struct WorkSessionComposerView: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    var workspaceSession: (WorkTreeProjection.SessionAddress, String)? = nil
    var focusRequest = 0
    var showsField = true

    private var composer: WorkComposer { window.composer(for: selection) }

    var body: some View {
        let defaultTarget = showsField ? steerTarget : nil
        let draftTarget = showsField ? composer.draftTarget : nil
        let target = draftTarget ?? defaultTarget
        if target != nil || composer.receipt != nil {
            Composer {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if let target {
                        let resolved = resolve(target)
                        WorkSteerHeaderRow(
                            window: window,
                            composer: composer,
                            target: target,
                            resolved: resolved,
                            showsClearDraft: draftTarget != nil && draftTarget != defaultTarget
                        )
                        let comments = window.store.projection.workID(for: selection).map { window.deck.reviewQueues[$0] }
                        if let comments, let sentence = QueuedNotesLine.sentence(count: comments.items.count, destination: nil) {
                            MetaText(sentence).monospacedDigit()
                        }
                        WorkSteerInputRow(
                            window: window,
                            selection: selection,
                            composer: composer,
                            target: target,
                            comments: comments,
                            canSend: resolved.canSend,
                            focusRequest: focusRequest
                        )
                    }
                    WorkSteerReceiptSlot(window: window, composer: composer)
                }
                .padding(.horizontal, Spacing.paneInset)
                .padding(.vertical, Spacing.sm)
            }
        }
    }

    private func resolve(_ target: WorkSteerTarget) -> ResolvedSteerTarget {
        switch target.destination {
        case .work(let id):
            return .work(id, window.store.projection.steerReach(for: id))
        case .session(let id):
            let live = target.machine.map { window.store.projection.hasLiveSession(.init(machine: $0, id: id)) } ?? false
            return .session(id, live: live)
        }
    }

    private var steerTarget: WorkSteerTarget? {
        switch selection {
        case .portfolio: return nil
        case .work(let id):
            guard let work = window.store.projection.work(id) else { return nil }
            return WorkSteerTarget(.work(workId: id), title: work.title, machine: nil)
        case .session(let machine, let id):
            return window.store.projection.session(selection).map {
                WorkSteerTarget(.session(sessionId: id), title: $0.value.title, machine: machine)
            }
        case .workspace:
            return workspaceSession.map { (address, title) in
                WorkSteerTarget(.session(sessionId: address.id), title: title, machine: address.machine)
            }
        }
    }
}

private enum ResolvedSteerTarget {
    case work(WorkId, WorkTreeProjection.SteerReach)
    case session(String, live: Bool)

    var canSend: Bool {
        switch self {
        case .work(_, let reach): !reach.sessions.isEmpty
        case .session(_, let live): live
        }
    }
}

private struct WorkSteerHeaderRow: View {
    private struct PreviewScope: Equatable {
        let work: WorkId
        let machine: String?
        let sessions: [String]
    }

    let window: WorkWindow
    let composer: WorkComposer
    let target: WorkSteerTarget
    let resolved: ResolvedSteerTarget
    let showsClearDraft: Bool

    @Environment(\.palette) private var palette
    @State private var preview: (work: WorkId, readers: SteerReaders)?

    private var previewScope: PreviewScope? {
        guard case .work(let id, let reach) = resolved, !reach.sessions.isEmpty else { return nil }
        return PreviewScope(work: id, machine: target.machine, sessions: reach.sessions.map(\.value.id).sorted())
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            targetLine
            Spacer(minLength: 0)
            if showsClearDraft {
                Button("Clear draft") { composer.clear() }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
            }
        }
        .font(Typography.meta)
        .task(id: previewScope) {
            if preview != nil { preview = nil }
            guard let previewScope else { return }
            do {
                let result = try await window.store.previewSteer(.work(workId: previewScope.work), on: previewScope.machine)
                try Task.checkCancellation()
                preview = result.map { (previewScope.work, $0) }
            } catch {
                // The fleet still shows which Machines we could contact.
            }
        }
    }

    @ViewBuilder private var targetLine: some View {
        switch resolved {
        case .work(let id, let reach):
            let readers = preview?.work == id ? preview?.readers.sessions : nil
            let sessions = readers.map { readers in reach.sessions.filter { report in readers.contains { $0.session == report.value.id } } }
                ?? reach.sessions
            let groups = Dictionary(grouping: sessions, by: \.machine)
            let scope = groups.map { machine, sessions in
                "\(window.store.machineName(machine)) (\(sessions.count))"
            }.sorted()
            HStack(spacing: Spacing.xs) {
                Text("Steer \(target.title)").font(Typography.meta).foregroundStyle(palette.textSecondary)
                if !scope.isEmpty {
                    Text("·").font(Typography.meta).foregroundStyle(palette.textTertiary)
                    Text(scope.joined(separator: " · "))
                        .font(Typography.meta)
                        .foregroundStyle(palette.textTertiary)
                        .help(sessions.map { "\($0.value.title) · \($0.label)" }.joined(separator: "\n"))
                }
                if !reach.unconfirmedMachines.isEmpty {
                    let unknown = reach.unconfirmedMachines.map { machine in
                        "\(workMachineName(machine)) (\(machine.id.map(window.store.machineFreshness) ?? "awaiting report"))"
                    }
                    Text("·").font(Typography.meta).foregroundStyle(palette.textTertiary)
                    Text("Cannot confirm \(unknown.joined(separator: " · "))")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textTertiary)
                }
            }
        case .session(let id, _):
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Steer · \(target.title)").font(Typography.textStrong)
                if let machine = target.machine {
                    Text("\(window.store.machineName(machine)) · \(window.store.machineFreshness(machine))").help(id)
                }
            }
            .foregroundStyle(palette.textSecondary)
        }
    }
}

private struct WorkSteerInputRow: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    let composer: WorkComposer
    let target: WorkSteerTarget
    let comments: ReviewComments?
    let canSend: Bool
    let focusRequest: Int

    @FocusState private var composerFocused: Bool
    @State private var queued = false

    var body: some View {
        HStack(spacing: Spacing.sm) {
            let value = Binding(get: { composer.draft }, set: { composer.edit($0, to: target) })
            InputField("Write a Steer…", text: value, focus: $composerFocused) { submit() }
                .disabled(composer.busy)
            SegmentedSwitch(items: [.init(false, "Steer"), .init(true, "Queue")],
                            selection: queued, compact: true) { queued = $0 }
            Button { submit() } label: {
                Image(systemName: "arrow.up").frame(width: HitTarget.minimum, height: HitTarget.minimum)
            }
            .buttonStyle(LoopflowButtonStyle(.accent))
            .keyboardShortcut(.return, modifiers: .command)
            .help(queued ? "Queue to \(target.title) (⌘Enter)" : "Steer \(target.title) (⌘Enter)")
            .accessibilityLabel(queued ? "Queue" : "Steer")
            .disabled(!canSend || !composer.canSubmit(including: comments))
        }
        .onChange(of: window.navigationGeneration, initial: true) { _, _ in
            if window.canvas.selection == selection, window.visitFocus == .composer {
                composerFocused = true
            }
        }
        .onChange(of: focusRequest) { _, _ in composerFocused = true }
        .onChange(of: composerFocused) { _, focused in
            if focused { window.noteFocus(.composer, on: selection) }
        }
    }

    private func submit() {
        guard canSend, window.store.canSteer(target.destination, on: target.machine) else { return }
        Task {
            await composer.submit(to: window, target: target, delivery: queued ? .afterTurn : .immediate, including: comments)
        }
    }
}

private struct WorkSteerReceiptSlot: View {
    let window: WorkWindow
    let composer: WorkComposer

    var body: some View {
        if let receipt = composer.receipt {
            WorkSteerReceiptView(receipt: receipt, canRetract: !composer.busy) {
                Task { await composer.retract(through: window) }
            }
            .task(id: composer.steerID) {
                if let id = composer.steerID { await composer.trackSteer(id, from: window) }
            }
        }
    }
}

struct WorkSteerReceiptView: View {
    let receipt: WorkComposer.Receipt
    let canRetract: Bool
    let retract: () -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            switch receipt {
            case .sending(let text):
                Text("Sending · \(text)").lineLimit(1)
            case .unconfirmed(let text):
                Text("Outcome unconfirmed · \(text)").lineLimit(1)
            case .saved(let saved):
                Text(saved.delivery.sentence)
            case .steer(let steer):
                HStack {
                    Text(steer.retractedAt == nil ? "Steer receipts" : "Steer taken back")
                    if steer.retractable && steer.retractedAt == nil {
                        Button("Take it back", action: retract).disabled(!canRetract)
                    }
                }
                ForEach(steer.deliveries, id: \.session) { delivery in
                    Text("\(delivery.session) · \(delivery.sentence)")
                        .textSelection(.enabled)
                }
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
    }
}
