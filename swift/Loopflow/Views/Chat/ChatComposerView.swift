import SwiftUI

struct ChatComposerView: View {
    @Bindable var model: SessionChatModel
    let isReadOnly: Bool
    let actions: SessionChatActions
    let jumpToQuote: (ChatItemKey) -> Void
    var canSend = true

    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if !isReadOnly, let draft = model.remoteDraft {
                ChatDraftStrip(model: model, draft: draft)
                    .id(draft.holder.id)
            }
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
                if model.stash != nil || !model.composerDraft.attachments.isEmpty {
                    attachments
                }
                #if os(iOS)
                ChatComposerControls(model: model, actions: actions, canSend: canSend)
                #else
                ChatComposerControls(model: model, actions: actions)
                #endif
            }
        }
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, isReadOnly ? Spacing.md : Spacing.xxs)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.background)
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
                Text(verbatim: submission.delivery.pendingLabel)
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
                        Button("Resend") { Task { await model.resend(submission.id, using: actions.steer) } }
                            .buttonStyle(LoopflowButtonStyle())
                            .disabled(!canSend || !model.canResend(submission))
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

private struct ChatDraftStrip: View {
    let model: SessionChatModel
    let draft: SessionDraft

    @Environment(\.palette) private var palette
    @State private var confirmingReplacement = false

    var body: some View {
        HStack(spacing: Spacing.sm) {
            Text("\(draft.holder.device) is drafting (\(draft.charCount) chars)")
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
            Spacer(minLength: 0)
            Button("Continue here") {
                if model.draft.isEmpty {
                    claim()
                } else {
                    confirmingReplacement = true
                }
            }
            .buttonStyle(LoopflowButtonStyle())
            .disabled(model.continuityController?.isTransferring == true)
            .fixedSize()
        }
        .alert("Replace the text in this composer?", isPresented: $confirmingReplacement) {
            Button("Cancel", role: .cancel) {}
            Button("Replace text", role: .destructive, action: claim)
        } message: {
            Text("The draft from \(draft.holder.device) will replace the text here. Attachments and stashed drafts stay here.")
        }
    }

    private func claim() {
        Task { await model.claimDraft(from: draft.holder) }
    }
}

struct ChatComposerField<Input: View>: View {
    let title: String
    let enabled: Bool
    let focused: Bool
    let submit: () -> Void
    var shortcut: KeyboardShortcut?
    @ViewBuilder let input: () -> Input
    @Environment(\.palette) private var palette

    var body: some View {
        let outline = RoundedRectangle(cornerRadius: CornerRadius.control)
        HStack(alignment: .bottom, spacing: Spacing.xs) {
            input()
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(title, action: submit)
                .buttonStyle(LoopflowButtonStyle(.accent))
                .fixedSize(horizontal: true, vertical: false)
                .keyboardShortcut(shortcut)
                .disabled(!enabled)
                .padding([.bottom, .trailing], Spacing.xs)
        }
        .frame(minHeight: HitTarget.touch)
        .background(palette.surface, in: outline)
        .overlay {
            outline.strokeBorder(focused ? palette.keyboardFocus : palette.borderStrong)
                .allowsHitTesting(false)
        }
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
