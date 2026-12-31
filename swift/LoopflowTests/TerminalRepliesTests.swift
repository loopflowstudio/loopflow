import Foundation
import Loopflow
import Testing
@testable import LoopflowMobile

@MainActor
struct TerminalRepliesTests {
    private let root = URL.temporaryDirectory.appending(path: UUID().uuidString)
    private let shell = TerminalAddress.shell(machine: "owner", workspace: WorkspaceId(rawValue: "ws_first"),
                                             shellID: "mobile-task")
    private let session = TerminalAddress.session("../session")

    private func cache(_ machine: String = "paired") -> SessionTranscriptCache {
        SessionTranscriptCache(machineID: machine, caches: root, support: root)
    }

    private func restore(_ task: String = "task") -> TerminalReplies {
        TerminalReplies(cache: cache(), work: WorkId(task))
    }

    @Test func legacyReplyRestoresAndSavesWithTheCanonicalWorkID() throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let work = WorkId("abcdef01-2345-6789-abcd-ef0123456789")
        let files = cache()
        let legacy = """
            {"machineID":"paired","task":"ABCDEF01-2345-6789-ABCD-EF0123456789",
             "drafts":[{"session":{"_0":"../session"}},"saved"],"attempts":[]}
            """
        try FileManager.default.createDirectory(at: files.draftDirectory, withIntermediateDirectories: true)
        let file = SessionTranscriptCache.File.terminal(work)
        try Data(legacy.utf8).write(to: files.draftDirectory.appending(path: file.name))
        let replies = TerminalReplies(cache: files, work: work)
        #expect(replies.draft(for: session) == "saved")
        replies.edit("edited", for: session)
        let saved = try #require(try files.load(JSONValue.self, file: file))
        #expect(saved["task"] == .string(work.rawValue))
    }

    @Test func onlyAnAnsweredHeartbeatCoversRepliesAlreadyInItsQueue() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let replies = restore()
        let carrier = ReplyCarrier()
        let attachment = try await carrier.open(shell, replies: replies)
        defer { attachment.close() }
        try attachment.sendHeartbeat()
        try attachment.send(Data("key".utf8))
        #expect(try attachment.reply("first", bracketed: false))
        try await eventually { carrier.inputs.count == 2 }
        try await carrier.answer(2, on: attachment)
        #expect(restore().uncertain.map(\.text) == ["first"])

        try attachment.sendHeartbeat()
        #expect(try attachment.reply("second", bracketed: false))
        replies.edit("third", for: shell)
        try await eventually { carrier.inputs.count == 3 }
        try await carrier.answer(3, on: attachment)
        #expect(replies.uncertain.isEmpty)
        #expect(restore().uncertain.map(\.text) == ["second"])
        attachment.close()
        #expect(replies.uncertain.map(\.text) == ["second"])
        #expect(replies.draft(for: shell) == "third")
        #expect(replies.draft(for: .shell(machine: "owner", workspace: WorkspaceId(rawValue: "ws_next"),
                                         shellID: "mobile-task")).isEmpty)

        // A fresh attachment can reuse request IDs but cannot settle or replay the old input.
        let reopened = ReplyCarrier()
        let next = try await reopened.open(shell, replies: replies)
        defer { next.close() }
        try next.sendHeartbeat()
        try await reopened.answer(2, on: next)
        #expect(reopened.inputs.isEmpty)
        next.close()
        #expect(restore().uncertain.map(\.text) == ["second"])
        #expect(restore().draft(for: shell) == "third")
    }

    @Test func failedWriterLeavesAllUncoveredRepliesAndNeverDrainsTheQueue() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let replies = restore()
        let carrier = ReplyCarrier()
        carrier.failInput = true
        let attachment = try await carrier.open(session, replies: replies)
        defer { attachment.close() }
        let long = String(repeating: "a\n", count: 8192)
        #expect(try attachment.reply(long, bracketed: true))
        #expect(try attachment.reply("queued", bracketed: true))
        try await eventually { replies.uncertain.count == 2 }
        #expect(carrier.inputs.count == 1)
        #expect(restore().uncertain.map(\.text) == [long, "queued"])
        #expect(try !attachment.reply("closed", bracketed: true))
    }

    @Test func coldRestoreAndDismissAreLocalToTheWorkAndPairing() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let replies = restore()
        for target in [session, shell] {
            let carrier = ReplyCarrier()
            let attachment = try await carrier.open(target, replies: replies)
            #expect(try attachment.reply("same", bracketed: false))
            replies.edit("next", for: target)
            attachment.close()
            #expect(carrier.inputs.isEmpty)
        }

        let restored = restore()
        #expect(restored.uncertain.map(\.address) == [session, shell])
        #expect(restore("other").uncertain.isEmpty)
        #expect(TerminalReplies(cache: cache("owner"), work: WorkId("task")).uncertain.isEmpty)
        restored.dismiss(try #require(restored.uncertain.first?.id))
        #expect(restore().uncertain.map(\.address) == [shell])
        #expect(restore().draft(for: session) == "next")
        #expect(restore().draft(for: shell) == "next")
        #expect(!FileManager.default.fileExists(atPath: cache().draftURL("../session").path))
    }

    @Test(arguments: [true, false])
    func backpressureRestoresOnlyTheRejectedDraft(byteLimit: Bool) async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let replies = restore()
        let carrier = ReplyCarrier()
        let attachment = try await carrier.open(session, replies: replies)
        defer { attachment.close() }
        if byteLimit {
            try attachment.send(Data(count: 65536 - 5))
        } else {
            for _ in 0..<64 { try attachment.send(Data([1])) }
        }
        #expect(throws: RegistryQueryError.self) { try attachment.reply("keep", bracketed: false) }
        #expect(restore().draft(for: session) == "keep")
        #expect(restore().uncertain.isEmpty)
        try await eventually { carrier.inputs.count == (byteLimit ? 1 : 64) }
        // A dropped frame must not keep consuming capacity.
        try attachment.send(Data(count: 65536 - 5))
    }

    @Test func unreadableAndMismatchedFilesBlockSendingUntilReadSucceeds() throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let files = cache()
        restore().edit("saved", for: shell)
        let url = files.draftDirectory.appending(path: "terminal-7461736b.json")
        let saved = try Data(contentsOf: url)
        let record = try JSONDecoder().decode(JSONValue.self, from: saved)
        #expect(record["task"] == .string("task"))
        try Data("invalid".utf8).write(to: url)
        let replies = restore()
        #expect(replies.warning != nil)
        #expect(!replies.submit("bad", to: session) { _ in Issue.record("Sent with unreadable storage") })
        #expect(try Data(contentsOf: url) == Data("invalid".utf8))
        try saved.write(to: url)
        replies.retryStorage()
        #expect(replies.warning == nil)
        #expect(replies.draft(for: shell) == "saved")
        try saved.write(to: url.deletingLastPathComponent().appending(path: SessionTranscriptCache.File.terminal(WorkId("other")).name))
        #expect(restore("other").warning != nil)
        try files.forget()
        try Data().write(to: files.draftDirectory)
        #expect(!replies.submit("unsaved", to: session) { _ in Issue.record("Sent without saving") })
        #expect(replies.warning != nil)
        #expect(replies.draft(for: session) == "unsaved")
        try files.forget()
        replies.retryStorage()
        #expect(restore().draft(for: session) == "unsaved")
        #expect(restore().uncertain.isEmpty)
    }

    @Test func forgetDuringAWriteStopsLateCallbacksFromRestoringTheFile() async throws {
        defer { try? FileManager.default.removeItem(at: root) }
        let replies = restore()
        let carrier = ReplyCarrier()
        let attachment = try await carrier.open(shell, replies: replies)
        defer { attachment.close() }
        #expect(try attachment.reply("old", bracketed: false))
        try attachment.sendHeartbeat()
        replies.invalidate()
        try cache().forget()
        try await carrier.answer(2, on: attachment)
        attachment.close()
        replies.edit("late", for: shell)
        replies.retryStorage()
        #expect(replies.uncertain.isEmpty)
        #expect(restore().uncertain.isEmpty)
        #expect(restore().draft(for: shell).isEmpty)
    }
}

@MainActor
private final class ReplyCarrier: TerminalCarrier {
    private var inbound: [Data] = []
    private(set) var inputs: [Data] = []
    var failInput = false

    func open(_ address: TerminalAddress, replies: TerminalReplies) async throws -> RemoteAttachment {
        inbound.append(try loadFixtureData("owner/observer.bin"))
        let attachment = RemoteAttachment(self, address: address, replies: replies)
        try await attachment.attach(size: TerminalGeometry(columns: 120, rows: 40))
        return attachment
    }

    func answer(_ request: UInt64, on attachment: RemoteAttachment) async throws {
        let reply = Data(#"{"answers":\#(request),"seq":2,"kind":"controlled","viewed":true,"ready":true}"#.utf8)
        let output = Data("unrelated".utf8)
        inbound.append(try OwnerStream.frame(.reply, body: reply) + OwnerStream.frame(.out, body: output))
        for await event in attachment.events {
            if case .output(output) = event { return }
        }
        Issue.record("The attachment closed before the heartbeat response")
    }

    func sendBytes(_ bytes: Data) async throws {
        guard bytes.first == OwnerTag.input.rawValue else { return }
        inputs.append(bytes)
        if failInput { throw CancellationError() }
    }

    func receiveBytes() async throws -> Data {
        guard !inbound.isEmpty else { throw CancellationError() }
        return inbound.removeFirst()
    }

    func close() {}
}
