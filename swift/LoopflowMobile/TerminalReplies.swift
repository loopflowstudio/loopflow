import Foundation
import Loopflow
import Observation

/// The address used to redeem a ticket. A Work can move while its old shell still has a draft.
public enum TerminalAddress: Codable, Hashable, Sendable {
    case session(String)
    case shell(machine: String, workspace: WorkspaceId, shellID: String)
}

/// One Work's local Reply fields and copies awaiting evidence from their original attachments.
/// No terminal connection is needed to inspect or dismiss a copy.
@MainActor
@Observable
public final class TerminalReplies {
    public struct Attempt: Codable, Identifiable, Sendable {
        public let id: UUID
        public let address: TerminalAddress
        public let text: String
    }

    private struct Record: Codable {
        let machineID: String
        let task: String
        var drafts: [TerminalAddress: String] = [:]
        var attempts: [Attempt] = []
    }

    private var cache: SessionTranscriptCache?
    private let task: String
    private var record: Record?
    private var inFlight: Set<UUID> = []
    public private(set) var warning: String?

    init(cache: SessionTranscriptCache?, task: String) {
        self.cache = cache
        self.task = task
        retryStorage()
    }

    public var uncertain: [Attempt] {
        record?.attempts.filter { !inFlight.contains($0.id) } ?? []
    }

    public var canEdit: Bool { record != nil }

    public func draft(for address: TerminalAddress) -> String {
        record?.drafts[address] ?? ""
    }

    public func edit(_ text: String, for address: TerminalAddress) {
        guard record != nil, draft(for: address) != text else { return }
        record?.drafts[address] = text.isEmpty ? nil : text
        save()
    }

    /// Publish the recovery copy before the writer can see a frame. A rejected enqueue
    /// never left the phone, so put the original text back in its own field.
    func submit(_ text: String, to address: TerminalAddress, enqueue: (UUID) throws -> Void) rethrows -> Bool {
        guard var next = record else { return false }
        let id = UUID()
        next.attempts.append(Attempt(id: id, address: address, text: text))
        next.drafts[address] = nil
        guard write(next) else {
            record?.drafts[address] = text
            return false
        }
        do {
            try enqueue(id)
            inFlight.insert(id)
            record = next
            return true
        } catch {
            record?.drafts[address] = text
            save()
            throw error
        }
    }

    func disconnected(_ ids: Set<UUID>) {
        inFlight.subtract(ids)
    }

    func confirmed(_ ids: Set<UUID>) {
        guard !inFlight.isDisjoint(with: ids) else { return }
        inFlight.subtract(ids)
        record?.attempts.removeAll { ids.contains($0.id) }
        save()
    }

    public func dismiss(_ id: UUID) {
        guard !inFlight.contains(id), record?.attempts.contains(where: { $0.id == id }) == true else { return }
        record?.attempts.removeAll { $0.id == id }
        save()
    }

    func invalidate() {
        cache = nil
        record = nil
        inFlight.removeAll()
        warning = nil
    }

    public func retryStorage() {
        guard let cache else { return }
        if record != nil { save(); return }
        do {
            let saved = try cache.load(Record.self, file: .terminal(task)) ?? Record(machineID: cache.machineID, task: task)
            guard saved.task == task, saved.machineID == cache.machineID,
                  Set(saved.attempts.map(\.id)).count == saved.attempts.count else {
                throw RegistryQueryError("Invalid terminal reply record.")
            }
            record = saved
            warning = nil
        } catch {
            warning = "Couldn’t read saved terminal replies. Retry before sending."
        }
    }

    private func save() {
        if let record { _ = write(record) }
    }

    private func write(_ next: Record) -> Bool {
        guard let cache else { return false }
        do {
            try cache.save(next, file: .terminal(task))
            warning = nil
            return true
        } catch {
            warning = "Couldn’t save terminal replies on this phone. Retry to save changes."
            return false
        }
    }
}
