import Foundation
import Testing
@testable import Loopflow

@MainActor
struct ChatCheckpointTests {
    @Test func aLostOrUnreadableReplyLeavesTheWriteLocallyUnconfirmed() async {
        let unconfirmed = UnconfirmedWrite("The Machine did not confirm your reply.")
        await #expect(throws: unconfirmed) {
            try await CheckpointReplyResult.read { throw URLError(.networkConnectionLost) }
        }
        await #expect(throws: unconfirmed) {
            try await CheckpointReplyResult.read { ServerAnswer(result: RawJSON(Data("null".utf8)), revisions: nil) }
        }
    }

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
        await reply.sendHeldAnswer(reply: submit)
        await reply.sendHeldAnswer(reply: submit)
        #expect(sent == [target.id])
        #expect(reply.sentence == "Already answered · Choice 0 · by Session reviewer from Mini")
    }

    @Test func heldFailureGoesToTheWindowThatSubmittedTheAnswer() async throws {
        let checkpoint = try stop()
        let reply = CheckpointReply(target: .init(machine: "Mini", work: WorkId("task_fixture"), checkpoint: checkpoint))
        let origin = NoticeCenter()
        let other = NoticeCenter()
        let refuse: CheckpointReply.Submit = { _, _, _ in
            throw ServerError(code: "invalid", failure: .sentence("Choice unavailable", machine: "stale generation"), data: .null)
        }
        await reply.submit("choice-0", connected: false, notices: origin, reply: refuse)
        await reply.submit("choice-1", connected: false, notices: other, reply: refuse)
        await reply.sendHeldAnswer(reply: refuse)
        #expect(origin.current?.text == "Reply couldn’t be sent: Choice unavailable")
        #expect(origin.current?.machine == "stale generation")
        #expect(other.current == nil)
    }

    @Test func heldCheckoutRefusalRestoresChoicesWithoutPostingANotice() async throws {
        let target = WaitingStop(machine: "mini", work: WorkId("task_fixture"), checkpoint: try stop())
        let reply = CheckpointReply(target: target)
        let notices = NoticeCenter()
        let refusals = LaunchRefusals()
        let error = missingCheckout()
        let refuse: CheckpointReply.Submit = { _, _, _ in throw error }
        await reply.submit("choice-0", connected: false, notices: notices, inline: refusals, reply: refuse)
        await reply.sendHeldAnswer(reply: refuse)
        #expect(reply.canSubmit && reply.state == .ready)
        #expect(notices.current == nil)
        #expect(refusals.entries[target.work]?.refusal == error.checkoutRefusal)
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
        await reply.sendHeldAnswer(reply: submit)
        #expect(reply.state == .ready)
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

    private func winner(for checkpoint: Checkpoint) throws -> CheckpointAnswer {
        try JSONDecoder().decode(CheckpointAnswer.self, from: Data("""
            {"run_step_id":"\(checkpoint.runStepId.rawValue)","generation":\(checkpoint.generation),
             "answered_at":10,"answered_value":"choice-0","answered_from":"Mini",
             "answered_by":{"kind":"session","session_id":"reviewer"}}
            """.utf8))
    }
}
