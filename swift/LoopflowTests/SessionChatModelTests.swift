import Foundation
import Testing
@testable import Loopflow

@MainActor
struct SessionChatModelTests {
    @Test(arguments: [true, false])
    func cancellingHoldOrAnExplicitWakeFailureReturnsTheDraftAndAttachments(cancel: Bool) async throws {
        let model = SessionChatModel()
        let attachment = ChatAttachment.paste("Attached before the Machine answered")
        model.composerDraft = ChatDraft(text: "First", attachments: [attachment])
        model.beginWaking()
        await model.submit { _, _, _ in
            Issue.record("A held draft was sent without a live answer")
            throw CancellationError()
        }
        let held = try #require(model.submissions.first)
        #expect(held.state == .held)
        model.draft = "Second"
        model.composerDraft.attachments = [.paste("Attached after Hold")]
        #expect(!model.canSubmit)
        if cancel { model.dismiss(held.id) }
        else { model.stopWaitingForMachine() }
        #expect(model.submissions.isEmpty)
        #expect(model.draft == "First\n\nSecond")
        #expect(model.composerDraft.attachments == [attachment, .paste("Attached after Hold")])
        #expect(model.canSubmit == cancel)
    }

    @Test func diffDisclosureSurvivesATranscriptJoinButDoesNotOpenARepeatedEdit() throws {
        let model = SessionChatModel()
        let interval = try turnDiffInterval(at: 10)
        let joined = try turnDiffInterval(at: 10, turn: key(1))
        let repeated = try turnDiffInterval(at: 20)
        let revision = model.disclosureRevision
        #expect(model.isFollowingLatest)
        model.toggleExpanded(interval.id)
        #expect(!model.isFollowingLatest)
        #expect(model.disclosureRevision != revision)
        #expect(model.openDiffs[joined.id] == .loading)
        #expect(model.openDiffs[repeated.id] == nil)

        model.toggleExpanded(joined.id)
        #expect(model.openDiffs[interval.id] == nil)
    }

    @Test func onlyASuccessfulListCanRetireAnOpenPatch() throws {
        let model = SessionChatModel()
        let older = try turnDiffInterval(at: 10, turn: key(1))
        let newer = try turnDiffInterval(at: 20, turn: key(2))
        let patch = SessionChatModel.TurnPatch(checkoutPatch(lines: 1))
        model.apply(turnDiffs: .available([older, newer]))
        model.toggleExpanded(older.id)
        model.toggleExpanded(newer.id)
        model.apply(.available(patch), for: older.id)

        model.apply(turnDiffs: .unavailable(lastGood: nil, reason: .machine("Disconnected")))
        #expect(model.turnDiffs.value == [older, newer])
        #expect(model.openDiffs == [older.id: .available(patch), newer.id: .loading])
        model.apply(turnDiffs: .available([older]))
        #expect(model.openDiffs == [older.id: .available(patch)])

        model.apply(turnDiffs: .available([]))
        #expect(model.openDiffs.isEmpty)
    }

    @Test func patchFailureKeepsTheLastReadAndALateReadCannotReopenTheCard() throws {
        let model = SessionChatModel()
        let id = try turnDiffInterval(at: 10).id
        let patch = SessionChatModel.TurnPatch(checkoutPatch(lines: 1))
        model.toggleExpanded(id)
        model.apply(.available(patch), for: id)
        model.apply(.unavailable(lastGood: nil, reason: .machine("Disconnected")), for: id)
        #expect(model.openDiffs[id] == .unavailable(lastGood: patch, reason: .machine("Disconnected")))
        model.toggleExpanded(id)
        model.apply(.available(patch), for: id)
        #expect(model.openDiffs[id] == nil)
        model.toggleExpanded(id)
        #expect(model.openDiffs[id] == .loading)
    }

    @Test func resettingOneChatKeepsOtherSessionsSentTints() async throws {
        let comments = ReviewComments()
        let first = SessionChatModel(review: comments)
        let second = SessionChatModel(review: comments)
        for (line, chat) in [(1, first), (2, second)] {
            chat.apply(.available(ChatTranscript(source: .read)))
            let range = ReviewSelection(path: "retry", side: .new, revision: "head", first: line, last: line)
            comments.items = [ReviewComment(selection: range, text: "Wait here", anchor: ["wait()"])]
            await chat.submit { _, id, _ in .init(steerID: id, sentence: "Saved") }
        }
        #expect(comments.sent.count == 2)
        first.resetComposer()
        #expect(comments.deliveries.map(\.id) == second.submissions.map(\.id))
        #expect(comments.sent.count == 1)
    }

    @Test func heldAndRejectedNotesReturnAsTextWithoutLeavingADelivery() async throws {
        let comments = ReviewComments()
        let model = SessionChatModel(review: comments)
        let range = ReviewSelection(path: "retry", side: .new, revision: "head", first: 1, last: 1)
        let note = ReviewComment(selection: range, text: "Wait here", anchor: ["wait()"])
        let text = ReviewComment.message([note])
        let reject: SessionChatModel.Steer = { _, _, _ in throw SessionChatModel.SteerRejected("Unavailable") }
        comments.items = [note]
        model.beginWaking()
        await model.submit(using: reject)
        let held = try #require(model.submissions.first)
        #expect(comments.deliveries.first?.id == held.id && comments.sent.isEmpty)
        model.stopWaitingForMachine()
        #expect(comments.deliveries.isEmpty && model.draft == text)

        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = ""
        comments.items = [note]
        await model.submit(using: reject)
        #expect(comments.deliveries.isEmpty && model.draft == text)
    }

    @Test func cardAloneKeepsTheDetachedPassageWithoutOfferingHandoff() async throws {
        let (model, controller) = ContinuityMachine().chat("Mac")
        defer { controller.stop() }
        try await eventually { controller.isAvailable }
        var saved: ChatItemKey?
        model.restoreReadingPlace(nil, savedAt: .distantPast) { saved = $0 }
        let passage = item(10, .message(body: ChatText("Passage before the checkout changes")))
        let latest = item(79, .message(body: ChatText("The very last reply")))
        model.apply(.available(transcript([turn([passage, latest])])))
        model.lastVisibleKey = latest.key
        model.setFollowingLatest(false)
        model.lastVisibleKey = passage.key
        try #require(model.canHandoffReading)

        model.lastVisibleKey = nil
        #expect(!model.canHandoffReading)
        #expect(saved == passage.key)
        #expect(model.lastSeenKey == latest.key)
        #expect(model.terminalReadingMatch()?("Passage before the checkout changes") == true)
        #expect(model.terminalReadingMatch()?("The very last reply") == false)
        model.enteredTerminal(offset: 12, atBottom: false)
        model.returnToChat(offset: 12, atBottom: false) { nil }
        #expect(model.continuityScrollTarget == .item(passage.key))

        model.jumpToLatest()
        #expect(saved == nil)
        #expect(model.continuityScrollTarget == nil)
        #expect(model.terminalReadingMatch() == nil)
    }

    @Test func joiningWindowTracksTheOtherReadersCurrentPassage() {
        let model = SessionChatModel()
        let pane = UUID(), reader = UUID(), joining = UUID()
        model.hosts[pane] = ChatHost(window: reader, showing: .chat, visible: false)
        let rows = (1...3).map { item($0, .message(body: ChatText("Reading passage \($0)"))) }
        model.apply(.available(transcript(rows.map { turn([$0]) })))
        #expect(model.joinTarget(in: joining) == nil)
        for row in rows.prefix(2) {
            model.setFollowingLatest(false)
            model.lastVisibleKey = row.key
            #expect(model.joinTarget(in: joining) == .item(row.key))
            #expect(model.joinTarget(in: reader) == nil)
            #expect(model.continuityScrollTarget == nil)
        }
        model.hosts[pane] = ChatHost(window: reader, showing: .terminal, visible: true)
        #expect(model.joinTarget(in: joining) == nil)
    }

    @Test func movingInTerminalRestoresAMatchingChatPassageOrLatest() {
        let model = SessionChatModel()
        let original = item(1, .request(from: .person, body: ChatText("Review the detached reading position.")))
        let second = item(2, .message(body: ChatText("This uniquely identifies the second passage.")))
        let latest = item(3, .message(body: ChatText("This is the latest message.")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([original, second, latest])])))
        model.setFollowingLatest(false)
        model.lastVisibleKey = original.key
        #expect(model.terminalReadingMatch()?("❯  Review the detached  reading position.") == true)
        // SwiftUI may still have the same window's Chat registered on a quick toggle.
        let window = UUID()
        model.hosts[UUID()] = ChatHost(window: window, showing: .chat, visible: true)
        model.enteredTerminal(offset: 30, atBottom: false)
        model.returnToChat(offset: 90, atBottom: false, from: window) { "• This uniquely identifies the second passage.\n" }
        #expect(model.continuityScrollTarget == .item(second.key))
        #expect(!model.isFollowingLatest)

        model.enteredTerminal(offset: 90, atBottom: false)
        model.returnToChat(offset: 120, atBottom: true, from: window) { nil }
        #expect(model.continuityScrollTarget == nil)
        #expect(model.isFollowingLatest)
        #expect(model.lastSeenKey == latest.key)
    }

    @Test(arguments: [
        (SessionSwitchOutcome.alreadyActive, HarnessModel.piOpus, "Already on Pi · anthropic/opus" as String?),
        (.switchedLive, .piSonnet, "live receipt from server"),
        (.restarted, .openCodeSonnet, "restart receipt from server"),
        (.afterTurn, .claudeSonnet, "after-turn receipt from server"),
        (.updatedForNextStart, .claudeSonnet, "next-open receipt from server"),
        (.restarted, .openCodeSonnet, nil),
    ])
    func acknowledgedSwitchKeepsTheDraftAndProjectsTheEffectiveAgent(
        _ outcome: SessionSwitchOutcome, _ target: HarnessModel, _ receipt: String?
    ) async throws {
        let model = SessionChatModel()
        let active = TranscriptSession(interactive: true, title: "Chat", skill: nil, endedAt: nil,
                                       agent: .piOpus, modelSwitch: outcome == .updatedForNextStart ? nil : .liveModelSwitch)
        model.apply(.available(ChatTranscript(source: .read, session: active)))
        model.draft = "Finish the"
        let attachment = ChatAttachment.shell(command: "pwd", output: "/tmp", exitCode: 0, truncated: false)
        model.composerDraft.attachments.append(attachment)
        let result = SessionSwitchResult(sessionId: "session", outcome: outcome, agent: target, receipt: receipt)
        let confirmed = outcome == .restarted || outcome == .afterTurn
        let spec = "\(target.harness):\(try #require(target.model))"
        await model.switchAgent(spec, confirmed: confirmed, session: active) { agent, confirm in
            #expect(agent == spec)
            #expect(confirm == confirmed)
            #expect(model.switchingAgent)
            #expect(model.session == active)
            model.draft += " draft."
            if outcome == .restarted {
                // The replacement can report its live socket before the write returns.
                let replacement = TranscriptSession(interactive: true, title: "Chat", skill: nil, endedAt: nil,
                                                    agent: result.agent, modelSwitch: .liveModelSwitch)
                model.apply(.available(ChatTranscript(source: .read, session: replacement)))
            }
            return result
        }
        #expect(model.session?.agent == (outcome == .afterTurn ? active.agent : result.agent))
        let feedback = outcome == .alreadyActive ? nil : receipt
        #expect(model.switchFeedback == feedback.map(SessionChatModel.SwitchFeedback.receipt))
        if outcome == .restarted { #expect(model.session?.modelSwitch == .liveModelSwitch) }
        #expect(model.draft == "Finish the draft.")
        #expect(model.composerDraft.attachments == [attachment])
        #expect(model.timeline.rows.isEmpty)
        #expect(!model.switchingAgent)
    }

    @Test func rejectedSwitchLeavesTheObservedAgentAndDraftInPlace() async {
        let model = SessionChatModel()
        let active = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                       agent: .init(harness: "opencode", model: "anthropic/opus",
                                                    harnessLabel: "OpenCode", label: "OpenCode · anthropic/opus"),
                                       modelSwitch: .liveModelSwitch)
        model.apply(.available(ChatTranscript(source: .read, session: active)))
        model.draft = "Keep this"
        await model.switchAgent("opencode:anthropic/sonnet", confirmed: false, session: active) { _, _ in
            throw RegistryQueryError("Provider credentials are unavailable.")
        }
        #expect(model.session == active)
        #expect(model.draft == "Keep this")
        #expect(model.switchFeedback == .failure("Provider credentials are unavailable."))
    }

    @Test func foldsAdjacentWorkWithoutCrossingVisibleRowsOrTurns() throws {
        let items = [
            item(1, .thought(body: ChatText("checking"))),
            tool(2, .runs), tool(3, .other), tool(4, .reads), tool(5, .reads),
            tool(6, .edits), tool(7, .reads), tool(8, .runs, status: .failed),
            tool(9, .reads), tool(10, .runs, status: .interrupted),
            tool(11, .reads), tool(12, .runs, status: .pending),
            tool(13, .reads), tool(14, .runs, status: .running),
            tool(15, .reads), item(16, .message(body: ChatText("answer"))),
            tool(17, .reads)
        ]
        let timeline = ChatTimelineProjection(turns: [turn(items), turn([tool(18, .reads)])])
        #expect(timeline.rows.map(\.id) == ([1] + Array(6...18)).map { .item(key($0)) })
        let bursts = timeline.rows.compactMap { row -> ChatTimelineProjection.WorkBurst? in
            if case .work(let burst) = row.content { return burst }
            return nil
        }
        let first = try #require(bursts.first)
        #expect(first.items == Array(items.prefix(5)))
        #expect(first.label == "Thought · 1 command · 2 reads · 1 tool")
        #expect(first.durationLabel == nil)
        #expect(timeline.rowContaining(key(3))?.id == .item(key(1)))
        #expect(timeline.rowContaining(key(3))?.lastItemKey == key(5))
    }

    @Test func settledCommandJoinsReadsWithoutChangingTheirRowIdentity() throws {
        let at = "2026-12-06T12:00:00Z"
        let read = tool(1, .reads, duration: .milliseconds(300), at: at,
                        subject: .init(kind: .file, text: "src/main.rs"))
        let running = tool(2, .runs, status: .running, at: at)
        let before = ChatTimelineProjection(turns: [turn([read, running], state: .running)])
        #expect(before.rows.map(\.id) == [.item(read.key), .item(running.key)])
        guard case .item = before.rows.first?.content else {
            Issue.record("Expected a single read with a subject to show its path")
            return
        }
        let command = tool(2, .runs, duration: .milliseconds(200), at: at)
        let after = ChatTimelineProjection(turns: [turn([read, command])])
        #expect(after.rows.map(\.id) == [before.rows[0].id])
        guard case .work(let burst) = after.rows.first?.content else {
            Issue.record("Expected the settled command to join the read")
            return
        }
        #expect(burst.label == "1 command · 1 read")
        #expect(burst.durationLabel == durationText(0.3))
    }

    @Test func readTimingMergesStaggeredSpansWithoutCountingIdleGaps() throws {
        let items = [
            tool(1, .reads, duration: .milliseconds(400), at: "2026-12-06T13:00:00.1+01:00"),
            tool(2, .reads, duration: .milliseconds(300), at: "2026-12-06T12:00:00Z"),
            tool(3, .reads, duration: .milliseconds(100), at: "2026-12-06T00:00:03.250000-12:00"),
            tool(4, .reads, duration: .milliseconds(100), at: "2026-12-06T12:00:00.2Z")
        ]
        let burst = try #require(ChatTimelineProjection.WorkBurst(items: items))
        #expect(burst.items == items)
        #expect(burst.durationLabel == durationText(0.6))
    }

    @Test(arguments: [nil, "not a timestamp", "2026-12-06T12:00:00Zjunk"] as [String?])
    func missingOrUnparseableStartOmitsBurstTiming(_ at: String?) throws {
        let burst = try #require(ChatTimelineProjection.WorkBurst(items: [
            tool(1, .reads, duration: .milliseconds(300), at: "2026-12-06T12:00:00Z"),
            tool(2, .reads, duration: .milliseconds(100), at: at)
        ]))
        #expect(burst.label == "2 reads")
        #expect(burst.durationLabel == nil)
    }

    @Test func measuredZeroIsNotMissingTiming() throws {
        let at = "2026-12-06T12:00:00Z"
        let zero = tool(1, .reads, duration: .zero, at: at)
        let unmeasured = tool(2, .reads, at: at)
        let measured = try #require(ChatTimelineProjection.WorkBurst(items: [zero]))
        let incomplete = try #require(ChatTimelineProjection.WorkBurst(items: [zero, unmeasured]))
        #expect(measured.durationLabel == durationText(0))
        #expect(incomplete.durationLabel == nil)
    }

    @Test func activityDoesNotHideFailuresOrOmittedRecords() {
        let items = [
            item(1, .request(from: .person, body: ChatText("review it"))),
            item(2, .thought(body: ChatText("thinking"))),
            tool(3, .reads), tool(4, .runs), tool(5, .edits), tool(6, .other),
            tool(7, .reads, status: .failed), tool(8, .runs, status: .running),
            item(9, .message(body: ChatText("found it"))),
            item(10, .omittedRecord(reason: "too large", sourceBytes: 16_000_000))
        ]
        let model = SessionChatModel()
        model.apply(.available(transcript([turn(items)])))
        #expect(model.activity == .grouped)
        #expect(model.timeline.rows.map(\.id) == [1, 2, 5, 6, 7, 8, 9, 10].map { .item(key($0)) })
        model.activity = .essential
        #expect(model.timeline.rows.map(\.id) == [1, 5, 7, 8, 9, 10].map { .item(key($0)) })
        model.activity = .full
        #expect(model.timeline.rows.map(\.id) == items.map { .item($0.key) })
        #expect(model.reading.value?.turns.first?.items == items)
    }

    @Test func preservesDisclosuresThroughResolutionAndPrependAndPrunesRemovedKeys() throws {
        let pending = tool(2, .reads, status: .pending)
        let model = SessionChatModel()
        model.apply(.available(transcript([turn([pending, tool(3, .reads)])], hasOlder: true)))
        func firstBurst() -> ChatTimelineProjection.WorkBurst? {
            guard let row = model.timeline.rowContaining(key(3)), case .work(let burst) = row.content else { return nil }
            return burst
        }
        let burst = try #require(firstBurst())
        model.toggleExpanded(burst)
        model.toggleExpanded(pending.key)

        let resolved = tool(2, .reads, status: .completed, output: ChatText("result"))
        model.apply(.available(transcript([turn([tool(1, .reads), resolved, tool(3, .reads)])])))
        let prepended = try #require(firstBurst())
        #expect(model.isExpanded(prepended))
        #expect(model.expandedKeys == [resolved.key])
        #expect(prepended.items[1] == resolved)

        model.apply(.available(transcript([turn([tool(2, .reads, generation: "new")])])))
        #expect(model.expandedKeys.isEmpty)
        #expect(!model.isExpanded(prepended))
        model.apply(.available(transcript([turn([resolved])])))
        guard case .work(let returned) = model.timeline.rows.first?.content else {
            Issue.record("Expected one read without a subject to stay discoverable")
            return
        }
        #expect(!model.isExpanded(returned))
        #expect(model.expandedKeys.isEmpty)
    }

    @Test func countsOnlyItemsAfterTheSeenKeyAndDoesNotGuessAfterReplacement() {
        let model = SessionChatModel()
        let pending = tool(2, .runs, status: .pending)
        model.apply(.available(transcript([turn([pending], state: .ended)], hasOlder: true)))
        model.setFollowingLatest(false)

        let resolved = tool(2, .runs, status: .completed, output: ChatText("done"))
        model.apply(.available(transcript([turn([tool(1, .reads), resolved], state: .running)])))
        #expect(model.lastSeenKey == resolved.key)
        #expect(model.unreadCount == 0)
        #expect(model.latestLabel == "Latest")

        // Reused provider locator, different part of the same record.
        let reply = ChatItem(key: key(2, part: 1), content: .message(body: ChatText("Hello")))
        model.apply(.available(transcript([turn([tool(1, .reads), resolved, reply])])))
        model.activity = .essential
        #expect(model.unreadCount == 1)
        #expect(model.latestLabel == "Latest (1 new)")

        let replacement = tool(2, .runs, generation: "new")
        model.apply(.available(transcript([turn([replacement])])))
        #expect(!model.isFollowingLatest)
        #expect(model.unreadCount == nil)
        #expect(model.latestLabel == "Latest")
        model.setFollowingLatest(true)
        #expect(model.lastSeenKey == replacement.key)
        #expect(model.latestLabel == nil)
        #expect(model.unreadCount == 0)
    }

    @Test func aSeamMeansProviderConversationChangeNotGenerationChange() {
        let claude = ChatConversation(harness: "claude", agentSessionID: "one")
        let codex = ChatConversation(harness: "codex", agentSessionID: "one")
        let next = ChatConversation(harness: "codex", agentSessionID: "two")
        let prompt = item(1, .request(from: .person, body: ChatText("look at the log")))
        let tailRequest = item(0, .request(from: .injected, body: ChatText("not the opening prompt")))
        let injected = item(2, .request(from: .injected, body: ChatText("new steer")), generation: "codex")
        let nextPrompt = item(1, .request(from: .person, body: ChatText("continue")), generation: "new thread")
        let turns = [
            ChatTurn(key: nil, conversation: claude, state: .ended, items: [tailRequest]),
            turn([prompt], in: claude),
            turn([item(1, .message(body: ChatText("reply")), generation: "reloaded")], in: claude),
            turn([injected], in: codex),
            turn([nextPrompt], in: next)
        ]
        let timeline = ChatTimelineProjection(turns: turns)
        let seams = timeline.rows.compactMap { row -> ChatConversation? in
            if case .seam(let conversation, _) = row.content { return conversation }
            return nil
        }
        #expect(seams == [codex, next])
        #expect(timeline.rows.map(\.turnIndex) == [0, 1, 2, 3, 3, 4, 4])
        #expect(timeline.turns.map(\.answeringPrompt) == [nil, prompt, nil, injected, nextPrompt])
    }

    @Test func loadingTheOpeningPromptKeepsVisibleScrollTargets() throws {
        let reply = item(2, .message(body: ChatText("A reply in the tail page")))
        let tail = ChatTurn(key: nil, conversation: conversation, state: .ended, items: [reply])
        let before = ChatTimelineProjection(turns: [tail])
        let target = try #require(before.rows.first?.id)
        let prompt = item(1, .request(from: .person, body: ChatText("The opening prompt")))
        let after = ChatTimelineProjection(turns: [turn([prompt, reply])])
        let index = try #require(after.indexByID[target])
        #expect(index == 1)
        #expect(after.rows[index].id == .item(reply.key))
        #expect(!after.rows[index].followsWork)
        #expect(after.turns[after.rows[index].turnIndex].answeringPrompt == prompt)
    }

    @Test func copyTurnKeepsMarkdownAndMarksMissingTextWithoutCopyingToolChrome() {
        let items = [
            item(1, .request(from: .person, body: ChatText("**Why?**"))),
            item(2, .thought(body: ChatText("private to the transcript"))),
            tool(3, .runs, status: .failed, output: ChatText("error")),
            item(4, .message(body: ChatText("🧪", totalBytes: 19, hasMore: true))),
            item(5, .omittedRecord(reason: "too large", sourceBytes: 100))
        ]
        let bounded = ChatTurn(key: nil, conversation: conversation, state: .ended, items: items)
        #expect(bounded.markdown == """
            > The start of this turn is not loaded.

            **Why?**

            🧪

            > 15 bytes not loaded.

            > Record not shown (100 bytes). too large
            """)
    }

    @Test func unreadableAndFailedReadsKeepTheLastGoodRowsAndReceiptTime() {
        let model = SessionChatModel()
        let unreadable = ChatTranscript(source: .unreadable(reason: "SQLite busy"))
        model.apply(.available(unreadable))
        #expect(model.reading.value == nil)
        #expect(model.reading.failure == .machine("SQLite busy"))

        let good = transcript([turn([tool(1, .runs)], state: .running)], hasOlder: true)
        let readAt = Date(timeIntervalSince1970: 1_000)
        model.apply(.available(good), receivedAt: readAt)
        model.toggleExpanded(key(1))
        model.draft = "wait until you're back"
        #expect(model.canSubmit)
        #expect(model.submitLabel() == "Steer")

        let later = readAt.addingTimeInterval(30)
        model.apply(.available(unreadable), receivedAt: later)
        #expect(model.reading == Reading.available(good).failed(.machine("SQLite busy")))
        #expect(model.receivedAt == readAt)
        #expect(model.expandedKeys == [key(1)])
        #expect(model.canSubmit)

        model.apply(.unavailable(lastGood: nil, reason: .machine("connection lost")), receivedAt: later)
        #expect(model.reading == Reading.available(good).failed(.machine("connection lost")))
        #expect(model.receivedAt == readAt)
        #expect(!model.canSubmit)

        let facts = ChatTranscript(source: .factsOnly(reason: "expired", turnCount: 7))
        model.apply(.available(facts), receivedAt: later)
        #expect(model.reading.current == facts)
        #expect(model.receivedAt == later)
        #expect(model.submitLabel() == "Send")
        #expect(model.draft == "wait until you're back")
        #expect(model.canSubmit)
        #expect(model.timeline.turns.isEmpty)
    }

    @Test(arguments: [false, true])
    func servedUnreadablePageAllowsSubmitAndManualResend(hasLastGood: Bool) async throws {
        let model = SessionChatModel()
        let good = hasLastGood ? transcript([turn([tool(1, .runs)])]) : nil
        let unreadable = ChatTranscript(source: .unreadable(reason: "SQLite busy"))
        if let good { model.apply(.available(good)) }
        model.draft = "check the queue"

        model.apply(.available(unreadable))
        #expect(model.reading.value == good)
        #expect(model.canSubmit)
        await model.submit { _, _, _ in throw URLError(.networkConnectionLost) }
        let unconfirmed = try #require(model.submissions.first)
        #expect(model.canResend(unconfirmed))

        model.apply(.available(unreadable).failed(.machine("Offline")))
        model.draft = "keep this draft"
        #expect(!model.canSubmit)
        #expect(!model.canResend(unconfirmed))
        #expect(model.reading.value == good)
        #expect(model.reading.failure == .machine("Offline"))

        model.apply(.available(unreadable))
        #expect(model.canSubmit)
        #expect(model.canResend(unconfirmed))
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Delivery waits for the next tool call.")
        await model.resend(unconfirmed.id) { body, requestID, _ in
            #expect(body == unconfirmed.body)
            #expect(requestID == unconfirmed.id)
            return receipt
        }
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "keep this draft")
    }

    @Test func recallsTheLastWholePersonPromptOnlyIntoAnEmptyDraft() {
        let model = SessionChatModel()
        let earlier = item(1, .request(from: .person, body: ChatText("Earlier")))
        let prompt = item(2, .request(from: .person, body: ChatText("  Keep the spaces\n")))
        let injected = item(3, .request(from: .injected, body: ChatText("Workflow notice")))
        model.apply(.available(transcript([turn([earlier]), turn([prompt, injected])])))
        #expect(model.recallLastPrompt())
        #expect(model.draft == "  Keep the spaces\n")
        model.draft = "new draft"
        #expect(!model.recallLastPrompt())
        #expect(model.draft == "new draft")

        let cut = item(4, .request(from: .person, body: ChatText("partial", totalBytes: 500, hasMore: true)))
        model.apply(.available(transcript([turn([earlier]), turn([cut])])))
        model.draft = ""
        #expect(!model.recallLastPrompt())
        #expect(model.draft.isEmpty)
    }

    @Test func recallsAJustSentDraftBeforeTheProviderTranscriptFlushes() async {
        let model = SessionChatModel()
        let earlier = item(1, .request(from: .person, body: ChatText("Earlier")))
        model.apply(.available(transcript([turn([earlier])])))
        let sent = ChatDraft(text: "  Keep the attachment", attachments: [.image(
            path: ".lf/scratch/attachments/capture.png", byteCount: 12
        )])
        model.composerDraft = sent
        await model.submit { body, _, _ in
            #expect(body == sent.wire)
            return ChatSteerReceipt(steerID: "one", sentence: "Saved")
        }
        #expect(model.recallLastPrompt())
        #expect(model.composerDraft == sent)
        #expect(!model.recallLastPrompt())
    }

    @Test func imageImportBlocksSendAndDoesNotRestoreAnImageAfterReset() async {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "With an image"
        let (received, receive) = AsyncStream<Void>.makeStream()
        let (results, finish) = AsyncStream<ChatAttachment>.makeStream()
        let (returned, returnedImage) = AsyncStream<Void>.makeStream()
        model.attachImages([{ .data(Data()) }], using: { _ in
            receive.yield(())
            defer { returnedImage.yield(()) }
            for await attachment in results { return attachment }
            throw CancellationError()
        })
        var started = received.makeAsyncIterator()
        _ = await started.next()
        #expect(model.isAttachingImage)
        #expect(!model.canSubmit)

        model.resetComposer()
        model.draft = "New draft"
        #expect(!model.isAttachingImage)
        #expect(model.canSubmit)
        finish.yield(.image(path: ".lf/scratch/attachments/old.png", byteCount: 10))
        finish.finish()
        var completed = returned.makeAsyncIterator()
        _ = await completed.next()
        #expect(model.composerDraft == ChatDraft(text: "New draft"))
    }

    @Test func oneExplicitSubmitKeepsTheExactBodyAndRefreshesDeliveryBySteerID() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .noConversation)))
        model.draft = " \n "
        await model.submit { _, _, _ in
            Issue.record("Whitespace is not a steer")
            throw CancellationError()
        }
        #expect(model.submissions.isEmpty)
        model.draft = "  **Review**\n"
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved. The Session is set to wake in its terminal.")
        await model.submit { body, id, _ in
            #expect(body == "  **Review**\n")
            #expect(model.submissions.count == 1)
            #expect(model.submissions.first?.id == id)
            #expect(model.submissions.first?.body == body)
            #expect(model.submissions.first?.state == .submitting)
            model.dismiss(id)
            #expect(!model.submissions.isEmpty)
            model.draft = "next draft"
            #expect(!model.canSubmit)
            await model.submit { _, _, _ in
                Issue.record("Duplicate in-flight submit")
                throw CancellationError()
            }
            return receipt
        }
        #expect(model.draft == "next draft")
        let saved = try #require(model.submissions.first)
        #expect(saved.state == .saved(receipt))
        #expect(model.canSubmit)

        model.apply("Unknown steer", forSteer: saved.id)
        #expect(model.submissions == [saved])
        let delivered = "Delivered to the Session."
        model.apply(delivered, forSteer: receipt.steerID)
        #expect(model.submissions.first?.state == .saved(ChatSteerReceipt(steerID: receipt.steerID, sentence: delivered)))
        #expect(model.submissions.first?.id == saved.id)
        #expect(model.submissions.first?.body == saved.body)
    }

    @Test func hostReceiptSettlesAnUnconfirmedRequestWithoutResending() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "check the queue"
        var attempts = 0
        let steer: SessionChatModel.Steer = { _, _, _ in
            attempts += 1
            throw URLError(.networkConnectionLost)
        }
        await model.submit(using: steer)
        let unconfirmed = try #require(model.submissions.first)
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Delivered to the Session.")
        model.apply(receipt, forRequest: receipt.steerID)
        #expect(model.submissions == [unconfirmed])

        model.apply(receipt, forRequest: unconfirmed.id)
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.submissions.first?.id == unconfirmed.id)
        #expect(model.submissions.first?.body == unconfirmed.body)
        await model.resend(unconfirmed.id, using: steer)
        #expect(attempts == 1)
    }

    @Test func rejectedSteerRestoresTheDraftUnlessThereIsNewText() async {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "keep this"
        await model.submit { _, _, _ in throw SessionChatModel.SteerRejected("Session unavailable") }
        #expect(model.draft == "keep this")
        #expect(model.submissions.last?.state == .failed(reason: "Session unavailable"))
        await model.submit { _, _, _ in
            model.draft = "new text"
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.draft == "new text")
    }

    @Test func completionUsesThePrefixAtTheCaretAndReplacesTheWholeToken() throws {
        let text = "🧭 compare @another.swift with @b"
        let trigger = try #require(ChatCompletionTrigger(in: text, caret: "🧭 compare @an".utf16.count))
        #expect(trigger.kind == .file)
        #expect(trigger.query == "an")
        #expect((text as NSString).substring(with: trigger.range) == "@another.swift")
        #expect(ChatCompletionTrigger(in: "jack@example.com", caret: 16) == nil)
        #expect(ChatCompletionTrigger(in: "see #LO", caret: 7)?.kind == .work)
        #expect(ChatCompletionTrigger(in: "try $de", caret: 7)?.kind == .skill)
    }

    @Test func stashSwapsWholeDraftsAndRejectedSteerRestoresAttachments() async {
        let model = SessionChatModel()
        let reply = item(1, .message(body: ChatText("Use the queue\nthen check it.")))
        model.apply(.available(transcript([turn([reply])])))
        model.citeFocusedTurn()
        model.draft = "compare @a with @b"
        let cited = model.composerDraft
        let originalID = model.draftID
        #expect(cited.attachments == [.quote(text: "Use the queue\nthen check it.", source: reply.key)])
        model.toggleStash()
        #expect(model.composerDraft.isEmpty)
        model.draft = "typed in between"
        model.toggleStash()
        #expect(model.stash?.draft.text == "typed in between")
        #expect(model.composerDraft == cited)

        await model.submit { body, requestID, _ in
            #expect(requestID == originalID)
            #expect(body == "> Use the queue\n> then check it.\n\ncompare @a with @b")
            #expect(model.composerDraft.isEmpty)
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.composerDraft == cited)
        #expect(model.submissions.last?.draft == cited)
        #expect(model.draftID != nil && model.draftID != originalID)
        #expect(model.stash?.draft.text == "typed in between")
        #expect(!model.recallLastPrompt())
        model.resetComposer()
        #expect(model.composerDraft.isEmpty)
        #expect(model.stash == nil)
    }

    @Test func pasteMeasuresUTF8AndFencesTheOriginalText() {
        var draft = ChatDraft()
        let threshold = String(repeating: "é", count: 16_384)
        let atThreshold = draft.attachPaste(threshold)
        let paste = threshold + "\n```\n"
        let attached = draft.attachPaste(paste)
        #expect(!atThreshold)
        #expect(attached)
        #expect(draft.attachments == [.paste(paste)])
        #expect(draft.text.isEmpty)
        #expect(draft.wire == "````\n" + paste + "````")
    }

    @Test func findRevealsOnlyTheActiveMatchWithoutChangingManualDisclosures() async throws {
        let manual = tool(1, .edits, output: ChatText("keep open"))
        let read = tool(2, .reads, output: ChatText("needle"))
        let thought = item(3, .thought(body: ChatText("Needle in a **thought**")))
        let model = SessionChatModel()
        model.apply(.available(transcript([turn([manual, read, thought])])))
        guard case .work(let burst) = model.timeline.rows[1].content else {
            Issue.record("Expected a grouped read burst")
            return
        }
        model.toggleExpanded(manual.key)
        model.openFind()
        model.queryFind("needle")
        await model.refreshFind(referencePrefixes: [])
        #expect(model.find?.label == "1 of 2")
        #expect(model.isExpanded(burst))
        #expect(model.isExpanded(read.key))
        #expect(!model.isExpanded(thought.key))

        model.stepFind(-1)
        #expect(model.find?.label == "2 of 2")
        #expect(model.isExpanded(burst))
        #expect(!model.isExpanded(read.key))
        #expect(model.find?.current?.row == .item(burst.id))
        #expect(model.isExpanded(thought.key))
        #expect(model.find?.proseHighlight(for: thought.key)?.range == NSRange(location: 0, length: 6))
        model.closeFind()
        #expect(!model.isExpanded(burst))
        #expect(model.isExpanded(manual.key))
        #expect(!model.isExpanded(thought.key))
        #expect(model.expandedKeys == [manual.key])
    }

    @Test func findOnlyClaimsAbsenceWhenTheWindowIsComplete() async {
        let model = SessionChatModel()
        let hidden = item(1, .thought(body: ChatText("needle")))
        model.activity = .essential
        model.apply(.available(transcript([turn([hidden])])))
        model.openFind()
        model.queryFind("needle")
        await model.refreshFind(referencePrefixes: [])
        #expect(model.find?.label == "No matches")

        model.apply(.available(transcript([turn([hidden])], hasOlder: true)))
        await model.refreshFind(referencePrefixes: [])
        #expect(model.find?.label == "No matches in the loaded transcript")

        let bounded = tool(2, .reads, output: ChatText("preview", totalBytes: 100, hasMore: true))
        model.apply(.available(transcript([turn([bounded])])))
        await model.refreshFind(referencePrefixes: [])
        #expect(model.find?.label == "No matches in the loaded transcript")
    }

    @Test func escapePeelsTheReadingAndEditingLayersInOrder() {
        let model = SessionChatModel()
        model.apply(.available(transcript([turn([item(1, .message(body: ChatText("Reply")))])])))
        model.focusTurn(-1)
        model.openFind()
        model.openCommandList()
        var completion = true
        model.citation = ChatCitationSelection(source: item(1, .message(body: ChatText("Reply"))).key, text: "Reply")
        var composer = true
        func escape() -> Bool {
            model.handleEscape(
                dismissCompletion: { defer { completion = false }; return completion },
                leaveComposer: { defer { composer = false }; return composer }
            )
        }
        #expect(escape())
        #expect(!model.commandListOpen && completion)
        #expect(escape())
        #expect(!completion && model.find != nil)
        #expect(escape())
        #expect(model.find == nil && model.citation != nil)
        #expect(escape())
        #expect(model.citation == nil && composer)
        #expect(escape())
        #expect(!composer && model.focusedTurn != nil)
        #expect(escape())
        #expect(model.focusedTurn == nil)
        #expect(!escape())
    }

    @Test func restoredSubmissionIsUnconfirmedAndDoesNotReplaceAReceipt() throws {
        let model = SessionChatModel()
        model.draft = "next draft"
        model.restoreSubmission(id: "pending", body: "original", state: .unconfirmed(reason: "Receipt missing"))
        let restored = try #require(model.submissions.first)
        #expect(restored.id == "pending")
        #expect(restored.body == "original")
        #expect(restored.state == .unconfirmed(reason: "Receipt missing"))
        #expect(!model.canResend(restored))

        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved")
        model.apply(receipt, forRequest: restored.id)
        model.restoreSubmission(id: restored.id, body: restored.body, state: .unconfirmed(reason: "Receipt missing"))
        #expect(model.submissions.count == 1)
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "next draft")
    }

    @Test func aLateRejectionDoesNotRestoreAResetComposer() async {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "forget this"
        await model.submit { _, _, _ in
            model.resetComposer()
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.submissions.isEmpty)
        #expect(model.draft.isEmpty)
    }

    @Test func uncertainSteerIsNeverReplayedOnRecoveryAndResendReusesItsID() async throws {
        let model = SessionChatModel()
        let fresh = Reading.available(ChatTranscript(source: .read))
        model.apply(fresh)
        model.draft = "check the queue"
        let lost = URLError(.networkConnectionLost)
        var attempts = 0
        await model.submit { _, _, _ in attempts += 1; throw lost }
        let unconfirmed = try #require(model.submissions.first)
        #expect(unconfirmed.state == .unconfirmed(reason: lost.localizedDescription))
        #expect(unconfirmed.body == "check the queue")
        #expect(model.draft.isEmpty)

        model.apply(fresh.failed(.machine("offline")))
        model.draft = "another draft"
        await model.submit { _, _, _ in
            Issue.record("A stale reading must not submit")
            throw CancellationError()
        }
        await model.resend(unconfirmed.id) { _, _, _ in
            Issue.record("A stale reading must not resend")
            throw CancellationError()
        }
        model.apply(fresh)
        #expect(attempts == 1)
        #expect(model.submissions == [unconfirmed])

        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved exactly as requested")
        await model.resend(unconfirmed.id) { body, id, _ in
            attempts += 1
            #expect(body == unconfirmed.body)
            #expect(id == unconfirmed.id)
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.submissions.first?.state == .unconfirmed(reason: "Resend rejected. Session unavailable"))
        #expect(model.draft == "another draft")

        await model.resend(unconfirmed.id) { body, id, _ in
            attempts += 1
            #expect(body == unconfirmed.body)
            #expect(id == unconfirmed.id)
            return receipt
        }
        #expect(attempts == 3)
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "another draft")

        await model.submit { _, _, _ in throw lost }
        let dismissed = try #require(model.submissions.last)
        model.dismiss(dismissed.id)
        await model.resend(dismissed.id) { _, _, _ in
            Issue.record("A dismissed steer must not resend")
            throw CancellationError()
        }
        #expect(model.submissions.count == 1)
    }

    private var conversation: ChatConversation { ChatConversation(harness: "codex", agentSessionID: "thread") }

    private func key(_ record: Int, generation: String = "current", part: UInt32 = 0) -> ChatItemKey {
        ChatItemKey(sourceGen: generation, recordLocator: String(record), partOrdinal: part)
    }

    private func item(_ record: Int, _ content: ChatItem.Content, generation: String = "current") -> ChatItem {
        ChatItem(key: key(record, generation: generation), content: content)
    }

    private func tool(
        _ record: Int, _ effect: ChatItem.ToolEffect, status: ChatItem.ToolStatus = .completed,
        output: ChatText? = nil, duration: Duration? = nil, at: String? = nil, generation: String = "current",
        name: String = "provider-tool", subject: TranscriptToolSubject? = nil
    ) -> ChatItem {
        // Default to the same name for each effect so the projection cannot pass by guessing names.
        ChatItem(key: key(record, generation: generation), at: at,
                 content: .tool(name: name, effect: effect, status: status, subject: subject, input: nil, output: output, duration: duration))
    }

    private func durationText(_ seconds: Double) -> String {
        seconds.formatted(.number.precision(.fractionLength(1))) + "s"
    }

    private func turn(_ items: [ChatItem], in conversation: ChatConversation? = nil, state: ChatTurn.State = .ended) -> ChatTurn {
        ChatTurn(key: items.first?.key, conversation: conversation ?? self.conversation, state: state, items: items)
    }

    private func transcript(_ turns: [ChatTurn], hasOlder: Bool = false) -> ChatTranscript {
        ChatTranscript(source: .read, hasOlder: hasOlder, turns: turns)
    }
}
