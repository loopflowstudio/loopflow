import Foundation
import Loopflow
import Observation

enum WorkChangeRange: Hashable {
    case branch
    case turn(before: String, after: String)

    var base: String {
        switch self {
        case .branch: "parent"
        case .turn(let before, _): before
        }
    }

    var head: String? {
        switch self {
        case .branch: nil
        case .turn(_, let after): after
        }
    }
}

@MainActor @Observable
final class WorkChangesReading {
    struct Request: Hashable {
        let checkout: WorkCheckout
        let range: WorkChangeRange
        let revision: Int
    }

    struct Patch {
        let before: String
        let after: String?
        let binary: Bool
        let truncated: Bool
        let file: ReviewFile?
    }

    private let query: RegistryQuery
    private(set) var checkout: WorkCheckout?
    private(set) var range: WorkChangeRange = .branch
    private(set) var listing: Reading<[TaskChangedFile]> = .loading
    private(set) var patches: [String: Reading<Patch>] = [:]
    @ObservationIgnored private var scrollOffsets: [WorkChangeRange: Double] = [:]
    private var revision = 0

    init(query: RegistryQuery) {
        self.query = query
    }

    var request: Request? {
        checkout.map { Request(checkout: $0, range: range, revision: revision) }
    }

    var scrollOffset: Double { scrollOffsets[range] ?? 0 }

    func noteScroll(_ offset: Double, for request: Request) {
        if request == self.request { scrollOffsets[range] = offset }
    }

    func follow(_ checkout: WorkCheckout?) {
        guard self.checkout != checkout else { return }
        self.checkout = checkout
        scrollOffsets.removeAll()
        range = .branch
        reload()
    }

    func select(_ range: WorkChangeRange) {
        guard self.range != range else { return }
        self.range = range
        reload()
    }

    func reload() {
        revision += 1
        listing = .loading
        patches.removeAll()
    }

    func readChanges(_ request: Request) async {
        guard self.request == request, listing.isLoading else { return }
        let result: Reading<[TaskChangedFile]>
        do {
            let snapshot = try await query.workChanges(work: request.checkout.work,
                base: request.range.base, head: request.range.head, machine: request.checkout.machine)
            result = .available(snapshot.files)
        } catch {
            result = .unavailable(lastGood: nil, reason: error.localizedDescription)
        }
        if !Task.isCancelled, self.request == request { listing = result }
    }

    func readPatch(_ path: String, for request: Request) async {
        guard self.request == request, patches[path] == nil else { return }
        let result: Reading<Patch>
        do {
            let snapshot = try await query.workDiff(work: request.checkout.work, path: path,
                base: request.range.base, head: request.range.head, machine: request.checkout.machine)
            guard !Task.isCancelled, self.request == request else { return }
            let file = await Task.detached { ReviewDiff.parse(snapshot.patch).file(path) }.value
            result = .available(Patch(before: snapshot.baseCommit, after: snapshot.headCommit,
                                      binary: snapshot.binary, truncated: snapshot.truncated, file: file))
        } catch {
            result = .unavailable(lastGood: nil, reason: error.localizedDescription)
        }
        if !Task.isCancelled, self.request == request { patches[path] = result }
    }

    func retryPatch(_ path: String, for request: Request) async {
        guard self.request == request, patches[path]?.failure != nil else { return }
        patches.removeValue(forKey: path)
        await readPatch(path, for: request)
    }
}
