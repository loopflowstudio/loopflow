import Loopflow
import LoopflowDesign
import SwiftUI

/// One tree per mounted (Machine, Workspace). Refresh only disclosed paths.
@MainActor @Observable
final class WorkFilesTreeStore {
    let files: WorkspaceAddress
    private let query: RegistryQuery
    private(set) var expanded: Set<String> = [""]
    private(set) var listings: [String: Reading<TaskDirectory>] = [:]
    private(set) var loading: Set<String> = []
    private(set) var generation = 0
    private(set) var failure: FailureText?
    private var revision: TaskFilesRevision?
    private var failedCursors: [String: String] = [:]

    init(files: WorkspaceAddress, query: RegistryQuery) {
        self.files = files
        self.query = query
    }

    func toggle(_ path: String) async {
        if expanded.contains(path) {
            expanded = expanded.filter { $0 != path && !$0.hasPrefix(path + "/") }
        } else {
            expanded.insert(path)
            if listings[path] == nil { await load(path) }
        }
    }

    func load(_ path: String, cursor: String? = nil) async {
        guard loading.insert(path).inserted else { return }
        let request = generation
        defer { if request == generation { loading.remove(path) } }
        do {
            let page = try await query.workspaceFiles(files.workspace, machine: files.machine, directory: path, cursor: cursor)
            guard !Task.isCancelled, request == generation else { return }
            var entries = cursor == nil ? [] : listings[path]?.value?.entries ?? []
            var seen = Set(entries.map(\.path))
            entries += page.entries.filter { seen.insert($0.path).inserted }
            failedCursors[path] = nil
            listings[path] = .available(TaskDirectory(path: path, entries: entries, nextCursor: page.nextCursor))
        } catch {
            guard !Task.isCancelled, request == generation else { return }
            failedCursors[path] = cursor
            listings[path] = (listings[path] ?? .loading).failed(FailureText(error))
        }
    }

    func retry(_ path: String) async {
        await load(path, cursor: failedCursors[path])
    }

    func refresh() async {
        generation += 1
        let request = generation
        loading.removeAll()
        failedCursors.removeAll()
        listings = listings.filter { expanded.contains($0.key) }
        for path in expanded.sorted() {
            guard request == generation, !Task.isCancelled else { return }
            if expanded.contains(path) { await load(path) }
        }
    }

    func receive(_ frame: Reading<TaskFilesRevision>) async {
        guard let next = frame.current else { failure = frame.failure; return }
        let changed = failure != nil || (revision != nil && revision != next)
        revision = next
        failure = nil
        if changed { await refresh() }
    }

    func follow(_ transport: any WorkTransport) async {
        let readings = await transport.observeFiles(files.workspace, on: files.machine)
        do {
            for try await frame in readings {
                if Task.isCancelled { return }
                await receive(frame)
            }
        } catch {
            if !Task.isCancelled { failure = FailureText(error) }
        }
    }
}

struct WorkFilesView: View {
    let window: WorkWindow
    let companion: WorkCompanionStore
    let files: WorkspaceAddress
    let query: RegistryQuery
    @State private var tree: WorkFilesTreeStore
    @State private var term = ""
    @State private var results: Reading<TaskFileInventory> = .loading
    @State private var searchAttempt = 0
    @State private var watchAttempt = 0
    @FocusState private var searching: Bool

    init(window: WorkWindow, companion: WorkCompanionStore, files: WorkspaceAddress, query: RegistryQuery) {
        self.window = window
        self.companion = companion
        self.files = files
        self.query = query
        _tree = State(initialValue: WorkFilesTreeStore(files: files, query: query))
    }

    private var bound: Bool { window.store.projection.boundCheckout(files) != nil }

    var body: some View {
        let bound = self.bound
        let watch = bound ? Watch(attempt: watchAttempt, failure: window.store.machineUnavailability(files.machine)) : nil
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if !bound {
                MetaLine([.init("Opening files and following edits require a bound Workspace.")])
            } else if let failure = tree.failure {
                InlineCallout("Live updates unavailable", failure: failure) {
                    Button("Retry") {
                        if window.store.isLive(files.machine) { watchAttempt += 1 }
                        else { window.store.retryFleet() }
                    }
                }
            }
            if bound, case .file(_, _, let path, let line, let revision) = companion.target {
                HStack {
                    RexIconButton("chevron.left", "Browse files") {
                        companion.checkout = files
                        window.navigate(to: .init(place: window.canvas, target: .files))
                    }
                    Text(verbatim: path).lineLimit(1).truncationMode(.middle).font(Typography.meta)
                }
                WorkSourceView(files: files, query: query, path: path, line: line, revision: revision,
                               generation: revision == nil ? tree.generation : 0)
                    .id(path).id(revision)
            } else {
                InputField.search("Find a file", text: $term, focus: $searching) {
                    if bound, let path = results.current?.paths.first, !term.isEmpty { open(path) }
                }
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        if term.isEmpty { directory("", depth: 0) }
                        else {
                            ReadingView(results, loading: "Searching…", unavailable: "Search unavailable",
                                        retry: { searchAttempt += 1 }) { inventory in
                                ForEach(inventory.paths, id: \.self) { path in
                                    row(.init(path: path, kind: .file), depth: 0, title: path)
                                }
                                if inventory.paths.isEmpty { StateView("No matching files") }
                                if inventory.truncated { MetaLine([.init("Refine your search for more matches")]) }
                            }
                        }
                    }
                }
                .task { if tree.listings[""] == nil { await tree.load("") } }
                .onChange(of: term) { results = .loading }
                .task(id: Search(term: term, generation: tree.generation, attempt: searchAttempt)) { await search() }
                .onChange(of: companion.searchRequest, initial: true) { _, request in
                    if request > 0 { searching = true }
                }
            }
        }
        .padding(Spacing.sm)
        .task(id: watch) {
            guard let watch else { return }
            if let failure = watch.failure {
                await tree.receive(.unavailable(lastGood: nil, reason: failure))
            } else {
                await tree.follow(window.store.transport)
            }
        }
    }

    private struct Watch: Equatable {
        let attempt: Int
        let failure: FailureText?
    }

    private struct Search: Equatable {
        let term: String
        let generation: Int
        let attempt: Int
    }

    private func search() async {
        let text = term
        guard !text.isEmpty else { return }
        do {
            try await Task.sleep(for: .milliseconds(150))
            let found = try await query.workspaceFind(files.workspace, machine: files.machine, query: text, limit: 100)
            if !Task.isCancelled && term == text { results = .available(found) }
        } catch {
            if !Task.isCancelled && term == text { results = results.failed(FailureText(error)) }
        }
    }

    private func directory(_ path: String, depth: Int) -> AnyView {
        let listing = tree.listings[path]
        return AnyView(
            ReadingView(listing ?? .loading, loading: "Reading folder…", unavailable: "Folder unavailable",
                        retry: { Task { await tree.retry(path) } }) { page in
                ForEach(page.entries) { entry in
                    row(entry, depth: depth, title: (entry.path as NSString).lastPathComponent)
                    if tree.expanded.contains(entry.path) { directory(entry.path, depth: depth + 1) }
                }
                if page.entries.isEmpty { MetaLine([.init("Empty directory")]).padding(.leading, Spacing.xl) }
                if let cursor = page.nextCursor, listing?.failure == nil {
                    Button("Show more") { Task { await tree.load(path, cursor: cursor) } }
                        .buttonStyle(LoopflowButtonStyle(.quiet)).disabled(tree.loading.contains(path))
                }
            }
        )
    }

    private func row(_ entry: TaskFileEntry, depth: Int, title: String) -> some View {
        let folder = entry.kind == .directory
        let toggle: () -> Void = { Task { await tree.toggle(entry.path) } }
        return WorkRow(title, depth: depth, expanded: folder ? tree.expanded.contains(entry.path) : nil,
                       selected: false, select: folder ? toggle : { open(entry.path) }, disclose: toggle) {
            Image(systemName: folder ? "folder" : "doc").font(Typography.meta)
        } facts: {} actions: { _ in }
        .disabled(!folder && !bound)
    }

    private func open(_ path: String) {
        window.navigate(to: .init(place: window.canvas, target: .file(machineId: files.machine,
            workspace: files.workspace, path: path, line: nil, revision: nil)))
    }
}

struct WorkSourceView: View {
    let files: WorkspaceAddress
    let query: RegistryQuery
    let path: String
    let line: Int?
    let revision: String?
    var generation = 0
    @State private var reading: Reading<TaskFileSnapshot> = .loading
    @State private var attempt = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            ReadingView(reading, loading: "Reading file…", unavailable: "File unavailable",
                        retry: { attempt += 1 }) { snapshot in
                ForEach(snapshot.recoveries.filter(\.changed)) { recovery in
                    InlineCallout(recovery.message, machine: recovery.directory, tone: .warning)
                }
                if snapshot.state != .text { StateView(snapshot.state.title) }
                else if let source = snapshot.content, !source.isEmpty {
                    CodeSurface(source: source, path: path, line: line)
                } else { StateView(snapshot.content == nil ? "No readable text" : "This file is empty") }
            }
        }
        .task(id: [attempt, generation]) {
            do {
                let value = try await query.workspaceFile(files.workspace, machine: files.machine, path: path,
                                                          at: revision, maxBytes: 1_048_576)
                if !Task.isCancelled { reading = .available(value) }
            } catch {
                if !Task.isCancelled { reading = reading.failed(FailureText(error)) }
            }
        }
    }
}
