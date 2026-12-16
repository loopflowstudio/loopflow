from pathlib import Path
def edit(path):
    global p,s
    p=Path("swift/"+path+".swift")
    s=p.read_text()
def replace(old,new):
    global s
    assert old in s, old
    s=s.replace(old,new)
def section(start,end,new=''):
    global s
    i=s.index(start)
    s=s[:i]+new+s[s.index(end,i):]
def save():p.write_text(s)
edit('LoopflowMobile/MobileReadyFeed')
replace('var choice: String?', '''var choice: String
        var presented = false''')
replace('''let attempts = next.compactMap { entry in
            entry.choice.map { Saved.Attempt(target: entry.reply.target, value: $0) }
        }''','''let attempts = next.filter { !$0.presented }.map { Saved.Attempt(target: $0.reply.target, value: $0.choice) }''')
replace('    public func presented(_ reply:', '''    public func attemptedLabel(for reply: CheckpointReply) -> String? {
        guard let choice = entries.first(where: { $0.reply === reply })?.choice else { return nil }
        return reply.target.checkpoint.options.first { $0.value == choice }?.label
    }

    public func presented(_ reply:''')
replace('entries[index].choice != nil','!entries[index].presented')
replace('entries[index].choice = nil','entries[index].presented = true')
save()
edit('LoopflowTests/MobileReadyTests')
replace('        restored.presented(original)','''        #expect(restored.attemptedLabel(for: original) == "Land")
        restored.presented(original)
        #expect(restored.attemptedLabel(for: original) == "Land")''')
replace('        #expect(sends == ["land", "land", "hold"])','''        #expect(feed.attemptedLabel(for: reply) == "Land")
        #expect(sends == ["land", "land", "hold"])''')
save()
edit('LoopflowTests/ChatCheckpointTests')
section('    @Test(arguments:', '    private func stop()')
section('    private func page(', '    private func winner(')
save()
chat='Loopflow/Views/Chat/'
edit(chat+'SessionChatModel')
section('    let checkpointNotices', '    private var steerInsteadOf')
section('    func openReadyCheckpoint(', '    func steerInstead(', '''    var canAnswerCheckpoint: Bool {
        acceptsSubmission && lastReadSucceeded && awaitingFirstLive == nil
    }

''')
save()
edit(chat+'SessionChatView')
replace('(submit: CheckpointReply.Submit, read: CheckpointReply.Read)?','(target: WaitingStop, answer: @MainActor (String) async -> Void)?')
for a in ['    let readyCheckpoint: WaitingStop?\n','        readyCheckpoint: WaitingStop? = nil,\n','        self.readyCheckpoint = readyCheckpoint\n','                                 readyCheckpoint: readyCheckpoint,\n']:replace(a,'')
save()
edit(chat+'ChatCheckpointCard')
s=s[:s.index('public struct MobileCheckpointReceiptView')].rstrip()+'\n'
replace('    let connected: Bool\n','')
replace('allowsAnswer: connected && model.awaitingFirstLive == nil','allowsAnswer: model.canAnswerCheckpoint')
save()
edit(chat+'ChatComposerView')
replace('    var readyCheckpoint: WaitingStop?\n','')
section('        guard !isReadOnly, canSend, actions.mobileCheckpoint','        return checkpoint','''        guard !isReadOnly, canSend, let checkpoint = actions.mobileCheckpoint?.target.checkpoint,
              !model.isSteeringInstead(of: checkpoint) else { return nil }
''')
section('        let hasMobileReceipt', '        let hasContent')
replace('model.checkpointNotices.current != nil || hasMobileReceipt || isReadOnly','isReadOnly')
section('                if let notice = model.checkpointNotices','                if isReadOnly')
section('                } else if let checkpoint = openCheckpoint','                } else {\n                    composerAnnex','''                } else if let checkpoint = openCheckpoint, let mobile = actions.mobileCheckpoint {
                    ChatCheckpointCard(checkpoint: checkpoint, model: model,
                                       shortcuts: checkpointShortcuts && !model.hasReadingOverlay) { option in
                        guard model.canAnswerCheckpoint, !model.isSteeringInstead(of: checkpoint) else { return }
                        await mobile.answer(option.value)
                    }
''')
replace('guard canSend, actions.mobileCheckpoint != nil, let checkpoint = model.openReadyCheckpoint(readyCheckpoint)','guard canSend, let checkpoint = actions.mobileCheckpoint?.target.checkpoint')
save()
