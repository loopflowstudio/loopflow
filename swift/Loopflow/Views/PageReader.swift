import LoopflowDesign
import SwiftUI

public enum PageAway: Sendable {
    case link
    case machine(String?)

    // The connection line already covers a dropped phone link.
    var heldNotice: String? {
        guard case .machine(let name) = self else { return nil }
        return "\(name ?? "The Machine") is away; showing what was last read"
    }

    public var empty: String {
        switch self {
        case .link, .machine(nil): "This page opens when the Machine reconnects."
        case .machine(let name?): "\(name) is away. This page opens when it reconnects."
        }
    }

    public var refusal: String {
        switch self {
        case .link, .machine(nil): "Open this link after the Machine reconnects."
        case .machine(let name?): "\(name) is away. Open this link after it reconnects."
        }
    }
}

public struct PageReader<Content: View>: View {
    let load: @MainActor () async throws -> String
    private var watch: (@MainActor () async throws -> Void)?
    let path: String
    let away: PageAway?
    let message: (any Error) -> FailureText
    let content: (String, String) -> Content
    @State private var html: String?
    @State private var failure: Failure?
    @Binding var attempt: Int

    private struct Read: Equatable {
        let attempt: Int
        let live: Bool
    }

    // An offline failure has no diagnostic to show while the first live read is pending.
    enum Failure {
        case interrupted
        case read(FailureText)
    }

    public init(query: RegistryQuery, address: WorkspaceAddress, path: String, attempt: Binding<Int>,
                away: PageAway? = nil,
                message: @escaping (any Error) -> FailureText = FailureText.init,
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
                message: @escaping (any Error) -> FailureText = FailureText.init,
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
        let reason: FailureText? = switch (failure, away) {
        case (.read(let message), nil): message
        case (.some, let away?): html == nil ? .sentence(away.empty) : nil
        default: nil
        }
        let page = Reading(value: html, readAt: nil, failure: reason)
        // Keep the browser mounted in the same slot as the notice changes.
        return VStack(alignment: .leading, spacing: Spacing.sm) {
            if html != nil, failure != nil, let notice = away?.heldNotice {
                InlineCallout(notice, tone: .neutral) {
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
            .task(id: Read(attempt: attempt, live: away == nil)) {
                do {
                    let value = try await load()
                    try Task.checkCancellation()
                    html = value.isEmpty ? nil : value
                    failure = value.isEmpty ? .read(.sentence("Empty page")) : nil
                } catch {
                    guard !Task.isCancelled else { return }
                    failure = away == nil ? .read(message(error)) : .interrupted
                }
            }
    }
}
