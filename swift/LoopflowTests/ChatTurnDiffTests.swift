import Foundation
@testable import LoopflowDesign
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
        let beforeWindow = try turnDiffInterval(at: 5)
        let betweenTurns = try turnDiffInterval(at: 20, reason: "Missing checkout")
        let joined = try turnDiffInterval(at: 35, turn: first.key)
        let later = try turnDiffInterval(at: 45)
        let diffs = try [later, joined, beforeWindow, betweenTurns, turnDiffInterval(at: 35),
                         turnDiffInterval(at: 2, turn: older.key), turnDiffInterval(at: 50, files: 0)]
        #expect(timeline.scrollTargets(diffs, hasOlder: true, includePages: false) == [
            .row(.item(first.key)), .row(.item(answer.key)), .diff(betweenTurns.id), .diff(joined.id),
            .row(.item(second.key)), .diff(later.id),
        ])
        #expect(ChatTurnDiffCard.summary(betweenTurns) == "Snapshot skipped: Missing checkout")
        #expect(ChatTurnDiffCard.summary(joined) == "Checkout changes observed between snapshots · 1 file · +1 −1")
    }

    @Test func forkOutcomeOpensTheAnsweredURL() throws {
        var links: [TerminalHyperlink] = []
        let forked = TurnFork(work: WorkId("task_2"), identifier: "LOO-13", url: "loopflow://loopflow/task/LOO-13")
        let actions = SessionChatActions(steer: { _, _, _ in throw CancellationError() },
            loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { links.append($0) })
        let view = SessionChatView(model: SessionChatModel(), actions: actions,
                                   composerHeader: AnyView(ForkOutcomeRow(forked: forked)))
            .environment(\.openURL, OpenURLAction { Issue.record("Fork escaped Chat: \($0)"); return .handled })
        try view.inspect().find(button: "Forked into LOO-13").tap()
        #expect(links == [.work(URL(string: "loopflow://loopflow/task/LOO-13")!)])
    }

    @Test func diffTruncationUsesNeutralInk() {
        #expect(InlineCallout.diffTruncation.tone == .neutral)
    }

    @Test(arguments: [false, true])
    func expandedTurnFlagsOnlyTruncatedPatches(_ truncated: Bool) async throws {
        let interval = try turnDiffInterval(at: 10)
        let query = CompanionFixture.query(truncated: truncated)
        let card = ChatTurnDiffCard(interval: interval, model: SessionChatModel(), read: { before, after in
            try await query.workspaceDiff(.init(workspace: CompanionFixture.workspace, machine: CompanionFixture.machine),
                                           base: before, head: after)
        }, fork: nil, canNote: false, willToggleDisclosure: { _ in })
        let (window, host) = CompanionFixture.mount(card)
        defer { window.contentView = nil }
        try await host.pressAX(ChatTurnDiffCard.summary(interval))
        try await host.waitForAX(CompanionFixture.path)
        #expect((host.axElement("The rest of this diff is too long to show.") != nil) == truncated)
    }

    @Test func patchHighlightsChangedTokensAndRangeNotesRideTheNextMessage() async throws {
        let file = try #require(ReviewDiff.parse("""
        diff --git a/main.swift b/main.swift
        --- a/main.swift
        +++ b/main.swift
        @@ -7,2 +7,2 @@
        -let scope = "old scope"
        +let scope = "new scope"
         scope.isEmpty

        """).files.first)
        let rows = file.rows
        #expect(rows.map(\.new) == [nil, nil, 7, 8])

        let comments = ReviewComments()
        comments.select(path: file.path, side: .new, revision: "head", line: 7, extend: false)
        let palette = LoopflowPalette.dark
        let view = try ChatTurnDiffFile(file: file, before: "base", after: "head", comments: comments, canNote: false)
            .environment(\.palette, palette).inspect()
        for (word, fill) in [("old", palette.diffRemoved.word), ("new", palette.diffAdded.word)] {
            let code = try view.find(text: "let scope = \"\(word) scope\"")
            try expectHighlights(code, [(word, fill)])
        }
        comments.select(path: file.path, side: .new, revision: "head", line: 8, extend: true)
        let selection = try #require(comments.selection)
        comments.draft = "Use one scope"
        comments.pin(in: file)
        #expect(comments.items.first?.anchor == [#"let scope = "new scope""#, "scope.isEmpty"])

        let chat = SessionChatModel(review: comments)
        chat.apply(.available(ChatTranscript(source: .read)))
        await chat.submit { body, _, _ in
            #expect(body.contains("`main.swift:L7-8` (after, head) Use one scope"))
            #expect(comments.sent.isEmpty)
            throw URLError(.networkConnectionLost)
        }
        #expect(comments.items.isEmpty)
        #expect(comments.sent.isEmpty)
        let pending = try #require(chat.submissions.last)
        chat.apply(.init(steerID: "stored", sentence: "Saved"), forRequest: pending.id)
        #expect(comments.sent.first?.note.original == selection)
        let sent = ChatTurnDiffFile(file: file, before: "base", after: "head", comments: comments, canNote: false)
        _ = try sent.inspect().find(text: "Use one scope")
        let at = try #require(comments.sent.first?.at)
        _ = try sent.inspect().find(text: "Sent \(at.formatted(date: .omitted, time: .shortened))")

        comments.selection = selection
        comments.draft = "Terminal note"
        comments.pin(in: file)
        comments.insert(route: .terminal) { _ in true }
        let inserted = try #require(comments.sent.last?.at)
        _ = try sent.inspect().find(text: "Inserted \(inserted.formatted(date: .omitted, time: .shortened))")
    }

    @Test func extendingAcrossSidesOrRevisionsStartsANewRange() {
        let comments = ReviewComments()
        comments.select(path: "main.swift", side: .old, revision: "base", line: 2, extend: false)
        comments.select(path: "main.swift", side: .new, revision: "base", line: 4, extend: true)
        #expect(comments.selection?.reference == "`main.swift:L4` (after, base) ")

        comments.select(path: "main.swift", side: .new, revision: "head", line: 8, extend: true)
        #expect(comments.selection?.reference == "`main.swift:L8` (after, head) ")
    }

    @Test func wrappedLinesCutAtWholeCharactersWithoutShorteningNotes() throws {
        let tail = String(repeating: "x", count: 1_200)
        let prefix = String(repeating: "y", count: 997) + "🌱" // 999 UTF-16 units
        let file = try #require(ReviewDiff.parse("""
        diff --git a/data b/data
        --- a/data
        +++ b/data
        @@ -1 +1,3 @@
        -old \(tail)
        +new \(tail)
        +\(prefix)👩‍💻end
        +\(prefix)!

        """).files.first)
        #expect(file.rows.dropFirst().map(\.text) == file.lines.map(\.text))
        let view = try ChatTurnDiffFile(file: file, before: "base", after: "head", comments: nil, canNote: false)
            .inspect()
        for line in ["old \(tail)", "new \(tail)"] {
            let code = try view.find(text: line.prefix(1_000) + " …")
            try expectHighlights(code, [])
        }
        _ = try view.find(text: "\(prefix) …")
        _ = try view.find(text: "\(prefix)!")
        let selection = ReviewSelection(path: file.path, side: .new, revision: "head", first: 1, last: 2)
        #expect(selection.excerpt(in: file) == ["new \(tail)", "\(prefix)👩‍💻end"])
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
                                         loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in })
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
}

func turnDiffInterval(at time: Int, turn: ChatItemKey? = nil, files: Int = 1, reason: String? = nil) throws -> SessionTurnDiff {
    let turnData = try JSONEncoder().encode(turn)
    let reasonData = try JSONEncoder().encode(reason)
    return try JSONDecoder().decode(SessionTurnDiff.self, from: Data("""
    {"before_oid":"base","after_oid":"head","recorded_at":\(time),"files":\(files),"added":1,"removed":1,
    "missed_reason":\(String(decoding: reasonData, as: UTF8.self)),
    "turn":\(String(decoding: turnData, as: UTF8.self))}
    """.utf8))
}

func checkoutPatch(lines: Int) throws -> WorkspaceDiffSnapshot {
    let patch = "diff --git a/main.swift b/main.swift\n--- a/main.swift\n+++ b/main.swift\n@@ -0,0 +1,\(lines) @@\n"
        + (1...lines).map { "+let value\($0) = \($0)\n" }.joined()
    let data = try JSONSerialization.data(withJSONObject: [
        "base_commit": "base", "head_commit": "head",
        "path": "main.swift", "patch": patch, "binary": false, "truncated": false,
    ])
    return try JSONDecoder().decode(WorkspaceDiffSnapshot.self, from: data)
}
