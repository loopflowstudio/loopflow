import Foundation
import OSLog
import os

/// The last readable tail for a transcript route. Cached pages are display data.
public final class ChatTranscriptTailCache: Sendable {
    public struct Tail: Codable, Sendable {
        public let receivedAt: Date
        public let page: SessionTranscriptPage

        public init(receivedAt: Date, page: SessionTranscriptPage) {
            self.receivedAt = receivedAt
            self.page = page
        }
    }

    private static let maxBytes = 4 * 1024 * 1024
    private static let log = Logger(subsystem: "studio.loopflow", category: "chat-tail-cache")
    private static let io = DispatchQueue(label: "studio.loopflow.chat-tail-cache", qos: .utility)
    private let pending = OSAllocatedUnfairLock(initialState: [String: Tail]())
    private let directory: URL

    public init(directory: URL) { self.directory = directory }

    public func load(_ sessionID: String) -> Tail? {
        Self.io.sync {
            let url = file(sessionID)
            do {
                let handle = try FileHandle(forReadingFrom: url)
                defer { try? handle.close() }
                if let bytes = try handle.read(upToCount: Self.maxBytes + 1),
                   bytes.count <= Self.maxBytes,
                   let tail = try? JSONDecoder().decode(Tail.self, from: bytes),
                   tail.page.sessionId == sessionID {
                    return tail
                }
                try FileManager.default.removeItem(at: url)
            } catch let error as CocoaError where error.code == .fileReadNoSuchFile {}
            catch { Self.log.error("Couldn't read a cached Session transcript") }
            return nil
        }
    }

    public func save(_ tail: Tail) {
        if case .unreadable = tail.page.conversation?.content { return }
        let sessionID = tail.page.sessionId
        let enqueue = pending.withLock { $0.updateValue(tail, forKey: sessionID) == nil }
        guard enqueue else { return }
        Self.io.async { [self] in
            guard let tail = pending.withLock({ $0.removeValue(forKey: sessionID) }) else { return }
            do {
                let bytes = try JSONEncoder().encode(tail)
                guard bytes.count <= Self.maxBytes else { return }
                try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
                #if os(iOS)
                try bytes.write(to: file(sessionID), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
                #else
                try bytes.write(to: file(sessionID), options: .atomic)
                #endif
            } catch { Self.log.error("Couldn't cache a Session transcript") }
        }
    }

    public func forget() throws {
        try Self.io.sync {
            do { try FileManager.default.removeItem(at: directory) }
            catch let error as CocoaError where error.code == .fileNoSuchFile {}
        }
    }

    private func file(_ id: String) -> URL {
        let component = id.utf8.map { String(format: "%02x", $0) }.joined()
        return directory.appending(path: component + ".json")
    }
}
