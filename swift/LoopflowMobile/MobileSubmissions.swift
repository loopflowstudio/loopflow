import Foundation
import Loopflow
import Observation

@MainActor
public protocol MobileTaskCreationClient {
    var machineID: String { get }
    func creationContext() async throws -> MobileCreationContext
    func create(_ submission: MobileTaskSubmission) async throws -> TaskCreated
    func receipt(_ id: UUID) async throws -> CreationLookup?
}

/// Immutable intent. Only the Machine knows how far a creation got.
public struct MobileTaskSubmission: Codable, Equatable, Identifiable, Sendable {
    public let id: UUID
    public let machineID: String
    public let machineName: String
    public let repository: WorkId
    public let repositoryName: String
    public let request: String
    public let submittedAt: Date

    public var displayTitle: String {
        request.split(whereSeparator: \.isNewline).lazy.map {
            $0.trimmingCharacters(in: .whitespaces)
        }.first { !$0.isEmpty } ?? request
    }
}

public struct PendingCreation: Identifiable, Equatable, Sendable {
    public enum State: Equatable, Sendable {
        case sending, waiting, refused(String), unconfirmed(String)
    }

    public let submission: MobileTaskSubmission
    public fileprivate(set) var state: State
    public fileprivate(set) var task: WorkId?
    public var id: UUID { submission.id }
}

/// The old sheet saved all Machines in one file. Ignore obsolete receipt shapes.
private struct LegacyDraft: Decodable {
    struct Request: Decodable {
        let id: UUID
        let machineID: String
        let machineName: String
        let repository: WorkId
        let repositoryName: String
        let request: String
    }
    struct Saved: Decodable { let submission: Request }

    let text: String
    let repository: WorkId?
    let machineID: String?
    let submission: Request?
    let savedRequests: [Saved]?
}

struct MobileSubmissionStore {
    let support: URL
    private var root: URL { support.appending(path: "Loopflow") }
    let machineID: String
    var draftURL: URL { root.appending(path: "new-work.json") }

    // A refusal leaves no receipt. Preserve it across launches until explicitly retried.
    private struct Record: Codable {
        let submission: MobileTaskSubmission
        let refusal: String?
    }

    private func directory() throws -> URL {
        guard !machineID.isEmpty, machineID != ".", machineID != "..",
              !machineID.contains("/"), !machineID.contains("\0") else {
            throw RegistryQueryError("Invalid Machine identity")
        }
        return root.appending(path: "submissions").appending(component: machineID)
    }

    private func file(_ id: UUID) throws -> URL {
        try directory().appending(component: "\(id.uuidString).json")
    }

    static func write(_ value: some Encodable, to url: URL) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(value).write(to: url, options: [.atomic, .completeFileProtection])
        var excluded = url
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try excluded.setResourceValues(values)
    }

    static func read<T: Decodable>(_ type: T.Type, at url: URL) throws -> T? {
        do { return try JSONDecoder().decode(type, from: Data(contentsOf: url)) }
        catch CocoaError.fileReadNoSuchFile { return nil }
    }

    func save(_ submission: MobileTaskSubmission, refusal: String? = nil) throws {
        let url = try file(submission.id)
        guard submission.machineID == machineID else { throw RegistryQueryError("Wrong Machine for creation") }
        try Self.write(Record(submission: submission, refusal: refusal), to: url)
    }

    func remove(_ id: UUID) throws {
        try FileManager.default.removeItem(at: file(id))
    }

    func load() throws -> [PendingCreation] {
        try migrate()
        let directory = try directory()
        let files: [URL]
        do { files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil) }
        catch CocoaError.fileReadNoSuchFile { return [] }
        return try files.filter { $0.pathExtension == "json" }.map { url in
            let record = try JSONDecoder().decode(Record.self, from: Data(contentsOf: url))
            guard record.submission.machineID == machineID,
                  url.lastPathComponent == (try file(record.submission.id)).lastPathComponent else {
                throw RegistryQueryError("Saved creation does not match its Machine or request")
            }
            return PendingCreation(submission: record.submission, state: record.refusal.map(PendingCreation.State.refused) ?? .waiting)
        }.sorted { $0.submission.submittedAt < $1.submission.submittedAt }
    }

    private func migrate() throws {
        if let old = try Self.read(LegacyDraft.self, at: draftURL), old.submission != nil || old.savedRequests != nil {
            var requests = (old.savedRequests ?? []).reversed().map(\.submission)
            if let last = old.submission { requests.append(last) }
            let now = Date()
            for (index, item) in requests.enumerated() {
                let store = Self(support: support, machineID: item.machineID)
                if try Self.read(Record.self, at: store.file(item.id)) != nil { continue }
                try store.save(MobileTaskSubmission(id: item.id, machineID: item.machineID, machineName: item.machineName,
                    repository: item.repository, repositoryName: item.repositoryName, request: item.request,
                    submittedAt: now.addingTimeInterval(Double(index - requests.count))))
            }
            try Self.write(MobileTaskDraft(text: old.submission == nil ? old.text : "",
                                           repository: old.repository, machineID: old.machineID), to: draftURL)
        }
        let items = try? FileManager.default.contentsOfDirectory(at: support, includingPropertiesForKeys: [.isDirectoryKey])
        for url in items ?? [] where url.lastPathComponent.hasPrefix("submissions-") && url.hasDirectoryPath {
            try? FileManager.default.removeItem(at: url)
        }
    }
}

/// One per pairing. The sheet can stop waiting without cancelling the send.
@MainActor
@Observable
public final class MobileSubmissions {
    enum Answer: Sendable {
        case created(MobileTask), refused(String), waiting
    }

    let client: any MobileTaskCreationClient
    let store: MobileSubmissionStore
    private let notices: NoticeCenter
    private let refreshTasks: @MainActor () -> Void
    public private(set) var pending: [PendingCreation] = []
    public private(set) var storageUnavailable = false
    private var live: [RepositoryTasks] = []
    private var active = true
    private var sends: [UUID: Task<Answer, Never>] = [:]
    private var checking: Task<Void, Never>?
    private var recheck = false

    public init(client: any MobileTaskCreationClient, notices: NoticeCenter,
                support: URL = .applicationSupportDirectory,
                refreshTasks: @escaping @MainActor () -> Void) {
        self.client = client
        self.notices = notices
        self.refreshTasks = refreshTasks
        store = MobileSubmissionStore(support: support, machineID: client.machineID)
        do { pending = try store.load() }
        catch {
            storageUnavailable = true
            notices.post(Notice("Couldn’t read saved Work on this phone. Your requests haven’t been overwritten."))
        }
    }

    public var rows: [PendingCreation] {
        pending.filter { item in
            guard case .unconfirmed = item.state, let id = item.task else { return true }
            return liveTask(id)?.ended ?? true
        }
    }

    private func liveTask(_ id: WorkId) -> MobileTaskRow? {
        live.lazy.flatMap(\.tasks).first { $0.id == id }
    }

    public func note(for work: WorkId) -> String? {
        for item in pending where item.task == work {
            if case .unconfirmed(let explanation) = item.state { return explanation }
        }
        return nil
    }

    public func invalidate() {
        active = false
        checking?.cancel()
        for send in sends.values { send.cancel() }
    }

    private func activeIndex(of id: UUID) -> Int? {
        active ? pending.firstIndex { $0.id == id } : nil
    }

    @discardableResult
    public func discard(_ id: UUID) -> Bool {
        guard let index = activeIndex(of: id) else { return false }
        do {
            try store.remove(id)
            pending.remove(at: index)
            return true
        } catch {
            notices.post(Notice("Couldn’t remove the saved request. \(error.localizedDescription)"))
            return false
        }
    }

    public func opened(_ work: WorkId) {
        for item in pending where item.task == work { discard(item.id) }
    }

    func start(_ submission: MobileTaskSubmission) throws -> Task<Answer, Never> {
        guard active, !storageUnavailable else { throw RegistryQueryError("Saved requests are unavailable.") }
        guard activeIndex(of: submission.id) == nil else { throw RegistryQueryError("This request is already saved.") }
        try store.save(submission)
        pending.append(PendingCreation(submission: submission, state: .sending))
        let send = Task {
            defer { sends[submission.id] = nil }
            return await self.send(submission)
        }
        sends[submission.id] = send
        return send
    }

    private func send(_ submission: MobileTaskSubmission) async -> Answer {
        let id = submission.id
        do {
            try Task.checkCancellation()
            let created = try await client.create(submission)
            guard active else { return .waiting }
            let task = MobileTask(created)
            resolve(id, task: WorkId(task.id))
            return .created(task)
        } catch let error as ServerError where error.code != nil && !error.mayHaveHappened {
            guard let index = activeIndex(of: id) else { return .waiting }
            if let task = pending[index].task {
                // A refused continuation cannot undo the filing. The receipt may have advanced.
                if let updated = try? await lookup(id), updated.disposition != .continue {
                    apply(updated, to: id)
                } else {
                    resolve(id, task: task, explanation: error.message)
                }
                return .waiting
            }
            pending[index].state = .refused(error.message)
            do { try store.save(submission, refusal: error.message) }
            catch { notices.post(Notice("Couldn’t save the refusal. \(error.localizedDescription)")) }
            return .refused(error.message)
        } catch {
            if let index = activeIndex(of: id) { pending[index].state = .waiting }
            return .waiting
        }
    }

    public func reconcile() async {
        guard active, !pending.isEmpty else { return }
        if checking != nil { recheck = true; return }
        let check = Task {
            repeat {
                recheck = false
                await checkPending()
            } while active && recheck
            checking = nil
        }
        checking = check
        await check.value
    }

    private func checkPending() async {
        for id in pending.map(\.id) {
            guard active else { return }
            guard sends[id] == nil, let index = activeIndex(of: id) else { continue }
            if case .refused = pending[index].state { continue }
            do {
                let receipt = try await lookup(id)
                if let receipt, receipt.disposition != .continue {
                    apply(receipt, to: id)
                } else if let index = activeIndex(of: id) {
                    pending[index].state = .sending
                    if let task = receipt?.taskId { pending[index].task = WorkId(task) }
                    _ = await send(pending[index].submission)
                }
            } catch {
                // Only a successful null reading authorizes a fresh send.
                if ServerLink.lostLink(error) { return }
            }
        }
    }

    private func lookup(_ id: UUID) async throws -> CreationLookup? {
        guard let receipt = try await client.receipt(id) else { return nil }
        guard receipt.creationId == id.uuidString.lowercased(), receipt.kind == "work.create",
              receipt.taskId != nil || receipt.disposition == .inspect else {
            throw RegistryQueryError("The Machine returned a different creation receipt")
        }
        return receipt
    }

    private func apply(_ receipt: CreationLookup, to id: UUID) {
        if let task = receipt.taskId {
            resolve(id, task: WorkId(task), explanation: receipt.disposition == .inspect ? receipt.explanation : nil)
        } else {
            removed(id, explanation: receipt.explanation)
        }
    }

    private func resolve(_ id: UUID, task: WorkId, explanation: String? = nil) {
        guard let index = activeIndex(of: id) else { return }
        pending[index].task = task
        pending[index].state = explanation.map(PendingCreation.State.unconfirmed) ?? .waiting
        settle(pending[index], newReading: false)
    }

    /// Only live, unfiltered readings from the Work watch reach this point.
    public func observed(_ repositories: [RepositoryTasks]) {
        guard active else { return }
        live = repositories
        for item in pending where item.state != .sending { settle(item, newReading: true) }
    }

    private func settle(_ item: PendingCreation, newReading: Bool) {
        guard let id = item.task else { return }
        let task = liveTask(id)
        if case .unconfirmed(let message) = item.state {
            if let task, !task.ended {
                if task.primaryRun != nil { discard(item.id); return }
            } else if newReading {
                // A reading from before the receipt can confirm presence, never absence.
                removed(item.id, explanation: message)
                return
            }
        } else if task != nil {
            discard(item.id)
            return
        }
        if !newReading { refreshTasks() }
    }

    private func removed(_ id: UUID, explanation: String) {
        if discard(id) { notices.post(Notice(explanation, key: "creation-\(id)")) }
    }
}
