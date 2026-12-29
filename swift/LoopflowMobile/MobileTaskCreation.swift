import Foundation
import Loopflow
import Observation

public struct MobileRepository: Identifiable, Equatable, Sendable {
    public var id: WorkId { registration.repositoryId }
    public let name: String
    public let registration: RepositoryRegistration
}

public struct MobileDestinations {
    public let name: String?
    public var machineName: String { name ?? "the paired Machine" }
    public let repositories: [MobileRepository]
    public let live: Bool
    public fileprivate(set) var selected: MobileRepository?
    public fileprivate(set) var canCreate = false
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
        case refreshing, reconnecting, starting(String)
    }

    private let submissions: MobileSubmissions
    private var retryID: UUID?
    private var defaultRepository: WorkId?
    private let readDestinations: @MainActor () -> MobileDestinations?
    private let refresh: @MainActor () async throws -> Void
    public private(set) var draft = MobileTaskDraft()
    private var savedDraft = MobileTaskDraft()
    private var activity: Activity?
    public var busy: Bool { activity != nil }
    public var progress: String? {
        switch activity {
        case .refreshing: "Refreshing…"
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

    public init(submissions: MobileSubmissions, retrying: MobileTaskSubmission? = nil, defaultRepository: WorkId? = nil,
                destinations: @escaping @MainActor () -> MobileDestinations?,
                refresh: @escaping @MainActor () async throws -> Void) {
        self.readDestinations = destinations
        self.refresh = refresh
        self.submissions = submissions
        retryID = retrying?.id
        do {
            if submissions.storageUnavailable { throw RegistryQueryError("Saved Work is unavailable.") }
            if let retrying {
                draft = MobileTaskDraft(text: retrying.request, repository: retrying.repository, machineID: retrying.machineID)
            } else {
                draft = try MobileSubmissionStore.read(MobileTaskDraft.self, at: submissions.store.draftURL) ?? MobileTaskDraft()
            }
            if draft.machineID != submissions.client.machineID {
                draft.repository = nil
                draft.machineID = submissions.client.machineID
            }
            if retrying == nil, draft.text.isEmpty { self.defaultRepository = defaultRepository }
            savedDraft = draft
        } catch {
            storageUnavailable = true
            self.error = "Couldn’t read saved Work on this phone. It hasn’t been overwritten."
        }
    }

    public var destinations: MobileDestinations? {
        guard var destinations = readDestinations() else { return nil }
        let repositories = destinations.repositories
        if let defaultRepository, let scoped = repositories.first(where: { $0.id == defaultRepository && $0.registration.launchable }) {
            destinations.selected = scoped
        } else if let saved = draft.repository {
            destinations.selected = repositories.first { $0.id == saved }
        } else {
            destinations.selected = repositories.first { $0.registration.launchable }
        }
        destinations.canCreate = !busy && !storageUnavailable && destinations.selected?.registration.launchable == true
            && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !instructionsTooLong
        return destinations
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
        if defaultRepository != nil || draft.repository == nil {
            draft.repository = destinations?.selected?.id ?? draft.repository
            defaultRepository = nil
        }
        draft.text = text
    }

    public func selectRepository(_ id: WorkId) {
        guard !starting, !storageUnavailable else { return }
        defaultRepository = nil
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

    public func refreshDestinations() async {
        guard !busy else { return }
        activity = .refreshing
        error = nil
        defer { activity = nil }
        await refreshReading()
    }

    public func reconnect(_ repository: WorkId, at path: String) async {
        guard !busy, readDestinations()?.live == true else { return }
        activity = .reconnecting
        error = nil
        defer { activity = nil }
        do {
            try await submissions.client.reconnect(repository, at: path, on: nil)
            await refreshReading()
        } catch { self.error = error.localizedDescription }
    }

    private func refreshReading() async {
        do { try await refresh() }
        catch { if !Task.isCancelled { self.error = error.localizedDescription } }
    }

    public func submit(defaultAgent: String? = nil, finish: (MobileTask?) -> Void) async {
        guard !Task.isCancelled, let destinations, destinations.canCreate, let repository = destinations.selected else { return }
        selectRepository(repository.id)
        guard saveDraft() else { return }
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
        let submission = MobileTaskSubmission(id: UUID(), machineID: submissions.client.machineID, machineName: destinations.machineName,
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
                    await refreshReading()
                    guard error == nil, self.destinations?.selected?.registration.launchable == true else { return }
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
