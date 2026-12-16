exec(open('.lf/scratch/bind.py').read().split("edit('LoopflowMobile")[0])
edit("LoopflowiOS/MobileDeckView")
replace('if link != .connected { ready.markCached() }','''if link == .connected { ready.checkPending() }
            else { ready.markCached() }''')
replace('if phase == .active { feed.sessionChats.setForeground(true) }','''if phase == .active {
                feed.sessionChats.setForeground(true)
                if !followsReady { ready.checkPending() }
            }''')
replace('feed: feed, ready: ready, task: task','feed: feed, task: task')
replace('MobileReadyView(client: client, ready: ready, feed: feed, retry:', '''MobileReadyView(feed: feed, visible: deck.allowsHitTesting(.list) && !deck.showingOverview && sheet.top == nil,
                                    retry:''')
save()
edit("LoopflowiOS/MobileReadyView")
section('    let client:', '    let retry:', '''    let feed: TaskFeed
    let visible: Bool
    private var ready: MobileReadyFeed { feed.ready }
    private var hasRecovery: Bool { ready.warning != nil || !ready.receipts.isEmpty }
''')
replace('            List {\n                ForEach(ready.reports','''            List {
                CheckpointReceipts(feed: feed, visible: visible && selected == nil)
                    .listRowBackground(palette.stage)
                ForEach(ready.reports''')
replace('if !ready.loaded && ready.failure == nil','if !hasRecovery && !ready.loaded && ready.failure == nil')
replace('if let failure = ready.failure, ready.reports.isEmpty','if !hasRecovery, let failure = ready.failure, ready.reports.isEmpty')
replace('if ready.loaded && ready.failure == nil','if !hasRecovery && ready.loaded && ready.failure == nil')
replace('if let failure = ready.failure, !ready.reports.isEmpty','if let failure = ready.failure, !ready.reports.isEmpty || hasRecovery')
replace('        .sheet(item:', '''        .onChange(of: visible, initial: true) { _, shown in
            if shown { ready.checkPending() }
        }
        .sheet(item:''')
section('        let landing = entry.work', '            Button("Open Work")', '''        let work = ready.reports[entry.machine]?.state?.works.first { $0.workId == entry.id }
        let landing = work?.workspaces.compactMap(\\.landing).filter { $0.state == .blocked } ?? []
        let checkpoints = work?.waitingStops(on: entry.machine) ?? []
        return List {
            Button("Open Work")'''.replace('            Button("Open Work")',''))
section('            ForEach(checkpoints,', '            ForEach(landing', '''            CheckpointReceipts(feed: feed, visible: visible, work: entry.id, machine: entry.machine)
                .listRowBackground(palette.stage)
            ForEach(checkpoints) { target in
                ReadyCheckpointView(target: target, ready: ready)
                    .listRowBackground(palette.stage)
            }
''')
section('struct ReadyCheckpointView:', 'private struct ReadySessionView:', r'''struct ReadyCheckpointView: View {
    let target: WaitingStop
    let ready: MobileReadyFeed
    @Environment(\.palette) private var palette

    var body: some View {
        let enabled = ready.canReply(to: target)
        if enabled || ready.receipt(for: target) == nil {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Text(verbatim: target.checkpoint.question).font(Typography.textStrong)
                ForEach(target.checkpoint.options, id: \.value) { option in
                    CheckpointOptionButton(option.label) {
                        Task { await ready.answer(option.value, at: target) }
                    }
                    .disabled(!enabled)
                }
                if !enabled && ready.warning == nil {
                    Text("Waiting for a live Machine report.")
                        .font(Typography.meta)
                        .foregroundStyle(palette.textSecondary)
                }
            }
        }
    }
}

/// Always inside a List or ScrollView. Mounted rows can be outside its viewport.
struct CheckpointReceipts: View {
    let feed: TaskFeed
    let visible: Bool
    var work: WorkId?
    var machine: String?
    private var ready: MobileReadyFeed { feed.ready }
    @Environment(\.palette) private var palette

    var body: some View {
        if let warning = ready.warning {
            HStack {
                Text(verbatim: warning).font(Typography.meta).foregroundStyle(palette.warning)
                Button("Retry", action: ready.retryStorage).buttonStyle(LoopflowButtonStyle())
            }
        }
        ForEach(ready.receipts, id: \.target.id) { reply in
            if (work == nil || work == reply.target.work) && (machine == nil || machine == reply.target.machine) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    if work == nil {
                        Text(verbatim: ready.titles[reply.target.work] ?? reply.target.work.rawValue)
                            .font(Typography.meta).foregroundStyle(palette.textSecondary)
                    }
                    MobileCheckpointReceiptView(feed: feed, reply: reply, visible: visible)
                }
            }
        }
    }
}

struct MobileCheckpointReceiptView: View {
    let feed: TaskFeed
    let reply: CheckpointReply
    let visible: Bool
    @Environment(\.palette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @State private var inViewport = false

    var body: some View {
        let ready = feed.ready
        if let sentence = reply.sentence {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                Text(verbatim: reply.target.checkpoint.question).font(Typography.textStrong)
                if !reply.isPending, let label = ready.attemptedLabel(for: reply) {
                    Text("You chose \(label)")
                }
                Text(verbatim: sentence)
                    .foregroundStyle(palette.textSecondary)
                    .onScrollVisibilityChange(threshold: 0.8) { inViewport = $0 }
                    .onChange(of: visible && scenePhase == .active && inViewport && !reply.isPending,
                              initial: true) { _, seen in
                        if seen { ready.presented(reply) }
                    }
                if reply.needsReadback {
                    Button("Check status") { ready.checkStatus(reply) }
                        .buttonStyle(LoopflowButtonStyle(.neutral))
                        .disabled(feed.pendingChanges.link != .connected || reply.isChecking)
                } else if !reply.isPending {
                    Button("Dismiss") { ready.dismiss(reply) }
                        .buttonStyle(LoopflowButtonStyle(.quiet))
                }
            }
            .font(Typography.meta)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("ready-checkpoint-receipt")
        }
    }
}

''')
save()
edit('LoopflowiOS/TaskWorkspaceView')
replace('    let ready: MobileReadyFeed','    private var ready: MobileReadyFeed { feed.ready }')
replace('feed: TaskFeed, ready: MobileReadyFeed, task:', 'feed: TaskFeed, task:')
replace('        self.ready = ready\n','')
replace('        } else if ready.readyTarget(for: work) != nil {','        } else if ready.readyTarget(for: work) != nil || ready.receipts.contains(where: { $0.target.work == work }) {')
replace('        let raw = rawChatTerminal','''        let raw = rawChatTerminal
        let visible = raw == nil && !inSheet && !deck.showingOverview && deck.allowsHitTesting(.chat)''')
section('                    chat(stream, seed: sessionSeed)', '                } else {\n                    StateView("No conversation', '''                    chat(stream, seed: sessionSeed, visible: visible).id(stream.sessionID)
                } else if ready.readyTarget(for: work) != nil || ready.warning != nil
                            || ready.receipts.contains(where: { $0.target.work == work }) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Spacing.md) {
                            CheckpointReceipts(feed: feed, visible: visible, work: work)
                            if let target = ready.readyTarget(for: work) {
                                ReadyCheckpointView(target: target, ready: ready)
                            }
                        }
                        .padding(Spacing.lg)
                    }
''')
replace('            .disabled(raw != nil || inSheet || deck.showingOverview || deck.resting != .chat)','''            .disabled(!visible)
            .onChange(of: visible, initial: true) { _, shown in
                if shown { ready.checkPending() }
            }''')
replace('private func chat(_ stream: SessionTranscriptStream, seed: TranscriptSession?)', 'private func chat(_ stream: SessionTranscriptStream, seed: TranscriptSession?, visible: Bool)')
section('            }, readyCheckpoint:', '\n    }\n\n    @ViewBuilder private func sheetPage', '''            }, checkpoints: CheckpointReceipts(feed: feed, visible: visible, work: work))''')
replace('chat(sheetStream, seed: session.transcriptSession)', 'chat(sheetStream, seed: session.transcriptSession, visible: sheet.shownSession?.id == session.id)')
save()
edit('LoopflowiOS/SessionChatContainerView')
section('    var readyCheckpoint:', '    @Environment', '''    var checkpoints: CheckpointReceipts?
    @State private var receiptHeight: CGFloat?

''')
replace('            } else {\n                if let notice', '''                receiptHeader
            } else {
                if let notice''')
replace('showsComposer: stream.showsComposer, readyCheckpoint: readyCheckpoint','showsComposer: stream.showsComposer, composerHeader: receiptHeader')
replace('    private var actions: SessionChatActions {',r'''    private var receiptHeader: AnyView? {
        guard let checkpoints else { return nil }
        let ready = checkpoints.feed.ready
        guard ready.warning != nil || ready.receipts.contains(where: { $0.target.work == checkpoints.work }) else { return nil }
        return AnyView(ScrollView {
            VStack(alignment: .leading, spacing: Spacing.sm) { checkpoints }
                .padding(Spacing.sm)
                .onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { receiptHeight = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: receiptHeight.map { min($0, Spacing.xxxl * 6) }))
    }

    private var actions: SessionChatActions {''')
replace('        SessionChatActions(steer:', '''        let checkpoint = checkpoints.flatMap { rows -> WaitingStop? in
            let ready = rows.feed.ready
            guard let work = rows.work, let target = ready.readyTarget(for: work), ready.canReply(to: target) else { return nil }
            return target
        }
        return SessionChatActions(steer:''')
replace('}, mobileCheckpoint: checkpoint,','''}, mobileCheckpoint: checkpoint.map { target in
            (target, { value in await checkpoints?.feed.ready.answer(value, at: target) })
        },''')
save()
