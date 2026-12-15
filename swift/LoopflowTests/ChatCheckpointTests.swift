import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ChatCheckpointTests {
    @Test func aHeldAnswerUsesItsOriginalGenerationOnceAndShowsTheWinner() async throws {
        let checkpoint = try stop()
        let target = WaitingStop(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint)
        let reply = CheckpointReply(target: target)
        let notices = NoticeCenter()
        let winner = try winner(for: checkpoint)
        var sent: [WaitingStop.ID] = []
        let submit: CheckpointReply.Submit = { value, pinned, id in
            #expect(value == checkpoint.options[1].value && !id.isEmpty)
            sent.append(pinned.id)
            return .alreadyAnswered(answer: winner)
        }
        await reply.submit(checkpoint.options[1].value, connected: false, notices: notices, reply: submit)
        #expect(sent.isEmpty && reply.state == .held(checkpoint.options[1].value))
        await reply.sendHeldAnswer(notices: notices, reply: submit)
        await reply.sendHeldAnswer(notices: notices, reply: submit)
        #expect(sent == [target.id])
        #expect(reply.sentence == "Already answered · Choice 0 · by Session reviewer from Mini")
    }

    @Test func cancellingAnOfflineAnswerLeavesItUnsent() async throws {
        let checkpoint = try stop()
        let reply = CheckpointReply(target: .init(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint))
        let notices = NoticeCenter()
        let submit: CheckpointReply.Submit = { _, _, _ in
            Issue.record("A cancelled checkpoint answer was sent")
            throw CancellationError()
        }
        await reply.submit(checkpoint.options[0].value, connected: false, notices: notices, reply: submit)
        #expect(reply.state == .held(checkpoint.options[0].value))
        reply.cancelHeldAnswer()
        await reply.sendHeldAnswer(notices: notices, reply: submit)
        #expect(reply.state == .ready)
    }

    @Test(arguments: ["waiting", "answered", "stale", "not_found"])
    func phoneUsesOnlyTheLiveTargetAndReadsBackAnExactDroppedReply(_ state: String) async throws {
        let model = SessionChatModel()
        let checkpoint = try stop()
        let target = WaitingStop(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint)
        let winner = try winner(for: checkpoint)
        let option = try #require(checkpoint.options.first)
        model.apply(.available(ChatTranscript(source: .read, session: try page().session)))
        model.draft = "Unsent"
        var sends = 0
        let submit: CheckpointReply.Submit = { value, pinned, _ in
            sends += 1
            #expect(pinned.id == target.id)
            #expect(value == option.value)
            return try await CheckpointReplyResult.read { throw URLError(.networkConnectionLost) }
        }
        await model.answerReadyCheckpoint(target, option: option, connected: false, using: submit)
        #expect(model.checkpointReply == nil && sends == 0)
        await model.answerReadyCheckpoint(target, option: option, connected: true, using: submit)
        let reply = try #require(model.checkpointReply)
        #expect(reply.needsReadback && sends == 1)
        #expect(model.openReadyCheckpoint(nil) == nil)
        await reply.checkStatus(notices: model.checkpointNotices) { pinned in
            // The live feed removed the checkpoint. Readback still addresses its
            // original Machine and exact generation, never the next live target.
            #expect(pinned.id == target.id)
            return switch state {
            case "waiting": .waiting
            case "answered": .answered(answer: winner)
            case "stale": .stale
            default: .notFound
            }
        }
        #expect(reply.needsReadback == (state == "waiting") && sends == 1 && model.draft == "Unsent")
        if state == "waiting" {
            #expect(reply.state == .unconfirmed(option.value) && model.openReadyCheckpoint(target) == checkpoint)
        } else if state == "answered" {
            guard case .recorded(let recorded) = reply.state else {
                Issue.record("The phone didn't show the recorded answer")
                return
            }
            #expect(recorded == winner && model.openReadyCheckpoint(target) == nil)
        } else {
            guard case .noLongerWaiting = reply.state else {
                Issue.record("The phone didn't clear the waiting checkpoint")
                return
            }
            #expect(model.openReadyCheckpoint(target) == nil)
        }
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
