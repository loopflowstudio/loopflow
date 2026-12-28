import Foundation
import Loopflow
import Observation

/// A repository's Work, with its checkout on the paired Machine or why it has none.
public struct MobileRepository: Identifiable, Equatable, Sendable {
    public enum Checkout: Equatable, Sendable {
        case available(String)
        case unavailable(String, foundAt: [String])
    }

    public let id: WorkId
    public let name: String
    public let checkout: Checkout

    public var path: String? {
        if case .available(let path) = checkout { return path }
        return nil
    }

    public var foundAt: [String] {
        if case .unavailable(_, let paths) = checkout { return paths }
        return []
    }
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

@MainActor
@Observable
public final class MobileTaskCreation: Identifiable {
    private enum Activity {
        case loading, reconnecting, starting(String)
    }

    private let submissions: MobileSubmissions
    private var retryID: UUID?
    private let defaultRepository: WorkId?
    public private(set) var draft = MobileTaskDraft()
    private var savedDraft = MobileTaskDraft()
    public private(set) var context: MobileCreationContext?
    private var activity: Activity?
    public var busy: Bool { activity != nil }
    public var progress: String? {
        switch activity {
        case .loading: "Loading destinations…"
        case .reconnecting: "Reconnecting…"
        case .starting: "Starting…"
        case nil: nil
        }
    }
    private var sending: String? {
        if case .starting(let text) = activity { return text }
        return nil
    }
    public var starting: Bool { sending != nil }
    public var instructions: String { sending ?? draft.text }
    public private(set) var agentChoices: [HarnessDetail] = []
    public private(set) var error: String?
    public private(set) var storageUnavailable = false

    public init(submissions: MobileSubmissions, retrying: MobileTaskSubmission? = nil, defaultRepository: WorkId? = nil) {
        self.defaultRepository = defaultRepository
        self.submissions = submissions
        retryID = retrying?.id
        do {
            if submissions.storageUnavailable { throw RegistryQueryError("Saved Work is unavailable.") }
            if let retrying {
                draft = MobileTaskDraft(text: retrying.request, repository: retrying.repository, machineID: retrying.machineID)
            } else {
                draft = try MobileSubmissionStore.read(MobileTaskDraft.self, at: submissions.store.draftURL) ?? MobileTaskDraft()
            }
            savedDraft = draft
        } catch {
            storageUnavailable = true
            self.error = "Couldn’t read saved Work on this phone. It hasn’t been overwritten."
        }
    }

    public var canCreate: Bool {
        guard !busy, !storageUnavailable, selectedRepository?.path != nil else { return false }
        return !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !instructionsTooLong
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
        guard hasUnsavedChanges else { return true }
        do {
            if retryID == nil { try MobileSubmissionStore.write(draft, to: submissions.store.draftURL) }
            savedDraft = draft
            return true
        } catch {
            self.error = "Couldn’t save your changes on this phone. \(error.localizedDescription)"
            return false
        }
    }

    public func prepare() async {
        guard !storageUnavailable, !busy else { return }
        activity = .loading
        error = nil
        defer { activity = nil }
        await reloadContext()
    }

    public func reconnect(_ repository: WorkId, at path: String) async {
        guard !busy else { return }
        activity = .reconnecting
        error = nil
        defer { activity = nil }
        do {
            try await submissions.client.reconnect(repository, at: path, on: nil)
            await reloadContext()
        } catch { self.error = error.localizedDescription }
    }

    private func reloadContext() async {
        do {
            let context = try await submissions.client.creationContext()
            try Task.checkCancellation()
            if draft.machineID != context.machineID { draft.repository = nil }
            if self.context == nil, retryID == nil, draft.text.isEmpty, let defaultRepository,
               context.repositories.contains(where: { $0.id == defaultRepository && $0.path != nil }) {
                draft.repository = defaultRepository
            }
            self.context = context
            draft.machineID = context.machineID
            if draft.repository == nil { draft.repository = context.repositories.first(where: { $0.path != nil })?.id }
            saveDraft()
        } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
    }

    public func submit(defaultAgent: String? = nil, finish: (MobileTask?) -> Void) async {
        guard !Task.isCancelled, canCreate, let context, let repository = selectedRepository, saveDraft() else { return }
        activity = .starting(draft.text)
        defer { activity = nil }
        error = nil
        if let defaultAgent {
            guard agentChoices.contains(where: { $0.harness == defaultAgent }) else { return }
            do { try await submissions.client.setDefaultAgent(defaultAgent) }
            catch {
                self.error = error.localizedDescription
                return
            }
            guard !Task.isCancelled else { return }
        }
        agentChoices = []
        let submission = MobileTaskSubmission(id: UUID(), machineID: context.machineID, machineName: context.name,
            repository: repository.id, repositoryName: repository.name, request: draft.text, submittedAt: .now)
        do {
            let send = try submissions.start(submission)
            if let retryID {
                submissions.discard(retryID)
                self.retryID = submission.id
            } else {
                // A relaunch during the send should show one pending row and a fresh editor.
                draft.text = ""
                saveDraft()
            }
            let answer = await send.value
            guard !Task.isCancelled else { return }
            switch answer {
            case .created(let task): finish(task)
            case .waiting: finish(nil)
            case .refused(let refusal):
                if retryID == nil {
                    draft.text = submission.request
                    guard saveDraft() else { return }
                    submissions.discard(submission.id)
                }
                if refusal.checkoutRefusal != nil {
                    await reloadContext()
                    guard error == nil, selectedRepository?.path != nil else { return }
                } else if refusal.needsAgentChoice {
                    agentChoices = (try? await submissions.client.installedAgents()) ?? []
                }
                if agentChoices.isEmpty { error = refusal.message }
            }
        } catch {
            self.error = "Couldn’t save your request on this phone. \(error.localizedDescription)"
        }
    }
}
