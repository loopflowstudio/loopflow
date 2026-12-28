import Foundation

/// The newest item received before the gap, independent of scroll position.
public struct AwayCursor: Equatable, Sendable {
    public let key: ChatItemKey
    public let since: Date

    public init(key: ChatItemKey, since: Date) {
        self.key = key
        self.since = since
    }
}

public struct ChatCatchUpDigest: Equatable, Sendable {
    public struct Counts: Equatable, Sendable {
        public fileprivate(set) var items = 0
        public fileprivate(set) var finished = 0
        public fileprivate(set) var interrupted = 0
        public fileprivate(set) var commands = 0
        public fileprivate(set) var edits = 0
        public fileprivate(set) var failures = 0
        public fileprivate(set) var omitted = 0
    }

    public enum Activity: Equatable, Sendable {
        case counted(Counts)
        case outsideWindow
    }

    public let anchor: ChatItemKey
    public let elapsed: TimeInterval
    public let activity: Activity

    public static func compute(after cursor: AwayCursor, in transcript: ChatTranscript, now: Date) -> Self? {
        guard transcript.source == .read else { return nil }
        let elapsed = max(0, now.timeIntervalSince(cursor.since))
        guard let turns = transcript.turns(after: cursor.key) else {
            // A bounded tail may have dropped the anchor. An unbounded
            // replacement is a different history, not evidence of a busy gap.
            return transcript.hasOlder ? Self(anchor: cursor.key, elapsed: elapsed, activity: .outsideWindow) : nil
        }
        var counts = Counts()
        for (state, items) in turns where !items.isEmpty {
            counts.items += items.count
            switch state {
            case .ended: counts.finished += 1
            case .interrupted: counts.interrupted += 1
            case .running: break
            }
            for item in items {
                switch item.content {
                case .tool(_, let effect, let status, _, _, _, _, _):
                    guard status != .pending, status != .running else { continue }
                    if effect == .runs { counts.commands += 1 }
                    if effect == .edits { counts.edits += 1 }
                    if status == .failed { counts.failures += 1 }
                case .omittedRecord:
                    counts.omitted += 1
                default: break
                }
            }
        }
        guard counts.items > 0 else { return nil }
        return Self(anchor: cursor.key, elapsed: elapsed, activity: .counted(counts))
    }

    public var label: String {
        let prefix = "While away (\(durationLabel))"
        guard case .counted(let counts) = activity else {
            return "\(prefix): activity moved past the loaded window."
        }
        func phrase(_ count: Int, _ one: String, _ many: String) -> String? {
            count > 0 ? "\(count) \(count == 1 ? one : many)" : nil
        }
        var parts = [
            phrase(counts.finished, "turn finished", "turns finished"),
            phrase(counts.interrupted, "turn interrupted", "turns interrupted"),
            phrase(counts.commands, "command ran", "commands ran"),
            phrase(counts.edits, "edit ran", "edits ran"),
            phrase(counts.failures, "tool failed", "tools failed"),
            phrase(counts.omitted, "record omitted", "records omitted"),
        ].compactMap { $0 }
        if parts.isEmpty {
            parts.append(counts.items == 1 ? "1 transcript item arrived" : "\(counts.items) transcript items arrived")
        } else if counts.failures == 0, counts.omitted == 0, counts.commands + counts.edits > 0 {
            parts.append("none failed")
        }
        return "\(prefix): \(parts.joined(separator: ", "))."
    }

    private var durationLabel: String {
        switch elapsed {
        case ..<60: "<1 min"
        case ..<3600: "\(Int(elapsed / 60)) min"
        default: "\(Int(elapsed / 3600)) h"
        }
    }
}
