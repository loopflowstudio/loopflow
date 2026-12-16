from pathlib import Path
p=Path('swift/LoopflowiOS/TaskWorkspaceView.swift')
s=p.read_text().replace('    @State private var terminalDrafts: [String: String] = [:]\n','').replace('    @State private var shellDraft = ""\n','')
s=s.replace('''            Group {
                if let stream = sessionStream {''','''            VStack(spacing: 0) {
                TerminalRecoveryView(replies: client.terminalReplies(for: task.id))
                if let stream = sessionStream {''')
a=s.index('            if let raw, case .session(let session) = raw.target {')
b=s.index('                    deck.mode = .changes',a)
s=s[:a]+'''            if let raw {
                TerminalView(link: raw) {
'''+s[b:]
s=s.replace('TerminalView(link: link, draft: $shellDraft)', 'TerminalView(link: link)')
p.write_text(s)
p=Path('swift/LoopflowiOS/SessionTerminal.swift')
s=p.read_text().replace('    @discardableResult\n    func reply','    func reply')
p.write_text(s)
p=Path('swift/LoopflowMobile/TerminalReplies.swift')
s=p.read_text().replace('    public func draft(for address:', '    public var canEdit: Bool { record != nil }\n\n    public func draft(for address:')
p.write_text(s)
p=Path('swift/LoopflowiOS/TerminalView.swift')
s=p.read_text().replace('    @Binding var draft: String\n','')
s=s.replace('''                if link.state == .live {
                    if showingKeys { keys }
                    replyBar
                }
            }
''','''            }
            TerminalRecoveryView(replies: link.replies, showAttempts: link.state != .live)
            if link.state == .live, let address = link.address {
                if showingKeys { keys }
                replyBar(for: address)
                    .disabled(!link.replies.canEdit)
                    .id(address)
            }
''')
s=s.replace('''    private var replyBar: some View {
        HStack''','''    private func replyBar(for address: TerminalAddress) -> some View {
        let draft = Binding(get: { link.replies.draft(for: address) },
                            set: { link.replies.edit($0, for: address) })
        return HStack''').replace('text: $draft','text: draft').replace('''                actions.reply(draft)
                draft = ""''','''                guard link.address == address else { return }
                if !actions.reply(draft.wrappedValue) { replying = true }''').replace('.disabled(draft.trimmingCharacters','.disabled(draft.wrappedValue.trimmingCharacters')
p.write_text(s)
p.write_text(s+Path('.lf/scratch/recovery-view.swift').read_text())
p=Path('swift/Loopflow/Views/Chat/ChatComposerView.swift')
s=p.read_text().replace('''        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: submission.body)
                .font(Typography.text)
                .lineLimit(2)''','''        let previewLines: Int? = switch submission.state {
        case .failed, .unconfirmed: nil
        case .held, .submitting, .saved: 2
        }
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: submission.body)
                .font(Typography.text)
                .lineLimit(previewLines)
                .fixedSize(horizontal: false, vertical: true)''')
p.write_text(s)
p=Path('swift/LoopflowiOS/SessionChatContainerView.swift')
s=p.read_text().replace('''            if stream.sessionMissing {''','''            if let warning = stream.draftWarning {
                HStack {
                    message(warning, ink: palette.warning)
                    Button("Retry", action: stream.retryStorage).buttonStyle(LoopflowButtonStyle())
                }
                .background(palette.surfaceMuted)
            }
            if stream.sessionMissing {''').replace('                if let warning = stream.draftWarning { message(warning, ink: palette.warning) }\n','')
p.write_text(s)
