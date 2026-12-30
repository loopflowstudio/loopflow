import Foundation

/// The Machine's last answer to one subscription, with the revisions it was read at.
/// While reads fail, `value` is the last good answer and `failure` says why.
public struct Reading<Value> {
    public let value: Value?
    /// The revisions `value` was read at; nil before a reading or without a store.
    public let readAt: Revisions?
    public let failure: FailureText?

    public static var loading: Reading { Reading(value: nil, readAt: nil, failure: nil) }

    public static func available(_ value: Value, readAt: Revisions? = nil) -> Reading {
        Reading(value: value, readAt: readAt, failure: nil)
    }

    public static func unavailable(lastGood: Value?, reason: FailureText, readAt: Revisions? = nil) -> Reading {
        Reading(value: lastGood, readAt: readAt, failure: reason)
    }

    public var isLoading: Bool { value == nil && failure == nil }

    /// The answer, when the last read succeeded.
    public var current: Value? { failure == nil ? value : nil }

    /// This reading's value kept as the last good one behind `reason`.
    public func failed(_ reason: FailureText) -> Reading {
        .unavailable(lastGood: value, reason: reason, readAt: readAt)
    }

    public func map<Other>(_ transform: (Value) -> Other) -> Reading<Other> {
        Reading<Other>(value: value.map(transform), readAt: readAt, failure: failure)
    }

    /// Whether `next` may replace this reading: one read at a lower revision never does.
    public func yields(to next: Reading) -> Bool {
        guard let readAt, let later = next.readAt else { return true }
        return later.covers(readAt)
    }
}

extension Reading: Equatable where Value: Equatable {}
extension Reading: Sendable where Value: Sendable {}

/// Readings kept as wire bytes per Machine and subscription, so a launch draws
/// before the first read. The live decoder reads them back, so a file an older
/// app wrote fails to load instead of showing a stale shape.
public struct SavedReadings: Sendable {
    public enum Part: String, CaseIterable, Sendable { case works, machines }

    private static let io = DispatchQueue(label: "studio.loopflow.saved-readings", qos: .utility)
    public let machine: String
    private let fileID: String
    private let directory: URL

    public init(machine: String, directory: URL = .cachesDirectory) {
        self.machine = machine
        // Preserve existing filenames while keeping a server-provided ID inside one component.
        fileID = machine.replacingOccurrences(of: "%", with: "%25", options: .literal)
            .replacingOccurrences(of: "/", with: "%2F", options: .literal)
            .replacingOccurrences(of: "\0", with: "%00", options: .literal)
        self.directory = directory
    }

    /// The reading saved for `subscription`; read it off the main thread where it can be large.
    public func load(_ subscription: Part) -> Data? {
        Self.io.sync { try? Data(contentsOf: url(subscription)) }
    }

    public func savedAt(_ subscription: Part) -> Date? {
        Self.io.sync { try? url(subscription).resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate }
    }

    public func save(_ wire: Data, _ subscription: Part) {
        let url = url(subscription)
        Self.io.async {
            #if os(iOS)
            try? wire.write(to: url, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
            #else
            try? wire.write(to: url, options: .atomic)
            #endif
        }
    }

    /// Drain already queued writes and delete only this pairing's two readings.
    public func forget() throws {
        try Self.io.sync {
            for part in Part.allCases {
                do { try FileManager.default.removeItem(at: url(part)) }
                catch let error as CocoaError where error.code == .fileNoSuchFile {}
            }
        }
    }

    private func url(_ part: Part) -> URL {
        directory.appending(component: "readings-\(fileID)-\(part.rawValue).json")
    }
}
