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

    public func answerRequest(_ value: String) -> CheckpointReplyRequest {
        CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation, value: value)
    }
}

extension WorkExecution {
    public func waitingStops(on machine: String) -> [WaitingStop] {
        guard status == .waiting else { return [] }
        return checkpoints.compactMap { checkpoint in
            guard checkpoint.addressee == .person, checkpoint.answer == nil else { return nil }
            return WaitingStop(machine: machine, work: workId, checkpoint: checkpoint)
        }
    }
}

/// Keeps one exact target and its receipt after it disappears from the feed.
@MainActor @Observable
public final class CheckpointReply {
    public typealias Submit = @MainActor (_ value: String, _ target: WaitingStop, _ requestID: String) async throws -> CheckpointReplyResult
    public typealias Read = @MainActor (WaitingStop) async throws -> CheckpointOutcome

    public enum State: Equatable {
        case ready, held(String), sending(String), submitted(CheckpointReplyResult)
        case unconfirmed(String), recorded(CheckpointAnswer), noLongerWaiting
    }

    public let target: WaitingStop
    public private(set) var state: State = .ready
    private let noticeKey = "checkpoint-status-\(UUID().uuidString)"
    public private(set) var isChecking = false

    public var isPending: Bool {
        switch state {
        case .held, .sending, .unconfirmed: true
        default: false
        }
    }

    public var needsReadback: Bool {
        if case .unconfirmed = state { return true }
        return false
    }

    public init(target: WaitingStop) {
        self.target = target
    }

    public func submit(_ value: String, connected: Bool = true, notices: NoticeCenter, reply: Submit) async {
        guard state == .ready, target.checkpoint.options.contains(where: { $0.value == value }) else { return }
        guard connected else {
            state = .held(value)
            return
        }
        state = .sending(value)
        do {
            state = .submitted(try await reply(value, target, UUID().uuidString))
        } catch let error as ServerError where error.mayHaveHappened {
            state = .unconfirmed(value)
        } catch {
            state = .ready
            notices.post(Notice(error.localizedDescription))
        }
    }

    public func cancelHeldAnswer() {
        if case .held = state { state = .ready }
    }

    public func sendHeldAnswer(notices: NoticeCenter, reply: Submit) async {
        guard case .held(let value) = state else { return }
        state = .ready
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
            state = switch outcome {
            case .waiting: .ready
            case .answered(let answer): .recorded(answer)
            case .stale, .notFound: .noLongerWaiting
            }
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
        return switch state {
        case .ready: nil
        case .held(let heldValue): "Held for generation \(target.checkpoint.generation) until Machine answers · \(label(heldValue))"
        case .sending(let value): "Sending · \(label(value))"
        case .submitted(.accepted(let answer)): "Answered · \(label(answer.answeredValue))"
        case .submitted(.alreadyAnswered(let answer)): "Already answered · \(winner(answer))"
        case .unconfirmed(let value): "Reply unconfirmed · \(label(value))"
        case .recorded(let answer): "Recorded answer · \(winner(answer))"
        case .noLongerWaiting: "This checkpoint is no longer waiting."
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

extension CheckpointReplyResult {
    /// A lost or unreadable answer leaves the outcome unknown.
    public static func read(_ perform: @Sendable () async throws -> ServerAnswer) async throws -> CheckpointReplyResult {
        let answer: ServerAnswer
        do {
            answer = try await perform()
        } catch where ServerLink.lostLink(error) {
            throw unconfirmedCheckpoint
        }
        do {
            return try answer.result.decode()
        } catch {
            throw unconfirmedCheckpoint
        }
    }

    private static var unconfirmedCheckpoint: ServerError {
        ServerError(code: "outcome_unknown", message: "The Machine did not confirm your reply", data: .null)
    }
}
