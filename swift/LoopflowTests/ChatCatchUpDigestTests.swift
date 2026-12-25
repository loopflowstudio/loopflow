import Foundation
import Testing
@testable import Loopflow

struct ChatCatchUpDigestTests {
    private let then = Date(timeIntervalSince1970: 1000)

    @Test func countsCommittedSuffixEvenInsideAnExistingTurn() throws {
        let first = turn(.ended, [tool(1, .runs, .failed), item(2), tool(3, .runs, .completed),
                                  tool(4, .reads, .failed), tool(5, .edits, .completed)])
        let second = turn(.interrupted, [
            item(6, .omittedRecord(reason: "too large", sourceBytes: 1_000_000)), tool(7, .runs, .interrupted)
        ])
        let third = turn(.running, [tool(8, .runs, .pending), tool(9, .edits, .running)])
        let transcript = ChatTranscript(source: .read, hasOlder: true, turns: [first, second, third])
        let anchor = item(2).key
        let digest = try #require(ChatCatchUpDigest.compute(after: AwayCursor(key: anchor, since: then),
                                                           in: transcript, now: then + 245))
        guard case .counted(let counts) = digest.activity else {
            Issue.record("Expected a counted suffix")
            return
        }
        #expect(digest.anchor == anchor)
        #expect(counts.items == 7)
        #expect(counts.finished == 1)
        #expect(counts.interrupted == 1)
        #expect(counts.commands == 2)
        #expect(counts.edits == 1)
        #expect(counts.failures == 1)
        #expect(counts.omitted == 1)
        #expect(digest.label == "While away (4 min): 1 turn finished, 1 turn interrupted, 2 commands ran, 1 edit ran, 1 tool failed, 1 record omitted.")
    }

    @Test func noSuffixIsQuietAndMissingCompositeKeyIsNotZero() throws {
        let tail = turn(.ended, [item(1)])
        let cursor = AwayCursor(key: item(1).key, since: then)
        let bounded = ChatTranscript(source: .read, hasOlder: true, turns: [tail])
        #expect(ChatCatchUpDigest.compute(after: cursor, in: bounded, now: then + 240) == nil)

        let sameLocator = TranscriptItemKey(sourceGen: "replacement", recordLocator: "line:1", partOrdinal: 0)
        let old = AwayCursor(key: sameLocator, since: then)
        let agedOut = try #require(ChatCatchUpDigest.compute(after: old, in: bounded, now: then + 240))
        #expect(agedOut.activity == .outsideWindow)
        #expect(agedOut.label == "While away (4 min): activity moved past the loaded window.")
        let replacement = ChatTranscript(source: .read, turns: [tail])
        #expect(ChatCatchUpDigest.compute(after: old, in: replacement, now: then + 240) == nil)
    }

    @Test func neverCountsAnEarlierFinishedTurnOrInventsAFailure() throws {
        let anchor = item(1)
        let transcript = ChatTranscript(source: .read, turns: [
            turn(.ended, [anchor]), turn(.ended, [tool(2, .runs, .completed)]),
        ])
        let digest = try #require(ChatCatchUpDigest.compute(after: AwayCursor(key: anchor.key, since: then),
                                                           in: transcript, now: then + 15))
        #expect(digest.label == "While away (<1 min): 1 turn finished, 1 command ran, none failed.")
    }

    private func item(_ line: Int, _ content: ChatItem.Content = .message(body: ChatText("ok"))) -> ChatItem {
        ChatItem(key: TranscriptItemKey(sourceGen: "a", recordLocator: "line:\(line)", partOrdinal: 0), content: content)
    }

    private func tool(_ line: Int, _ effect: ChatItem.ToolEffect, _ status: ChatItem.ToolStatus) -> ChatItem {
        item(line, .tool(name: "tool", effect: effect, status: status, input: nil, output: nil, duration: nil))
    }

    private func turn(_ state: ChatTurn.State, _ items: [ChatItem]) -> ChatTurn {
        ChatTurn(key: nil, conversation: ChatConversation(harness: "codex", agentSessionID: "agent"),
                 state: state, items: items)
    }
}
