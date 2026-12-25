import Foundation
import Loopflow
import Observation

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
/// Start, `work.show` on a deep link, or a row in the Task list.
public struct MobileTask: Hashable, Sendable {
    public let id: String
    public let identifier: String?
    public let title: String
    public internal(set) var primarySession: String?
    public let workspace: WorkspaceIdentity?

    public init(_ row: MobileTaskRow) {
        id = row.id.rawValue
        identifier = row.identifier
        title = row.title
        primarySession = row.primarySession
        workspace = row.location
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
        workspace = nil
    }
}

public struct MobileTaskDraft: Codable, Equatable {
    public internal(set) var text = ""
    public internal(set) var repository: WorkId?
    var machineID: String?
}

struct MobileTaskDraftStore {
    let load: () throws -> MobileTaskDraft
    let save: (MobileTaskDraft) throws -> Void

    init(url: URL) {
        load = { try MobileSubmissionStore.read(MobileTaskDraft.self, at: url) ?? MobileTaskDraft() }
        save = { try MobileSubmissionStore.write($0, to: url) }
    }

    init(retrying request: MobileTaskSubmission) {
        var draft = MobileTaskDraft(text: request.request, repository: request.repository, machineID: request.machineID)
        load = { draft }
        save = { draft = $0 }
    }
}

@MainActor
@Observable
public final class MobileTaskCreation: Identifiable {
    private let submissions: MobileSubmissions
    private let store: MobileTaskDraftStore
    private var replacing: UUID?
    public private(set) var draft = MobileTaskDraft()
    private var savedDraft = MobileTaskDraft()
    public private(set) var context: MobileCreationContext?
    public private(set) var busy = false
    private var sending: MobileTaskSubmission?
    public var starting: Bool { sending != nil }
    public var instructions: String { sending?.request ?? draft.text }
    public private(set) var error: String?
    public private(set) var storageUnavailable = false

    public init(submissions: MobileSubmissions, retrying: MobileTaskSubmission? = nil) {
        self.submissions = submissions
        replacing = retrying?.id
        store = retrying.map(MobileTaskDraftStore.init(retrying:)) ?? MobileTaskDraftStore(url: submissions.store.draftURL)
        do {
            if submissions.storageUnavailable { throw RegistryQueryError("Saved Work is unavailable.") }
            draft = try store.load()
            savedDraft = draft
        } catch {
            storageUnavailable = true
            self.error = "Couldn’t read saved Work on this phone. It hasn’t been overwritten."
        }
    }

    public var canCreate: Bool {
        !busy && !storageUnavailable && context != nil
            && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !instructionsTooLong
            && selectedRepository?.error == nil && selectedRepository != nil
    }

    public var selectedRepository: MobileRepository? {
        context?.repositories.first { $0.id == draft.repository }
    }

    public var hasUnsavedChanges: Bool { draft != savedDraft }

    public var instructionsTooLong: Bool {
        guard draft.text.utf8.count <= 32_768,
              let encoded = try? JSONEncoder().encode(draft.text) else { return true }
        // Escaped characters also count toward the bounded Machine frame.
        return encoded.count > 48 * 1024
    }

    public func editText(_ text: String) {
        guard !starting, !storageUnavailable else { return }
        draft.text = text
    }

    public func selectRepository(_ id: WorkId) {
        guard !starting, !storageUnavailable else { return }
        draft.repository = id
    }

    @discardableResult
    public func saveDraft() -> Bool {
        guard !storageUnavailable else { return false }
        do { try store.save(draft); savedDraft = draft; return true }
        catch { self.error = "Couldn’t save your changes on this phone. \(error.localizedDescription)"; return false }
    }

    public func prepare() async {
        guard !storageUnavailable, !busy else { return }
        busy = true
        error = nil
        defer { busy = false }
        do {
            let context = try await submissions.client.creationContext()
            try Task.checkCancellation()
            self.context = context
            if draft.machineID != context.machineID { draft.repository = nil }
            draft.machineID = context.machineID
            if draft.repository == nil { draft.repository = context.repositories.first(where: { $0.error == nil })?.id }
            saveDraft()
        } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
    }

    public func submit(finish: (MobileTask?) -> Void) async {
        guard !Task.isCancelled, canCreate, let context, let repository = selectedRepository, saveDraft() else { return }
        let submission = MobileTaskSubmission(id: UUID(), machineID: context.machineID, machineName: context.name,
            repository: repository.id, repositoryName: repository.name, request: draft.text, submittedAt: .now)
        do {
            let send = try submissions.start(submission, replacing: replacing)
            replacing = nil
            busy = true
            sending = submission
            error = nil
            defer { busy = false; sending = nil }
            // A relaunch during the send should show one pending row and a fresh editor.
            draft.text = ""
            saveDraft()
            let answer = await send.value
            guard !Task.isCancelled else { return }
            switch answer {
            case .created(let task): finish(task)
            case .waiting: finish(nil)
            case .refused(let message):
                draft.text = submission.request
                error = message
                if saveDraft() { submissions.discard(submission.id) }
            }
        } catch {
            self.error = "Couldn’t save your request on this phone. \(error.localizedDescription)"
        }
    }
}
