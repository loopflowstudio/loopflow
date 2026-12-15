// Isolated behavior probe. Compile alongside the unchanged CheckpointReply.swift at 943e4a5edc.
import Foundation
public typealias WorkId = String
public typealias RunStepId = String
public enum CheckpointParty: Equatable, Sendable { case person, session(String) }
public struct CheckpointAnswer: Equatable, Sendable {
    let runStepId: RunStepId, generation: UInt64, answeredValue: String, answeredFrom: String, answeredBy: CheckpointParty
}
public struct Checkpoint: Sendable {
    let runStepId: RunStepId, generation: UInt64
    let options = [(value:"hold",label:"Hold"),(value:"go",label:"Go")]
    let answer: CheckpointAnswer? = nil
    let addressee = CheckpointParty.person
}
public struct CheckpointReplyRequest { let runStepId: RunStepId, generation: UInt64, value: String }
public enum CheckpointOutcome: Sendable { case waiting, answered(CheckpointAnswer), stale, notFound }
public enum CheckpointReplyResult: Equatable, Sendable { case accepted(CheckpointAnswer), alreadyAnswered(CheckpointAnswer) }
public struct WorkExecution {
    enum Status { case waiting }
    let status: Status, checkpoints: [Checkpoint], workId: WorkId
}
public struct Notice { init(_ s:String,key:String?=nil){} }
public struct NoticeCenter { func post(_ n:Notice){}; func clear(key:String){} }
public struct RegistryQueryError: Error { init(_ s:String){} }
public struct ServerError: Error {
    enum Data { case null }
    let code: String, message: String, data: Data
    var mayHaveHappened: Bool { code == "outcome_unknown" }
}
public struct ServerAnswer { var result: Self { self }; func decode() throws -> CheckpointReplyResult { fatalError() } }
public enum ServerLink { static func lostLink(_ e:any Error) -> Bool { false } }
@main struct Probe {
    @MainActor static func main() async {
        let cp = Checkpoint(runStepId:"s",generation:1)
        let target = WaitingStop(machine:"home",work:"W1",checkpoint:cp)
        print("Different Work compares equal:", target.id == WaitingStop(machine:"home",work:"W2",checkpoint:cp).id)
        let n = NoticeCenter()
        let reply = CheckpointReply(target:target)
        await reply.submit("hold",notices:n) { _,_,_ in throw ServerError(code:"outcome_unknown",message:"lost",data:.null) }
        print("after write:",reply.state)
        var reads = 0
        await reply.checkStatus(notices:n) { _ in reads += 1; return .waiting }
        print("after waiting:",reply.state, "needsReadback:",reply.needsReadback)
        let winner = CheckpointAnswer(runStepId:"s",generation:1,answeredValue:"go",answeredFrom:"home",answeredBy:.session("reviewer"))
        await reply.checkStatus(notices:n) { _ in reads += 1; return .answered(winner) }
        print("after second check:",reply.state,"total reads:", reads)
        let other = CheckpointReply(target:target)
        await other.submit("go",notices:n) { _,_,_ in throw CancellationError() }
        print("after cancellation:",other.state)
    }
}
