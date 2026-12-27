import LoopflowDesign
import SwiftUI

#if os(iOS)
/// Keep discovery and the selected page on the same Machine and Workspace.
public struct CompanionPages<Content: View>: View {
    private let query: RegistryQuery
    private let address: WorkspaceAddress
    private let checkpoints: [Checkpoint]
    private let offline: String?
    @Binding private var requested: String?
    private let message: (any Error) -> String
    private let content: (String, String) -> Content
    @State private var discovery: Reading<[String]> = .loading
    @State private var attempt = 0

    public init(query: RegistryQuery, address: WorkspaceAddress, checkpoints: [Checkpoint],
                requested: Binding<String?>, offline: String? = nil,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (_ path: String, _ html: String) -> Content) {
        self.query = query
        self.address = address
        self.checkpoints = checkpoints
        self.offline = offline
        _requested = requested
        self.message = message
        self.content = content
    }

    public var body: some View {
        let pointers = checkpoints.filter { $0.answer == nil }.compactMap(\.pagePath)
        let paths = TaskFileInventory.compiledPages([requested].compactMap { $0 } + pointers + (discovery.value ?? []))
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let requested, !paths.contains(requested) {
                StateView("This link does not name a compiled page") {
                    Button("Browse pages") { self.requested = nil }
                }
            } else if let path = paths.first {
                let title = (path as NSString).lastPathComponent
                let choices = ForEach(paths, id: \.self) { item in
                    Button(item) { requested = item }
                }
                Menu(title) {
                    choices
                    Button("Refresh") { attempt += 1 }
                }
                .frame(minHeight: HitTarget.touch)
                .padding(.horizontal, Spacing.md)
                PageReader(query: query, address: address, path: path, message: message, content: content,
                           attempt: $attempt, listFailure: offline ?? discovery.failure)
                    .id(path)
            } else if let failure = discovery.failure {
                StateView("Pages unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
            } else if discovery.isLoading { StateView("Finding pages…") }
            else { StateView("No compiled pages") { Button("Refresh") { attempt += 1 } } }
        }
        .onChange(of: offline) { _, reason in
            if reason == nil { attempt += 1 }
        }
        .task(id: attempt) {
            do {
                // Scratch metadata is independent of the ranked filename limit.
                let inventory = try await query.workspaceFind(address.workspace, machine: address.machine, limit: 1)
                try Task.checkCancellation()
                discovery = .available([inventory.latestScratchPage].compactMap { $0 } + inventory.scratch)
            } catch {
                guard !Task.isCancelled else { return }
                discovery = .loading.failed(message(error))
            }
        }
    }
}

#endif

public struct PageReader<Content: View>: View {
    let query: RegistryQuery
    let address: WorkspaceAddress
    let path: String
    let message: (any Error) -> String
    let content: (String, String) -> Content
    @State private var page: Reading<String> = .loading
    @Binding var attempt: Int
    let listFailure: String?

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (String, String) -> Content,
                attempt: Binding<Int>, listFailure: String?) {
        self.query = query
        self.address = address
        self.path = path
        self.message = message
        self.content = content
        _attempt = attempt
        self.listFailure = listFailure
    }

    public var body: some View {
        let reading = listFailure.map { page.failed($0) } ?? page
        ReadingView(reading, loading: "Reading page…",
                    unavailable: listFailure == nil || page.failure != nil ? "Page unavailable" : "Page list unavailable",
                    retry: { attempt += 1 }) { html in
            content(path, html)
        }
        .task(id: attempt) {
            do {
                let file = try await query.workspaceFile(address.workspace, machine: address.machine, path: path)
                try Task.checkCancellation()
                guard file.state == .text, let html = file.content, !html.isEmpty else {
                    page = .loading.failed(file.state == .text ? "Empty page" : file.state.title)
                    return
                }
                page = .available(html)
            } catch {
                if !Task.isCancelled { page = page.failed(message(error)) }
            }
        }
    }
}
