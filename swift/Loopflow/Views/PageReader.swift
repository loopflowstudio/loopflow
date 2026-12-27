import LoopflowDesign
import SwiftUI

public struct PageReader<Content: View>: View {
    let query: RegistryQuery
    let address: WorkspaceAddress
    let path: String
    let message: (any Error) -> String
    let content: (String, String) -> Content
    @State private var page: Reading<String> = .loading
    @Binding var attempt: Int
    let listFailure: String?

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String, attempt: Binding<Int>,
                listFailure: String? = nil, message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (String, String) -> Content) {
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
