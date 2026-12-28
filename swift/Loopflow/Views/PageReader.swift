import LoopflowDesign
import SwiftUI

public enum PageAway: Equatable, Sendable {
    case link
    case machine(String)

    // The connection line already covers a dropped link.
    var notice: String? {
        switch self {
        case .link: nil
        case .machine(let name): "\(name) is away; showing what was last read"
        }
    }

    public var empty: String {
        switch self {
        case .link: "This page opens when the Machine reconnects."
        case .machine(let name): "\(name) is away. This page opens when it reconnects."
        }
    }

    public var refusal: String {
        switch self {
        case .link: "Open this link after the Machine reconnects."
        case .machine(let name): "\(name) is away. Open this link after it reconnects."
        }
    }
}

public struct PageReader<Content: View>: View {
    let load: @MainActor () async throws -> String
    private var watch: (@MainActor () async throws -> Void)?
    let path: String
    let away: PageAway?
    let message: (any Error) -> String
    let content: (String, String) -> Content
    @State private var html: String?
    @State private var failure: Failure?
    @Binding var attempt: Int

    // An offline failure has no diagnostic to show while the first live read is pending.
    enum Failure {
        case interrupted
        case read(String)
    }

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String, attempt: Binding<Int>,
                away: PageAway? = nil,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.init(path: path, attempt: attempt, away: away, message: message, load: {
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

    public init(path: String, attempt: Binding<Int>, away: PageAway? = nil,
                message: @escaping (any Error) -> String = { $0.localizedDescription },
                load: @escaping @MainActor () async throws -> String,
                @ViewBuilder content: @escaping (String, String) -> Content) {
        self.load = load
        self.path = path
        self.away = away
        self.message = message
        self.content = content
        _attempt = attempt
    }

    func display(_ html: String?, failure: Failure?) -> some View {
        var page: Reading<String> = html.map { .available($0) } ?? .loading
        if failure != nil, let away, html == nil {
            page = page.failed(away.empty)
        } else if away == nil, case .read(let reason) = failure {
            page = page.failed(reason)
        }
        // Keep the browser mounted in the same slot as the notice changes.
        return VStack(alignment: .leading, spacing: Spacing.sm) {
            if let notice = away?.notice, html != nil, failure != nil {
                InlineCallout(notice, tone: .stopped) {
                    Button("Retry") { attempt += 1 }
                }
            }
            ReadingView(page, loading: "Reading page…", unavailable: "Page unavailable",
                        retry: { attempt += 1 }) { html in
                content(path, html)
            }
        }
    }

    public var body: some View {
        display(html, failure: failure)
            // Losing the subscription leaves the last read on screen.
            .task { try? await watch?() }
            .task(id: attempt) {
                do {
                    let value = try await load()
                    try Task.checkCancellation()
                    html = value.isEmpty ? nil : value
                    failure = value.isEmpty ? .read("Empty page") : nil
                } catch {
                    if !Task.isCancelled { failure = away == nil ? .read(message(error)) : .interrupted }
                }
            }
    }
}
