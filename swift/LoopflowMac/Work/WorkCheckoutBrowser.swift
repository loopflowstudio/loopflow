import Foundation
import Loopflow
import Observation

@MainActor @Observable
final class WorkCheckoutBrowser: Identifiable {
    enum Tab: String, CaseIterable {
        case files = "Files"
        case changes = "Changes"
    }

    enum Reading<Value> {
        case loading
        case value(Value)
        case failed(String)
    }

    enum Listing {
        case files(TaskDirectory)
        case changes(TaskChangesSnapshot)
    }

    enum Preview: Hashable {
        case file(String)
        case diff(String)

        var path: String {
            switch self {
            case .file(let path), .diff(let path): path
            }
        }
    }

    enum Content {
        case file(TaskFileSnapshot)
        case diff(TaskDiffSnapshot, lines: [(text: Substring, kind: PatchLineKind)])
    }

    struct ListingRequest: Hashable {
        let tab: Tab
        let directory: String
        let revision: Int
    }

    struct PreviewRequest: Hashable {
        let preview: Preview
        let revision: Int
    }

    let branch: String
    let machineLabel: String
    private let files: WorkCheckoutFiles
    private let work: WorkId
    private let query: RegistryQuery

    private(set) var tab: Tab
    private(set) var directory = ""
    private(set) var preview: Preview?
    private(set) var listing: Reading<Listing> = .loading
    private(set) var content: Reading<Content> = .loading
    private(set) var pageCursor: String?
    private(set) var pageError: String?
    private var revision = 0

    init(workspace: WorkspaceId, work: WorkId, machine: String, machineLabel: String,
         branch: String, tab: Tab, query: RegistryQuery) {
        files = WorkCheckoutFiles(workspace: workspace, machine: machine)
        self.work = work
        self.branch = branch
        self.machineLabel = machineLabel
        self.tab = tab
        self.query = query
    }

    var listingRequest: ListingRequest { .init(tab: tab, directory: directory, revision: revision) }
    var previewRequest: PreviewRequest? { preview.map { .init(preview: $0, revision: revision) } }

    func select(tab: Tab) {
        guard self.tab != tab else { return }
        self.tab = tab
        select(preview: nil)
        reload()
    }

    func open(_ entry: TaskFileEntry) {
        if entry.kind == .directory {
            browse(entry.path)
        } else {
            select(preview: .file(entry.path))
        }
    }

    func up() {
        browse(directory.split(separator: "/").dropLast().joined(separator: "/"))
    }

    private func browse(_ path: String) {
        guard directory != path else { return }
        directory = path
        select(preview: nil)
        reload()
    }

    func select(preview: Preview?) {
        guard self.preview != preview else { return }
        self.preview = preview
        content = .loading
    }

    func reload() {
        revision += 1
        listing = .loading
        content = .loading
        pageCursor = nil
        pageError = nil
    }

    func requestMore(_ cursor: String) {
        pageError = nil
        pageCursor = cursor
    }

    func read(_ request: ListingRequest) async {
        let result: Reading<Listing>
        do {
            switch request.tab {
            case .files:
                let page = try await query.workspaceFiles(files.workspace, machine: files.machine,
                                                          directory: request.directory)
                result = .value(.files(page))
            case .changes:
                result = .value(.changes(try await query.workChanges(work: work, machine: files.machine)))
            }
        } catch {
            result = .failed(error.localizedDescription)
        }
        if !Task.isCancelled, listingRequest == request { listing = result }
    }

    func readMore(_ cursor: String) async {
        guard pageCursor == cursor, case .value(.files(let current)) = listing else { return }
        let request = listingRequest
        do {
            let page = try await query.workspaceFiles(files.workspace, machine: files.machine,
                                                      directory: request.directory, cursor: cursor)
            guard !Task.isCancelled, listingRequest == request, pageCursor == cursor else { return }
            var paths = Set(current.entries.map(\.path))
            let entries = current.entries + page.entries.filter { paths.insert($0.path).inserted }
            listing = .value(.files(TaskDirectory(path: current.path, entries: entries, nextCursor: page.nextCursor)))
        } catch {
            guard !Task.isCancelled, listingRequest == request, pageCursor == cursor else { return }
            pageError = error.localizedDescription
        }
        pageCursor = nil
    }

    func read(_ request: PreviewRequest) async {
        let result: Reading<Content>
        do {
            switch request.preview {
            case .file(let path):
                let file = try await query.workspaceFile(files.workspace, machine: files.machine, path: path)
                result = .value(.file(file))
            case .diff(let path):
                let diff = try await query.workDiff(work: work, path: path, machine: files.machine)
                var inHunk = false
                let lines = diff.patch.split(separator: "\n", omittingEmptySubsequences: false).map {
                    ($0, PatchLineKind.next($0, inHunk: &inHunk))
                }
                result = .value(.diff(diff, lines: lines))
            }
        } catch {
            result = .failed(error.localizedDescription)
        }
        if !Task.isCancelled, previewRequest == request { content = result }
    }
}
