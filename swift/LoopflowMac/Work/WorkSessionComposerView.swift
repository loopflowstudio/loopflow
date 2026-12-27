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
    struct PendingDrop: Equatable {
        var id: String
        let session: WorkTreeProjection.SessionAddress?
        let text: String
    }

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
    @ObservationIgnored private var retracting = false {
        didSet { updateBusy() }
    }
    private(set) var hasDraft = false
    private(set) var busy = false
    private(set) var pendingDrop: PendingDrop?
    @ObservationIgnored private var chatHost: (id: UUID, session: WorkTreeProjection.SessionAddress)?
    var chatDropSession: WorkTreeProjection.SessionAddress? { chatHost?.session }
    @ObservationIgnored private var draftWriter: (@MainActor (String, String?) async -> Void)?
    @ObservationIgnored private var scheduledDraft: Task<Void, Never>?
    @ObservationIgnored private var savingDraft: Task<Void, Never>?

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
        if let pendingDrop { self.pendingDrop = PendingDrop(id: pendingDrop.id, session: pendingDrop.session, text: value) }
        syncStagedDraft(value)
    }

    func clear() {
        syncStagedDraft("")
        resetStagedDraft()
    }

    private func resetStagedDraft() {
        editRevision += 1
        draftWriter = nil
        pendingDrop = nil
        draft = ""
        draftTarget = nil
    }

    func stage(_ text: String, to target: WorkSteerTarget, session: WorkTreeProjection.SessionAddress?,
               write: (@MainActor (String, String?) async -> Void)?) throws {
        let staged = hasDraft ? draft + Self.dropSeparator + text : text
        guard staged.utf8.count <= WorkDrop.textLimit else { throw WorkDrop.Failure.tooLarge }
        if draftTarget == nil { draftTarget = target }
        draftWriter = draftWriter ?? write
        draft = staged
        pendingDrop = PendingDrop(id: pendingDrop?.id ?? UUID().uuidString,
                                  session: pendingDrop?.session ?? session, text: staged)
        syncStagedDraft(staged, delay: .zero)
    }

    func consumePendingDrop(into model: SessionChatModel, at address: WorkTreeProjection.SessionAddress) async {
        guard let pendingDrop, pendingDrop.session == nil || pendingDrop.session == address, !busy else { return }
        // Finish a write already handed off before Chat continuity becomes the writer.
        await savingDraft?.value
        guard !Task.isCancelled, self.pendingDrop == pendingDrop, !busy else { return }
        scheduledDraft?.cancel()
        resetStagedDraft()
        model.stageDraft(pendingDrop.text, id: pendingDrop.id)
    }

    func offerChatDropTarget(_ address: WorkTreeProjection.SessionAddress?, host: UUID) {
        if let address { chatHost = (host, address) }
        else if chatHost?.id == host { chatHost = nil }
    }

    private func syncStagedDraft(_ text: String, delay: Duration = .milliseconds(250)) {
        guard let draftWriter else { return }
        let id = text.isEmpty ? nil : pendingDrop?.id
        scheduledDraft?.cancel()
        scheduledDraft = Task { [weak self] in
            do { try await Task.sleep(for: delay) } catch { return }
            await self?.savingDraft?.value
            guard !Task.isCancelled, let self else { return }
            let write = Task { await draftWriter(text, id) }
            self.savingDraft = write
            await write.value
        }
    }

    func submit(to window: WorkWindow, delivery: SteerDeliveryMode = .immediate) async {
        guard !busy, let target = draftTarget, hasDraft else { return }
        let text = draft
        let revision = editRevision
        let requestID = pendingDrop?.id ?? UUID().uuidString
        let previous = receipt
        receipt = .sending(text)
        do {
            let saved = try await window.store.sendSteer(text, to: target.destination, on: target.machine,
                                                 delivery: delivery, requestID: requestID)
            steerMachine = target.machine ?? (saved.delivery.reached == .owner ? saved.delivery.runsOn?.id : nil)
            receipt = .saved(saved)
        } catch let error as ServerError where error.isDefiniteRefusal {
            receipt = previous
            if error.idempotencyConflict, pendingDrop?.id == requestID {
                pendingDrop?.id = UUID().uuidString
                window.notices.post(Notice(error.chatSteerRejection))
            } else {
                window.notices.post(Notice(error.localizedDescription))
            }
            return
        } catch {
            receipt = .unconfirmed(text)
        }
        // Any text left after the write belongs to a new request.
        if pendingDrop?.id == requestID { pendingDrop?.id = UUID().uuidString }
        guard editRevision == revision else {
            syncStagedDraft(draft)
            return
        }
        if draft == text { clear() }
        else { edit(String(draft.dropFirst((text + Self.dropSeparator).count)), to: target) }
    }

    func trackSteer(_ id: String, from window: WorkWindow) async {
        do {
            for try await update in await window.store.observeSteer(id, on: steerMachine) {
                guard !Task.isCancelled, steerID == id else { return }
                if update.id == id { receipt = .steer(update) }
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
                        WorkSteerInputRow(
                            window: window,
                            selection: selection,
                            composer: composer,
                            target: target,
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
            .disabled(composer.busy || !composer.hasDraft || !canSend)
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
        Task { await composer.submit(to: window, delivery: queued ? .afterTurn : .immediate) }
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
