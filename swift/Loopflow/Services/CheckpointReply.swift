import Foundation
import Observation

/// The exact waiting checkpoint and the Machine that reported it.
public struct WaitingStop: Identifiable, Sendable {
    public struct ID: Hashable, Sendable {
        public let machine: String
        public let runStepId: RunStepId
        public let generation: UInt64
    }

    public let machine: String
    public let work: WorkId
    public let checkpoint: Checkpoint
    public var id: ID { ID(machine: machine, runStepId: checkpoint.runStepId, generation: checkpoint.generation) }

    public init(machine: String, work: WorkId, checkpoint: Checkpoint) {
        self.machine = machine
        self.work = work
        self.checkpoint = checkpoint
    }

    public func matches(_ other: WaitingStop) -> Bool {
        id == other.id
    }
}

/// Keeps one exact target and its receipt after it disappears from the feed.
@MainActor @Observable
public final class CheckpointReply {
    public typealias Submit = @MainActor (_ value: String, _ target: WaitingStop, _ requestID: String) async throws -> CheckpointReplyResult
    public typealias Read = @MainActor (WaitingStop) async throws -> CheckpointOutcome

    public let target: WaitingStop
    public private(set) var heldValue: String?
    private let sender = ReplySend()
    private let noticeKey = "checkpoint-status-\(UUID().uuidString)"
    public private(set) var isChecking = false
    public var receipt: ReplySend.Receipt? { sender.receipt }
    public var needsReadback: Bool {
        if case .unconfirmed = receipt { return true }
        return false
    }

    public init(target: WaitingStop) {
        self.target = target
    }

    public func submit(_ value: String, connected: Bool = true, notices: NoticeCenter, reply: Submit) async {
        guard receipt == nil, heldValue == nil, target.checkpoint.options.contains(where: { $0.value == value }) else { return }
        guard connected else {
            heldValue = value
            return
        }
        _ = await sender.send(value, notices: notices) { requestID in
            .checkpoint(try await reply(value, target, requestID))
        }
    }

    public func cancelHeldAnswer() { heldValue = nil }

    public func sendHeldAnswer(notices: NoticeCenter, reply: Submit) async {
        guard let value = heldValue else { return }
        heldValue = nil
        await submit(value, notices: notices, reply: reply)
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
        func winner(_ answer: CheckpointAnswer) -> String {
            "\(label(answer.answeredValue)) · by \(answer.answeredBy.answerer) from \(answer.answeredFrom)"
        }
        if let heldValue {
            return "Held for generation \(target.checkpoint.generation) until Machine answers · \(label(heldValue))"
        }
        return switch receipt {
        case .sending(let value): "Sending · \(label(value))"
        case .checkpoint(.accepted(let answer)): "Answered · \(label(answer.answeredValue))"
        case .checkpoint(.alreadyAnswered(let answer)): "Already answered · \(winner(answer))"
        case .unconfirmed(let value): "Reply unconfirmed · \(label(value))"
        case .recorded(let answer): "Recorded answer · \(winner(answer))"
        case .noLongerWaiting: "This checkpoint is no longer waiting."
        default: nil
        }
    }
}

extension CheckpointParty {
    public var answerer: String {
        switch self {
        case .person: "you"
        case .session(let id): "Session \(id)"
        }
    }
}
