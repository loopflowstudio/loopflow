import Foundation
import Observation

/// The exact waiting checkpoint and the Machine that reported it.
public struct ReadyCheckpointTarget: Sendable {
    public let machine: String
    public let work: WorkId
    public let checkpoint: Checkpoint

    public init(machine: String, work: WorkId, checkpoint: Checkpoint) {
        self.machine = machine
        self.work = work
        self.checkpoint = checkpoint
    }

    public func matches(_ other: ReadyCheckpointTarget) -> Bool {
        machine == other.machine && work == other.work
            && checkpoint.runStepId == other.checkpoint.runStepId && checkpoint.generation == other.checkpoint.generation
    }
}

/// Ready and Working Chat keep the target after it disappears from the feed.
@MainActor @Observable
public final class MobileCheckpointReply {
    public typealias Submit = @MainActor (CheckpointReplyRequest, ReadyCheckpointTarget, String) async throws -> CheckpointReplyResult
    public typealias Read = @MainActor (ReadyCheckpointTarget) async throws -> CheckpointOutcome

    public let target: ReadyCheckpointTarget
    private let sender = ReplySend()
    private let noticeKey = "checkpoint-status-\(UUID().uuidString)"
    public private(set) var isChecking = false
    public var receipt: ReplySend.Receipt? { sender.receipt }
    public var needsReadback: Bool {
        if case .unconfirmed = receipt { return true }
        return false
    }

    public init(target: ReadyCheckpointTarget) {
        self.target = target
    }

    public func submit(_ value: String, notices: NoticeCenter, reply: Submit) async {
        let checkpoint = target.checkpoint
        guard receipt == nil, checkpoint.options.contains(where: { $0.value == value }) else { return }
        _ = await sender.send(value, notices: notices) { requestID in
            let request = CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation, value: value)
            return .checkpoint(try await reply(request, target, requestID))
        }
    }

    public func checkStatus(notices: NoticeCenter, read: Read) async {
        guard needsReadback, !isChecking else { return }
        isChecking = true
        defer { isChecking = false }
        do {
            let outcome = try await read(target)
            guard !Task.isCancelled else { return }
            if case .answered(let answer) = outcome,
               answer.runStepId != target.checkpoint.runStepId || answer.generation != target.checkpoint.generation {
                throw RegistryQueryError("The Machine returned an answer for a different checkpoint.")
            }
            sender.resolveCheckpoint(outcome)
            notices.clear(key: noticeKey)
        } catch {
            if !Task.isCancelled { notices.post(Notice(error.localizedDescription, key: noticeKey)) }
        }
    }

    public var sentence: String? {
        func label(_ value: String) -> String {
            target.checkpoint.options.first { $0.value == value }?.label ?? value
        }
        return switch receipt {
        case .sending(let value): "Sending · \(label(value))"
        case .checkpoint(.accepted(let answer)): "Answered · \(label(answer.answeredValue))"
        case .checkpoint(.alreadyAnswered(let answer)): "Already answered · \(label(answer.answeredValue))"
        case .unconfirmed(let value): "Reply unconfirmed · \(label(value))"
        case .recorded(let answer): "Recorded answer · \(label(answer.answeredValue))"
        case .noLongerWaiting: "This checkpoint is no longer waiting."
        default: nil
        }
    }
}
