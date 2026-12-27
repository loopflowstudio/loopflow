import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ChatPageCardTests {
    let path = ".lf/scratch/explore.html"

    @Test func cardAndWebViewShareStateAndSendOneNote() async throws {
        let page = try #require(ReviewPage.read(snapshot(stamp)))
        let comments = ReviewComments()
        let bridge = ReviewPageBridge(comments: comments, path: path, html: try #require(snapshot(stamp).content)) { _ in
            throw URLError(.fileDoesNotExist)
        }
        let choice = try #require(page.controls.first)

        comments.select(["draft  B"], for: choice, on: page)
        let restored = try #require(await bridge.reply(to: ["type": "ready", "build_id": "build-1"]) as? [String: Any])
        let choices = try #require(restored["choices"] as? [String: [String: String]])
        #expect(choices["design"] == ["value": "draft  B", "label": "Design"])
        #expect(ReviewComment.message(comments.items) == "`\(path)` § Design: draft B ")

        _ = await bridge.reply(to: [
            "type": "sync", "build_id": "build-1",
            "state": ["choices": ["design": ["value": "draft-A", "label": "Design"]],
                      "notes": [["text": "Keep this margin"]],
                      "receipts": [["kind": "work.create", "summary": "LOO-1"]]],
            "items": ["`\(path)` § Intro Keep this margin", "`\(path)` § Design: draft-A"],
        ])
        let state = try #require(comments.savedPageState(path: path))
        #expect(choice.selected(in: state) == ["draft-A"])

        comments.select(["draft  B"], for: choice, on: page)
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "Use this direction."
        var sent: String?
        await model.submit(including: comments) { body, _, _ in
            sent = body
            throw URLError(.networkConnectionLost)
        }
        let message = try #require(sent)
        #expect(message.hasPrefix("Use this direction.\n\n"))
        #expect(message.contains("Keep this margin"))
        #expect(message.contains("Design: draft B"))
        #expect(message.contains("already ran: work.create → LOO-1"))
        #expect(comments.items.isEmpty)
        #expect(comments.savedPageState(path: path)?["choices"] == .null)
        #expect(comments.savedPageState(path: path)?["receipts"] != .null)
    }

    @Test func webViewReadsOnlyUnchangedStampedScratchImages() async throws {
        let encoded = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII="
        let digest = "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460"
        let manifest = """
        {"images":[
          {"src":"x.png","path":".lf/scratch/x.png","sha256":"\(digest)","mime":"image/png"},
          {"src":"outside","path":".lf/scratch/../elsewhere","sha256":"\(digest)","mime":"image/png"}
        ]}
        """
        let html = String(repeating: " ", count: 300_000) + ReviewPageBridge.stamp + manifest + "</script>"
        var reads = [String]()
        var bytes = try #require(Data(base64Encoded: encoded))
        let bridge = ReviewPageBridge(comments: ReviewComments(), path: path, html: html) { path in
            reads.append(path)
            return TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "work", path: path,
                                    content: nil, data: bytes, state: .binary, revision: nil, readOnlyReason: nil,
                                    sizeBytes: UInt64(bytes.count))
        }
        func reply(_ src: String) async throws -> [String: String] {
            let value = await bridge.reply(to: ["type": "image", "src": src])
            return try #require(value as? [String: String])
        }
        #expect(try await reply("missing")["error"] != nil)
        #expect(try await reply("outside")["error"] != nil)
        #expect(reads.isEmpty)
        #expect(try await reply("x.png")["content_base64"] == encoded)
        #expect(reads == [".lf/scratch/x.png"])
        bytes.append(0)
        #expect(try await reply("x.png")["error"] != nil)
    }

    @Test func previousPageBuildsAndOversizePagesDoNotCreateControls() {
        #expect(ReviewPage.read(snapshot(#"{"path":".lf/scratch/explore.html","build_id":"old"}"#)) == nil)
        #expect(ReviewPage.read(snapshot(stamp, size: 256 * 1024 + 1)) == nil)
        #expect(ReviewPage.read(snapshot(stamp.replacingOccurrences(of: "explore.html", with: "elsewhere.html"))) == nil)
    }

    @Test func showsNewestPageReferenceInEssentialActivity() throws {
        let conversation = ChatConversation(harness: "codex", agentSessionID: "agent")
        let a = command(1, "lf page build './.lf/scratch/explore.page.html' --base parent")
        let b = command(2, "lf page show \(path) --host desktop")
        let c = command(3, "lf page show .lf/scratch/../other.html")
        let d = command(4, "lf page show \(path) && echo done")
        #expect(ReviewPage.path(in: a) == path)
        #expect(ReviewPage.path(in: b) == path)
        #expect(ReviewPage.path(in: c) == nil)
        #expect(ReviewPage.path(in: d) == nil)
        let timeline = ChatTimelineProjection(turns: [
            .init(key: nil, conversation: conversation, state: .ended, items: [a]),
            .init(key: nil, conversation: conversation, state: .ended, items: [b, c, d]),
        ], activity: .essential)
        #expect(timeline.scrollTargets([], hasOlder: false, includePages: true) == [
            .row(.item(a.key)), .row(.item(b.key)), .page(path),
        ])
    }

    @Test func scrollTargetsKeepPagesAndDiffsOutOfTheMessageIndex() throws {
        let first = command(1, "lf page show .lf/scratch/z.html")
        let second = command(2, "lf page show \(path)")
        let timeline = ChatTimelineProjection(turns: [
            .init(key: first.key, conversation: .init(harness: "codex", agentSessionID: "agent"),
                  state: .ended, items: [first, second], startedAt: "1970-01-01T00:00:10Z"),
        ], activity: .essential)
        let prelude = try turnDiffInterval(at: 5)
        let a = try turnDiffInterval(at: 20, turn: first.key)
        let b = try turnDiffInterval(at: 30, turn: first.key)
        let diffs = [b, prelude, a, b]
        #expect(timeline.scrollTargets(diffs, hasOlder: false, includePages: true) == [
            .diff(prelude), .row(.item(second.key)), .page(path), .page(".lf/scratch/z.html"), .diff(a), .diff(b),
        ])
        #expect(timeline.scrollTargets(diffs, hasOlder: true, includePages: false) == [
            .row(.item(second.key)), .diff(a), .diff(b),
        ])
        #expect(timeline.indexByID == [.item(second.key): 0])
    }

    private func command(_ index: UInt64, _ text: String) -> ChatItem {
        ChatItem(key: .init(sourceGen: "agent", recordLocator: String(index), partOrdinal: 0), content: .tool(name: "exec", effect: .runs, status: .completed,
            subject: .init(kind: .command, text: text), input: nil, output: nil, duration: nil))
    }

    private func snapshot(_ stamp: String, size: UInt64? = nil) -> TaskFileSnapshot {
        let html = ReviewPageBridge.stamp + stamp + "</script>"
        return TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "work", path: path, content: html,
            data: nil, state: .text, revision: "revision", readOnlyReason: nil, sizeBytes: size ?? UInt64(html.utf8.count))
    }

    private var stamp: String {
        """
        {"path":"\(path)","build_id":"build-1","controls":[
          {"kind":"choice","id":"design","label":"Design","reference":"`\(path)` § Design: ","options":[
            {"value":"draft-A","label":"Draft A","reply":"draft-A"},
            {"value":"draft  B","label":"Draft B","reply":"draft B"}
          ]}
        ]}
        """
    }
}
