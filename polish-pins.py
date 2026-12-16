exec(open('.lf/scratch/bind.py').read().split("edit('LoopflowMobile")[0])
edit('LoopflowiOS/SessionChatContainerView')
replace('var checkpoints: CheckpointReceipts?', 'var checkpoints: (feed: TaskFeed, work: WorkId, visible: Bool)?')
replace('''            VStack(alignment: .leading, spacing: Spacing.sm) { checkpoints }
                .padding(Spacing.sm)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { receiptHeight = $0 }''','''            VStack(alignment: .leading, spacing: Spacing.sm) {
                CheckpointReceipts(feed: checkpoints.feed, visible: checkpoints.visible, work: checkpoints.work)
            }
            .padding(.horizontal, Spacing.paneInset)
            .padding(.vertical, Spacing.sm)
            .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { receiptHeight = $0 }''')
section('    private var actions: SessionChatActions {', '        return SessionChatActions(steer:', '''    private var liveCheckpoint: (target: WaitingStop, answer: @MainActor (String) async -> Void)? {
        guard let checkpoints else { return nil }
        let ready = checkpoints.feed.ready
        guard let target = ready.readyTarget(for: checkpoints.work), ready.canReply(to: target) else { return nil }
        return (target, { value in
            guard stream.isLive else { return }
            await ready.answer(value, at: target)
        })
    }

    private var actions: SessionChatActions {
''')
replace('        return SessionChatActions(steer:', '        SessionChatActions(steer:')
section('        }, mobileCheckpoint: checkpoint.map', '            forkTurn:', '''        }, mobileCheckpoint: liveCheckpoint,
''')
save()
edit('LoopflowiOS/TaskWorkspaceView')
replace('} else if ready.readyTarget(for: work) != nil || ready.receipts.contains(where: { $0.target.work == work }) {','} else if ready.readyTarget(for: work) != nil {')
replace('checkpoints: CheckpointReceipts(feed: feed, visible: visible, work: work)', 'checkpoints: (feed, work, visible)')
replace('            if let sheetStream { chat(sheetStream, seed: session.transcriptSession, visible: sheet.shownSession?.id == session.id).id(session.id) }','''            if let sheetStream {
                chat(sheetStream, seed: session.transcriptSession, visible: true)
                    .id(session.id)
                    .onAppear { ready.checkPending() }
            }''')
save()
edit('LoopflowiOS/MobileReadyView')
replace('    @State private var selected: Entry?', '''    @State private var selected: Entry?
    @State private var previewingSession = false''')
replace('CheckPointReceipts'.replace('Point','point')+'(feed: feed, visible: visible, work: entry.id, machine: entry.machine)','CheckpointReceipts(feed: feed, visible: visible && !previewingSession, work: entry.id, machine: entry.machine)')
replace('                            ReadySessionView(entry: entry, session: session, feed: feed)','''                            ReadySessionView(entry: entry, session: session, feed: feed)
                                .onAppear { previewingSession = true }
                                .onDisappear { previewingSession = false }''')
replace('                Text(verbatim: target.checkpoint.question).font(Typography.textStrong)','''                if ready.receipt(for: target) == nil {
                    Text(verbatim: target.checkpoint.question).font(Typography.textStrong)
                }''')
replace('                    MobileCheckpointReceiptView(feed: feed, reply: reply, visible: visible)','''                    MobileCheckpointReceiptView(feed: feed, reply: reply, visible: visible)
                        .id(reply.isPending)''')
replace('        .scrollContentBackground(.hidden)\n        .background(palette.stage)\n        .navigationTitle(entry.title)', '''        .scrollContentBackground(.hidden)
        .background(palette.stage)
        .onAppear { ready.checkPending() }
        .navigationTitle(entry.title)''')
save()
