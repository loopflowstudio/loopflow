
/// The Work can outlive its terminal. Inspecting a saved copy never opens a link.
struct TerminalRecoveryView: View {
    let replies: TerminalReplies
    var showAttempts = true
    @Environment(\.palette) private var palette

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
                    Text(verbatim: warning).foregroundStyle(palette.warning)
                    Button("Retry", action: replies.retryStorage)
                }
            }
            ForEach(attempts) { attempt in
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    HStack {
                        Text("Terminal reply unconfirmed").foregroundStyle(palette.warning)
                        Spacer()
                        Button("Dismiss") { replies.dismiss(attempt.id) }
                    }
                    Text(verbatim: title(attempt.address)).foregroundStyle(palette.textSecondary)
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

    private func title(_ target: TerminalAddress) -> String {
        switch target {
        case .session(let id): "Session \(id)"
        case .shell(let machine, let workspace, let id): "Shell \(id) · \(workspace.rawValue) · \(machine)"
        }
    }
}
