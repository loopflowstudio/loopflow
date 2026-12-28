import LoopflowDesign
import SwiftUI

public struct PageReader<Content: View>: View {
    let load: @MainActor () async throws -> String
    private var watch: (@MainActor () async throws -> Void)?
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
        watch = {
            let files = try query.watchFiles(address)
            defer { files.cancel() }
            var previous: String?
            for try await frame in files.updates {
                try Task.checkCancellation()
                guard let stamp = frame.body?.fileStamp(for: path) else { continue }
                if let previous, previous != stamp { attempt.wrappedValue += 1 }
                previous = stamp
            }
        }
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
        // Losing the subscription leaves the last read on screen.
        .task { try? await watch?() }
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
