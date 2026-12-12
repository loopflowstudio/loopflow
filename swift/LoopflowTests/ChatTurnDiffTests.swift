import Foundation
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct ChatTurnDiffTests {
    @Test func joinedDiffsFollowTurnAndUnjoinedDiffsStayInTimeOrder() throws {
        let first = item("first")
        let answer = item("answer")
        let second = item("second")
        let older = item("older")
        let conversation = ChatConversation(harness: "codex", agentSessionID: "agent")
        let timeline = ChatTimelineProjection(turns: [
            .init(key: first.key, conversation: conversation, state: .ended, items: [first, answer],
                  startedAt: "1970-01-01T00:00:10Z"),
            .init(key: second.key, conversation: conversation, state: .ended, items: [second],
                  startedAt: "1970-01-01T00:00:30Z"),
        ])
        let beforeWindow = try interval(at: 5)
        let betweenTurns = try interval(at: 20, reason: "Missing checkout")
        let joined = try interval(at: 35, turn: first.key)
        let later = try interval(at: 45)
        let placed = try timeline.placing(
            [later, joined, beforeWindow, betweenTurns, joined, interval(at: 2, turn: older.key), interval(at: 50, files: 0)],
            hasOlder: true
        )
        #expect(placed[nil] == nil)
        #expect(placed[.item(answer.key)] == [betweenTurns, joined])
        #expect(placed[.item(second.key)] == [later])
        #expect(timeline.placing([beforeWindow], hasOlder: false)[nil] == [beforeWindow])
        #expect(ChatTurnDiffCard.summary(betweenTurns) == "Snapshot skipped: Missing checkout")
        #expect(ChatTurnDiffCard.summary(joined) == "Checkout changes observed between snapshots · 1 file · +1 −1")
    }

    @Test func forkOutcomeOpensTheAnsweredURL() throws {
        var opened: [URL] = []
        let forked = TurnFork(work: "task_2", identifier: "LOO-13", url: "loopflow://loopflow/task/LOO-13")
        let view = ForkOutcomeRow(forked: forked)
            .environment(\.openURL, OpenURLAction { opened.append($0); return .handled })
        try view.inspect().find(button: "Forked into LOO-13").tap()
        #expect(opened == [URL(string: "loopflow://loopflow/task/LOO-13")!])
    }

    @Test func findsRenamedAndDeletedPathsWhenGitQuotesTheirUTF8() throws {
        let diff = ReviewDiff.parse(#"""
        diff --git "a/r\303\251sum\303\251\t2025.md" "b/r\303\251sum\303\251.md"
        similarity index 100%
        rename from "r\303\251sum\303\251\t2025.md"
        rename to "r\303\251sum\303\251.md"
        diff --git "a/caf\303\251.md" "b/caf\303\251.md"
        deleted file mode 100644
        --- "a/caf\303\251.md"
        +++ /dev/null
        @@ -1 +0,0 @@
        -Closing time
        """#)
        let renamed = try #require(diff.file("résumé.md"))
        #expect(renamed.oldPath == "résumé\t2025.md")
        let deleted = try #require(diff.file("café.md"))
        #expect(deleted.status == .deleted)
        #expect(deleted.oldPath == nil)
        #expect(deleted.lines.first?.text == "Closing time")
    }

    @Test(arguments: [false, true])
    func patchHighlightsChangedTokensAndRangeNotesRideTheNextMessage(workingFile: Bool) async throws {
        let file = try #require(ReviewDiff.parse("""
        diff --git a/main.swift b/main.swift
        --- a/main.swift
        +++ b/main.swift
        @@ -7,2 +7,2 @@
        -let scope = "old scope"
        +let scope = "new scope"
         scope.isEmpty

        """).files.first)
        let rows = file.turnDiffRows
        #expect(rows.count == 4)
        guard case .line(let line, let segments) = rows[2].content else {
            Issue.record("Missing added line")
            return
        }
        #expect(line.new == 7)
        #expect(segments?.filter(\.changed).map(\.text) == ["new"])
        #expect(segments?.map(\.text).joined() == line.text)

        let comments = ReviewComments()
        let source = ReviewSelection.Source.comparison(side: .new, before: "base", after: workingFile ? nil : "head")
        #expect(source == (workingFile ? .file(draft: false) : .diff(side: .new, revision: "head")))
        #expect(ReviewSelection.Source.comparison(side: .old, before: "base", after: nil)
                == .diff(side: .old, revision: "base"))
        comments.select(path: file.path, source: source, line: 7, extend: false)
        comments.select(path: file.path, source: source, line: 8, extend: true)
        let selection = try #require(comments.selection)
        comments.draft = "Use one scope"
        comments.add(anchor: selection.excerpt(in: file))
        #expect(comments.items.first?.anchor == [#"let scope = "new scope""#, "scope.isEmpty"])

        let chat = SessionChatModel()
        chat.apply(.available(ChatTranscript(source: .read)))
        await chat.submit(including: comments) { body, _, _ in
            let label = workingFile ? "working file" : "after, head"
            #expect(body.contains("`main.swift:L7-8` (\(label)) Use one scope"))
            #expect(chat.sentLineNotes.isEmpty)
            throw URLError(.networkConnectionLost)
        }
        #expect(comments.items.isEmpty)
        #expect(chat.sentLineNotes.isEmpty)
        let pending = try #require(chat.submissions.last)
        chat.apply(.init(steerID: "stored", sentence: "Saved"), forRequest: pending.id)
        #expect(chat.sentLineNotes.first?.0.original == selection)
    }

    @Test func recordedRetryHidesOnlyThePromptUntilOpened() throws {
        let request = ChatItem(key: key("prompt"), content: .request(from: .injected, body: ChatText("Retry input")))
        let answer = item("Visible answer")
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read, turns: [
            .init(key: request.key, conversation: .init(harness: nil, agentSessionID: "agent"),
                  state: .ended, items: [request, answer],
                  provenance: .retried(step: "test", reason: "Timeout")),
        ])))
        let actions = SessionChatActions(steer: { _, _, _ in throw CancellationError() },
                                         loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in })
        let view = SessionChatView(model: model, actions: actions)
        let contents = try view.inspect()
        _ = try contents.find(text: "Retried after step failed")
        _ = try contents.find(text: "Visible answer")
        #expect(throws: InspectionError.self) { try contents.find(text: "Retry input") }
        try contents.find(button: "Retried after step failed").tap()
        _ = try view.inspect().find(text: "Retry input")
        _ = try view.inspect().find(text: "test · Timeout")
    }

    private func item(_ text: String) -> ChatItem { .init(key: key(text), content: .message(body: ChatText(text))) }

    private func key(_ text: String) -> ChatItemKey {
        .init(sourceGen: "source", recordLocator: text, partOrdinal: 0)
    }

    private func interval(at time: Int, turn: ChatItemKey? = nil, files: Int = 1, reason: String? = nil) throws -> SessionTurnDiff {
        let turnData = try JSONEncoder().encode(turn)
        let reasonData = try JSONEncoder().encode(reason)
        return try JSONDecoder().decode(SessionTurnDiff.self, from: Data("""
        {"before_oid":"base","after_oid":"head","recorded_at":\(time),"files":\(files),"added":1,"removed":1,
        "missed_reason":\(String(decoding: reasonData, as: UTF8.self)),
        "turn":\(String(decoding: turnData, as: UTF8.self))}
        """.utf8))
    }
}
