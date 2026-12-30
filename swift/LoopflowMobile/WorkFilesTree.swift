import Foundation
import Loopflow
import Observation

/// Each directory opened on the phone, one page at a time. Machine readings
/// locate the Workspace. Changes to the tree or a move to another Machine
/// refresh every open directory.
@MainActor
@Observable
public final class WorkFilesTree {
    public struct Listing: Equatable {
        public internal(set) var entries: [TaskFileEntry]
        public internal(set) var nextCursor: String?
        public internal(set) var receivedAt: Date
    }

    private let work: WorkId
    /// Each opened directory by path; the empty path is the root.
    public private(set) var listings: [String: Loaded<Listing>] = [:]
    /// The Work has no Workspace yet, wherever it runs.
    public private(set) var notStarted = false
    /// Why the live reading stopped, naming the Machine when it is away; nil while it follows the Work.
    public private(set) var unavailable: FailureText?
    /// The Machine and checkout of the last reading; a different one is a move.
    private(set) var machineID: String?
    private(set) var checkout: String?
    @ObservationIgnored private let client: RemoteMobileClient
    @ObservationIgnored private var revision: String?
    /// Where the Work was last found; nil until it is looked up.
    @ObservationIgnored private var found: WorkPlacement?

    public init(client: RemoteMobileClient, work: WorkId) {
        self.client = client
        self.work = work
    }

    /// The Workspace to list, looking again until the Work has one.
    private func workspaceAddress() async throws -> WorkspaceAddress? {
        if found?.workspace == nil { found = try await client.placement(for: work) }
        return found?.address
    }

    /// Read `path`'s first page again.
    public func load(_ path: String) async {
        do {
            guard let address = try await workspaceAddress() else {
                notStarted = true
                listings[path] = nil
                return
            }
            let page = try await client.query.workspaceFiles(address.workspace, machine: address.machine,
                                                           directory: path)
            guard !Task.isCancelled, address == found?.address else { return }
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
            guard let address = try await workspaceAddress() else { return }
            let page = try await client.query.workspaceFiles(address.workspace, machine: address.machine,
                                                           directory: path, cursor: cursor)
            guard !Task.isCancelled, address == found?.address,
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

    /// Recheck placement when the open Workspaces or planning revision change.
    private func placementInputs(_ readings: [MachineReading<MachineState>]) -> [String] {
        readings.flatMap { reading -> [String] in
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

    /// Follow the Workspace until cancelled. Files fills in when a Workspace
    /// opens. An outage keeps the last listing and names the Machine that is away.
    public func follow() async {
        let machines = client.observeMachines(status: nil)
        var files: Task<Void, Never>?
        var watched: WorkPlacement?
        var seen: [String]?
        defer {
            machines.cancel()
            files?.cancel()
        }
        do {
            for try await frame in machines.updates {
                guard let fleet = frame.body else {
                    unavailable = frame.unavailable ?? .sentence("Live file observation unavailable")
                    continue
                }
                let next = placementInputs(fleet.machines)
                if next == seen { continue }
                do {
                    let current = try await client.placement(for: work)
                    try Task.checkCancellation()
                    seen = next
                    found = current
                    if current == watched { continue }
                    files?.cancel()
                    files = nil
                    watched = current
                    if let address = current.address {
                        files = Task { [weak self] in await self?.watchFiles(address) }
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

    private func watchFiles(_ address: WorkspaceAddress) async {
        do {
            let watch = try client.query.watchFiles(address)
            defer { watch.cancel() }
            for try await reading in watch.updates {
                if Task.isCancelled { return }
                guard let body = reading.body else {
                    unavailable = reading.unavailable ?? .sentence("Live file observation unavailable")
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
