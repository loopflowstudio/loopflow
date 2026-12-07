import Foundation
import Loopflow

public struct MobileConnectionLine: Equatable {
    public let text: String
    public let offersRetry: Bool

    /// The caller supplies evidence from the visible reading, never a heartbeat time.
    public init?(link: PendingChanges.Link, asOf: String?) {
        let lead: String
        switch link {
        case .connected: return nil
        case .blip: lead = "Reconnecting"
        case .away: lead = PendingChanges.awayText
        }
        text = asOf.map { "\(lead) · \($0)" } ?? lead
        offersRetry = link == .away
    }

    public static func asOf(_ date: Date?) -> String? {
        date.map { "As of \($0.formatted(.dateTime.hour(.twoDigits(amPM: .omitted)).minute(.twoDigits).second(.twoDigits)))" }
    }
}
