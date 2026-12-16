import LoopflowDesign
import SwiftUI

struct ChatComposerView: View {
    @Bindable var model: SessionChatModel
    let session: TranscriptSession?
    let actions: SessionChatActions
    let jumpToQuote: (ChatItemKey) -> Void
    var canSend = true
    var readyCheckpoint: WaitingStop?
    var checkpointShortcuts = true
    var stageFocused = true

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var compactSwitcher = true

    private var isReadOnly: Bool { session?.isEndedHeadless == true }

    private var modelSwitcher: HarnessModelSwitcherView? {
        guard let session, let switcher = actions.modelSwitcher else { return nil }
        return HarnessModelSwitcherView(model: model, session: session, switcher: switcher,
                                       connected: canSend && model.awaitingFirstLive == nil, labelStyle: compactSwitcher ? .compact : .full)
    }

    private var openCheckpoint: Checkpoint? {
        guard !isReadOnly, canSend, actions.mobileCheckpoint != nil,
              let checkpoint = model.openReadyCheckpoint(readyCheckpoint),
              !model.isSteeringInstead(of: checkpoint) else { return nil }
        return checkpoint
    }

    var body: some View {
        VStack(spacing: 0) {
            stageSection
            commandBar
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onGeometryChange(for: Bool.self) { $0.size.width < 640 } action: { compactSwitcher = $0 }
    }

    /// Drafts, receipts, notices and the open Checkpoint stay on the Stage above the Command Bar.
    @ViewBuilder private var stageSection: some View {
        let hasMobileReceipt = model.checkpointReply != nil && actions.mobileCheckpoint != nil
        let hasContent = (!isReadOnly && model.remoteDraft != nil) || !model.submissions.isEmpty
            || model.checkpointNotices.current != nil || hasMobileReceipt || isReadOnly
            || openCheckpoint != nil || hasComposerAnnex
        if hasContent {
            VStack(alignment: .leading, spacing: Spacing.xs) {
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
                    .frame(maxHeight: Spacing.xxxl * (model.submissions.contains(where: \.needsRecovery) ? 6 : 4),
                           alignment: .top)
                }
                if let notice = model.checkpointNotices.current {
                    HStack {
                        Text(verbatim: notice.text)
                        Button("Dismiss", action: model.checkpointNotices.dismiss).buttonStyle(.borderless)
                    }
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .padding(.horizontal, Spacing.sm)
                }
                if let reply = model.checkpointReply, let mobile = actions.mobileCheckpoint {
                    MobileCheckpointReceiptView(reply: reply, connected: canSend, notices: model.checkpointNotices, read: mobile.read)
                        .padding(.horizontal, Spacing.sm)
                }
                if isReadOnly {
                    Text("Ended · read-only")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                } else if let checkpoint = openCheckpoint, let target = readyCheckpoint, let mobile = actions.mobileCheckpoint {
                    ChatCheckpointCard(checkpoint: checkpoint, model: model, connected: model.lastReadSucceeded,
                                       shortcuts: checkpointShortcuts && !model.hasReadingOverlay) { option in
                        await model.answerReadyCheckpoint(target, option: option, connected: canSend, using: mobile.submit)
                    }
                } else {
                    composerAnnex
                }
            }
            .padding(.vertical, isReadOnly ? Spacing.md : Spacing.xs)
            .readingColumn(density)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(stageFocused ? palette.stage : Color.clear)
        }
    }

    private var hasComposerAnnex: Bool {
        guard !isReadOnly, openCheckpoint == nil else { return false }
        return !(actions.reviewComments?.items.isEmpty ?? true)
            || !model.composerDraft.attachments.isEmpty || model.switchFeedback != nil
    }

    /// Things that ride with the next message sit on the Stage, above the Command Bar hairline.
    @ViewBuilder private var composerAnnex: some View {
        if let comments = actions.reviewComments, !comments.items.isEmpty {
            Text(verbatim: ReviewComment.message(comments.items))
                .lineLimit(2)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .accessibilityLabel("Goes with your next message")
                .padding(.horizontal, Spacing.sm)
        }
        if !model.composerDraft.attachments.isEmpty {
            attachments
        }
        HarnessModelSwitchFeedback(model: model)
            .padding(.horizontal, Spacing.sm)
    }

    /// The input stays in the pane footer below the transcript and its notices.
    @ViewBuilder private var commandBar: some View {
        if !isReadOnly {
            Composer(focused: stageFocused) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if openCheckpoint == nil {
                        ChatComposerControls(model: model, actions: actions, canSend: canSend, modelSwitcher: modelSwitcher,
                                             canReturnToCheckpoint: canReturnToCheckpoint)
                    }
                }
                .readingColumn(density)
                .padding(.bottom, Spacing.sm)
            }
        }
    }

    private var canReturnToCheckpoint: Bool {
        guard canSend, actions.mobileCheckpoint != nil, let checkpoint = model.openReadyCheckpoint(readyCheckpoint) else { return false }
        return model.isSteeringInstead(of: checkpoint)
    }

    private var attachments: some View {
        ScrollView(.horizontal) {
            HStack(spacing: Spacing.xs) {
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
            if !submission.needsRecovery {
                Text(verbatim: submission.body)
                    .font(Typography.text)
                    .lineLimit(2)
                    .textSelection(.enabled)
            }
            switch submission.state {
            case .held:
                Text("Held until the Machine answers")
                    .foregroundStyle(palette.textSecondary)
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
                    Button(submission.state == .held ? "Cancel" : "Dismiss") { model.dismiss(submission.id) }
                        .buttonStyle(LoopflowButtonStyle())
                }
            }
            if submission.needsRecovery {
                Text(verbatim: submission.body)
                    .font(Typography.text)
                    .lineLimit(nil)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }
        }
        .font(Typography.meta)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, Spacing.sm)
    }
}

private extension SessionChatModel.Submission {
    var needsRecovery: Bool {
        switch state {
        case .failed, .unconfirmed: true
        case .held, .submitting, .saved: false
        }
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

extension UserDefaults {
    public static let chatBusySendModeKey = "chatBusySendMode"
}

struct ChatComposerCard<Input: View>: View {
    let model: SessionChatModel
    let actions: SessionChatActions
    let title: String
    let enabled: Bool
    let focused: Bool
    let insert: (String) -> Void
    let submit: () -> Void
    var delivery: Binding<SteerDeliveryMode>?
    var symbol = "arrow.up"
    var modelSwitcher: HarnessModelSwitcherView?
    var stashShortcut: String?
    var canReturnToCheckpoint = false
    var showsShellFeedback = false
    @ViewBuilder let input: () -> Input
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density

    var body: some View {
        let outline = RoundedRectangle(cornerRadius: CornerRadius.container)
        VStack(alignment: .leading, spacing: 0) {
            input()
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, density.textInset)
            HStack(spacing: Spacing.xs) {
                insertMenu
                Spacer(minLength: 0)
                feedback
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .multilineTextAlignment(.trailing)
                modelSwitcher
                if let delivery { deliveryPicker(delivery) }
                Button(action: submit) {
                    if title == "Hold" { Text("Hold").padding(.horizontal, Spacing.xs) }
                    else { Label(title, systemImage: symbol).labelStyle(.iconOnly) }
                }
                .buttonStyle(SubmitStyle(target: buttonTarget))
                .disabled(!enabled)
            }
            .padding(.horizontal, Spacing.xs)
        }
        .padding(.vertical, Spacing.xs)
        .background(palette.stage, in: outline)
        .overlay {
            outline.strokeBorder(focused ? palette.keyboardFocus : palette.borderStrong)
                .allowsHitTesting(false)
        }
    }

    @ViewBuilder
    private var feedback: some View {
        if showsShellFeedback && model.isRunningShell {
            Text("Running command…")
        } else if model.isAttachingImage {
            Text("Attaching image…")
        } else if let imageError = model.imageError {
            Text(verbatim: imageError).foregroundStyle(palette.failure)
        } else if showsShellFeedback && model.shellCommand != nil {
            if actions.runShell == nil {
                Text(verbatim: actions.shellUnavailable)
            } else if let error = model.shellError {
                Text(verbatim: error).foregroundStyle(palette.failure)
            }
        }
    }

    private var insertMenu: some View {
        Menu {
            if canReturnToCheckpoint {
                Button("Answer Checkpoint") { model.steerInstead(of: nil) }
            }
            Button("@ File") { insert("@") }
            Button("# Work") { insert("#") }
            Button("$ Skill") { insert("$") }
            if actions.runShell != nil {
                Button("! Local shell") { insert("!") }
                    .disabled(!model.draft.isEmpty)
            }
            if let restoreStash = model.restoreStash {
                let title = stashShortcut.map { "Restore stash (\($0))" } ?? "Restore stash"
                Button(title, action: restoreStash)
            }
            ChatHandoffButton(model: model)
        } label: {
            Label("Insert", systemImage: "plus")
                .labelStyle(.iconOnly)
                .font(Typography.meta)
                .foregroundStyle(palette.textSecondary)
                .frame(width: buttonTarget, height: buttonTarget)
                .contentShape(Rectangle())
        }
        #if os(macOS)
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        #else
        .buttonStyle(.plain)
        #endif
        .fixedSize()
        .help("Insert")
    }

    private func deliveryPicker(_ delivery: Binding<SteerDeliveryMode>) -> some View {
        HStack(spacing: 0) {
            ForEach(SteerDeliveryMode.allCases, id: \.self) { mode in
                let selected = delivery.wrappedValue == mode
                Button { delivery.wrappedValue = mode } label: {
                    Text(verbatim: mode.label)
                        .font(Typography.meta)
                        .padding(.horizontal, Spacing.sm)
                        .frame(minWidth: buttonTarget, minHeight: buttonTarget)
                        .tabSelection(selected, palette: palette)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("\(mode.label) delivery")
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .fixedSize()
        .background(palette.commandBarBase, in: RoundedRectangle(cornerRadius: CornerRadius.control))
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Busy send mode")
    }

    private var buttonTarget: CGFloat {
        #if os(iOS)
        HitTarget.touch
        #else
        density.controlHeight
        #endif
    }

    private struct SubmitStyle: ButtonStyle {
        let target: CGFloat
        @Environment(\.palette) private var palette
        @Environment(\.isEnabled) private var enabled
        @Environment(\.isFocused) private var focused

        func makeBody(configuration: Configuration) -> some View {
            let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
            let face = min(target, HitTarget.comfortable)
            configuration.label
                .font(Typography.meta)
                .foregroundStyle(enabled ? palette.accentText : palette.textSecondary)
                .frame(minWidth: face, minHeight: face)
                .background(enabled ? (configuration.isPressed ? palette.accentPressed : palette.accent)
                            : .clear, in: shape)
                .overlay { if !enabled { shape.strokeBorder(palette.borderStrong) } }
                .overlay(alignment: .bottom) {
                    if enabled {
                        Rectangle().fill(palette.accentPressed).frame(height: Mark.keycapBase)
                            .clipShape(shape)
                    }
                }
                .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
                .frame(minWidth: target, minHeight: target)
                .contentShape(Rectangle())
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
            case let .image(path, byteCount):
                Image(systemName: "photo").accessibilityHidden(true)
                Text(verbatim: URL(filePath: path).lastPathComponent).truncationMode(.middle)
                Text(ByteCountFormatter.string(fromByteCount: Int64(byteCount), countStyle: .file))
                    .monospacedDigit().fixedSize()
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
