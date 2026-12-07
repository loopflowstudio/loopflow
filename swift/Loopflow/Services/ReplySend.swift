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
    }

    public private(set) var receipt: Receipt?

    public init() {}

    public var isSending: Bool {
        if case .sending = receipt { return true }
        return false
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
            notices.post(Notice(error.localizedDescription))
            if (error as? ServerError)?.mayHaveHappened == true {
                receipt = .unconfirmed(text)
                return false
            }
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
