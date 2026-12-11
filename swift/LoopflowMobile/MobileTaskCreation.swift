import Foundation
import Loopflow
import Observation

/// Phone-owned presentation of a shared creation receipt, not a server response.
public struct MobileTaskOutcome: Codable, Hashable {
    public enum State: String, Codable { case inProgress = "in_progress", started, failed, unknown }
    public let taskId: String
    public let state: State
    public let receipt: TaskCreateReceipt?
    public let message: String?

    private enum CodingKeys: String, CodingKey {
        case taskId = "task_id", state, receipt, message
    }

    init(taskId: String, state: State, receipt: TaskCreateReceipt?, message: String?) {
        self.taskId = taskId
        self.state = state
        self.receipt = receipt
        self.message = message
    }

    public init(from decoder: any Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        taskId = try fields.decode(String.self, forKey: .taskId)
        state = try fields.decode(State.self, forKey: .state)
        message = try fields.decodeIfPresent(String.self, forKey: .message)
        let saved = try fields.decodeIfPresent(JSONValue.self, forKey: .receipt)
        if let saved, saved["milestone"] != .null {
            receipt = try fields.decode(TaskCreateReceipt.self, forKey: .receipt)
        } else {
            // Older phone drafts keep their submission and Task identity. Read a
            // current receipt from the Machine instead of inventing a milestone.
            receipt = nil
        }
    }
}

/// A repository's Work, with its checkout on the paired Machine or why it has none.
public struct MobileRepository: Identifiable, Equatable, Sendable {
    public let id: WorkId
    public let name: String
    public let path: String?
    public let error: String?
}

public struct MobileCreationContext {
    public let machineID: String
    public let name: String
    public let repositories: [MobileRepository]
}

/// The Task as its phone workspace shows it: from `work.create`'s answer on
/// Start, `work.show` on recovery, or a row in the Task list.
public struct MobileTask: Hashable {
    public let id: String
    public let identifier: String?
    public let title: String
    public let primarySession: String?
    public let workspace: WorkspaceIdentity?

    public init(_ row: WorkViewPlan.Content) {
        id = row.work.id
        identifier = row.identifier
        title = row.title
        primarySession = row.primarySession
        workspace = row.location.map { WorkspaceIdentity(machineId: $0.machineID, worktree: $0.cwd) }
    }

    init(_ detail: WorkDetail, primarySession: String?) {
        id = detail.work.id.rawValue
        identifier = detail.work.tracker?.identifier
        title = detail.work.title
        self.primarySession = primarySession
        workspace = nil
    }

    init(_ created: TaskCreated) {
        id = created.receipt.task.id
        identifier = created.receipt.task.identifier
        title = created.receipt.task.title
        primarySession = created.session?.id ?? created.receipt.sessionId
        workspace = created.row?.reference.workspace?.identity
    }
}

/// A first Start's live answer: the outcome kept for recovery, and the Task to open.
public struct MobileTaskStart {
    public let outcome: MobileTaskOutcome
    public let task: MobileTask

    init(outcome: MobileTaskOutcome, task: MobileTask) {
        self.outcome = outcome
        self.task = task
    }

    init(_ created: TaskCreated) {
        let recorded = ["admitted", "started"].contains(created.receipt.milestone)
        self.init(outcome: MobileTaskOutcome(taskId: created.receipt.task.id, state: recorded ? .started : .unknown,
                                             receipt: created.receipt, message: nil),
                  task: MobileTask(created))
    }
}

@MainActor
public struct MobileTaskOpening {
    public let task: MobileTask
    public let presented: () -> Void
}

/// Local recovery state, not another Machine wire type. Credentials stay in Keychain.
public struct MobileTaskSubmission: Codable, Equatable {
    public let id: UUID
    public let machineID: String
    public let machineName: String
    public let repository: WorkId
    public let repositoryName: String
    public let request: String
}

@MainActor
public protocol MobileTaskCreationClient {
    func creationContext() async throws -> MobileCreationContext
    /// The first send: saved, sent, and the Machine's answer.
    func startTask(_ submission: MobileTaskSubmission) async throws -> MobileTaskStart
    /// A saved request whose answer was lost: asks the Machine, resends only when told to.
    func recoverTask(_ submission: MobileTaskSubmission) async throws -> MobileTaskOutcome
    /// A recovered Task, read again; its receipt names no Session to open.
    func createdTask(_ submission: MobileTaskSubmission, taskID: String) async throws -> MobileTask
    func taskPresented(_ submission: MobileTaskSubmission) async throws
}

public struct MobileSavedTaskRequest: Codable, Identifiable, Equatable {
    public let submission: MobileTaskSubmission
    public var outcome: MobileTaskOutcome?
    public var id: UUID { submission.id }
}

public struct MobileTaskDraft: Codable, Equatable {
    public internal(set) var text = ""
    public internal(set) var repository: WorkId?
    var machineID: String?
    public internal(set) var submission: MobileTaskSubmission?
    public internal(set) var outcome: MobileTaskOutcome?
    public internal(set) var savedRequests: [MobileSavedTaskRequest] = []

    init() {}

    private enum CodingKeys: String, CodingKey {
        case text, repository, machineID, submission, outcome, savedRequests
    }

    public init(from decoder: any Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        text = try values.decode(String.self, forKey: .text)
        repository = try values.decodeIfPresent(WorkId.self, forKey: .repository)
        machineID = try values.decodeIfPresent(String.self, forKey: .machineID)
        submission = try values.decodeIfPresent(MobileTaskSubmission.self, forKey: .submission)
        outcome = try values.decodeIfPresent(MobileTaskOutcome.self, forKey: .outcome)
        // Preserve drafts saved before the local recovery list was introduced.
        // This file is phone-owned UI state, not a Machine wire DTO.
        savedRequests = try values.decodeIfPresent([MobileSavedTaskRequest].self, forKey: .savedRequests) ?? []
    }
}

struct MobileTaskDraftStore {
    let url: URL

    static var application: Self {
        Self(url: URL.applicationSupportDirectory.appending(path: "Loopflow/new-work.json"))
    }

    func load() throws -> MobileTaskDraft {
        guard FileManager.default.fileExists(atPath: url.path) else { return MobileTaskDraft() }
        return try JSONDecoder().decode(MobileTaskDraft.self, from: Data(contentsOf: url))
    }

    func save(_ draft: MobileTaskDraft) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(draft).write(to: url, options: [.atomic, .completeFileProtection])
        var excluded = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try excluded.setResourceValues(values)
    }
}

@MainActor
@Observable
public final class MobileTaskCreation: Identifiable {
    private let client: any MobileTaskCreationClient
    private let store: MobileTaskDraftStore
    public private(set) var draft = MobileTaskDraft()
    private var savedDraft = MobileTaskDraft()
    public private(set) var context: MobileCreationContext?
    public private(set) var busy = false
    /// A first Start is on its one send; recovery and opening are other work.
    public private(set) var starting = false
    public private(set) var error: String?
    public private(set) var storageUnavailable = false
    /// Tasks a first Start's answer named, by submission; opening one reads nothing.
    @ObservationIgnored private var answered: [UUID: MobileTask] = [:]

    public convenience init(client: any MobileTaskCreationClient) {
        self.init(client: client, store: .application)
    }

    init(client: any MobileTaskCreationClient, store: MobileTaskDraftStore) {
        self.client = client
        self.store = store
        do { draft = try store.load(); savedDraft = draft }
        catch {
            storageUnavailable = true
            self.error = "Couldn’t read your saved draft. Close this sheet and try again. It hasn’t been overwritten."
        }
    }

    public var canCreate: Bool {
        !busy && !storageUnavailable && draft.submission == nil && context != nil
            && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !instructionsTooLong
            && selectedRepository?.error == nil && selectedRepository != nil
    }

    public var selectedRepository: MobileRepository? {
        context?.repositories.first { $0.id == draft.repository }
    }

    public var settled: Bool { draft.outcome.map { $0.state != .inProgress } ?? false }
    public var hasUnsavedChanges: Bool { draft != savedDraft }

    public var instructionsTooLong: Bool {
        guard draft.text.utf8.count <= 32_768,
              let encoded = try? JSONEncoder().encode(draft.text) else { return true }
        // Escaped characters also count toward the bounded Machine frame.
        return encoded.count > 48 * 1024
    }

    public func editText(_ text: String) {
        guard draft.submission == nil, !storageUnavailable else { return }
        draft.text = text
    }

    public func selectRepository(_ id: WorkId) {
        guard draft.submission == nil, !storageUnavailable else { return }
        draft.repository = id
    }

    @discardableResult
    public func saveDraft() -> Bool {
        persist(draft)
    }

    private func persist(_ next: MobileTaskDraft) -> Bool {
        guard !storageUnavailable else { return false }
        do { try store.save(next); draft = next; savedDraft = next; return true }
        catch { self.error = "Couldn’t save your changes on this phone. \(error.localizedDescription)"; return false }
    }

    @discardableResult
    public func saveForLater() -> Bool {
        guard !busy, let submission = draft.submission else { return false }
        var next = draft
        next.savedRequests.insert(MobileSavedTaskRequest(submission: submission, outcome: draft.outcome), at: 0)
        next.submission = nil
        next.outcome = nil
        next.text = ""
        if let context, next.machineID != context.machineID {
            next.machineID = context.machineID
            next.repository = context.repositories.first(where: { $0.error == nil })?.id
        }
        guard persist(next) else { return false }
        error = nil
        return true
    }

    public func savedRequest(_ id: UUID) -> MobileSavedTaskRequest? {
        draft.savedRequests.first { $0.id == id }
    }

    public func clearError() {
        if !storageUnavailable { error = nil }
    }

    public func prepare() async {
        guard !storageUnavailable, !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let context = try await client.creationContext()
            try Task.checkCancellation()
            self.context = context
            if let submission = draft.submission {
                guard submission.machineID == context.machineID else {
                    throw RegistryQueryError("This request belongs to \(submission.machineName). Reconnect that Machine to check or open it.")
                }
            } else {
                if draft.machineID != context.machineID { draft.repository = nil }
                draft.machineID = context.machineID
                if draft.repository == nil { draft.repository = context.repositories.first(where: { $0.error == nil })?.id }
                _ = saveDraft()
            }
        } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
    }

    /// Reusing this method after uncertain delivery always submits the saved intent.
    public func submit(savedRequestID: UUID? = nil) async {
        guard !busy, !storageUnavailable else { return }
        let saved = savedRequestID.flatMap { savedRequest($0) }
        if savedRequestID != nil && saved == nil { return }
        let previous = savedRequestID == nil ? draft.outcome : saved?.outcome
        if let previous, previous.state != .inProgress { return }
        let first = savedRequestID == nil && draft.submission == nil
        if first {
            guard canCreate, let context, let repository = selectedRepository else { return }
            draft.submission = MobileTaskSubmission(id: UUID(), machineID: context.machineID,
                machineName: context.name, repository: repository.id,
                repositoryName: repository.name, request: draft.text)
        }
        // Even a failed local write leaves the same ID in memory for the next attempt.
        guard saveDraft(), let submission = saved?.submission ?? draft.submission else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let outcome: MobileTaskOutcome
            if first {
                starting = true
                defer { starting = false }
                let start = try await client.startTask(submission)
                answered[submission.id] = start.task
                outcome = start.outcome
            } else {
                outcome = try await client.recoverTask(submission)
            }
            try Task.checkCancellation()
            if let previous, previous.taskId != outcome.taskId {
                throw RegistryQueryError("The Machine returned a different Task for this request")
            }
            if let receipt = outcome.receipt, receipt.task.id != outcome.taskId {
                throw RegistryQueryError("The Machine returned a receipt for a different Task")
            }
            var next = draft
            if let savedRequestID {
                guard let index = next.savedRequests.firstIndex(where: { $0.id == savedRequestID }) else { return }
                next.savedRequests[index].outcome = outcome
            } else {
                next.outcome = outcome
            }
            _ = persist(next)
        } catch {
            if !Task.isCancelled {
                self.error = "Couldn’t confirm the result. Check status to recover this same request. \(error.localizedDescription)"
            }
        }
    }

    public func openTask(savedRequestID: UUID? = nil) async -> MobileTaskOpening? {
        guard !busy, !storageUnavailable else { return nil }
        let saved = savedRequestID.flatMap { savedRequest($0) }
        if savedRequestID != nil && saved == nil { return nil }
        guard let submission = saved?.submission ?? draft.submission,
              let outcome = savedRequestID == nil ? draft.outcome : saved?.outcome else { return nil }
        let presented = { self.didPresentTask(submission, taskID: outcome.taskId) }
        if let task = answered[submission.id], task.id == outcome.taskId {
            return MobileTaskOpening(task: task, presented: presented)
        }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let task = try await client.createdTask(submission, taskID: outcome.taskId)
            try Task.checkCancellation()
            guard task.id == outcome.taskId else { throw RegistryQueryError("The Machine returned a different Task") }
            return MobileTaskOpening(task: task, presented: presented)
        } catch {
            if !Task.isCancelled { self.error = error.localizedDescription }
            return nil
        }
    }

    private func didPresentTask(_ submission: MobileTaskSubmission, taskID: String) {
        do {
            // Another sheet may already own a newer draft. Retire only the
            // request whose destination appeared, using the current saved file.
            var next = try store.load()
            if next.submission == submission, next.outcome?.taskId == taskID {
                next.text = ""
                next.submission = nil
                next.outcome = nil
            } else if let index = next.savedRequests.firstIndex(where: {
                $0.submission == submission && $0.outcome?.taskId == taskID
            }) {
                next.savedRequests.remove(at: index)
            } else {
                return
            }
            _ = persist(next)
            Task { try? await client.taskPresented(submission) }
        } catch {
            self.error = "Couldn’t update your saved request. It remains available for recovery. \(error.localizedDescription)"
        }
    }
}
