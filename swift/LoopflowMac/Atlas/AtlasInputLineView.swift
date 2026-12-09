import Loopflow
import SwiftUI

enum AtlasInputTarget: Equatable {
    case checkpoint(work: WorkId, machine: String, stop: Checkpoint)
    case steer(SteerTarget, title: String, machine: String?)
}

@MainActor @Observable
final class AtlasComposer {
    struct PendingDrop: Equatable {
        let session: AtlasTreeProjection.SessionAddress?
        let text: String
    }

    private let send = ReplySend()
    private(set) var draftTarget: AtlasInputTarget?
    private(set) var draft = ""
    private(set) var savedSteer: SteerReceipt?
    private var steerMachine: String?
    private var retracting = false
    private var heldReply: (text: String, target: AtlasInputTarget)?
    private(set) var pendingDrop: PendingDrop?
    @ObservationIgnored private var chatHost: (id: UUID, session: AtlasTreeProjection.SessionAddress)?
    var chatDropSession: AtlasTreeProjection.SessionAddress? { chatHost?.session }
    @ObservationIgnored private var draftWriter: (@MainActor (String) async -> Void)?
    @ObservationIgnored private var scheduledDraft: Task<Void, Never>?
    @ObservationIgnored private var savingDraft: Task<Void, Never>?

    var receipt: ReplySend.Receipt? { send.receipt }
    var busy: Bool { send.isSending || retracting }
    var hasDraft: Bool { !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var steer: Steer? {
        if case .steer(let steer) = receipt { return steer }
        return nil
    }

    func edit(_ value: String, to target: AtlasInputTarget) {
        if draftTarget == nil { draftTarget = target }
        draft = value
        if let pendingDrop { self.pendingDrop = PendingDrop(session: pendingDrop.session, text: value) }
        if value.isEmpty { clear() }
        else { syncStagedDraft(value) }
    }

    func clear() {
        syncStagedDraft("")
        resetStagedDraft()
    }

    private func resetStagedDraft() {
        draftWriter = nil
        pendingDrop = nil
        draft = heldReply?.text ?? ""
        draftTarget = heldReply?.target
        heldReply = nil
    }

    func stage(_ text: String, to target: AtlasInputTarget, session: AtlasTreeProjection.SessionAddress?,
               write: (@MainActor (String) async -> Void)?) throws {
        let replacesReply: Bool = if case .checkpoint = draftTarget { true } else { false }
        let staged = replacesReply || !hasDraft ? text : draft + "\n\n" + text
        guard staged.utf8.count <= AtlasDrop.textLimit else { throw AtlasDrop.Failure.tooLarge }
        if replacesReply, let draftTarget { heldReply = (draft, draftTarget) }
        if replacesReply || draftTarget == nil { draftTarget = target }
        draftWriter = draftWriter ?? write
        draft = staged
        pendingDrop = PendingDrop(session: pendingDrop?.session ?? session, text: staged)
        syncStagedDraft(staged, delay: .zero)
    }

    func consumePendingDrop(into model: SessionChatModel, at address: AtlasTreeProjection.SessionAddress,
                            beside checkpoint: Checkpoint? = nil) async {
        guard let pendingDrop, pendingDrop.session == nil || pendingDrop.session == address, !busy else { return }
        // Finish a write already handed off before Chat continuity becomes the writer.
        await savingDraft?.value
        guard !Task.isCancelled, self.pendingDrop == pendingDrop, !busy else { return }
        scheduledDraft?.cancel()
        resetStagedDraft()
        model.stageDraft(pendingDrop.text, beside: checkpoint)
    }

    func offerChatDropTarget(_ address: AtlasTreeProjection.SessionAddress?, host: UUID) {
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

    func submit(to store: AtlasStore, afterTurn: AtlasInputTarget? = nil) async {
        guard !busy, let draftTarget, hasDraft else { return }
        let target = afterTurn ?? draftTarget
        let text = draft
        let restore = await send.send(text, notices: store.notices) { requestID in
            switch target {
            case .checkpoint(let work, let machine, let stop):
                let request = CheckpointReplyRequest(runStepId: stop.runStepId, generation: stop.generation, value: text)
                let answer = try await store.reply(request, work: work, machine: machine, requestID: requestID)
                savedSteer = nil
                return .checkpoint(answer)
            case .steer(let target, _, let machine):
                let delivery: SteerDeliveryMode = afterTurn == nil ? .immediate : .afterTurn
                let saved = try await store.sendSteer(text, to: target, on: machine, delivery: delivery, requestID: requestID)
                steerMachine = machine ?? (saved.delivery.reached == .owner ? saved.delivery.runsOn?.id : nil)
                savedSteer = saved
                return .saved(saved)
            }
        }
        // Keep a newer drop if it arrived while this draft was being sent.
        if !restore, self.draftTarget == draftTarget {
            if draft == text { clear() }
            else if draft.hasPrefix(text + "\n\n") { edit(String(draft.dropFirst(text.count + 2)), to: draftTarget) }
        } else if !restore, heldReply?.target == draftTarget, heldReply?.text == text {
            heldReply = nil
        }
    }

    func trackSteer(_ id: String, from store: AtlasStore) async {
        do {
            for try await update in await store.observeSteer(id, on: steerMachine) {
                guard !Task.isCancelled, savedSteer?.steerID == id else { return }
                send.update(update)
            }
        } catch {
            if !Task.isCancelled { store.notices.post(Notice(error.localizedDescription)) }
        }
    }

    func retract(through store: AtlasStore) async {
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

struct AtlasInputLineView: View {
    let store: AtlasStore
    let selection: AtlasSelection
    var workspaceSession: (AtlasTreeProjection.SessionAddress, String)? = nil

    @Environment(\.palette) private var palette
    @FocusState private var composerFocused: Bool
    @State private var steerOverride: AtlasInputTarget?
    @State private var preview: SteerReaders?
    @State private var previewedTarget: SteerTarget?

    private var composer: AtlasComposer { store.composer(for: selection) }

    var body: some View {
        let checkpoint = checkpointTarget
        let steer = steerTarget
        let defaultTarget = checkpoint.flatMap { $0 == steerOverride ? nil : $0 } ?? steer
        let target = composer.draftTarget ?? defaultTarget
        let previewScope = target.flatMap { target -> PreviewScope? in
            guard case .steer(let destination, _, let machine) = target else { return nil }
            return PreviewScope(target: destination, machine: machine, sessions: previewSessions(for: destination))
        }
        if target != nil || composer.receipt != nil {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Rectangle().fill(palette.stageEdge).frame(height: 1)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    AtlasCommandSlipView(store: store)
                    if let target {
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                            targetLine(target)
                            Spacer(minLength: 0)
                            if let checkpoint, steer != nil, composer.draftTarget == nil {
                                if case .checkpoint = target {
                                    Button("Steer instead") { steerOverride = checkpoint }
                                        .buttonStyle(LoopflowButtonStyle(.quiet))
                                } else {
                                    Button("Answer Checkpoint") { steerOverride = nil }
                                        .buttonStyle(LoopflowButtonStyle(.quiet))
                                }
                            }
                            if composer.draftTarget != nil, composer.draftTarget != defaultTarget {
                                Button("Clear draft") { composer.clear() }
                                    .buttonStyle(LoopflowButtonStyle(.quiet))
                            }
                        }
                        .font(Typography.meta)
                        HStack(spacing: Spacing.sm) {
                            field(for: target)
                                .disabled(composer.busy)
                            Button(actionLabel(target)) { Task { await composer.submit(to: store) } }
                                .buttonStyle(LoopflowButtonStyle())
                                .disabled(composer.busy || !composer.hasDraft || !canSend(target))
                            if let afterTurn = afterTurnTarget(for: target) {
                                Button("Queue") { Task { await composer.submit(to: store, afterTurn: afterTurn) } }
                                    .buttonStyle(LoopflowButtonStyle())
                                    .keyboardShortcut(.return, modifiers: .command)
                                    .help("Send to \(afterTurn.steerTitle) after its turn (⌘Enter)")
                                    .disabled(composer.busy || !composer.hasDraft || !canSend(afterTurn))
                            }
                        }
                    }
                    if let receipt = composer.receipt {
                        AtlasInputReceiptView(receipt: receipt, canRetract: !composer.busy) {
                            Task { await composer.retract(through: store) }
                        }
                    }
                }
                .padding(.horizontal, Spacing.xxl)
                .padding(.vertical, Spacing.sm)
            }
            .background(palette.commandBarBase)
            .onChange(of: store.navigationGeneration, initial: true) { _, _ in
                if store.canvas.selection == selection, store.restoringVisit.focus == .composer {
                    composerFocused = true
                }
            }
            .onChange(of: composerFocused) { _, focused in
                if focused { store.noteFocus(.composer, on: .page(selection)) }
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
            .task(id: composer.savedSteer?.steerID) {
                if let id = composer.savedSteer?.steerID { await composer.trackSteer(id, from: store) }
            }
        }
    }

    private var checkpointTarget: AtlasInputTarget? {
        guard case .work(let work) = selection, let report = store.projection.checkpoint(for: work) else { return nil }
        return .checkpoint(work: work, machine: report.machine, stop: report.value)
    }

    private var steerTarget: AtlasInputTarget? {
        switch selection {
        case .work(let id):
            guard let work = store.projection.work(id) else { return nil }
            return .steer(.work(workId: id), title: work.title, machine: nil)
        case .session(let machine, let id):
            return store.projection.session(selection).map {
                .steer(.session(sessionId: id), title: $0.value.title, machine: machine)
            }
        case .workspace:
            return workspaceSession.map { (address, title) in
                .steer(.session(sessionId: address.id), title: title, machine: address.machine)
            }
        }
    }

    private func canSend(_ target: AtlasInputTarget) -> Bool {
        switch target {
        case .checkpoint(_, let machine, _): store.isLive(machine)
        case .steer(let steer, _, let machine): store.canSteer(steer, on: machine)
        }
    }

    @ViewBuilder private func targetLine(_ target: AtlasInputTarget) -> some View {
        switch target {
        case .checkpoint(_, let machine, let stop):
            Text("Checkpoint · \(stop.question)").font(Typography.textStrong)
            Text("\(store.machineName(machine)) · \(store.machineFreshness(machine))")
                .foregroundStyle(palette.textSecondary)
        case .steer(.work(let id), let title, _):
            let reach = store.projection.steerReach(for: id)
            let readers = previewedTarget == .work(workId: id) ? preview?.sessions : nil
            let sessions = readers.map { readers in reach.sessions.filter { report in readers.contains { $0.session == report.value.id } } }
                ?? reach.sessions
            let groups = Dictionary(grouping: sessions, by: \.machine)
            let scope = groups.map { machine, sessions in
                "\(store.machineName(machine)) (\(sessions.count))"
            }.sorted()
            HStack(spacing: Spacing.xs) {
                Text("Steer \(title)").font(Typography.meta).foregroundStyle(palette.textSecondary)
                if !scope.isEmpty {
                    Text("·").font(Typography.meta).foregroundStyle(palette.textTertiary)
                    Text(scope.joined(separator: " · "))
                        .font(Typography.meta)
                        .foregroundStyle(palette.textTertiary)
                        .help(sessions.map { "\($0.value.title) · \($0.label)" }.joined(separator: "\n"))
                }
                if !reach.unconfirmedMachines.isEmpty {
                    let unknown = reach.unconfirmedMachines.map { machine in
                        "\(atlasMachineName(machine)) (\(machine.id.map(store.machineFreshness) ?? "awaiting report"))"
                    }
                    Text("·").font(Typography.meta).foregroundStyle(palette.textTertiary)
                    Text("Cannot confirm \(unknown.joined(separator: " · "))")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textTertiary)
                }
            }
        case .steer(.session(let id), let title, let machine):
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Steer · \(title)").font(Typography.textStrong)
                if let machine {
                    Text("\(store.machineName(machine)) · \(store.machineFreshness(machine))").help(id)
                }
            }
            .foregroundStyle(palette.textSecondary)
        }
    }

    @ViewBuilder private func field(for target: AtlasInputTarget) -> some View {
        let value = Binding(get: { composer.draft }, set: { composer.edit($0, to: target) })
        if case .checkpoint(_, _, let stop) = target {
            HStack(spacing: Spacing.xs) {
                ForEach(Array(stop.options.enumerated()), id: \.element.value) { index, option in
                    let key = checkpointOptionKey(at: index)
                    let prefix = key.map { "\($0.character) " } ?? ""
                    let button = Button {
                        value.wrappedValue = option.value
                    } label: {
                        Text(prefix + option.label)
                            .foregroundStyle(value.wrappedValue == option.value ? palette.accentInk : palette.text)
                    }
                    .buttonStyle(LoopflowButtonStyle())
                    if let key, index == 0 {
                        button.keyboardShortcut(key, modifiers: []).focused($composerFocused)
                    } else if let key {
                        button.keyboardShortcut(key, modifiers: [])
                    } else {
                        button
                    }
                }
            }
            .disabled(!canSend(target))
        } else {
            InputField("Write a Steer…", text: value) {
                if canSend(target) { Task { await composer.submit(to: store) } }
            }
            .focused($composerFocused)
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

    private func afterTurnTarget(for target: AtlasInputTarget) -> AtlasInputTarget? {
        switch target {
        case .checkpoint: return nil
        case .steer(.session, _, _): return target
        case .steer(.work(let work), _, _):
            guard previewedTarget == .work(workId: work), let preview else { return nil }
            let sessions = store.projection.steerReach(for: work).sessions.filter { report in
                preview.sessions.contains { $0.session == report.value.id }
            }
            let reader = sessions.first { $0.value.id == workspaceSession?.0.id && $0.machine == workspaceSession?.0.machine }
                ?? (sessions.count == 1 ? sessions.first : nil)
            guard let reader else { return nil }
            return .steer(.session(sessionId: reader.value.id), title: reader.value.title, machine: reader.machine)
        }
    }

    private func actionLabel(_ target: AtlasInputTarget) -> String {
        if case .checkpoint = target { return "Answer" }
        return "Steer"
    }
}

struct AtlasInputReceiptView: View {
    let receipt: ReplySend.Receipt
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
            case .checkpoint(.accepted(let answer)):
                Text("Accepted · \(answer.answeredValue)")
            case .checkpoint(.alreadyAnswered(let answer)):
                Text("Already answered · \(answer.answeredValue) by \(answer.answeredBy.answerer) from \(answer.answeredFrom)")
            case .recorded(let answer):
                Text("Recorded answer · \(answer.answeredValue)")
            case .noLongerWaiting:
                Text("This checkpoint is no longer waiting.")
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

private extension AtlasInputTarget {
    var steerTitle: String {
        if case .steer(_, let title, _) = self { return title }
        return ""
    }
}

extension CheckpointParty {
    /// Who answered, as the person reading it would say it.
    var answerer: String {
        switch self {
        case .person: "you"
        case let .session(sessionId): "Session \(sessionId)"
        }
    }
}
