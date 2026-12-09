import Foundation
import Loopflow

struct PendingSessionSteer: Codable, Equatable, Sendable {
    let id: String
    let body: String
    let machineID: String
    let sessionID: String
    let task: String?
    let directory: String
    // Pending records from older versions used immediate delivery.
    var delivery: SteerDeliveryMode?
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

    private var draftDirectory: URL {
        support.appending(path: "Loopflow/session-chat-\(Self.component(machineID))")
    }

    func loadDraft(_ id: String) throws -> Draft {
        do {
            let draft = try JSONDecoder().decode(Draft.self, from: Data(contentsOf: file(draftDirectory, id)))
            guard draft.pending.allSatisfy({ $0.sessionID == id && $0.machineID == machineID }) else {
                throw RegistryQueryError("The saved steers belong to a different Machine or Session.")
            }
            return draft
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            return Draft()
        }
    }

    func saveDraft(_ draft: Draft, sessionID: String) throws {
        var directory = draftDirectory
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        #if os(iOS)
        // Set this before publishing a protected file inside the directory.
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try directory.setResourceValues(values)
        try JSONEncoder().encode(draft).write(to: file(directory, sessionID), options: [.atomic, .completeFileProtection])
        #else
        try JSONEncoder().encode(draft).write(to: file(directory, sessionID), options: .atomic)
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

    private func file(_ directory: URL, _ id: String) -> URL {
        directory.appending(path: Self.component(id) + ".json")
    }

    /// Keep opaque IDs distinct without treating server-provided characters as a path.
    private static func component(_ id: String) -> String {
        id.utf8.map { String(format: "%02x", $0) }.joined()
    }
}
