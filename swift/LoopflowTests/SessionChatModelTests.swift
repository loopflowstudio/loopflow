import Foundation
import Testing
@testable import Loopflow

@MainActor
struct SessionChatModelTests {
    @Test func clustersOnlyAdjacentReadsWithCompleteTiming() {
        let items = [
            tool(1, .reads, duration: .milliseconds(100), at: "2026-12-06T12:00:00Z"),
            tool(2, .reads, duration: .milliseconds(200), at: "2026-12-06T12:00:00.100Z"),
            tool(3, .reads, status: .failed),
            tool(4, .reads, duration: .milliseconds(500)),
            tool(5, .reads),
            tool(6, .other),
            tool(7, .other),
            tool(8, .reads),
            item(9, .thought(body: ChatText("thinking"))),
            tool(10, .reads)
        ]
        let turns = [turn(items), turn([tool(11, .reads)])]
        let timeline = ChatTimelineProjection(turns: turns)
        #expect(timeline.rows.map(\.id) == [
            .reads(key(1)), .item(key(3)), .reads(key(4)), .item(key(6)), .item(key(7)),
            .reads(key(8)), .item(key(9)), .reads(key(10)), .reads(key(11))
        ])
        let clusters = timeline.rows.compactMap { row -> ChatTimelineProjection.ReadCluster? in
            if case .reads(let cluster) = row.content { return cluster }
            return nil
        }
        #expect(timeline.rows.map(\.followsTool) == [false, true, true, true, true, true, true, false, false])
        #expect(clusters.map(\.label) == ["2 reads", "2 reads", "1 read", "1 read", "1 read"])
        #expect(clusters.map(\.durationLabel) == [durationText(0.3), nil, nil, nil, nil])
    }

    @Test func parallelReadsQueuedBehindACommandCountTheirTimeOnce() {
        let at = "2026-12-06T12:00:00Z"
        let command = tool(0, .runs, duration: .milliseconds(200), at: at, name: "Bash")
        let reads = ["Read", "grep", "glob", "web_search", "webfetch"].enumerated().map { index, name in
            tool(index + 1, .reads, duration: .milliseconds(300), at: at, name: name)
        }
        let timeline = ChatTimelineProjection(turns: [turn([command] + reads)])
        #expect(timeline.rows.map(\.id) == [.item(command.key), .reads(key(1))])
        guard case .reads(let cluster) = timeline.rows.last?.content else {
            Issue.record("Expected a read cluster after Bash")
            return
        }
        #expect(cluster.label == "5 reads")
        #expect(cluster.durationLabel == durationText(0.3))
    }

    @Test func readTimingMergesStaggeredSpansWithoutCountingIdleGaps() throws {
        let items = [
            tool(1, .reads, duration: .milliseconds(400), at: "2026-12-06T13:00:00.1+01:00"),
            tool(2, .reads, duration: .milliseconds(300), at: "2026-12-06T12:00:00Z"),
            tool(3, .reads, duration: .milliseconds(100), at: "2026-12-06T00:00:03.250000-12:00"),
            tool(4, .reads, duration: .milliseconds(100), at: "2026-12-06T12:00:00.2Z")
        ]
        let cluster = try #require(ChatTimelineProjection.ReadCluster(items: items))
        #expect(cluster.items == items)
        #expect(cluster.durationLabel == durationText(0.6))
    }

    @Test(arguments: [nil, "not a timestamp", "2026-12-06T12:00:00Zjunk"] as [String?])
    func missingOrUnparseableStartOmitsClusterTiming(_ at: String?) throws {
        let cluster = try #require(ChatTimelineProjection.ReadCluster(items: [
            tool(1, .reads, duration: .milliseconds(300), at: "2026-12-06T12:00:00Z"),
            tool(2, .reads, duration: .milliseconds(100), at: at)
        ]))
        #expect(cluster.label == "2 reads")
        #expect(cluster.durationLabel == nil)
    }

    @Test func measuredZeroIsNotMissingTiming() throws {
        let at = "2026-12-06T12:00:00Z"
        let zero = tool(1, .reads, duration: .zero, at: at)
        let running = tool(2, .reads, status: .running, at: at)
        let measured = try #require(ChatTimelineProjection.ReadCluster(items: [zero]))
        let incomplete = try #require(ChatTimelineProjection.ReadCluster(items: [zero, running]))
        #expect(measured.durationLabel == durationText(0))
        #expect(incomplete.durationLabel == nil)
    }

    @Test func densityDoesNotHideFailuresOrOmittedRecords() {
        let items = [
            item(1, .request(from: .person, body: ChatText("review it"))),
            item(2, .thought(body: ChatText("thinking"))),
            tool(3, .reads), tool(4, .runs), tool(5, .edits), tool(6, .other),
            tool(7, .reads, status: .failed), tool(8, .runs, status: .failed),
            item(9, .message(body: ChatText("found it"))),
            item(10, .omittedRecord(reason: "too large", sourceBytes: 16_000_000))
        ]
        let model = SessionChatModel()
        model.apply(.available(transcript([turn(items)])))
        #expect(model.density == .compact)
        #expect(model.timeline.rows.count == items.count)
        model.density = .zen
        #expect(model.timeline.rows.map(\.id) == [1, 5, 7, 8, 9, 10].map { .item(key($0)) })
        model.density = .all
        #expect(model.timeline.rows.map(\.id) == items.map { .item($0.key) })
        #expect(model.reading.value?.turns.first?.items == items)
    }

    @Test func preservesDisclosuresThroughResolutionAndPrependAndPrunesRemovedKeys() throws {
        let pending = tool(2, .reads, status: .pending)
        let model = SessionChatModel()
        model.apply(.available(transcript([turn([pending, tool(3, .reads)])], hasOlder: true)))
        func firstCluster() -> ChatTimelineProjection.ReadCluster? {
            guard case .reads(let cluster) = model.timeline.rows.first?.content else { return nil }
            return cluster
        }
        let cluster = try #require(firstCluster())
        model.toggleExpanded(cluster)
        model.toggleExpanded(pending.key)

        let resolved = tool(2, .reads, status: .completed, output: ChatText("result"))
        model.apply(.available(transcript([turn([tool(1, .reads), resolved, tool(3, .reads)])])))
        let prepended = try #require(firstCluster())
        #expect(model.isExpanded(prepended))
        #expect(model.expandedKeys == [resolved.key])
        #expect(prepended.items[1] == resolved)

        model.apply(.available(transcript([turn([tool(2, .reads, generation: "new")])])))
        #expect(model.expandedKeys.isEmpty)
        #expect(!model.isExpanded(prepended))
        model.apply(.available(transcript([turn([resolved])])))
        let returned = try #require(firstCluster())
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
        model.density = .zen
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
        #expect(!after.rows[index].followsTool)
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
        #expect(model.reading.failure == "SQLite busy")

        let good = transcript([turn([tool(1, .runs)], state: .running)], hasOlder: true)
        let readAt = Date(timeIntervalSince1970: 1_000)
        model.apply(.available(good), receivedAt: readAt)
        model.toggleExpanded(key(1))
        model.draft = "wait until you're back"
        #expect(model.canSubmit)
        #expect(model.submitLabel == "Steer")

        let later = readAt.addingTimeInterval(30)
        model.apply(.available(unreadable), receivedAt: later)
        #expect(model.reading == Reading.available(good).failed("SQLite busy"))
        #expect(model.receivedAt == readAt)
        #expect(model.expandedKeys == [key(1)])
        #expect(model.canSubmit)

        model.apply(.unavailable(lastGood: nil, reason: "connection lost"), receivedAt: later)
        #expect(model.reading == Reading.available(good).failed("connection lost"))
        #expect(model.receivedAt == readAt)
        #expect(!model.canSubmit)

        let facts = ChatTranscript(source: .factsOnly(reason: "expired", turnCount: 7))
        model.apply(.available(facts), receivedAt: later)
        #expect(model.reading.current == facts)
        #expect(model.receivedAt == later)
        #expect(model.submitLabel == "Send")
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
        await model.submit { _, _ in throw URLError(.networkConnectionLost) }
        let unconfirmed = try #require(model.submissions.first)
        #expect(model.canResend(unconfirmed))

        model.apply(.available(unreadable).failed("Offline"))
        model.draft = "keep this draft"
        #expect(!model.canSubmit)
        #expect(!model.canResend(unconfirmed))
        #expect(model.reading.value == good)
        #expect(model.reading.failure == "Offline")

        model.apply(.available(unreadable))
        #expect(model.canSubmit)
        #expect(model.canResend(unconfirmed))
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Delivery waits for the next tool call.")
        await model.resend(unconfirmed.id) { body, requestID in
            #expect(body == unconfirmed.body)
            #expect(requestID == unconfirmed.id)
            return receipt
        }
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "keep this draft")
    }

    @Test func sourceAbsenceDoesNotConfuseEmptyHistoryWithMissingText() {
        #expect(ChatTranscript(source: .noConversation).emptyTitle == "No conversation yet")
        #expect(ChatTranscript(source: .read).emptyTitle == "No messages yet")
        #expect(ChatTranscript(source: .factsOnly(reason: "expired", turnCount: 7)).emptyTitle == nil)
        #expect(ChatTranscript(source: .unreadable(reason: "SQLite busy")).emptyTitle == nil)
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

    @Test func oneExplicitSubmitKeepsTheExactBodyAndRefreshesDeliveryBySteerID() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .noConversation)))
        model.draft = " \n "
        await model.submit { _, _ in
            Issue.record("Whitespace is not a steer")
            throw CancellationError()
        }
        #expect(model.submissions.isEmpty)
        model.draft = "  **Review**\n"
        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved. The Session is set to wake in its terminal.")
        await model.submit { body, id in
            #expect(body == "  **Review**\n")
            #expect(model.submissions.count == 1)
            #expect(model.submissions.first?.id == id)
            #expect(model.submissions.first?.body == body)
            #expect(model.submissions.first?.state == .submitting)
            model.dismiss(id)
            #expect(!model.submissions.isEmpty)
            model.draft = "next draft"
            #expect(!model.canSubmit)
            await model.submit { _, _ in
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
        let steer: SessionChatModel.Steer = { _, _ in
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
        await model.submit { _, _ in throw SessionChatModel.SteerRejected("Session unavailable") }
        #expect(model.draft == "keep this")
        #expect(model.submissions.last?.state == .failed(reason: "Session unavailable"))
        await model.submit { _, _ in
            model.draft = "new text"
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.draft == "new text")
    }

    @Test func completingAReferenceEditsOnlyTheTextAtTheCaret() throws {
        let source = "🧭 compare @a with @b"
        var draft = ChatDraft(text: source)
        #expect(draft.wire == source)
        let caret = "🧭 compare @a".utf16.count
        let trigger = try #require(ChatCompletionTrigger(in: source, caret: caret))
        #expect(trigger.kind == .file)
        #expect(trigger.query == "a")
        let accepted = draft.accept(.init(token: "@a.swift"), for: trigger)
        #expect(accepted == NSRange(location: "🧭 compare @a.swift".utf16.count, length: 0))
        #expect(draft.wire == "🧭 compare @a.swift with @b")
        #expect(draft.attachments.isEmpty)
        #expect(draft.accept(.init(token: "@stale"), for: trigger) == nil)
        let middle = try #require(ChatCompletionTrigger(in: draft.text, caret: caret))
        let edited = draft.accept(.init(token: "@another.swift"), for: middle)
        #expect(edited != nil)
        #expect(draft.wire == "🧭 compare @another.swift with @b")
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
        #expect(cited.attachments == [.quote(text: "Use the queue\nthen check it.", source: reply.key)])
        model.toggleStash()
        #expect(model.composerDraft.isEmpty)
        model.draft = "typed in between"
        model.toggleStash()
        #expect(model.stash?.text == "typed in between")
        #expect(model.composerDraft == cited)

        await model.submit { body, _ in
            #expect(body == "> Use the queue\n> then check it.\n\ncompare @a with @b")
            #expect(model.composerDraft.isEmpty)
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.composerDraft == cited)
        #expect(model.submissions.last?.draft == cited)
        #expect(model.stash?.text == "typed in between")
        #expect(!model.recallLastPrompt())
        model.resetComposer()
        #expect(model.composerDraft.isEmpty)
        #expect(model.stash == nil)
    }

    @Test func pasteMeasuresUTF8AndFencesTheOriginalText() {
        var draft = ChatDraft()
        let threshold = String(repeating: "é", count: 16_384)
        let atThreshold = draft.attachPaste(threshold, raw: false)
        let paste = threshold + "\n```\n"
        let raw = draft.attachPaste(paste, raw: true)
        let attached = draft.attachPaste(paste, raw: false)
        #expect(!atThreshold)
        #expect(!raw)
        #expect(attached)
        #expect(draft.attachments == [.paste(paste)])
        #expect(draft.text.isEmpty)
        #expect(draft.wire == "````\n" + paste + "````")
    }

    @Test func findRevealsOnlyTheActiveMatchWithoutChangingManualDisclosures() async throws {
        let manual = tool(1, .other, output: ChatText("keep open"))
        let read = tool(2, .reads, output: ChatText("needle"))
        let thought = item(3, .thought(body: ChatText("Needle in a **thought**")))
        let model = SessionChatModel()
        model.apply(.available(transcript([turn([manual, read, thought])])))
        guard case .reads(let cluster) = model.timeline.rows[1].content else {
            Issue.record("Expected a compact read cluster")
            return
        }
        model.toggleExpanded(manual.key)
        model.openFind()
        model.queryFind("needle")
        await model.refreshFind(referencePrefixes: [])
        #expect(model.find?.label == "1 of 2")
        #expect(model.isExpanded(cluster))
        #expect(model.isExpanded(read.key))
        #expect(!model.isExpanded(thought.key))

        model.stepFind(-1)
        #expect(model.find?.label == "2 of 2")
        #expect(!model.isExpanded(cluster))
        #expect(model.isExpanded(thought.key))
        #expect(model.find?.proseHighlight(for: thought.key)?.range == NSRange(location: 0, length: 6))
        model.closeFind()
        #expect(model.isExpanded(manual.key))
        #expect(!model.isExpanded(thought.key))
        #expect(model.expandedKeys == [manual.key])
    }

    @Test func findOnlyClaimsAbsenceWhenTheWindowIsComplete() async {
        let model = SessionChatModel()
        let hidden = item(1, .thought(body: ChatText("needle")))
        model.density = .zen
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
        model.restoreUnconfirmed(id: "pending", body: "original", reason: "Receipt missing")
        let restored = try #require(model.submissions.first)
        #expect(restored.id == "pending")
        #expect(restored.body == "original")
        #expect(restored.state == .unconfirmed(reason: "Receipt missing"))
        #expect(!model.canResend(restored))

        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved")
        model.apply(receipt, forRequest: restored.id)
        model.restoreUnconfirmed(id: restored.id, body: restored.body, reason: "Receipt missing")
        #expect(model.submissions.count == 1)
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "next draft")
    }

    @Test func aLateRejectionDoesNotRestoreAResetComposer() async {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "forget this"
        await model.submit { _, _ in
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
        await model.submit { _, _ in attempts += 1; throw lost }
        let unconfirmed = try #require(model.submissions.first)
        #expect(unconfirmed.state == .unconfirmed(reason: lost.localizedDescription))
        #expect(unconfirmed.body == "check the queue")
        #expect(model.draft.isEmpty)

        model.apply(fresh.failed("offline"))
        model.draft = "another draft"
        await model.submit { _, _ in
            Issue.record("A stale reading must not submit")
            throw CancellationError()
        }
        await model.resend(unconfirmed.id) { _, _ in
            Issue.record("A stale reading must not resend")
            throw CancellationError()
        }
        model.apply(fresh)
        #expect(attempts == 1)
        #expect(model.submissions == [unconfirmed])

        let receipt = ChatSteerReceipt(steerID: "steer-1", sentence: "Saved exactly as requested")
        await model.resend(unconfirmed.id) { body, id in
            attempts += 1
            #expect(body == unconfirmed.body)
            #expect(id == unconfirmed.id)
            throw SessionChatModel.SteerRejected("Session unavailable")
        }
        #expect(model.submissions.first?.state == .unconfirmed(reason: "Resend rejected. Session unavailable"))
        #expect(model.draft == "another draft")

        await model.resend(unconfirmed.id) { body, id in
            attempts += 1
            #expect(body == unconfirmed.body)
            #expect(id == unconfirmed.id)
            return receipt
        }
        #expect(attempts == 3)
        #expect(model.submissions.first?.state == .saved(receipt))
        #expect(model.draft == "another draft")

        await model.submit { _, _ in throw lost }
        let dismissed = try #require(model.submissions.last)
        model.dismiss(dismissed.id)
        await model.resend(dismissed.id) { _, _ in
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
        name: String = "provider-tool"
    ) -> ChatItem {
        // Default to the same name for each effect so the projection cannot pass by guessing names.
        ChatItem(key: key(record, generation: generation), at: at,
                 content: .tool(name: name, effect: effect, status: status, input: nil, output: output, duration: duration))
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
