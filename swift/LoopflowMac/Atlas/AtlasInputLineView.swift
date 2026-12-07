import Loopflow
import SwiftUI

enum AtlasInputTarget: Equatable {
    case checkpoint(machine: String, stop: Checkpoint)
    case steer(SteerTarget, title: String, machine: String?)
}

@MainActor @Observable
final class AtlasComposer {
    enum Receipt {
        case checkpoint(CheckpointReplyResult)
        case steer(AtlasSteerReceipt)
    }

    private(set) var draftTarget: AtlasInputTarget?
    private(set) var draft = ""
    private(set) var receipt: Receipt?
    private(set) var busy = false
    private(set) var error: String?

    var steer: Steer? { steerReceipt?.steer }

    var steerReceipt: AtlasSteerReceipt? {
        if case .steer(let receipt) = receipt { return receipt }
        return nil
    }

    func edit(_ value: String, to target: AtlasInputTarget) {
        if draftTarget == nil { draftTarget = target }
        draft = value
        if value.isEmpty { draftTarget = nil }
    }

    func clear() {
        draft = ""
        draftTarget = nil
        error = nil
    }

    func submit(to store: AtlasStore) async {
        guard !busy, let draftTarget, !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        await perform {
            switch draftTarget {
            case .checkpoint(let machine, let stop):
                let request = CheckpointReplyRequest(runStepId: stop.runStepId, generation: stop.generation, value: draft)
                receipt = .checkpoint(try await store.reply(request, on: machine))
            case .steer(let target, _, let machine):
                receipt = .steer(try await store.sendSteer(draft, to: target, on: machine))
            }
            clear()
        }
    }

    func trackSteer(_ tracked: AtlasSteerReceipt, from store: AtlasStore) async {
        for await update in await store.observeSteer(tracked) {
            guard !Task.isCancelled, let current = steerReceipt,
                  current.machine == tracked.machine, current.steer.id == tracked.steer.id else { return }
            // The retract reply can arrive ahead of a buffered feed update.
            if current.steer.retractedAt == nil || update.retractedAt != nil {
                receipt = .steer(AtlasSteerReceipt(machine: tracked.machine, steer: update))
            }
        }
    }

    func retract(through store: AtlasStore) async {
        guard !busy, let steerReceipt, steerReceipt.steer.retractable, steerReceipt.steer.retractedAt == nil else { return }
        await perform { receipt = .steer(try await store.retractSteer(steerReceipt)) }
    }

    private func perform(_ action: () async throws -> Void) async {
        busy = true
        error = nil
        defer { busy = false }
        do { try await action() }
        catch { self.error = error.localizedDescription }
    }
}

struct AtlasInputLineView: View {
    let store: AtlasStore
    let selection: AtlasSelection
    var workspaceSession: (AtlasTreeProjection.SessionAddress, String)? = nil

    @Environment(\.palette) private var palette
    @State private var composer = AtlasComposer()
    @State private var steerOverride: AtlasInputTarget?

    var body: some View {
        let checkpoint = checkpointTarget
        let steer = steerTarget
        let defaultTarget = checkpoint.flatMap { $0 == steerOverride ? nil : $0 } ?? steer
        let target = composer.draftTarget ?? defaultTarget
        if target != nil || composer.receipt != nil || composer.error != nil {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Rectangle().fill(palette.border).frame(height: 1)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if let target {
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                            targetLine(target)
                            Spacer(minLength: 0)
                            if let checkpoint, steer != nil, composer.draftTarget == nil {
                                if case .checkpoint = target {
                                    Button("Steer instead") { steerOverride = checkpoint }
                                } else {
                                    Button("Answer Checkpoint") { steerOverride = nil }
                                }
                            }
                            if composer.draftTarget != nil, composer.draftTarget != defaultTarget {
                                Button("Clear draft") { composer.clear() }
                            }
                        }
                        .font(Typography.meta)
                        .buttonStyle(.borderless)
                        HStack(spacing: Spacing.sm) {
                            field(for: target)
                                .disabled(composer.busy)
                            Button(actionLabel(target)) { Task { await composer.submit(to: store) } }
                                .buttonStyle(LoopflowButtonStyle())
                                .disabled(composer.busy || composer.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                    || !canSend(target))
                        }
                    }
                    if let receipt = composer.receipt {
                        AtlasInputReceiptView(receipt: receipt, canRetract: !composer.busy) {
                            Task { await composer.retract(through: store) }
                        }
                    }
                    if let error = composer.error {
                        Text(error).font(Typography.meta).foregroundStyle(palette.accentInk)
                    }
                }
                .padding(.horizontal, Spacing.xxl)
                .padding(.vertical, Spacing.sm)
            }
            .background(palette.surface)
            .task(id: composer.steerReceipt.map { [$0.machine, $0.steer.id] }) {
                if let receipt = composer.steerReceipt { await composer.trackSteer(receipt, from: store) }
            }
        }
    }

    private var checkpointTarget: AtlasInputTarget? {
        guard case .work(let work) = selection, let report = store.projection.checkpoint(for: work),
              let machine = report.machine.id else { return nil }
        return .checkpoint(machine: machine, stop: report.value)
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
        case .checkpoint(let machine, _): store.isLive(machine)
        case .steer(let steer, _, let machine): store.canSteer(steer, on: machine)
        }
    }

    @ViewBuilder private func targetLine(_ target: AtlasInputTarget) -> some View {
        switch target {
        case .checkpoint(let machine, let stop):
            Text("Checkpoint · \(stop.question)").font(Typography.textStrong)
            Text("\(store.machineName(machine)) · \(store.machineFreshness(machine))")
                .foregroundStyle(palette.textSecondary)
        case .steer(.work(let id), let title, _):
            let reach = store.projection.steerReach(for: id)
            let groups = Dictionary(grouping: reach.sessions, by: \.machine)
            let scope = groups.map { machine, sessions in
                "\(atlasMachineName(machine)) (\(sessions.count))"
            }.sorted()
            VStack(alignment: .leading, spacing: Spacing.xxs) {
                Text("Steer · \(title) and its subtree").font(Typography.textStrong)
                Text(scope.isEmpty ? "No live Sessions confirmed" : scope.joined(separator: " · "))
                    .help(reach.sessions.map { "\($0.value.title) · \(atlasMachineName($0.machine))" }.joined(separator: "\n"))
                if !reach.unconfirmedMachines.isEmpty {
                    let unknown = reach.unconfirmedMachines.map { machine in
                        "\(atlasMachineName(machine)) (\(machine.id.map(store.machineFreshness) ?? "awaiting report"))"
                    }
                    Text("Cannot confirm \(unknown.joined(separator: " · "))")
                }
            }
            .foregroundStyle(palette.textSecondary)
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
        if case .checkpoint(_, let stop) = target, !stop.options.isEmpty {
            Picker("Answer", selection: value) {
                Text("Choose an answer…").tag("")
                ForEach(stop.options, id: \.value) { Text($0.label).tag($0.value) }
            }
            .labelsHidden()
        } else {
            let prompt = actionLabel(target) == "Answer" ? "Write an answer…" : "Write a Steer…"
            TextField(actionLabel(target), text: value, prompt: Text(prompt))
                .textFieldStyle(.roundedBorder)
                .onSubmit { if canSend(target) { Task { await composer.submit(to: store) } } }
        }
    }

    private func actionLabel(_ target: AtlasInputTarget) -> String {
        if case .checkpoint = target { return "Answer" }
        return "Steer"
    }
}

struct AtlasInputReceiptView: View {
    let receipt: AtlasComposer.Receipt
    let canRetract: Bool
    let retract: () -> Void
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            switch receipt {
            case .checkpoint(.accepted(let answer)):
                Text("Accepted · \(answer.answeredValue)")
            case .checkpoint(.alreadyAnswered(let answer)):
                Text("Already answered · \(answer.answeredValue) by \(answer.answeredBy.answerer) from \(answer.answeredFrom)")
            case .steer(let receipt):
                let steer = receipt.steer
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

extension CheckpointParty {
    /// Who answered, as the person reading it would say it.
    var answerer: String {
        switch self {
        case .person: "you"
        case let .session(sessionId): "Session \(sessionId)"
        }
    }
}
