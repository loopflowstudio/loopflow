import Foundation
import Testing
@testable import Loopflow

let reviewPNG = (
    encoded: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=",
    digest: "431ced6916a2a21a156e38701afe55bbd7f88969fbbfc56d7fe099d47f265460"
)

@MainActor
struct ChatPageCardTests {
    private let png = reviewPNG.encoded
    let path = ".lf/scratch/explore.html"

    @Test func cardAndWebViewShareStateAndSendOneNote() async throws {
        let page = try #require(ReviewPage.read(snapshot(stamp)))
        let comments = ReviewComments()
        let bridge = try makeBridge(comments)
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
        let model = SessionChatModel(review: comments)
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "Use this direction."
        var sent: String?
        await model.submit { body, _, _ in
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

    @Test func documentReceivesOnlyStateItDoesNotHold() async throws {
        let comments = ReviewComments()
        let a = try makeBridge(comments)
        let b = try makeBridge(comments)
        let ready = ["type": "ready", "build_id": "build-1"]
        func type(_ text: String) async {
            _ = await a.reply(to: ["type": "sync", "build_id": "build-1",
                                   "state": ["overall": text], "items": [text]])
        }

        #expect(await a.reply(to: ready) is NSNull)
        await type("A")
        #expect(b.takePendingState() == nil)
        let restored = await b.reply(to: ready) as? [String: String]
        #expect(restored == ["overall": "A"])
        #expect(b.takePendingState() == nil)

        await type("AB")
        #expect(a.takePendingState() == nil)
        await type("ABC")
        #expect(a.takePendingState() == nil)
        #expect(b.takePendingState()?["state"] as? [String: String] == ["overall": "ABC"])
        #expect(b.takePendingState() == nil)

        _ = await a.reply(to: ["type": "sync", "build_id": "build-1", "state": ["overall": "invalid"],
                               "composites": [["src": "unknown.png"]]])
        #expect(comments.savedPageState(path: path)?["overall"] == .string("ABC"))
        #expect(a.takePendingState() == nil)

        comments.insert(route: .terminal) { $0.contains("ABC") }
        for document in [a, b] {
            #expect(document.takePendingState()?["state"] is NSNull)
            #expect(document.takePendingState() == nil)
        }
    }

    private func makeBridge(_ comments: ReviewComments) throws -> ReviewPageBridge {
        let html = try #require(snapshot(stamp).content)
        return ReviewPageBridge(comments: comments, path: path, html: html) { _ in
            throw URLError(.fileDoesNotExist)
        }
    }

    @Test func nativeMarksShareOneAttachmentWithTheCardAndKeepNumberingAfterSend() async throws {
        let comments = ReviewComments()
        let bridge = try makeBridge(comments)
        var edit: [String: Any] = [
            "type": "sync", "build_id": "build-1", "state": ["nextMark": 3],
            "items": ["#1 [Like] x.png", "#2 [Cut] x.png"],
            "composites": [["src": "x.png", "name": "x-marked", "content_base64": png]],
        ]
        _ = await bridge.reply(to: edit)
        edit["composites"] = nil
        _ = await bridge.reply(to: edit)
        let page = try #require(ReviewPage.read(snapshot(stamp)))
        comments.select(["draft-A"], for: try #require(page.controls.first), on: page)
        #expect(comments.composites.count == 1)

        let checkout = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: checkout, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: checkout) }
        let model = SessionChatModel(review: comments)
        model.apply(.available(ChatTranscript(source: .read)))
        var messages = [String]()
        await model.submit(attachImage: { image in
            #expect(!model.canSubmit)
            return try await image.save(in: checkout.path)
        }) { body, _, _ in
            messages.append(body)
            return ChatSteerReceipt(steerID: "1", sentence: "Saved")
        }
        let message = try #require(messages.first)
        let file = try #require(message.components(separatedBy: "\n\n").first)
        #expect(file.hasPrefix(".lf/scratch/attachments/x-marked-"))
        #expect(try Data(contentsOf: checkout.appendingPathComponent(file)) == Data(base64Encoded: png))
        #expect(message.hasPrefix(file + "\n\n(1) #1 [Like] x.png (2) #2 [Cut] x.png (3)"))
        #expect(comments.items.isEmpty && comments.composites.isEmpty)
        #expect(comments.pageReady(path: path, buildID: "build-1") == .object(["nextMark": .integer(3)]))
        model.draft = "Again"
        await model.submit { body, _, _ in
            messages.append(body)
            return ChatSteerReceipt(steerID: "2", sentence: "Saved")
        }
        #expect(messages.last == "Again")
    }

    @Test func deletingOrRebuildingDropsCompositesButInvalidEditsCannotReplaceThem() async throws {
        let comments = ReviewComments()
        let bridge = try makeBridge(comments)
        func sync(_ images: [[String: String]], _ reference: String) async {
            _ = await bridge.reply(to: ["type": "sync", "build_id": "a", "state": ["nextMark": 2],
                                        "items": [reference], "composites": images])
        }
        let entry = ["src": "x.png", "name": "x-marked", "content_base64": png]
        await sync([entry], "#1")
        await sync([entry, entry], "#2")
        await sync([["src": "unknown.png", "name": "y", "content_base64": png]], "#3")
        await sync([["src": "x.png", "name": "x", "content_base64": "invalid"]], "#4")
        #expect(ReviewComment.message(comments.items) == "#1 ")
        #expect(comments.composites.count == 1)
        await sync([], "other note")
        #expect(comments.composites.isEmpty)
        await sync([entry], "#1")
        #expect(comments.pageReady(path: path, buildID: "b") == nil)
        #expect(comments.composites.isEmpty && comments.items.isEmpty)
        await sync([entry], "#1")
        comments.syncPage(path: path, buildID: "b", state: .object([:]), items: ["new"])
        #expect(comments.composites.isEmpty)
    }

    @Test func failedOrSupersededUploadsKeepTheLatestReviewAndDraft() async throws {
        let comments = ReviewComments()
        let model = SessionChatModel(review: comments)
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "Keep this"
        let image = PageComposite(name: "x-marked.png", data: try #require(Data(base64Encoded: png)))
        comments.syncPage(path: path, buildID: "a", state: .object([:]), items: ["#1"], composites: [image])
        let unexpected: SessionChatModel.Steer = { _, _, _ in
            Issue.record("Sent a partial review")
            throw CancellationError()
        }
        await model.submit(using: unexpected)
        #expect(model.imageError != nil)
        await model.submit(attachImage: { _ in throw URLError(.notConnectedToInternet) }, using: unexpected)
        #expect(model.imageError == URLError(.notConnectedToInternet).localizedDescription)
        #expect(ReviewComment.message(comments.items) == "#1 ")
        await model.submit(attachImage: { _ in
            comments.syncPage(path: path, buildID: "a", state: .object([:]), items: ["#1 edited"])
            return .image(path: "old.png", byteCount: 10)
        }, using: unexpected)
        #expect(ReviewComment.message(comments.items) == "#1 edited ")
        #expect(model.composerDraft == ChatDraft(text: "Keep this"))
        #expect(comments.composites.count == 1)
        #expect(!model.isAttachingImage)

        model.draft = ""
        await model.submit(attachImage: { _ in
            model.resetComposer()
            return .image(path: "old.png", byteCount: 10)
        }, using: unexpected)
        #expect(comments.composites.count == 1)
        #expect(model.imageError == nil)
    }

    @Test func webViewReadsOnlyUnchangedStampedScratchImages() async throws {
        let encoded = png
        let digest = reviewPNG.digest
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
            return TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: WorkId("work"), path: path,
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
        return TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: WorkId("work"), path: path, content: html,
            data: nil, state: .text, revision: "revision", readOnlyReason: nil, sizeBytes: size ?? UInt64(html.utf8.count))
    }

    private var stamp: String {
        """
        {"path":"\(path)","build_id":"build-1",
         "images":[{"src":"x.png","path":".lf/scratch/x.png","sha256":"digest","mime":"image/png"}],
         "controls":[
          {"kind":"choice","id":"design","label":"Design","reference":"`\(path)` § Design: ","options":[
            {"value":"draft-A","label":"Draft A","reply":"draft-A"},
            {"value":"draft  B","label":"Draft B","reply":"draft B"}
          ]}
        ]}
        """
    }
}
