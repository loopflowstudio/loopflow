import LoopflowDesign
import SwiftUI

public struct PageReader<Content: View>: View {
    let load: @MainActor () async throws -> String
    let path: String
    let message: (any Error) -> String
    let content: (String, String) -> Content
    @State private var page: Reading<String> = .loading
    @Binding var attempt: Int
    let listFailure: String?

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String, attempt: Binding<Int>,
                listFailure: String? = nil, message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.init(path: path, attempt: attempt, listFailure: listFailure, message: message, load: {
            let file = try await query.workspaceFile(address.workspace, machine: address.machine, path: path)
            guard file.state == .text else { throw RegistryQueryError(file.state.title) }
            return file.content ?? ""
        }, content: content)
    }

    public init(path: String, attempt: Binding<Int>, listFailure: String? = nil,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                load: @escaping @MainActor () async throws -> String,
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.load = load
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
