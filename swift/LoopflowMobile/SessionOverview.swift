import Foundation
import Loopflow

public struct SessionOverviewCard: Equatable, Identifiable {
    public enum Snippet: Equatable, Sendable {
        case live(String)
        case cached(String, asOf: Date)
        case none
    }

    public let row: WorkViewPlan.Content
    public let sessionID: String
    public let machine: String?
    public var id: WorkWorkspaceKey { row.work }
}

public enum SessionOverviewProjection {
    /// The same repository selection as the Task list, using its already patched rows.
    public static func cards(repositories: [RepositoryTasks], repository: String, pairedMachine: String,
                             labels: [String: String]) -> [SessionOverviewCard] {
        let pairedMachine = StructuredIdentity.prefixed(pairedMachine, "home_")
        return repositories.filter { repository.isEmpty || $0.repository == repository }.flatMap { entry in
            entry.tasks.compactMap { row in
                guard let sessionID = row.primarySession else { return nil }
                let machine = row.location?.machineID
                return SessionOverviewCard(row: row, sessionID: sessionID,
                                           machine: machine.flatMap {
                                               StructuredIdentity.prefixed($0, "home_") == pairedMachine ? nil : labels[$0] ?? $0
                                           })
            }
        }
    }

    static func snippet(in transcript: ChatTranscript?) -> String? {
        guard let items = transcript?.turns.last?.items else { return nil }
        var prompt: String?
        for item in items.reversed() {
            switch item.content {
            case .message(let body):
                if let text = preview(body.text) { return text }
            case .request(.person, let body) where prompt == nil:
                prompt = preview(body.text)
            default:
                break
            }
        }
        return prompt
    }

    private static func preview(_ body: String) -> String? {
        let preview = body.prefix(192).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return preview.isEmpty ? nil : preview
    }
}
