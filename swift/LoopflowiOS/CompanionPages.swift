import Loopflow
import LoopflowDesign
import SwiftUI

/// Keep discovery and the selected page on the same Machine and Workspace.
struct CompanionPages<Content: View>: View {
    private let query: RegistryQuery
    private let address: WorkspaceAddress
    private let checkpoints: [Checkpoint]
    @Binding private var requested: String?
    private let message: (any Error) -> String
    private let content: (String, String) -> Content
    @State private var discovery: Reading<[String]> = .loading
    @State private var attempt = 0

    init(query: RegistryQuery, address: WorkspaceAddress, checkpoints: [Checkpoint],
         requested: Binding<String?>,
         message: @escaping (any Error) -> String = { $0.localizedDescription },
         @ViewBuilder content: @escaping (_ path: String, _ html: String) -> Content) {
        self.query = query
        self.address = address
        self.checkpoints = checkpoints
        _requested = requested
        self.message = message
        self.content = content
    }

    var body: some View {
        let pointers = checkpoints.filter { $0.answer == nil }.compactMap(\.pagePath)
        let paths = TaskFileInventory.compiledPages([requested].compactMap { $0 } + pointers + (discovery.value ?? []))
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let requested, !paths.contains(requested) {
                StateView("This link does not name a compiled page") {
                    Button("Browse pages") { self.requested = nil }
                }
            } else if let path = paths.first {
                let title = (path as NSString).lastPathComponent
                Menu(title) {
                    ForEach(paths, id: \.self) { item in
                        Button(item) { requested = item }
                    }
                    Button("Refresh") { attempt += 1 }
                }
                .frame(minHeight: HitTarget.touch)
                .padding(.horizontal, Spacing.md)
                PageReader(query: query, address: address, path: path, attempt: $attempt,
                           listFailure: discovery.failure, message: message, content: content)
                    .id(path)
            } else if let failure = discovery.failure {
                StateView("Pages unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
            } else if discovery.isLoading { StateView("Finding pages…") }
            else { StateView("No compiled pages") { Button("Refresh") { attempt += 1 } } }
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
