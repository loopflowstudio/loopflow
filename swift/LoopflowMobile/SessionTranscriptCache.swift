import Foundation
import Loopflow

struct SessionTranscriptCache: Sendable {
    let machineID: String
    let tails: ChatTranscriptTailCache
    let support: URL

    init(machineID: String, caches: URL = .cachesDirectory, support: URL = .applicationSupportDirectory) {
        self.machineID = machineID
        tails = ChatTranscriptTailCache(directory: caches.appending(path: "session-chat-\(Self.component(machineID))"))
        self.support = support
    }

    var draftDirectory: URL {
        support.appending(path: "Loopflow/session-chat-\(Self.component(machineID))")
    }

    func draftURL(_ sessionID: String) -> URL {
        draftDirectory.appending(path: File.chat(sessionID).name)
    }

    enum File {
        case chat(String)
        case terminal(WorkId)
        case checkpoints

        var name: String {
            switch self {
            case .checkpoints: "checkpoints.json"
            case .chat(let session): component(session) + ".json"
            case .terminal(let work): "terminal-" + component(work.rawValue) + ".json"
            }
        }
    }

    func load<T: Decodable>(_ type: T.Type, file: File) throws -> T? {
        do {
            let data = try Data(contentsOf: draftDirectory.appending(path: file.name))
            return try JSONDecoder().decode(type, from: data)
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            return nil
        }
    }

    func save(_ value: some Encodable, file: File) throws {
        try saveSessionRecovery(value, to: draftDirectory.appending(path: file.name))
    }

    func forget() throws {
        var failure: (any Error)?
        do { try FileManager.default.removeItem(at: draftDirectory) }
        catch let error as CocoaError where error.code == .fileNoSuchFile {}
        catch { failure = error }
        do { try tails.forget() }
        catch { failure = failure ?? error }
        if let failure { throw failure }
    }

    /// Keep opaque IDs distinct without treating server-provided characters as a path.
    private static func component(_ id: String) -> String {
        id.utf8.map { String(format: "%02x", $0) }.joined()
    }
}
