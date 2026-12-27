import Foundation
import Observation

public struct PendingSessionSteer: Codable, Equatable, Sendable {
    public let id: String
    public let body: String
    public let machineID: String?
    public let sessionID: String
    public let task: String?
    // Older phone records omitted delivery and failure status.
    public let delivery: SteerDeliveryMode?
    private let failed: Bool?
    private var failureReason: String?
    var rejection: String? {
        get { failureReason ?? (failed == true ? "The Machine rejected this steer." : nil) }
        set { failureReason = newValue }
    }

    public init(id: String, body: String, machineID: String?, sessionID: String, task: String?,
                delivery: SteerDeliveryMode? = nil, failed: Bool? = nil) {
        self.id = id
        self.body = body
        self.machineID = machineID
        self.sessionID = sessionID
        self.task = task
        self.delivery = delivery
        self.failed = failed
    }
}

struct SavedChatDraft: Codable, Equatable {
    var id: String?
    var text = ""
    var attachments: [ChatAttachment] = []
    var confirmedRevision: String?
    var pending: [PendingSessionSteer] = []
}

extension SavedChatDraft {
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        text = try fields.decode(String.self, forKey: .text)
        pending = try fields.decode([PendingSessionSteer].self, forKey: .pending)
        // The original iPhone file contained just text and pending requests.
        attachments = try fields.decodeIfPresent([ChatAttachment].self, forKey: .attachments) ?? []
        id = try fields.decodeIfPresent(String.self, forKey: .id)
        confirmedRevision = try fields.decodeIfPresent(String.self, forKey: .confirmedRevision)
    }
}

/// One local composer and its unanswered writes share an atomic file. A send
/// replaces the draft with the exact retry request before leaving the device.
@MainActor @Observable
public final class ChatDraftFile {
    public private(set) var warning: String?
    private let url: URL
    private let machineID: String?
    private let sessionID: String
    private let model: SessionChatModel
    private var saved: SavedChatDraft?
    @ObservationIgnored private var scheduled: Task<Void, Never>?

    public init(url: URL, machineID: String?, sessionID: String, model: SessionChatModel) {
        self.url = url
        self.machineID = machineID
        self.sessionID = sessionID
        self.model = model
        model.draftFile = self
        model.isDraftLoaded = { [weak self] in self?.saved != nil }
        model.onRecoveryChange = { [weak self] id, state in self?.reconcile(id, state: state) }
        retryStorage()
    }

    public func retryStorage() {
        if saved != nil { flush(); return }
        let value: SavedChatDraft
        do {
            let decoded = try JSONDecoder().decode(SavedChatDraft.self, from: Data(contentsOf: url))
            var ids = Set<String>()
            guard decoded.pending.allSatisfy({
                $0.sessionID == sessionID && $0.machineID == machineID && ids.insert($0.id).inserted
            }) else { throw RegistryQueryError("Invalid saved steers.") }
            if let id = decoded.id {
                guard !ids.contains(id), (1...128).contains(id.utf8.count) else { throw RegistryQueryError("Invalid draft ID.") }
            } else if decoded.confirmedRevision != nil {
                throw RegistryQueryError("Missing confirmed draft ID.")
            }
            value = decoded
        } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
            value = SavedChatDraft()
        } catch {
            warning = "Couldn't read the saved draft or steers. They won't be overwritten. Retry to read them again."
            return
        }

        saved = value
        warning = nil
        var local = model.composerDraft
        let merged = !local.text.isEmpty && !local.text.utf8.elementsEqual(value.text.utf8)
        if merged { local.text = ChatDraft.join(local.text, value.text) }
        else { local.text = value.text }
        local.attachments += value.attachments
        model.restoreDraft(local, id: value.id ?? model.draftID, revision: merged ? nil : value.confirmedRevision)
        for pending in value.pending {
            model.restoreSubmission(id: pending.id, body: pending.body, state: pending.rejection.map { .failed(reason: $0) }
                ?? .unconfirmed(reason: "No receipt was saved on this device."),
                delivery: pending.delivery ?? .immediate)
        }
        model.continuityController?.resumePendingWork()
        flush()
    }

    func scheduleSave() {
        guard saved != nil else { return }
        scheduled?.cancel()
        scheduled = Task { [weak self] in
            do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
            self?.flush()
        }
    }

    public func flush() {
        guard let saved else { return }
        _ = save(saved)
    }

    public func prepareSteer(body: String, requestID: String, task: String?, delivery: SteerDeliveryMode) throws -> PendingSessionSteer {
        guard var next = saved else {
            throw SessionChatModel.SteerRejected("Couldn't read saved steers. Nothing was sent.")
        }
        if let pending = next.pending.first(where: { $0.id == requestID }) {
            // Older local steers have no Work. Keep their original local route.
            guard pending.rejection == nil, pending.task == nil || pending.task == task,
                  pending.body.utf8.elementsEqual(body.utf8), (pending.delivery ?? .immediate) == delivery else {
                throw SessionChatModel.SteerRejected("This steer doesn't match the saved request for this Work.")
            }
            return pending
        }
        let pending = PendingSessionSteer(id: requestID, body: body, machineID: machineID,
                                          sessionID: sessionID, task: task, delivery: delivery)
        next.pending.append(pending)
        guard save(next) else {
            saved?.pending.removeAll { $0.id == requestID }
            throw SessionChatModel.SteerRejected("Couldn't save this steer. Nothing was sent.")
        }
        return pending
    }

    private func reconcile(_ id: String, state: SessionChatModel.Submission.State?) {
        guard var next = saved else { return }
        if let index = next.pending.firstIndex(where: { $0.id == id }) {
            switch state {
            case nil: next.pending.remove(at: index)
            case .failed(let reason): next.pending[index].rejection = reason
            default: break
            }
        }
        _ = save(next)
    }

    private func save(_ value: SavedChatDraft) -> Bool {
        scheduled?.cancel()
        scheduled = nil
        let current = model.draftForPersistence
        var next = value
        next.text = current.draft.text
        next.attachments = current.draft.attachments
        next.id = current.id
        next.confirmedRevision = current.revision
        if let saved, warning == nil, saved.text.utf8.elementsEqual(next.text.utf8), saved == next { return true }
        saved = next
        do {
            if next == SavedChatDraft() {
                do { try FileManager.default.removeItem(at: url) }
                catch let error as CocoaError where error.code == .fileNoSuchFile {}
            } else {
                try saveSessionRecovery(next, to: url)
            }
            warning = nil
            return true
        } catch {
            #if os(iOS)
            warning = "Couldn't save the draft or update saved steers on this phone."
            #else
            warning = "Couldn't save the draft or update saved steers on this Mac."
            #endif
            return false
        }
    }
}

/// Chat, terminal replies and checkpoint answers share the same phone protection policy.
public func saveSessionRecovery(_ value: some Encodable, to url: URL) throws {
    let data = try JSONEncoder().encode(value)
    var directory = url.deletingLastPathComponent()
    try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
    #if os(iOS)
    var values = URLResourceValues()
    values.isExcludedFromBackup = true
    try directory.setResourceValues(values)
    try data.write(to: url, options: [.atomic, .completeFileProtection])
    #else
    try data.write(to: url, options: .atomic)
    #endif
}
