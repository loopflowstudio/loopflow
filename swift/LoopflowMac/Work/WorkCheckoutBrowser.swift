import Foundation
import Loopflow
import Observation

@MainActor @Observable
final class WorkCheckoutBrowser {
    struct Request: Hashable {
        let checkout: WorkCheckout
        let path: String
        let revision: Int
    }

    private let query: RegistryQuery
    private(set) var checkout: WorkCheckout?
    private(set) var directory = ""
    private(set) var file: String?
    private(set) var listing: Reading<TaskDirectory> = .loading
    private(set) var content: Reading<TaskFileSnapshot> = .loading
    private(set) var pageCursor: String?
    private(set) var pageError: String?
    @ObservationIgnored private(set) var directoryOffset: Double = 0
    @ObservationIgnored private(set) var fileOffset: CGPoint = .zero
    private var directoryRevision = 0
    private var fileRevision = 0

    init(query: RegistryQuery) {
        self.query = query
    }

    var listingRequest: Request? {
        checkout.map { Request(checkout: $0, path: directory, revision: directoryRevision) }
    }

    var previewRequest: Request? {
        guard let checkout, let file else { return nil }
        return Request(checkout: checkout, path: file, revision: fileRevision)
    }

    func follow(_ checkout: WorkCheckout?) {
        guard self.checkout != checkout else { return }
        self.checkout = checkout
        directory = ""
        directoryOffset = 0
        closeFile()
        reload()
    }

    func open(_ entry: TaskFileEntry) {
        if entry.kind == .directory {
            browse(entry.path)
        } else {
            openFile(entry.path)
        }
    }

    func up() {
        browse(directory.split(separator: "/").dropLast().joined(separator: "/"))
    }

    private func browse(_ path: String) {
        guard directory != path else { return }
        directory = path
        directoryOffset = 0
        closeFile()
        reloadDirectory()
    }

    func openFile(_ path: String) {
        browse((path as NSString).deletingLastPathComponent)
        guard file != path else { return }
        file = path
        fileOffset = .zero
        reloadFile()
    }

    func closeFile() {
        guard file != nil else { return }
        file = nil
        fileOffset = .zero
        reloadFile()
    }

    func reload() {
        reloadDirectory()
        reloadFile()
    }

    func reloadDirectory() {
        directoryRevision += 1
        listing = .loading
        pageCursor = nil
        pageError = nil
    }

    func reloadFile() {
        fileRevision += 1
        content = .loading
    }

    func noteDirectoryScroll(_ offset: Double, for request: Request) {
        if request == listingRequest { directoryOffset = offset }
    }

    func noteFileScroll(_ offset: CGPoint, for request: Request) {
        if request == previewRequest { fileOffset = offset }
    }

    func requestMore(_ cursor: String) {
        pageError = nil
        pageCursor = cursor
    }

    func readDirectory(_ request: Request) async {
        guard listingRequest == request, listing.isLoading else { return }
        let result: Reading<TaskDirectory>
        do {
            let page = try await query.workspaceFiles(request.checkout.workspace, machine: request.checkout.machine,
                                                      directory: request.path)
            result = .available(page)
        } catch {
            result = .unavailable(lastGood: nil, reason: error.localizedDescription)
        }
        if !Task.isCancelled, listingRequest == request { listing = result }
    }

    func readMore(_ cursor: String, for request: Request) async {
        guard listingRequest == request, pageCursor == cursor, let current = listing.current else { return }
        do {
            let page = try await query.workspaceFiles(request.checkout.workspace, machine: request.checkout.machine,
                                                      directory: request.path, cursor: cursor)
            guard !Task.isCancelled, listingRequest == request, pageCursor == cursor else { return }
            var paths = Set(current.entries.map(\.path))
            let entries = current.entries + page.entries.filter { paths.insert($0.path).inserted }
            listing = .available(TaskDirectory(path: current.path, entries: entries, nextCursor: page.nextCursor))
        } catch {
            guard !Task.isCancelled, listingRequest == request, pageCursor == cursor else { return }
            pageError = error.localizedDescription
        }
        pageCursor = nil
    }

    func readFile(_ request: Request) async {
        guard previewRequest == request, content.isLoading else { return }
        let result: Reading<TaskFileSnapshot>
        do {
            let file = try await query.workspaceFile(request.checkout.workspace, machine: request.checkout.machine,
                                                     path: request.path)
            result = .available(file)
        } catch {
            result = .unavailable(lastGood: nil, reason: error.localizedDescription)
        }
        if !Task.isCancelled, previewRequest == request { content = result }
    }
}
