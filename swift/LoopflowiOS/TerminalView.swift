import LoopflowDesign
import Loopflow
import Observation
import SwiftUI
import LoopflowMobile

/// A grid takeover is either awaiting confirmation or holding one live link.
@MainActor
@Observable
final class MobileTerminal {
    private enum Mode {
        case inactive, confirming(String), open(TerminalLink)
    }

    private var mode = Mode.inactive

    var link: TerminalLink? {
        if case .open(let link) = mode { return link }
        return nil
    }

    var confirming: String? {
        if case .confirming(let target) = mode { return target }
        return nil
    }

    func confirm(_ session: String) {
        close()
        mode = .confirming(session)
    }

    func open(_ target: TerminalTarget, client: RemoteMobileClient, work: MobileWork) {
        close()
        if case .session = target { Perf.opening(work.id) }
        mode = .open(TerminalLink(client: client, work: work, target: target, timing: .init(begin: { event in
            switch event {
            case .opening(let work):
                Perf.takeOpening(work) ?? Perf.begin("return_session", scenario: "remote_attach")
            case .echo:
                Perf.begin("typing_echo", scenario: "remote_terminal")
            }
        }, end: Perf.end)))
    }

    func close() {
        link?.close()
        mode = .inactive
    }
}

/// A live Session or shell for the open Work, with a reply field under your thumb.
struct TerminalView: View {
    let link: TerminalLink
    let replyTitle: (TerminalAddress) -> MetaText
    var chatModel: SessionChatModel? = nil
    let openLink: (TerminalHyperlink) -> Void
    let showChanges: () -> Void
    @State private var actions = TerminalActions()
    @State private var showingKeys = false
    @FocusState private var replying: Bool

    var body: some View {
        VStack(spacing: 0) {
            if case .unavailable(let reason) = link.state {
                StateView("No conversation here", sentence: reason) {
                    Button("Changes", action: showChanges).buttonStyle(LoopflowButtonStyle(.accent))
                }
            } else {
                SessionTerminal(link: link, actions: actions, chatModel: chatModel, openLink: openLink)
                    .overlay { notice }
            }
            TerminalRecoveryView(replies: link.replies, title: replyTitle, showAttempts: link.state != .live)
            if link.state == .live, let address = link.address {
                if showingKeys { keys }
                replyBar(for: address)
                    .disabled(!link.replies.canEdit)
                    .id(address)
            }
        }
        .ground(.background)
    }

    /// Shown only when the terminal is not live here; a healthy terminal has no status chrome.
    @ViewBuilder
    private var notice: some View {
        switch (link.state, link.target) {
        case (.live, _), (.unavailable, _): EmptyView()
        case (.opening, _):
            ProgressView {
                if let step = link.startupStep { Text(step) }
            }
            .controlSize(.large)
        case (.elsewhere, _):
            state("This terminal is open on another device.", action: "Continue here") { link.continueHere() }
        case (.ended, .session):
            state("The Session ended.", action: "Start it again") { Task { await link.start() } }
        case (.ended, .shell):
            state("This shell has ended.", action: "New shell") { Task { await link.start() } }
        case (.notRunning, _):
            state("The Session is saved, but not running.", action: "Start it") { Task { await link.start() } }
        case (.takeOverRequired(let offer), _):
            @Bindable var offer = offer
            state(offer.summary, action: TakeOverConfirmation.actionLabel) { offer.isConfirming = true }
                .confirmationDialog(TakeOverConfirmation.title, isPresented: $offer.isConfirming,
                                    titleVisibility: .visible) {
                    Button(TakeOverConfirmation.confirmLabel, role: .destructive) {
                        Task { await link.takeOver(offer) }
                    }
                    Button(TakeOverConfirmation.cancelLabel, role: .cancel) {}
                } message: {
                    Text(offer.cost)
                }
        case (.notStarted, _):
            state("No Workspace yet", action: "Retry") { Task { await link.open() } }
        case (.disconnected(let reason), _):
            state("Disconnected", failure: reason, action: "Reconnect") { Task { await link.open() } }
        }
    }

    private func state(_ title: String, failure: FailureText? = nil, action: String,
                       perform: @escaping () -> Void) -> some View {
        StateView(title, failure: failure) {
            Button(action, action: perform).buttonStyle(LoopflowButtonStyle(.accent))
        }
        .ground(.background)
    }

    private var keys: some View {
        HStack(spacing: 0) {
            ForEach(DesktopKey.phoneRow, id: \.self) { key in
                Button { actions.press(key) } label: {
                    Image(systemName: key.symbol).frame(maxWidth: .infinity, minHeight: HitTarget.touch)
                }
                .accessibilityLabel(key.title)
            }
        }
        .padding(.horizontal, Spacing.sm)
    }

    private func replyBar(for address: TerminalAddress) -> some View {
        let draft = Binding(get: { link.replies.draft(for: address) },
                            set: { link.replies.edit($0, for: address) })
        return HStack(alignment: .bottom, spacing: Spacing.sm) {
            Button { showingKeys.toggle() } label: {
                Image(systemName: showingKeys ? "keyboard.chevron.compact.down" : "arrow.up.arrow.down")
                    .frame(width: HitTarget.touch, height: HitTarget.touch)
            }
            .accessibilityLabel(showingKeys ? "Hide keys" : "Arrow and menu keys")
            InputField("Reply", text: draft, lines: .growing(1...6), focus: $replying)
            Button {
                guard link.address == address else { return }
                if !actions.reply(draft.wrappedValue) { replying = true }
            } label: {
                Image(systemName: "arrow.up.circle.fill").font(Typography.lede).imageScale(.large).frame(width: HitTarget.touch, height: HitTarget.touch)
            }
            .disabled(draft.wrappedValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            .accessibilityLabel("Send reply")
        }
        .padding(.horizontal, Spacing.sm)
        .padding(.vertical, Spacing.xs)
    }
}

/// The Work can outlive its terminal. Inspecting a saved copy never opens a link.
struct TerminalRecoveryView: View {
    let replies: TerminalReplies
    let title: (TerminalAddress) -> MetaText
    var showAttempts = true

    var body: some View {
        let attempts = showAttempts ? replies.uncertain : []
        if replies.warning != nil || !attempts.isEmpty {
            ViewThatFits(in: .vertical) {
                contents(attempts)
                ScrollView { contents(attempts) }
            }
            .frame(maxHeight: Spacing.xxxl * 5, alignment: .top)
            .padding(.horizontal, Spacing.md)
        }
    }

    private func contents(_ attempts: [TerminalReplies.Attempt]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let warning = replies.warning {
                HStack {
                    MetaText(warning, tone: .warning)
                    Button("Retry", action: replies.retryStorage)
                }
            }
            ForEach(attempts) { attempt in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    HStack {
                        MetaText("Terminal reply unconfirmed", tone: .warning)
                        Spacer()
                        Button("Dismiss") { replies.dismiss(attempt.id) }
                    }
                    title(attempt.address)
                    Text(verbatim: attempt.text)
                        .font(Typography.text)
                        .textSelection(.enabled)
                }
            }
        }
        .font(Typography.meta)
        .buttonStyle(LoopflowButtonStyle())
        .frame(maxWidth: .infinity, alignment: .leading)
        .fixedSize(horizontal: false, vertical: true)
        .padding(.vertical, Spacing.xs)
    }
}
