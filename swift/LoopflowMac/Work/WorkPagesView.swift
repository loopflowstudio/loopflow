import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkPagesView: View {
    let store: WorkStore
    let files: WorkCheckoutFiles
    let work: WorkId
    let query: RegistryQuery
    let comments: ReviewComments
    let target: ViewAddress.Target
    @State private var discovery: Reading<[String]> = .loading
    @State private var attempt = 0

    static func baseURL(machine: String, local: String?, directory: String, path: String) -> URL? {
        guard machine == local, directory.hasPrefix("/") else { return nil }
        return URL(fileURLWithPath: directory).appending(path: path)
    }

    private var requested: String? {
        if case .page(_, _, let path) = target { return path }
        return nil
    }

    var body: some View {
        let checkpoints = store.projection.states[work]?.first { $0.machine == files.machine }?.value.checkpoints ?? []
        let pointers = checkpoints.filter { $0.answer == nil }.compactMap(\.pagePath)
        let paths = TaskFileInventory.compiledPages([requested].compactMap { $0 } + pointers + (discovery.value ?? []))
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let requested, !paths.contains(requested) {
                StateView("This link does not name a compiled page") {
                    Button("Browse pages") { store.navigate(to: .init(place: store.canvas, target: .pages)) }
                }
            } else if let path = paths.first, let report = store.projection.workspace(files.place) {
                HStack {
                    DropdownMenu((path as NSString).lastPathComponent, truncates: true) {
                        ForEach(paths, id: \.self) { item in
                            Button(item) {
                                store.navigate(to: .init(place: store.canvas, target: .page(machineId: files.machine,
                                    workspace: files.workspace, path: item)))
                            }
                        }
                    }
                    RexIconButton("arrow.clockwise", "Refresh pages") { attempt += 1 }
                }
                if let failure = discovery.failure { InlineCallout("Page list unavailable", detail: failure) }
                PageReader(store: store, files: files, workspace: report.value, path: path, query: query, comments: comments)
                    .id(path).id(attempt)
            } else if let failure = discovery.failure {
                StateView("Pages unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
            } else if discovery.isLoading { StateView("Finding pages…") }
            else { StateView("No compiled pages") { Button("Refresh") { attempt += 1 } } }
        }
        .padding(Spacing.sm)
        .task(id: attempt) {
            do {
                let paths = try await query.scratchPages(files.workspace, machine: files.machine)
                if !Task.isCancelled { discovery = .available(paths) }
            } catch {
                if !Task.isCancelled { discovery = discovery.failed(error.localizedDescription) }
            }
        }
    }
}

private struct PageReader: View {
    let store: WorkStore
    let files: WorkCheckoutFiles
    let workspace: Workspace
    let path: String
    let query: RegistryQuery
    let comments: ReviewComments
    @State private var page: Reading<String> = .loading
    @State private var attempt = 0

    var body: some View {
        Group {
            if let html = page.value {
                let base = WorkPagesView.baseURL(machine: files.machine, local: store.localMachineId,
                                                 directory: workspace.path, path: path)
                let bridge = html.contains(ReviewPageBridge.stamp)
                    ? TaskHTMLBridge(comments: comments, path: path, localDirectoryOverride: {
                        if base != nil { return nil }
                        return try await query.repositoryPath(workspace.repository.rawValue)
                    }) : nil
                TaskHTMLView(html: html, baseURL: base, bridge: bridge) { url in
                    store.openDeepLink(url, using: query)
                }
            } else if let failure = page.failure {
                StateView("Review page unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
            } else { StateView("Reading review page…") }
        }
        .task(id: attempt) {
            do {
                let snapshot = try await query.workspaceFile(files.workspace, machine: files.machine, path: path)
                try Task.checkCancellation()
                guard snapshot.state == .text, let html = snapshot.content, !html.isEmpty else {
                    throw RegistryQueryError("The page has no readable HTML.")
                }
                page = .available(html)
            } catch {
                if !Task.isCancelled { page = .loading.failed(error.localizedDescription) }
            }
        }
    }
}
