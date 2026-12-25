import Foundation
import Loopflow
import Observation

/// A Task's checkout as the phone browses it, read from wherever the Task
/// runs: each directory opened so far, one page at a time. Machine readings say
/// which Workspace that is; its `workspace.files.watch` readings re-read every
/// open directory when the tree changes or the Task moves to another Machine.
@MainActor
@Observable
public final class TaskFilesTree {
    public struct Listing: Equatable {
        public internal(set) var entries: [TaskFileEntry]
        public internal(set) var nextCursor: String?
        public internal(set) var receivedAt: Date
    }

    private let issue: String
    /// Each opened directory by path; the empty path is the root.
    public private(set) var listings: [String: Loaded<Listing>] = [:]
    /// The Task has no checkout yet, wherever it runs.
    public private(set) var notStarted = false
    /// Why the live reading stopped, naming the Machine when it is away; nil while it follows the Task.
    public private(set) var unavailable: String?
    /// The Machine and checkout of the last reading; a different one is a move.
    private(set) var machineID: String?
    private(set) var checkout: String?
    @ObservationIgnored private let client: RemoteMobileClient
    @ObservationIgnored private var revision: String?
    /// Where the Task was last found; nil until it is looked up.
    @ObservationIgnored private var found: TaskCheckout?

    public init(client: RemoteMobileClient, issue: String) {
        self.client = client
        self.issue = issue
    }

    /// The Workspace to list, looking again until the Task has one.
    private func workspace() async throws -> (WorkspaceId, machine: String)? {
        if found?.workspace == nil { found = try await client.checkout(task: issue) }
        guard let found, let workspace = found.workspace else { return nil }
        return (workspace.id, found.machine)
    }

    /// Read `path`'s first page again.
    public func load(_ path: String) async {
        do {
            guard let (workspace, machine) = try await workspace() else {
                notStarted = true
                listings[path] = nil
                return
            }
            let page = try await client.query.workspaceFiles(workspace, machine: machine, directory: path)
            guard !Task.isCancelled, workspace == found?.workspace?.id, machine == found?.machine else { return }
            notStarted = false
            listings[path] = .value(Listing(entries: page.entries, nextCursor: page.nextCursor, receivedAt: .now))
        } catch {
            failed(path, error)
        }
    }

    /// The next page of `path`, after what is already listed.
    public func more(_ path: String) async {
        guard case .value(var listing) = listings[path], let cursor = listing.nextCursor else { return }
        do {
            guard let (workspace, machine) = try await workspace() else { return }
            let page = try await client.query.workspaceFiles(workspace, machine: machine, directory: path, cursor: cursor)
            guard !Task.isCancelled, workspace == found?.workspace?.id, machine == found?.machine,
                  case .value(let current) = listings[path], current == listing else { return }
            listing.entries += page.entries
            listing.nextCursor = page.nextCursor
            listings[path] = .value(listing)
        } catch {
            failed(path, error)
        }
    }

    private func failed(_ path: String, _ error: any Error) {
        guard !Task.isCancelled else { return }
        notStarted = false
        if ServerLink.lostLink(error), case .value = listings[path] {
            unavailable = machineConnectionMessage(error)
            return
        }
        listings[path] = .failed(machineConnectionMessage(error))
    }

    /// Re-read every opened directory, the root first.
    public func reload() async {
        let paths = Set(listings.keys).union([""]).sorted()
        for path in paths { await load(path) }
    }

    /// What in a Machine reading can change where the Task's checkout is: its
    /// Workspaces, and planning, which names its owner.
    private func placement(_ readings: [MachineReading<MachineState>]) -> [String] {
        let work = WorkId(issue)
        return readings.flatMap { reading -> [String] in
            let state: MachineState
            switch reading.reading {
            case .live(let value), .cached(_, let value): state = value
            case .unreachable: return [reading.machine]
            }
            let workspaces = state.works.first { $0.workId == work }?.workspaces ?? []
            return ["\(reading.machine) \(state.readAt.domains["planning"] ?? 0)"]
                + workspaces.filter { $0.endedAt == nil }.map(\.id.rawValue)
        }
    }

    /// Follow the Task's checkout until cancelled. The first reading is the
    /// tree already read; a later revision, Machine or checkout re-reads it.
    /// A Task without a checkout shows **No Workspace yet**, and Files fills in once it
    /// has one. An outage keeps what was listed and says which Machine is away.
    public func follow() async {
        let machines = client.observeMachines(status: nil)
        var files: Task<Void, Never>?
        var watched: TaskCheckout?
        var seen: [String]?
        defer {
            machines.cancel()
            files?.cancel()
        }
        do {
            for try await frame in machines.updates {
                guard let fleet = frame.body else {
                    unavailable = frame.unavailable ?? "Live file observation unavailable"
                    continue
                }
                let next = placement(fleet.machines)
                if next == seen { continue }
                do {
                    let current = try await client.checkout(task: issue)
                    try Task.checkCancellation()
                    seen = next
                    found = current
                    if current == watched { continue }
                    files?.cancel()
                    files = nil
                    watched = current
                    if let workspace = current.workspace {
                        files = Task { [weak self] in await self?.watchFiles(workspace.id, machine: current.machine) }
                    } else {
                        machineID = current.machine
                        checkout = nil
                        revision = nil
                        unavailable = nil
                        notStarted = true
                        listings = [:]
                    }
                } catch is CancellationError {
                    return
                } catch {
                    // The next reading looks again, and a fresh watch re-reads the tree.
                    files?.cancel()
                    files = nil
                    watched = nil
                    found = nil
                    unavailable = machineConnectionMessage(error)
                }
            }
        } catch is CancellationError {
            return
        } catch {
            unavailable = machineConnectionMessage(error)
        }
    }

    private func watchFiles(_ workspace: WorkspaceId, machine: String) async {
        let watch = client.observe(.workspaceFilesWatch(workspace, machine: machine))
        defer { watch.cancel() }
        do {
            for try await frame in watch.updates {
                let reading = try JSONDecoder().decode(SubscriptionFrame<TaskFilesRevision>.self, from: frame.bytes)
                if Task.isCancelled { return }
                guard let body = reading.body else {
                    unavailable = reading.unavailable ?? "Live file observation unavailable"
                    continue
                }
                let recovered = unavailable != nil
                unavailable = nil
                let changed = machineID != nil
                    && (body.machineID != machineID || body.checkout != checkout || body.revision != revision)
                machineID = body.machineID
                checkout = body.checkout
                revision = body.revision
                if changed || recovered || notStarted {
                    await reload()
                }
            }
        } catch is CancellationError {
            return
        } catch {
            unavailable = machineConnectionMessage(error)
        }
    }
}
