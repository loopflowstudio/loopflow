import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct SessionChatViewTests {
    @Test func loadingEmptyFactsAndReadFailureSayDifferentThings() throws {
        let model = SessionChatModel()
        var retries = 0
        let view = SessionChatView(model: model, actions: actions(retry: { retries += 1 }))
        _ = try view.inspect().find(text: "Reading transcript")
        model.apply(.available(ChatTranscript(source: .noConversation)))
        _ = try view.inspect().find(text: "No conversation yet")
        model.apply(.available(ChatTranscript(source: .read)))
        _ = try view.inspect().find(text: "No messages yet")
        model.apply(.available(ChatTranscript(source: .factsOnly(reason: "Source expired", turnCount: 7))))
        _ = try view.inspect().find(text: "7 recorded turns")
        _ = try view.inspect().find(text: "Source expired")

        let unreadable = SessionChatModel()
        unreadable.draft = "check the queue"
        unreadable.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        let error = try SessionChatView(model: unreadable, actions: actions(retry: { retries += 1 })).inspect()
        _ = try error.find(text: "Transcript unreadable")
        _ = try error.find(text: "Transcript file busy")
        #expect(!(try error.find(button: "Send").isDisabled()))
        try error.find(button: "Retry").tap()
        #expect(retries == 1)
    }

    @Test func staleReadingRetainsRowsAndDraftButCannotSteer() throws {
        let model = SessionChatModel()
        model.draft = "keep this draft"
        let reply = item(1, .message(body: ChatText("Last good reply")))
        let receiptTime = Date(timeIntervalSince1970: 1_000)
        let running = Reading.available(ChatTranscript(source: .read, turns: [turn([reply], state: .running)]))
        model.apply(running, receivedAt: receiptTime)
        var retries = 0
        let view = SessionChatView(model: model, actions: actions(retry: { retries += 1 }))

        #expect(!(try view.inspect().find(button: "Steer").isDisabled()))
        model.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        let busy = try view.inspect()
        _ = try busy.find(textWhere: { text, _ in text.hasPrefix("Was working as of ") })
        _ = try busy.find(text: "Transcript file busy")
        _ = try busy.find(text: "Last good reply")
        #expect(!(try busy.find(button: "Steer").isDisabled()))

        model.apply(running.failed("Machine unreachable"))
        let stale = try view.inspect()
        _ = try stale.find(textWhere: { text, _ in text.hasPrefix("Was working as of ") })
        _ = try stale.find(text: "Machine unreachable")
        _ = try stale.find(text: "Last good reply")
        #expect(try stale.find(button: "Steer").isDisabled())
        try stale.find(button: "Retry").tap()
        #expect(retries == 1)
        #expect(model.draft == "keep this draft")

        let ended = Reading.available(ChatTranscript(source: .read, turns: [turn([reply])]))
        model.apply(ended, receivedAt: receiptTime)
        #expect(!(try view.inspect().find(button: "Send").isDisabled()))
        model.apply(ended.failed("Machine unreachable"))
        _ = try view.inspect().find(textWhere: { text, _ in
            text.hasPrefix("As of ") && text.hasSuffix("Nothing here says it stopped")
        })
        #expect(try view.inspect().find(button: "Send").isDisabled())
    }

    @Test func waitingAndPagingInvokeTheirOwnHostActions() throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("Read that file")))
        let reply = item(2, .message(body: ChatText("A preview", totalBytes: 40, hasMore: true)))
        let omitted = item(3, .omittedRecord(reason: "Record exceeded budget", sourceBytes: 8_000_000))
        let reading = Reading.available(ChatTranscript(source: .read, hasOlder: true, turns: [turn([prompt, reply, omitted])]))
        model.apply(reading)
        var opened = 0
        var pages = 0
        var loaded: [ChatItemKey] = []
        let view = SessionChatView(
            model: model, actions: actions(loadEarlier: { pages += 1 }, loadMore: { loaded.append($0) },
                                           openTerminal: { opened += 1 }),
            waitingInTerminal: "Approve the command in the terminal."
        )
        let chat = try view.inspect()
        _ = try chat.find(text: "Waiting in terminal")
        _ = try chat.find(text: "Approve the command in the terminal.")
        _ = try chat.find(text: "You")
        _ = try chat.find(text: "Read that file")
        _ = try chat.find(text: "31 bytes not loaded")
        _ = try chat.find(text: "Record exceeded budget")
        try chat.find(button: "Open TUI").tap()
        try chat.find(button: "Load earlier").tap()
        try chat.find(button: "Load more").tap()
        #expect(opened == 1)
        #expect(pages == 1)
        #expect(!model.isFollowingLatest)
        #expect(loaded == [reply.key])

        model.apply(.available(ChatTranscript(source: .unreadable(reason: "Transcript file busy"))))
        _ = try view.inspect().find(text: "Waiting in terminal")
        _ = try view.inspect().find(button: "Open TUI")

        model.apply(reading.failed("Offline"))
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "Open TUI") }
        _ = try view.inspect().find(button: "Load earlier")
    }

    @Test func latestOffersToCatchUpWithoutRecountingOlderRows() throws {
        let model = SessionChatModel()
        let recent = item(2, .message(body: ChatText("Last seen")))
        let older = item(1, .request(from: .person, body: ChatText("Earlier")))
        let new = item(3, .message(body: ChatText("New here")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([recent])])))
        model.setFollowingLatest(false)
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([older, recent, new])])))
        let view = SessionChatView(model: model, actions: actions())
        try view.inspect().find(button: "Latest (1 new)").tap()
        #expect(model.isFollowingLatest)
        #expect(model.lastSeenKey == new.key)
    }

    @Test func keepsSteerReceiptVerbatimAndShowsUnconfirmedActions() async throws {
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        let view = SessionChatView(model: model, actions: actions())
        _ = try view.inspect().find(text: "Steer Session")
        model.draft = "sleep awhile"
        let receipt = ChatSteerReceipt(
            steerID: "steer-1", sentence: "Saved to the Session. Delivery waits for the next tool call."
        )
        await model.submit { _, _ in receipt }
        _ = try view.inspect().find(text: receipt.steerID)
        _ = try view.inspect().find(text: receipt.sentence)
        let delivered = "Delivered to the Session."
        model.apply(delivered, forSteer: receipt.steerID)
        _ = try view.inspect().find(text: delivered)
        #expect(throws: InspectionError.self) { try view.inspect().find(text: receipt.sentence) }
        model.draft = "check back"
        await model.submit { _, _ in throw URLError(.networkConnectionLost) }
        _ = try view.inspect().find(text: "Delivery unconfirmed")
        #expect(!(try view.inspect().find(button: "Resend").isDisabled()))
        model.apply(model.reading.failed("Offline"))
        #expect(try view.inspect().find(button: "Resend").isDisabled())
        try view.inspect().find(button: "Dismiss").tap()
        #expect(model.submissions.map(\.state) == [.saved(ChatSteerReceipt(steerID: receipt.steerID, sentence: delivered))])
    }

    @Test func compactReadsAreLazyAndFailuresStayOpenInZen() throws {
        let at = "2026-12-06T12:00:00Z"
        let read = item(1, .tool(name: "Read", effect: .reads, status: .completed, input: nil,
                                 output: ChatText("File contents"), duration: .milliseconds(100)), at: at)
        let grep = item(2, .tool(name: "grep", effect: .reads, status: .completed, input: nil,
                                 output: nil, duration: .milliseconds(300)), at: at)
        let failed = item(3, .tool(name: "Run", effect: .runs, status: .failed, input: ChatText("make"),
                                   output: ChatText("Error details"), duration: nil))
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([read, grep, failed])])))
        let view = SessionChatView(model: model, actions: actions())
        _ = try view.inspect().find(text: "Error details")
        let parallelTime = 0.3.formatted(.number.precision(.fractionLength(1)))
        let reads = try view.inspect().find(button: "2 reads")
        _ = try reads.find(text: "· \(parallelTime)s")
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "File contents") }
        try reads.tap()
        try view.inspect().find(button: "Read").tap()
        _ = try view.inspect().find(text: "File contents")
        model.density = .zen
        _ = try view.inspect().find(text: "Error details")
        #expect(throws: InspectionError.self) { try view.inspect().find(button: "Read") }
    }

    @Test func findMakesCollapsedReadOutputVisibleAndClosingRestoresTheRows() async throws {
        let model = SessionChatModel()
        let read = item(1, .tool(name: "Read", effect: .reads, status: .completed, input: nil,
                                 output: ChatText("The requested line"), duration: nil))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([read])])))
        let view = SessionChatView(model: model, actions: actions())
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "The requested line") }
        model.openFind()
        model.queryFind("requested")
        await model.refreshFind(referencePrefixes: [])
        _ = try view.inspect().find(text: "1 of 1")
        _ = try view.inspect().find(text: "The requested line")
        model.closeFind()
        #expect(throws: InspectionError.self) { try view.inspect().find(text: "The requested line") }
    }

    @Test func restoringStashKeepsTheQuoteChipAndItsRemoveAction() throws {
        let model = SessionChatModel()
        let reply = item(1, .message(body: ChatText("An agent reply")))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([reply])])))
        model.citeFocusedTurn()
        model.toggleStash()
        let view = SessionChatView(model: model, actions: actions())
        try view.inspect().find(button: "Restore stash").tap()
        _ = try view.inspect().find(button: "An agent reply")
        let remove = try view.inspect().find(ViewType.Button.self, where: {
            (try? $0.accessibilityLabel().string()) == "Remove attachment"
        })
        try remove.tap()
        #expect(model.composerDraft.isEmpty)
    }

    @Test func linksRouteThroughTheViewAndCodeUsesTheHostClipboard() throws {
        let model = SessionChatModel()
        let prompt = item(1, .request(from: .person, body: ChatText("Read README.md")))
        let reply = item(2, .message(body: ChatText("""
            See `README.md:8` for LOO-12.

            ~~~sh
            cat README.md
            ~~~
            """)))
        model.apply(.available(ChatTranscript(source: .read, turns: [turn([prompt, reply])])))
        var references: [MarkdownReference] = []
        var opened: [URL] = []
        var copied: [String] = []
        let view = SessionChatView(
            model: model, actions: actions(openReference: { references.append($0) }), referencePrefixes: ["LOO"]
        )
        .environment(\.copyText, { copied.append($0) })
        .environment(\.openURL, OpenURLAction { opened.append($0); return .handled })
        let chat = try view.inspect().find(ViewType.VStack.self)
        let action = try chat.environment(\.openURL)
        let prose = try chat.find(text: "See README.md:8 for LOO-12.").attributedString()
        for url in prose.runs.compactMap(\.link) { action(url) }
        let web = try #require(URL(string: "https://example.com"))
        action(web)
        action(try #require(URL(string: "loopflow-ref://pr?number=0")))
        #expect(references == [.file(path: "README.md", line: 8), .task("LOO-12")])
        #expect(opened == [web])
        try chat.find(button: "Copy code").tap()
        #expect(copied == ["cat README.md"])
    }

    private func item(_ record: Int, _ content: ChatItem.Content, at: String? = nil) -> ChatItem {
        ChatItem(key: ChatItemKey(sourceGen: "test", recordLocator: String(record), partOrdinal: 0), at: at, content: content)
    }

    private func turn(_ items: [ChatItem], state: ChatTurn.State = .ended) -> ChatTurn {
        ChatTurn(key: items.first?.key, conversation: ChatConversation(harness: "codex", agentSessionID: "chat"),
                 state: state, items: items)
    }

    private func actions(
        loadEarlier: @escaping () -> Void = {},
        loadMore: @escaping (ChatItemKey) -> Void = { _ in },
        retry: @escaping () -> Void = {},
        openTerminal: @escaping () -> Void = {},
        openReference: @escaping (MarkdownReference) -> Void = { _ in }
    ) -> SessionChatActions {
        SessionChatActions(steer: { _, _ in
                               Issue.record("Unexpected steer")
                               throw CancellationError()
                           },
                           loadEarlier: loadEarlier, loadMore: loadMore, retry: retry,
                           openTerminal: openTerminal, openReference: openReference)
    }
}
