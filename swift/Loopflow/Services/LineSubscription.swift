import Foundation

extension DecodingError {
    /// Where decoding stopped, for the log and the Notice: "(missing owned_by_you at body.tasks.0)".
    var place: String {
        // An array position names itself "Index 0"; the path says 0.
        func path(_ context: Context) -> String {
            if context.codingPath.isEmpty { return "root" }
            return context.codingPath.map { $0.intValue.map(String.init) ?? $0.stringValue }.joined(separator: ".")
        }
        return switch self {
        case .keyNotFound(let key, let context): "(missing \(key.stringValue) at \(path(context)))"
        case .valueNotFound(_, let context), .typeMismatch(_, let context), .dataCorrupted(let context):
            "(unexpected value at \(path(context)))"
        @unknown default: "(unreadable)"
        }
    }
}

/// Every field is required; an absent one is a parse error, not a nil.
public struct SubscriptionFrame<Body: Decodable>: Decodable {
    public let answers: Int?
    public let unavailable: String?
    public let body: Body?
    public let readAt: Revisions?

    enum CodingKeys: String, CodingKey { case answers, unavailable, body, readAt = "read_at" }

    init(unavailable reason: String) {
        answers = nil
        unavailable = reason
        body = nil
        readAt = nil
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        answers = try container.decode(Int?.self, forKey: .answers)
        unavailable = try container.decode(String?.self, forKey: .unavailable)
        body = try container.decode(Body?.self, forKey: .body)
        readAt = try container.decode(Revisions?.self, forKey: .readAt)
    }
}

extension SubscriptionFrame: Sendable where Body: Sendable {}

/// One served subscription speaking `lf <read> --json --subscribe`'s newline-delimited JSON.
public struct LineSubscription: Sendable {
    public let lines: AsyncThrowingStream<Data, any Error>
    /// Ask for a reading begun after this request, even when its body is unchanged.
    public let checkpoint: @Sendable (Int) -> Void

    /// Returns only after the subscription has ended.
    public let cancel: @Sendable () async -> Void
    /// What to say of a line this build can't decode, when the transport knows
    /// which server sent it: `ServerLink.unreadable`.
    public let unreadable: @Sendable () -> String?
    /// Install before the first reading. A resumed link can otherwise be silent.
    public let onReconnect: @Sendable (@escaping @Sendable () async -> Void) -> Void

    public init(lines: AsyncThrowingStream<Data, any Error>, checkpoint: @escaping @Sendable (Int) -> Void,
                cancel: @escaping @Sendable () async -> Void, unreadable: @escaping @Sendable () -> String?,
                onReconnect: @escaping @Sendable (@escaping @Sendable () async -> Void) -> Void = { _ in }) {
        self.lines = lines
        self.checkpoint = checkpoint
        self.cancel = cancel
        self.unreadable = unreadable
        self.onReconnect = onReconnect
    }
}
