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
    public static func cards(in repositories: [RepositoryTasks], pairedMachine: String, labels: [String: String]) -> [Self] {
        let pairedMachine = StructuredIdentity.prefixed(pairedMachine, "home_")
        return repositories.flatMap { entry in
            entry.tasks.compactMap { Self(row: $0, pairedMachine: pairedMachine, labels: labels) }
        }
    }

    private init?(row: WorkViewPlan.Content, pairedMachine: String, labels: [String: String]) {
        guard let sessionID = row.primarySession else { return nil }
        self.row = row
        self.sessionID = sessionID
        if let id = row.location?.machineID,
           StructuredIdentity.prefixed(id, "home_") != pairedMachine {
            machine = labels[id] ?? id
        } else {
            machine = nil
        }
    }
}

extension ChatTranscript {
    var overviewSnippet: String? {
        guard let items = turns.last?.items else { return nil }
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

    private func preview(_ body: String) -> String? {
        let preview = body.prefix(192).split(whereSeparator: \.isWhitespace).joined(separator: " ")
        return preview.isEmpty ? nil : preview
    }
}
