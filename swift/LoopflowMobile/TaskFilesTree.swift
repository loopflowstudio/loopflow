import Foundation
import Loopflow
import Observation

/// A Task's checkout as the phone browses it, read from wherever the Task
/// runs: each directory opened so far, one page at a time. The checkout's
/// `task.files.watch` readings re-read every open directory when the tree
/// changes or the Task moves to another Machine.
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

    public init(client: RemoteMobileClient, issue: String) {
        self.client = client
        self.issue = issue
    }

    /// Read `path`'s first page again.
    public func load(_ path: String) async {
        do {
            let page = try await client.query.taskFiles(issue: issue, directory: path)
            notStarted = false
            listings[path] = .value(Listing(entries: page.entries, nextCursor: page.nextCursor, receivedAt: .now))
        } catch let refusal as ServerError where refusal.notStarted {
            notStarted = true
            listings[path] = nil
        } catch {
            failed(path, error)
        }
    }

    /// The next page of `path`, after what is already listed.
    public func more(_ path: String) async {
        guard case .value(var listing) = listings[path], let cursor = listing.nextCursor else { return }
        do {
            let page = try await client.query.taskFiles(issue: issue, directory: path, cursor: cursor)
            listing.entries += page.entries
            listing.nextCursor = page.nextCursor
            listings[path] = .value(listing)
        } catch {
            failed(path, error)
        }
    }

    private func failed(_ path: String, _ error: any Error) {
        if ServerLink.lostLink(error), case .value = listings[path] { return }
        listings[path] = .failed(machineConnectionMessage(error))
    }

    /// Re-read every opened directory, the root first.
    public func reload() async {
        let paths = Set(listings.keys).union([""]).sorted()
        for path in paths { await load(path) }
    }

    /// Follow the Task's checkout until cancelled. The first reading is the
    /// tree already read; a later revision, Machine or checkout re-reads it.
    /// A reading with no checkout is **Not started**, and the same reading
    /// fills Files in once the Task starts. An outage keeps what was listed
    /// and says which Machine is away.
    public func follow() async {
        let watch = client.observe(.taskFilesWatch(issue: issue))
        defer { watch.cancel() }
        do {
            for try await frame in watch.updates {
                let reading = try JSONDecoder().decode(SubscriptionFrame<TaskFilesRevision>.self, from: frame.bytes)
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
                if body.notStarted {
                    notStarted = true
                    listings = [:]
                } else if changed || recovered || notStarted {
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
