import SwiftUI

struct ChatComposerView: View {
    @Bindable var model: SessionChatModel
    let isReadOnly: Bool
    let steer: SessionChatModel.Steer

    @Environment(\.palette) private var palette
    @FocusState private var messageFocused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if !model.submissions.isEmpty {
                ViewThatFits(in: .vertical) {
                    VStack(alignment: .leading, spacing: Spacing.sm) { receipts }
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: Spacing.sm) { receipts }
                    }
                }
                .frame(maxHeight: Spacing.xxxl * 4, alignment: .top)
            }
            if isReadOnly {
                Text("Ended · read-only")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            } else {
                composer
            }
        }
        .padding(Spacing.md)
        .background(palette.surfaceMuted)
    }

    private var composer: some View {
        Group {
            Text("Steer Session")
                .font(Typography.textStrong)
                .accessibilityAddTraits(.isHeader)
            TextField("Message", text: $model.draft, axis: .vertical)
                .textFieldStyle(.plain)
                .font(Typography.text)
                .lineLimit(2...5)
                .focused($messageFocused)
                .onKeyPress(.upArrow) { model.recallLastPrompt() ? .handled : .ignored }
                .padding(Spacing.sm)
                .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                .overlay {
                    RoundedRectangle(cornerRadius: CornerRadius.control)
                        .strokeBorder(messageFocused ? palette.keyboardFocus : palette.borderStrong)
                        .allowsHitTesting(false)
                }
            HStack(spacing: 0) {
                Spacer(minLength: 0)
                Button(model.submitLabel) { Task { await model.submit(using: steer) } }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(!model.canSubmit)
            }
        }
    }

    private var receipts: some View {
        ForEach(model.submissions.reversed()) { submission in
            receipt(submission)
        }
    }

    private func receipt(_ submission: SessionChatModel.Submission) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: submission.body)
                .font(Typography.text)
                .lineLimit(2)
                .textSelection(.enabled)
            switch submission.state {
            case .submitting:
                Text("Submitting")
                    .foregroundStyle(palette.textSecondary)
            case .saved(let receipt):
                Text(verbatim: receipt.steerID)
                    .font(Typography.mono)
                    .foregroundStyle(palette.textSecondary)
                    .textSelection(.enabled)
                Text(verbatim: receipt.sentence)
                    .foregroundStyle(palette.textSecondary)
            case .unconfirmed(let reason):
                Text("Delivery unconfirmed")
                    .foregroundStyle(palette.warning)
                Text(verbatim: reason)
                    .foregroundStyle(palette.textSecondary)
            case .failed(let reason):
                Text("Steer failed")
                    .foregroundStyle(palette.failure)
                Text(verbatim: reason)
                    .foregroundStyle(palette.textSecondary)
            }
            if submission.state != .submitting {
                HStack(spacing: Spacing.sm) {
                    if !isReadOnly, case .unconfirmed = submission.state {
                        Button("Resend") { Task { await model.resend(submission.id, using: steer) } }
                            .buttonStyle(LoopflowButtonStyle())
                            .disabled(!model.canResend(submission))
                    }
                    Button("Dismiss") { model.dismiss(submission.id) }
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
        }
        .font(Typography.meta)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(Spacing.sm)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.row))
    }
}
