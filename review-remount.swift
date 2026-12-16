import Foundation
@testable import Loopflow
@testable import LoopflowMobile

@main struct Probe {
    @MainActor static func main() async throws {
        let root = URL.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let cache = SessionTranscriptCache(machineID: "paired", caches: root, support: root)
        let notices = NoticeCenter()
        var connected = true
        var writes = 0
        var reads = 0
        let submit: CheckpointReply.Submit = { _, _, _ in
            writes += 1
            connected = false
            throw URLError(.networkConnectionLost)
        }
        func phone() -> MobileReadyFeed {
            MobileReadyFeed(cache: cache, notices: notices, connected: { connected }, submit: submit, read: { target in
                reads += 1
                return .answered(answer: try JSONDecoder().decode(CheckpointAnswer.self, from: Data("""
                  {"run_step_id":"\(target.id.runStepId.rawValue)","generation":\(target.id.generation),
                   "answered_at":10,"answered_value":"hold","answered_from":"Studio",
                   "answered_by":{"kind":"session","session_id":"reviewer"}}
                  """.utf8)))
            })
        }
        let data = try Data(contentsOf: URL(fileURLWithPath:"tests/fixtures/dto/contract_machine_state.json"))
        var body = try JSONSerialization.jsonObject(with: data) as! [String: Any]
        var works = body["works"] as! [[String: Any]]
        var stops = works[0]["checkpoints"] as! [[String: Any]]
        stops[0]["addressee"] = ["kind":"person"]
        stops[0]["options"] = [["value":"land","label":"Land"],["value":"hold","label":"Keep open"]]
        works[0]["checkpoints"] = stops
        works[0]["status"] = "waiting"
        body["works"] = works
        let state = try JSONDecoder().decode(MachineState.self, from: JSONSerialization.data(withJSONObject: body))
        let ready = phone()
        ready.apply([MachineReading(machine:"mini", label:"Mini", reading:.live(value: state))])
        let target = ready.readyTarget(for: state.works[0].workId)!
        precondition(ready.canReply(to: target))
        // ReadyCheckpointView.submit at HEAD
        let local = CheckpointReply(target: target)
        await local.submit("land", notices: notices, reply: submit)
        print("Waiting handler   pending",local.isPending,"feed",ready.receipts.count,"remount",phone().receipts.count)
        connected = true
        let chat = SessionChatModel()
        let page = try JSONDecoder().decode(SessionTranscriptPage.self, from: Data("""
        {"session_id":"session","conversation":null,"session":{"interactive":true,
         "title":"Chat","skill":null,"ended_at":null,"harness":null,"model":null,"model_switch":null}}
        """.utf8))
        chat.apply(.available(ChatTranscript(source: .read, session: page.session)))
        await chat.answerReadyCheckpoint(target, option: target.checkpoint.options[0], connected: true, using: submit)
        print("Chat handler      pending",chat.checkpointReply?.isPending == true,"feed",ready.receipts.count,"remount",phone().receipts.count)
        connected = true
        await ready.answer("land", at: target)
        let restored = phone()
        print("Feed handler      pending",ready.receipts.first?.isPending == true,"feed",ready.receipts.count,"remount",restored.receipts.count)
        connected = true
        restored.apply([])
        for _ in 0..<100 where restored.receipts.first?.isPending == true { await Task.yield() }
        print("Empty Waiting     reads",reads,"writes across three trials",writes)
        print(restored.receipts.first?.sentence ?? "absent")
    }
}
