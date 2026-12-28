import LoopflowDesign
import SwiftUI

public struct PageReader<Content: View>: View {
    let load: @MainActor () async throws -> String
    private var watch: (() throws -> ServerWatch<SubscriptionFrame<TaskFilesRevision>>)?
    let path: String
    let message: (any Error) -> String
    let content: (String, String) -> Content
    @State private var page: Reading<String> = .loading
    @Binding var attempt: Int

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String, attempt: Binding<Int>,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.init(path: path, attempt: attempt, message: message, load: {
            let file = try await query.workspaceFile(address.workspace, machine: address.machine, path: path)
            guard file.state == .text else { throw RegistryQueryError(file.state.title) }
            return file.content ?? ""
        }, content: content)
        watch = { try query.watchFiles(address) }
    }

    public init(path: String, attempt: Binding<Int>,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                load: @escaping @MainActor () async throws -> String,
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.load = load
        self.path = path
        self.message = message
        self.content = content
        _attempt = attempt
    }

    public var body: some View {
        ReadingView(page, loading: "Reading page…", unavailable: "Page unavailable",
                    retry: { attempt += 1 }) { html in
            content(path, html)
        }
        .task {
            // The first frame is a baseline. Only a rewrite of this file
            // invalidates the reader. Keep the page if the watch goes away.
            guard let watch = try? watch?() else { return }
            defer { watch.cancel() }
            var previous: String?
            do {
                for try await frame in watch.updates {
                    if Task.isCancelled { return }
                    guard let stamp = frame.body?.fileStamp(for: path) else { continue }
                    if let previous, previous != stamp { attempt += 1 }
                    previous = stamp
                }
            } catch { return }
        }
        .task(id: attempt) {
            do {
                let html = try await load()
                try Task.checkCancellation()
                guard !html.isEmpty else {
                    page = .loading.failed("Empty page")
                    return
                }
                page = .available(html)
            } catch {
                if !Task.isCancelled { page = page.failed(message(error)) }
            }
        }
    }
}
