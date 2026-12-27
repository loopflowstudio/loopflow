import Foundation
import Loopflow
import LoopflowDesign

public struct AgentCard: Equatable, Identifiable {
    public enum Snippet: Equatable, Sendable {
        case live(String)
        case cached(String, asOf: Date)
        case none
    }

    public let row: MobileTaskRow
    public let machine: String?
    public var id: WorkId { row.id }

    public static func statusFacts(for cards: [Self]) -> [MetaLine.Fact] {
        var waiting = 0, failed = 0, working = 0, stopped = 0
        for card in cards {
            switch card.row.status {
            case .execution(.waiting, _, _): waiting += 1
            case .execution(.stopped, true, _): failed += 1
            case .execution(.working, _, _): working += 1
            case .execution(.stopped, false, _): stopped += 1
            default: break
            }
        }
        return MetaLine.Fact.agentStatus(waiting: waiting, failed: failed, working: working, stopped: stopped)
    }

    public static func cards(for agents: [MobileTaskRow], pairedMachine: String, labels: [String: String]) -> [Self] {
        let paired = StructuredIdentity.prefixed(pairedMachine, "home_")
        return agents.map { row in
            let machine = row.primaryRun?.machine ?? row.location?.machineId ?? row.owner
            let label = machine.flatMap { id in
                StructuredIdentity.prefixed(id, "home_") == paired ? nil : labels[id] ?? id
            }
            return Self(row: row, machine: label)
        }
    }
}

extension ChatTranscript {
    var agentSnippet: String? {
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
