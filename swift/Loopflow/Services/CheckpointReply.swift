import Foundation
import Observation

/// The exact waiting checkpoint and the Machine that reported it.
public struct WaitingStop: Identifiable, Codable, Sendable {
    public struct ID: Hashable, Sendable {
        public let machine: String
        public let work: WorkId
        public let runStepId: RunStepId
        public let generation: UInt64
    }

    public let machine: String
    public let work: WorkId
    public let checkpoint: Checkpoint
    public var id: ID { ID(machine: machine, work: work, runStepId: checkpoint.runStepId, generation: checkpoint.generation) }

    public init(machine: String, work: WorkId, checkpoint: Checkpoint) {
        self.machine = machine
        self.work = work
        self.checkpoint = checkpoint
    }

    public func answerRequest(_ value: String) -> CheckpointReplyRequest {
        CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation, value: value, reason: nil)
    }
}

extension WorkExecution {
    public var failedCompletion: QueuedCompletion? {
        guard status == .waiting, let completion, completion.status == .failed else { return nil }
        return completion
    }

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

    private var requestID: String?
    private var heldDestination: (notices: NoticeCenter, refusals: LaunchRefusals?)?
    private var stillWaiting = false

    /// A waiting read permits a new choice, but the previous write could still commit.
    public var canSubmit: Bool {
        state == .ready || (needsReadback && stillWaiting && !isChecking)
    }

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

    public convenience init(target: WaitingStop, unconfirmed value: String) {
        self.init(target: target)
        state = .unconfirmed(value)
    }

    /// Readback must not have to wait for a stalled write callback.
    public func lostConfirmation() {
        if case .sending(let value) = state { state = .unconfirmed(value) }
    }

    public func submit(_ value: String, connected: Bool = true, notices: NoticeCenter,
                       inline refusals: LaunchRefusals? = nil, reply: Submit) async {
        guard canSubmit, target.checkpoint.options.contains(where: { $0.value == value }) else { return }
        guard connected else {
            if state == .ready {
                heldDestination = (notices, refusals)
                state = .held(value)
            }
            return
        }
        let previous = state
        let id = UUID().uuidString
        requestID = id
        stillWaiting = false
        state = .sending(value)
        do {
            let result = try await reply(value, target, id)
            guard isPending else { return }
            switch result {
            case .accepted(let answer), .alreadyAnswered(let answer):
                try validate(answer)
            }
            state = .submitted(result)
            refusals?.dismiss(target.work)
            notices.clear(key: noticeKey)
        } catch {
            guard isPending, requestID == id else { return }
            if let refusal = error as? ServerError, refusal.isDefiniteRefusal {
                state = previous
                stillWaiting = needsReadback
                if refusals?.take(refusal, for: target.work) != true {
                    notices.post(Notice("Reply couldn’t be sent", failure: refusal.failure))
                }
            } else {
                lostConfirmation()
            }
        }
    }

    private func validate(_ answer: CheckpointAnswer) throws {
        guard answer.runStepId == target.id.runStepId, answer.generation == target.id.generation else {
            throw RegistryQueryError("The Machine returned an answer for a different checkpoint.")
        }
    }

    public func invalidate() {
        requestID = nil
        heldDestination = nil
        state = .ready
    }

    public func cancelHeldAnswer() {
        if case .held = state { invalidate() }
    }

    public func sendHeldAnswer(reply: Submit) async {
        guard case .held(let value) = state, let heldDestination else { return }
        self.heldDestination = nil
        state = .ready
        await submit(value, notices: heldDestination.notices, inline: heldDestination.refusals, reply: reply)
    }

    public func checkStatus(notices: NoticeCenter, read: Read) async {
        guard !Task.isCancelled, needsReadback, !isChecking else { return }
        isChecking = true
        defer { isChecking = false }
        do {
            let outcome = try await read(target)
            guard !Task.isCancelled, needsReadback else { return }
            switch outcome {
            case .waiting:
                stillWaiting = true
            case .answered(let answer):
                try validate(answer)
                state = .recorded(answer)
            case .stale, .notFound:
                state = .noLongerWaiting
            }
            notices.clear(key: noticeKey)
        } catch {
            if !Task.isCancelled, needsReadback { notices.post(Notice("Reply status couldn’t be read", failure: FailureText(error), key: noticeKey)) }
        }
    }

    public var sentence: String? {
        sentence { "by \($0.answeredBy.answerer) from \($0.answeredFrom)" }
    }

    public func sentence(attribution: (CheckpointAnswer) -> String) -> String? {
        func label(_ value: String) -> String {
            target.checkpoint.options.first { $0.value == value }?.label ?? value
        }
        func winner(_ answer: CheckpointAnswer) -> String {
            "\(label(answer.answeredValue)) · \(attribution(answer))"
        }
        return switch state {
        case .ready: nil
        case .held(let heldValue): "Held for generation \(target.checkpoint.generation) until Machine answers · \(label(heldValue))"
        case .sending(let value): "Sending · \(label(value))"
        case .submitted(.accepted(let answer)): "Answered · \(winner(answer))"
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
        let unconfirmed = UnconfirmedWrite("The Machine did not confirm your reply.")
        let answer: ServerAnswer
        do {
            answer = try await perform()
        } catch where ServerLink.lostLink(error) {
            throw unconfirmed
        }
        do {
            return try answer.result.decode()
        } catch {
            throw unconfirmed
        }
    }
}
