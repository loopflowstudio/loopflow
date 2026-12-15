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
        let session: WorkTreeProjection.SessionAddress?
        let text: String
    }

    enum Receipt {
        case sending(String), unconfirmed(String), saved(SteerReceipt), steer(Steer)
    }

    private(set) var receipt: Receipt?
    private(set) var draftTarget: WorkSteerTarget?
    private(set) var draft = ""
    // Drops append to this revision. Editing or clearing replaces it.
    @ObservationIgnored private var editRevision = 0
    private static let dropSeparator = "\n\n"
    private var steerMachine: String?
    private var retracting = false
    private(set) var pendingDrop: PendingDrop?
    @ObservationIgnored private var chatHost: (id: UUID, session: WorkTreeProjection.SessionAddress)?
    var chatDropSession: WorkTreeProjection.SessionAddress? { chatHost?.session }
    @ObservationIgnored private var draftWriter: (@MainActor (String) async -> Void)?
    @ObservationIgnored private var scheduledDraft: Task<Void, Never>?
    @ObservationIgnored private var savingDraft: Task<Void, Never>?

    var busy: Bool {
        if case .sending = receipt { return true }
        return retracting
    }

    var steerID: String? {
        switch receipt {
        case .saved(let saved): saved.steerID
        case .steer(let steer): steer.id
        default: nil
        }
    }
    var hasDraft: Bool { !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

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
        if let pendingDrop { self.pendingDrop = PendingDrop(session: pendingDrop.session, text: value) }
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
               write: (@MainActor (String) async -> Void)?) throws {
        let staged = hasDraft ? draft + Self.dropSeparator + text : text
        guard staged.utf8.count <= WorkDrop.textLimit else { throw WorkDrop.Failure.tooLarge }
        if draftTarget == nil { draftTarget = target }
        draftWriter = draftWriter ?? write
        draft = staged
        pendingDrop = PendingDrop(session: pendingDrop?.session ?? session, text: staged)
        syncStagedDraft(staged, delay: .zero)
    }

    func consumePendingDrop(into model: SessionChatModel, at address: WorkTreeProjection.SessionAddress) async {
        guard let pendingDrop, pendingDrop.session == nil || pendingDrop.session == address, !busy else { return }
        // Finish a write already handed off before Chat continuity becomes the writer.
        await savingDraft?.value
        guard !Task.isCancelled, self.pendingDrop == pendingDrop, !busy else { return }
        scheduledDraft?.cancel()
        resetStagedDraft()
        model.stageDraft(pendingDrop.text)
    }

    func offerChatDropTarget(_ address: WorkTreeProjection.SessionAddress?, host: UUID) {
        if let address { chatHost = (host, address) }
        else if chatHost?.id == host { chatHost = nil }
    }

    private func syncStagedDraft(_ text: String, delay: Duration = .milliseconds(250)) {
        guard let draftWriter else { return }
        scheduledDraft?.cancel()
        scheduledDraft = Task { [weak self] in
            do { try await Task.sleep(for: delay) } catch { return }
            await self?.savingDraft?.value
            guard !Task.isCancelled, let self else { return }
            let write = Task { await draftWriter(text) }
            self.savingDraft = write
            await write.value
        }
    }

    func submit(to store: WorkStore, delivery: SteerDeliveryMode = .immediate) async {
        guard !busy, let target = draftTarget, hasDraft else { return }
        let text = draft
        let revision = editRevision
        let previous = receipt
        receipt = .sending(text)
        do {
            let saved = try await store.sendSteer(text, to: target.destination, on: target.machine,
                                                 delivery: delivery, requestID: UUID().uuidString)
            steerMachine = target.machine ?? (saved.delivery.reached == .owner ? saved.delivery.runsOn?.id : nil)
            receipt = .saved(saved)
        } catch let error as ServerError where error.isDefiniteRefusal {
            receipt = previous
            store.notices.post(Notice(error.localizedDescription))
            return
        } catch {
            receipt = .unconfirmed(text)
        }
        guard editRevision == revision else { return }
        if draft == text { clear() }
        else { edit(String(draft.dropFirst((text + Self.dropSeparator).count)), to: target) }
    }

    func trackSteer(_ id: String, from store: WorkStore) async {
        do {
            for try await update in await store.observeSteer(id, on: steerMachine) {
                guard !Task.isCancelled, steerID == id else { return }
                if update.id == id { receipt = .steer(update) }
            }
        } catch {
            if !Task.isCancelled { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    func retract(through store: WorkStore) async {
        guard !busy, let steer, steer.retractable, steer.retractedAt == nil else { return }
        retracting = true
        defer { retracting = false }
        do {
            if case .claimed = try await store.retractSteer(steer.id, on: steerMachine) {
                store.notices.post(Notice("A Session already read this steer."))
            }
        } catch {
            store.notices.post(Notice(error.localizedDescription))
        }
    }
}

struct WorkSessionComposerView: View {
    let store: WorkStore
    let selection: ViewAddress.Place
    var workspaceSession: (WorkTreeProjection.SessionAddress, String)? = nil
    var focusRequest = 0
    var showsField = true

    @Environment(\.palette) private var palette
    @FocusState private var composerFocused: Bool
    @State private var queued = false
    @State private var preview: SteerReaders?
    @State private var previewedTarget: SteerTarget?

    private var composer: WorkComposer { store.composer(for: selection) }

    var body: some View {
        let target = showsField ? composer.draftTarget ?? steerTarget : nil
        let previewScope = target.map {
            PreviewScope(target: $0.destination, machine: $0.machine, sessions: previewSessions(for: $0.destination))
        }
        if target != nil || composer.receipt != nil {
            Composer {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if let target {
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                            targetLine(target)
                            Spacer(minLength: 0)
                            if composer.draftTarget != nil, composer.draftTarget != steerTarget {
                                Button("Clear draft") { composer.clear() }
                                    .buttonStyle(LoopflowButtonStyle(.quiet))
                            }
                        }
                        .font(Typography.meta)
                        HStack(spacing: Spacing.sm) {
                            let value = Binding(get: { composer.draft }, set: { composer.edit($0, to: target) })
                            InputField("Write a Steer…", text: value, focus: $composerFocused) { submit(target) }
                                .disabled(composer.busy)
                            SegmentedSwitch(items: [.init(false, "Steer"), .init(true, "Queue")],
                                            selection: queued, compact: true) { queued = $0 }
                            Button { submit(target) } label: {
                                Image(systemName: "arrow.up").frame(width: HitTarget.minimum, height: HitTarget.minimum)
                            }
                            .buttonStyle(LoopflowButtonStyle(.accent))
                            .keyboardShortcut(.return, modifiers: .command)
                            .help(queued ? "Queue to \(target.title) (⌘Enter)" : "Steer \(target.title) (⌘Enter)")
                            .accessibilityLabel(queued ? "Queue" : "Steer")
                            .disabled(composer.busy || !composer.hasDraft || !canSend(target))
                        }
                    }
                    if let receipt = composer.receipt {
                        WorkSteerReceiptView(receipt: receipt, canRetract: !composer.busy) {
                            Task { await composer.retract(through: store) }
                        }
                    }
                }
                .padding(.horizontal, Spacing.paneInset)
                .padding(.vertical, Spacing.sm)
            }
            .onChange(of: store.navigationGeneration, initial: true) { _, _ in
                if store.canvas.selection == selection, store.visitFocus == .composer {
                    composerFocused = true
                }
            }
            .onChange(of: focusRequest) { _, _ in composerFocused = true }
            .onChange(of: composerFocused) { _, focused in
                if focused { store.noteFocus(.composer, on: selection) }
            }
            .task(id: previewScope) {
                previewedTarget = nil
                preview = nil
                guard let previewScope else { return }
                do {
                    let result = try await store.previewSteer(previewScope.target, on: previewScope.machine)
                    try Task.checkCancellation()
                    preview = result
                    previewedTarget = previewScope.target
                } catch {
                    if !Task.isCancelled {
                        // The fleet still shows which Machines we could contact.
                        previewedTarget = previewScope.target
                    }
                }
            }
            .task(id: composer.steerID) {
                if let id = composer.steerID { await composer.trackSteer(id, from: store) }
            }
        }
    }

    private var steerTarget: WorkSteerTarget? {
        switch selection {
        case .allWork: return nil
        case .work(let id):
            guard let work = store.projection.work(id) else { return nil }
            return WorkSteerTarget(.work(workId: id), title: work.title, machine: nil)
        case .session(let machine, let id):
            return store.projection.session(selection).map {
                WorkSteerTarget(.session(sessionId: id), title: $0.value.title, machine: machine)
            }
        case .workspace:
            return workspaceSession.map { (address, title) in
                WorkSteerTarget(.session(sessionId: address.id), title: title, machine: address.machine)
            }
        }
    }

    private func canSend(_ target: WorkSteerTarget) -> Bool {
        store.canSteer(target.destination, on: target.machine)
    }

    private func submit(_ target: WorkSteerTarget) {
        guard canSend(target) else { return }
        Task { await composer.submit(to: store, delivery: queued ? .afterTurn : .immediate) }
    }

    @ViewBuilder private func targetLine(_ target: WorkSteerTarget) -> some View {
        switch target.destination {
        case .work(let id):
            let reach = store.projection.steerReach(for: id)
            let readers = previewedTarget == .work(workId: id) ? preview?.sessions : nil
            let sessions = readers.map { readers in reach.sessions.filter { report in readers.contains { $0.session == report.value.id } } }
                ?? reach.sessions
            let groups = Dictionary(grouping: sessions, by: \.machine)
            let scope = groups.map { machine, sessions in
                "\(store.machineName(machine)) (\(sessions.count))"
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
                        "\(workMachineName(machine)) (\(machine.id.map(store.machineFreshness) ?? "awaiting report"))"
                    }
                    Text("·").font(Typography.meta).foregroundStyle(palette.textTertiary)
                    Text("Cannot confirm \(unknown.joined(separator: " · "))")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textTertiary)
                }
            }
        case .session(let id):
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Steer · \(target.title)").font(Typography.textStrong)
                if let machine = target.machine {
                    Text("\(store.machineName(machine)) · \(store.machineFreshness(machine))").help(id)
                }
            }
            .foregroundStyle(palette.textSecondary)
        }
    }

    private struct PreviewScope: Equatable {
        let target: SteerTarget
        let machine: String?
        let sessions: [String]
    }

    private func previewSessions(for target: SteerTarget) -> [String] {
        switch target {
        case .work(let id):
            return store.projection.steerReach(for: id).sessions.map(\.value.id).sorted()
        case .session(let id): return [id]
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
