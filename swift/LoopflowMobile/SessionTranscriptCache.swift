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

/// Display data may be purged. An unsent draft or an uncertain write may not.
struct SessionTranscriptCache: Sendable {
    let machineID: String
    let caches: URL
    let support: URL

    init(machineID: String, caches: URL = .cachesDirectory, support: URL = .applicationSupportDirectory) {
        self.machineID = machineID
        self.caches = caches
        self.support = support
    }

    struct Tail: Codable, Sendable {
        let receivedAt: Date
        let page: SessionTranscriptPage
    }

    struct Draft: Codable, Equatable {
        var text = ""
        var pending: [PendingSessionSteer] = []
    }

    private var tailDirectory: URL { caches.appending(path: "session-chat-\(Self.component(machineID))") }
    private var draftDirectory: URL {
        support.appending(path: "Loopflow/session-chat-\(Self.component(machineID))")
    }

    func loadTail(_ id: String) -> Tail? {
        try? JSONDecoder().decode(Tail.self, from: Data(contentsOf: file(tailDirectory, id)))
    }

    func saveTail(_ bytes: Data, sessionID: String) throws {
        try FileManager.default.createDirectory(at: tailDirectory, withIntermediateDirectories: true)
        #if os(iOS)
        try bytes.write(to: file(tailDirectory, sessionID), options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
        #else
        try bytes.write(to: file(tailDirectory, sessionID), options: .atomic)
        #endif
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
        for directory in [draftDirectory, tailDirectory] {
            do { try FileManager.default.removeItem(at: directory) }
            catch let error as CocoaError where error.code == .fileNoSuchFile {}
            catch { failure = failure ?? error }
        }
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
