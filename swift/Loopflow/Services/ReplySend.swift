import Foundation
import Observation

/// One submission and its server receipt, shared by the Desktop input line
/// and checkpoint inbox. The caller keeps the draft and its target.
@MainActor @Observable
public final class ReplySend {
    public enum Receipt {
        case sending(String)
        case checkpoint(CheckpointReplyResult)
        case saved(SteerReceipt)
        case steer(Steer)
        case unconfirmed(String)
        case recorded(CheckpointAnswer)
        case noLongerWaiting
    }

    func resolveCheckpoint(_ outcome: CheckpointOutcome) {
        guard case .unconfirmed = receipt else { return }
        receipt = switch outcome {
        case .waiting: nil
        case .answered(let answer): .recorded(answer)
        case .stale, .notFound: .noLongerWaiting
        }
    }

    public private(set) var receipt: Receipt?

    public init() {}

    public var isSending: Bool {
        if case .sending = receipt { return true }
        return false
    }

    /// A lost or unreadable answer leaves the outcome unknown.
    public nonisolated static func checkpoint(_ perform: @Sendable () async throws -> ServerAnswer) async throws -> CheckpointReplyResult {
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

    private nonisolated static var unconfirmedCheckpoint: ServerError {
        ServerError(code: "outcome_unknown", message: "The Machine did not confirm your reply", data: .null)
    }

    /// Returns whether to restore the draft. An unknown outcome keeps the sent
    /// text visible while the live feed catches up.
    public func send(_ text: String, notices: NoticeCenter,
                     perform: (String) async throws -> Receipt) async -> Bool {
        guard !isSending else { return false }
        let previous = receipt
        receipt = .sending(text)
        do {
            let result = try await perform(UUID().uuidString)
            receipt = result
            if case .checkpoint(.alreadyAnswered) = result { return true }
            return false
        } catch {
            if (error as? ServerError)?.mayHaveHappened == true {
                receipt = .unconfirmed(text)
                return false
            }
            notices.post(Notice(error.localizedDescription))
            receipt = previous
            return true
        }
    }

    public func update(_ steer: Steer) {
        switch receipt {
        case .saved(let saved) where saved.steerID == steer.id: receipt = .steer(steer)
        case .steer(let reading) where reading.id == steer.id: receipt = .steer(steer)
        default: break
        }
    }
}
