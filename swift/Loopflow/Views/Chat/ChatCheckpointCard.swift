import SwiftUI

/// The first nine served options have a single-key shortcut in displayed order.
public func checkpointOptionKey(at index: Int) -> KeyEquivalent? {
    guard (0..<9).contains(index), let digit = String(index + 1).first else { return nil }
    return KeyEquivalent(digit)
}

struct ChatCheckpointCard: View {
    let checkpoint: Checkpoint
    let model: SessionChatModel
    let connected: Bool
    let shortcuts: Bool
    let reply: SessionChatActions.CheckpointReply

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    private var holding: Bool { !connected || model.awaitingFirstLive != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(alignment: .firstTextBaseline) {
                Text(verbatim: "Checkpoint · \(checkpoint.question)").font(Typography.textStrong)
                Spacer(minLength: Spacing.sm)
                Button("Steer instead") {
                    model.steerInstead(of: checkpoint)
                }
                .buttonStyle(.borderless)
                .font(Typography.meta)
            }
            if let held = model.heldCheckpoint {
                HeldCheckpointRow(held: held, cancel: model.cancelHeldCheckpoint)
            } else if model.checkpointSending {
                Text("Sending answer…").font(Typography.meta).foregroundStyle(palette.textSecondary)
            } else {
                #if os(iOS)
                VStack(alignment: .leading, spacing: Spacing.xs) { options }
                #else
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: Spacing.xs) { options }.fixedSize(horizontal: true, vertical: false)
                    VStack(alignment: .leading, spacing: Spacing.xs) { options }
                }
                #endif
            }
        }
        .padding(.horizontal, density.textInset)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .leading) { Rectangle().fill(palette.warning).frame(width: Mark.spine) }
        .accessibilityIdentifier("chat-checkpoint")
    }

    private var options: some View {
        ForEach(Array(checkpoint.options.enumerated()), id: \.element.value) { index, option in
            let key = checkpointOptionKey(at: index)
            let prefix = key.map { "\($0.character) " } ?? ""
            let label = holding ? "Hold answer · \(option.label)" : option.label
            let button = Button(prefix + label) {
                Task { await model.answerCheckpoint(checkpoint, option: option, connected: connected, using: reply) }
            }
            #if os(iOS)
            .buttonStyle(.plain)
            .font(Typography.text)
            .foregroundStyle(palette.text)
            .frame(maxWidth: .infinity, minHeight: HitTarget.touch, alignment: .leading)
            .contentShape(Rectangle())
            #else
            .buttonStyle(LoopflowButtonStyle())
            .overlay(alignment: .bottom) {
                Rectangle().fill(palette.borderStrong).frame(height: Mark.keycapBase)
                    .allowsHitTesting(false)
            }
            #endif
            if shortcuts, let key {
                button.keyboardShortcut(key, modifiers: [])
            } else {
                button
            }
        }
    }
}

struct HeldCheckpointRow: View {
    let held: SessionChatModel.HeldCheckpointAnswer
    let cancel: () -> Void

    @Environment(\.palette) private var palette

    var body: some View {
        HStack {
            Text("Held for generation \(held.request.generation) until Machine answers · \(held.label)")
                .foregroundStyle(palette.textSecondary)
            Button("Cancel", action: cancel).buttonStyle(.borderless)
        }
        .font(Typography.meta)
    }
}
