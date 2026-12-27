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
            _ = try next.prepareSteer(body: body, requestID: requestID, task: "work", delivery: delivery)
            let interrupted = SessionChatModel()
            let reopened = open(interrupted)
            #expect(reopened.warning == nil && interrupted.composerDraft.isEmpty)
            let pending = try #require(interrupted.submissions.first)
            #expect(pending.id == id && pending.body == original.wire)
            if case .unconfirmed = pending.state {} else { Issue.record("Missing pending request") }
            return ChatSteerReceipt(steerID: "saved", sentence: "Saved")
        }
        #expect(!FileManager.default.fileExists(atPath: url.path))
    }

    @Test func unreadableFileSurvivesEditsAndRetryMergesLegacyPhoneText() throws {
        defer { try? FileManager.default.removeItem(at: directory) }
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let damaged = Data("broken".utf8)
        try damaged.write(to: url)
        let model = SessionChatModel()
        let file = open(model)
        model.beginWaking()
        model.draft = "new"
        file.flush()
        #expect(file.warning != nil && !model.canSubmit)
        #expect(try Data(contentsOf: url) == damaged)
        try Data(#"{"text":"old","pending":[]}"#.utf8).write(to: url)
        file.retryStorage()
        #expect(file.warning == nil && model.canSubmit)
        #expect(model.draft == "new\n\nold" && model.draftID != nil)
        let restored = SessionChatModel()
        let next = open(restored)
        #expect(next.warning == nil && restored.draftID == model.draftID && restored.draft == model.draft)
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
