import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ChatDraftFileTests {
    private let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
    private var url: URL { directory.appending(path: "draft.json") }

    private func open(_ model: SessionChatModel) -> ChatDraftFile {
        ChatDraftFile(url: url, machineID: nil, sessionID: "session", model: model)
    }

    @Test func legacySteerRetriesOnTheSameWorkAfterUUIDNormalization() throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let legacy = """
            {"text":"next","pending":[{"id":"retry","sessionID":"session","body":"check",
            "task":"task_ABCDEF0123456789ABCDEF0123456789"}]}
            """
        try Data(legacy.utf8).write(to: url)
        let model = SessionChatModel()
        let file = open(model)
        let work = WorkId("task_abcdef0123456789abcdef0123456789")
        let retry = try file.prepareSteer(body: "check", requestID: "retry", task: work, delivery: .immediate)
        #expect(retry.task == work)
        #expect(model.draft == "next")
        model.draft = "edited"
        file.flush()
        let saved = try JSONSerialization.jsonObject(with: Data(contentsOf: url)) as? [String: Any]
        let pending = try #require(saved?["pending"] as? [[String: Any]])
        #expect(pending.first?["task"] as? String == work.rawValue)
    }

    @Test func revisionFilesLoadUnconfirmedAndSaveOnlyTheBoolean() throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        try Data(#"{"id":"D1","text":"saved","pending":[],"confirmedRevision":"R1"}"#.utf8).write(to: url)
        let model = SessionChatModel()
        let file = open(model)
        #expect(file.warning == nil && model.draftID == "D1")
        #expect(model.draft == "saved" && !model.isDraftConfirmed)
        model.confirmDraft(true)
        file.flush()
        let data = try Data(contentsOf: url)
        let fields = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(fields["confirmed"] as? Bool == true)
        #expect(fields["confirmedRevision"] == nil)
    }

    @Test func confirmedDraftWithoutIdentityIsProtectedFromOverwrite() throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let invalid = Data(#"{"text":"saved","pending":[],"confirmed":true}"#.utf8)
        try invalid.write(to: url)
        let model = SessionChatModel()
        let file = open(model)
        #expect(file.warning != nil && !file.isLoaded)
        model.draft = "new"
        file.flush()
        #expect(try Data(contentsOf: url) == invalid)
    }

    @Test func relaunchRestoresHeldChipsAndIdentityUntilTheWriteBegins() async throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        let model = SessionChatModel()
        let file = open(model)
        model.beginWaking()
        let original = ChatDraft(text: "check", attachments: [
            .quote(text: "why", source: ChatItemKey(sourceGen: "a", recordLocator: "line:2", partOrdinal: 1)),
            .shell(command: "pwd", output: "/tmp", exitCode: 0, truncated: false),
            .paste("snippet"), .image(path: "/photo.png", byteCount: 10)
        ])
        model.composerDraft = original
        let id = try #require(model.draftID)
        await model.submit { _, _, _ in
            Issue.record("Held before a live reading")
            throw RegistryQueryError("offline")
        }
        file.flush()

        let restored = SessionChatModel()
        let next = open(restored)
        #expect(restored.composerDraft == original && restored.draftID == id)
        restored.apply(.available(ChatTranscript(source: .read)))
        await restored.submit { body, requestID, delivery in
            #expect(id == requestID && body == original.wire)
            _ = try next.prepareSteer(body: body, requestID: requestID, task: WorkId("work"), delivery: delivery)
            return ChatSteerReceipt(steerID: "saved", sentence: "Saved")
        }
        #expect(!FileManager.default.fileExists(atPath: url.path))
    }

    @Test func failedPreflightRestoresDraftWithoutAnUnsentPendingRow() async throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        let model = SessionChatModel()
        let file = open(model)
        model.apply(.available(ChatTranscript(source: .read)))
        model.draft = "save me"
        let id = model.draftID
        try Data().write(to: directory)
        await model.submit { body, requestID, delivery in
            _ = try file.prepareSteer(body: body, requestID: requestID, task: nil, delivery: delivery)
            Issue.record("Write should have stopped before sending")
            throw RegistryQueryError("sent")
        }
        #expect(file.warning != nil && model.draft == "save me" && model.draftID != id)
        try FileManager.default.removeItem(at: directory)
        file.retryStorage()
        let restored = SessionChatModel()
        let next = open(restored)
        #expect(next.warning == nil && restored.draft == model.draft && restored.submissions.isEmpty)
    }
}
