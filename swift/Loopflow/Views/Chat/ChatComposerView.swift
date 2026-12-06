import SwiftUI

struct ChatComposerView: View {
    @Bindable var model: SessionChatModel
    let steer: SessionChatModel.Steer
    let messageFocused: FocusState<Bool>.Binding
    let jumpToQuote: (ChatItemKey) -> Void

    @Environment(\.palette) private var palette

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
            Text("Steer Session")
                .font(Typography.textStrong)
                .accessibilityAddTraits(.isHeader)
            if model.stash != nil || !model.composerDraft.attachments.isEmpty {
                attachments
            }
            TextField("Message", text: $model.draft, axis: .vertical)
                .textFieldStyle(.plain)
                .font(Typography.text)
                .lineLimit(2...5)
                .focused(messageFocused)
                .onKeyPress(.upArrow) { model.recallLastPrompt() ? .handled : .ignored }
                .padding(Spacing.sm)
                .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                .overlay {
                    RoundedRectangle(cornerRadius: CornerRadius.control)
                        .strokeBorder(messageFocused.wrappedValue ? palette.keyboardFocus : palette.borderStrong)
                        .allowsHitTesting(false)
                }
            HStack(spacing: 0) {
                Spacer(minLength: 0)
                Button(model.submitLabel) { Task { await model.submit(using: steer) } }
                    .buttonStyle(LoopflowButtonStyle(.accent))
                    .disabled(!model.canSubmit)
            }
        }
        .padding(Spacing.md)
        .background(palette.surfaceMuted)
    }

    private var attachments: some View {
        ScrollView(.horizontal) {
            HStack(spacing: Spacing.xs) {
                if model.stash != nil {
                    Button("Restore stash", action: model.toggleStash)
                        .buttonStyle(LoopflowButtonStyle())
                }
                ForEach(Array(model.composerDraft.attachments.enumerated()), id: \.offset) { index, attachment in
                    ChatAttachmentChip(
                        attachment: attachment, canJumpToQuote: model.canJumpToQuote, jumpToQuote: jumpToQuote,
                        remove: { model.removeAttachment(at: index) }
                    )
                }
            }
        }
        .scrollIndicators(.hidden)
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
                    if case .unconfirmed = submission.state {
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

private struct ChatAttachmentChip: View {
    let attachment: ChatAttachment
    let canJumpToQuote: (ChatItemKey) -> Bool
    let jumpToQuote: (ChatItemKey) -> Void
    let remove: () -> Void

    @Environment(\.palette) private var palette
    @State private var showingOutput = false

    var body: some View {
        HStack(spacing: Spacing.xs) {
            switch attachment {
            case .shell(let command, _, let code, _):
                Button { showingOutput = true } label: {
                    Text(verbatim: "\(command) · Exit \(code)").font(Typography.mono)
                        .lineLimit(1)
                }
                .popover(isPresented: $showingOutput) {
                    ScrollView {
                        Text(verbatim: attachment.wire)
                            .font(Typography.mono)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(Spacing.md)
                    }
                    .frame(idealWidth: 360, idealHeight: 200)
                }
            case .quote(let text, let source):
                let title = text.split(whereSeparator: \.isNewline).first.map { String($0.prefix(48)) } ?? "Quote"
                if canJumpToQuote(source) {
                    Button(title) { jumpToQuote(source) }
                        .accessibilityLabel("Jump to quote: \(title)")
                } else {
                    Text(verbatim: title)
                }
            case .paste(let text):
                Text("Paste · \(text.utf8.count.formatted()) bytes").monospacedDigit()
            }
            Button(action: remove) {
                Image(systemName: "xmark").accessibilityHidden(true)
            }
            .accessibilityLabel("Remove attachment")
        }
        .font(Typography.meta)
        .lineLimit(1)
        .buttonStyle(.plain)
        .padding(.horizontal, Spacing.sm)
        .frame(maxWidth: 240, minHeight: HitTarget.control)
        .background(palette.surface, in: RoundedRectangle(cornerRadius: CornerRadius.control))
        .overlay { RoundedRectangle(cornerRadius: CornerRadius.control).strokeBorder(palette.border) }
    }
}
