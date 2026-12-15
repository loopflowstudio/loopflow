import Foundation
import Loopflow

struct PendingSessionSteer: Codable, Equatable, Sendable {
    let id: String
    let body: String
    let machineID: String
    let sessionID: String
    let task: String?
    // Pending records from older versions used immediate delivery.
    var delivery: SteerDeliveryMode?
    // Absent on older records and on writes still awaiting a receipt.
    var failed: Bool?
}

struct SessionTranscriptCache: Sendable {
    let machineID: String
    let tails: ChatTranscriptTailCache
    let support: URL

    init(machineID: String, caches: URL = .cachesDirectory, support: URL = .applicationSupportDirectory) {
        self.machineID = machineID
        tails = ChatTranscriptTailCache(directory: caches.appending(path: "session-chat-\(Self.component(machineID))"))
        self.support = support
    }

    /// Display tails may be purged. An unsent draft or an uncertain write may not.
    struct Draft: Codable, Equatable {
        var text = ""
        var pending: [PendingSessionSteer] = []
    }

    var draftDirectory: URL {
        support.appending(path: "Loopflow/session-chat-\(Self.component(machineID))")
    }

    func loadDraft(_ id: String) throws -> Draft {
        let draft = try load(Draft.self, file: .chat(id)) ?? Draft()
        var ids = Set<String>()
        guard draft.pending.allSatisfy({ $0.sessionID == id && $0.machineID == machineID && ids.insert($0.id).inserted }) else {
            throw RegistryQueryError("Invalid saved steers for this Machine and Session.")
        }
        return draft
    }

    func saveDraft(_ draft: Draft, sessionID: String) throws {
        try save(draft, file: .chat(sessionID))
    }

    enum File {
        case chat(String)
        case terminal(String)
        case checkpoints

        var name: String {
            switch self {
            case .checkpoints: "checkpoints.json"
            case .chat(let session): component(session) + ".json"
            case .terminal(let work): "terminal-" + component(work) + ".json"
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
        let data = try JSONEncoder().encode(value)
        var directory = draftDirectory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        // Set this before publishing a protected file inside the directory.
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
        try data.write(to: directory.appending(path: file.name), options: [.atomic, .completeFileProtection])
        #else
        try data.write(to: directory.appending(path: file.name), options: .atomic)
        #endif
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
