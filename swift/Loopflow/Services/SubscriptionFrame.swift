import Foundation
import Synchronization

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
    public let answers: UInt64?
    public let unavailable: String?
    public let body: Body?
    public let readAt: Revisions?

    enum CodingKeys: String, CodingKey { case answers, unavailable, body, readAt = "read_at" }

    public init(_ update: ServerSubscriptionUpdate) throws {
        switch update {
        case .reading(let raw, let ifUnreadable):
            do { self = try raw.decode(Self.self) }
            catch is DecodingError { throw RegistryQueryError(ifUnreadable) }
        case .unavailable(let reason):
            self.init(unavailable: reason)
        }
    }

    private init(unavailable reason: String) {
        answers = nil
        unavailable = reason
        body = nil
        readAt = nil
    }

    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        answers = try container.decode(UInt64?.self, forKey: .answers)
        unavailable = try container.decode(String?.self, forKey: .unavailable)
        body = try container.decode(Body?.self, forKey: .body)
        readAt = try container.decode(Revisions?.self, forKey: .readAt)
    }
}

extension SubscriptionFrame: Sendable where Body: Sendable {}

extension ServerWatch where Output == ServerSubscriptionUpdate {
    /// Pull one update at a time from the watch's bounded queue. Decode off the
    /// caller's actor without introducing another queue or a forwarding task.
    public func frames<Value: Decodable & Sendable>(_ type: Value.Type) -> ServerWatch<SubscriptionFrame<Value>> {
        // An unfolding stream can be polled after a throw. Drop the source on
        // failure so queued readings cannot follow a terminal decode error.
        let source = Mutex(Optional(updates))
        let frames = AsyncThrowingStream<SubscriptionFrame<Value>, any Error>(unfolding: { @concurrent [cancel] in
            guard let updates = source.withLock({ $0 }) else { return nil }
            do {
                guard let update = try await updates.first(where: { _ in true }) else { return nil }
                return try SubscriptionFrame(update)
            } catch {
                source.withLock { $0 = nil }
                cancel()
                throw error
            }
        })
        return ServerWatch<SubscriptionFrame<Value>>(updates: frames, checkpoint: checkpoint, cancel: cancel)
    }
}
