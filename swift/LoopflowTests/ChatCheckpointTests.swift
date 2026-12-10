import Foundation
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct ChatCheckpointTests {
    @Test func theCardTakesTheComposerSlotAndSteerRestoresTheWholeDraft() throws {
        let checkpoint = try stop()
        let model = SessionChatModel()
        let draft = ChatDraft(text: "My unsent steer", attachments: [.paste("Attached notes")])
        model.composerDraft = draft
        model.apply(.available(ChatTranscript(source: .read, session: try page().session)))
        let chat = SessionChatView(model: model, actions: actions(), checkpoint: checkpoint)

        let card = try chat.inspect().find(ChatCheckpointCard.self)
        let buttons = card.findAll(ViewType.Button.self)
        for index in 0..<9 {
            #expect(checkpointOptionKey(at: index)?.character == String(index + 1).first)
            #expect(buttons.contains { (try? $0.labelView().text().string()) == "\(index + 1) Choice \(index)" })
        }
        #expect(checkpointOptionKey(at: 9) == nil)
        #expect(buttons.contains { (try? $0.labelView().text().string()) == "Choice 9" })
        #expect(try chat.inspect().findAll(ChatComposerControls.self).isEmpty)
        try card.find(button: "Steer instead").tap()
        _ = try chat.inspect().find(ChatComposerControls.self)
        try chat.inspect().find(button: "Answer Checkpoint").tap()
        _ = try chat.inspect().find(ChatCheckpointCard.self)
        #expect(model.composerDraft == draft)

        let ended = SessionChatView(model: SessionChatModel(), actions: actions(), session: try page(ended: true).session,
                                    checkpoint: checkpoint)
        #expect(try ended.inspect().findAll(ChatCheckpointCard.self).isEmpty)
    }

    @Test func aStagedDropRevealsTheDraftWithoutAnsweringTheCheckpoint() throws {
        let checkpoint = try stop()
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read, session: try page().session)))
        model.draft = "Unsent"
        let chat = SessionChatView(model: model, actions: actions(), checkpoint: checkpoint)
        _ = try chat.inspect().find(ChatCheckpointCard.self)

        model.stageDraft("Dropped text", beside: checkpoint)
        _ = try chat.inspect().find(ChatComposerControls.self)
        #expect(model.draft == "Unsent\n\nDropped text")
        #expect(model.heldCheckpoint == nil)
        try chat.inspect().find(button: "Answer Checkpoint").tap()
        _ = try chat.inspect().find(ChatCheckpointCard.self)
        #expect(model.draft == "Unsent\n\nDropped text")
    }

    @Test(.timeLimit(.minutes(1)))
    func aHeldAnswerUsesItsOriginalGenerationOnceAndShowsTheWinner() async throws {
        let model = SessionChatModel()
        let checkpoint = try stop()
        let answer = try winner(for: checkpoint)
        let live = try page()
        var sent: [CheckpointReplyRequest] = []
        model.draft = "Unsent"
        model.beginWaking()
        await model.answerCheckpoint(checkpoint, option: checkpoint.options[1], connected: true) { request, id in
            #expect(!id.isEmpty)
            sent.append(request)
            return .alreadyAnswered(answer: answer)
        }
        #expect(sent.isEmpty)
        #expect(model.heldCheckpoint?.label == "Choice 1")

        // The Ready feed may drop the settled checkpoint before the transcript returns.
        #expect(model.openCheckpoint(nil) == nil)
        model.machineAnswered(live)
        model.machineAnswered(live)
        try await awaitAtlasChange { !model.checkpointSending }
        #expect(sent == [CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation,
                                                value: checkpoint.options[1].value)])
        #expect(model.heldCheckpoint == nil)
        #expect(model.checkpointNotices.current?.text
            == "Your held answer was not applied. Session reviewer settled generation 2 from Mini.")
        #expect(model.openCheckpoint(checkpoint) == nil)
        #expect(model.draft == "Unsent")
    }

    @Test func cancellingAnOfflineAnswerLeavesItUnsent() async throws {
        let model = SessionChatModel()
        let checkpoint = try stop()
        await model.answerCheckpoint(checkpoint, option: checkpoint.options[0], connected: false) { _, _ in
            Issue.record("A cancelled checkpoint answer was sent")
            throw CancellationError()
        }
        #expect(model.heldCheckpoint != nil)
        model.cancelHeldCheckpoint()
        model.machineAnswered(try page())
        #expect(model.heldCheckpoint == nil)
        #expect(!model.checkpointSending)
        #expect(model.openCheckpoint(checkpoint) == checkpoint)
    }

    @Test func anUnconfirmedReplyStaysVisibleWithoutResubmitting() async throws {
        let model = SessionChatModel()
        let checkpoint = try stop()
        await model.answerCheckpoint(checkpoint, option: checkpoint.options[0], connected: true) { _, _ in
            try await ReplySend.checkpoint {
                throw URLError(.networkConnectionLost)
            }
        }
        model.beginWaking()
        model.machineAnswered(try page())
        #expect(model.checkpointNotices.current?.text == "Reply unconfirmed · Choice 0")
        #expect(!model.checkpointSending)
        #expect(model.openCheckpoint(checkpoint) == nil)
    }

    @Test(arguments: ["waiting", "answered", "stale", "not_found"])
    func phoneUsesOnlyTheLiveTargetAndReadsBackAnExactDroppedReply(_ state: String) async throws {
        let model = SessionChatModel()
        let checkpoint = try stop()
        let target = ReadyCheckpointTarget(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint)
        let winner = try winner(for: checkpoint)
        let option = try #require(checkpoint.options.first)
        model.apply(.available(ChatTranscript(source: .read, session: try page().session)))
        model.draft = "Unsent"
        var sends = 0
        let submit: MobileCheckpointReply.Submit = { value, pinned, _ in
            sends += 1
            #expect(pinned.matches(target))
            #expect(value == option.value)
            return try await ReplySend.checkpoint { throw URLError(.networkConnectionLost) }
        }
        await model.answerReadyCheckpoint(target, option: option, connected: false, using: submit)
        #expect(model.heldCheckpoint == nil && model.mobileCheckpointReply == nil && sends == 0)
        await model.answerReadyCheckpoint(target, option: option, connected: true, using: submit)
        let reply = try #require(model.mobileCheckpointReply)
        #expect(reply.needsReadback && sends == 1)
        #expect(model.openReadyCheckpoint(nil) == nil)
        await reply.checkStatus(notices: model.checkpointNotices) { pinned in
            // The live feed removed the checkpoint. Readback still addresses its
            // original Machine and exact generation, never the next live target.
            #expect(pinned.matches(target))
            return switch state {
            case "waiting": .waiting
            case "answered": .answered(answer: winner)
            case "stale": .stale
            default: .notFound
            }
        }
        #expect(!reply.needsReadback && sends == 1 && model.draft == "Unsent")
        if state == "waiting" {
            #expect(reply.receipt == nil && model.openReadyCheckpoint(target) == checkpoint)
        } else if state == "answered" {
            guard case .recorded(let recorded) = reply.receipt else {
                Issue.record("The phone didn't show the recorded answer")
                return
            }
            #expect(recorded == winner && model.openReadyCheckpoint(target) == nil)
        } else {
            guard case .noLongerWaiting = reply.receipt else {
                Issue.record("The phone didn't clear the waiting checkpoint")
                return
            }
            #expect(model.openReadyCheckpoint(target) == nil)
        }
    }

    private func actions() -> SessionChatActions {
        SessionChatActions(steer: { _, _, _ in throw CancellationError() },
                           loadEarlier: {}, loadMore: { _ in }, retry: {}, openReference: { _ in },
                           checkpointReply: { _, _ in throw CancellationError() })
    }

    private func stop() throws -> Checkpoint {
        let data = try loadFixtureData("contract_machine_state.json")
        let state = try JSONDecoder().decode(MachineState.self, from: data)
        let first = try #require(state.works.first?.checkpoints.first)
        var fields = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(first)) as? [String: Any])
        fields["addressee"] = ["kind": "person"]
        fields["options"] = (0..<10).map { ["value": "choice-\($0)", "label": "Choice \($0)"] }
        return try JSONDecoder().decode(Checkpoint.self, from: JSONSerialization.data(withJSONObject: fields))
    }

    private func page(ended: Bool = false) throws -> SessionTranscriptPage {
        try JSONDecoder().decode(SessionTranscriptPage.self, from: Data("""
            {"session_id":"session","conversation":null,"session":{"interactive":\(!ended),
             "title":"Chat","skill":null,"ended_at":\(ended ? "2" : "null"),"harness":null,"model":null,"model_switch":null}}
            """.utf8))
    }

    private func winner(for checkpoint: Checkpoint) throws -> CheckpointAnswer {
        try JSONDecoder().decode(CheckpointAnswer.self, from: Data("""
            {"run_step_id":"\(checkpoint.runStepId.rawValue)","generation":\(checkpoint.generation),
             "answered_at":10,"answered_value":"choice-0","answered_from":"Mini",
             "answered_by":{"kind":"session","session_id":"reviewer"}}
            """.utf8))
    }
}
