import Foundation
import Loopflow
import LoopflowDesign

public enum AgentSnippet: Equatable, Sendable {
    case live(String)
    case cached(String, asOf: Date)
    case none
}

public extension MobileTaskRow {
    func agentMachineLabel(pairedMachine: String, labels: [String: String]) -> String? {
        guard let id = primaryRun?.machine ?? location?.machineId ?? owner,
              StructuredIdentity.prefixed(id, "home_") != StructuredIdentity.prefixed(pairedMachine, "home_")
        else { return nil }
        return labels[id] ?? id
    }
}

public enum AgentGridRow: Hashable, Sendable {
    case heading
    case tiles(Int)
}

public extension Array where Element == MobileTaskRow {
    func agentJumpTarget(active: String?, columns: Int) -> AgentGridRow {
        guard let active, let index = firstIndex(where: { $0.id.rawValue == active }) else { return .heading }
        return .tiles(index - index % Swift.max(1, columns))
    }

    var agentStatusFacts: [MetaLine.Fact] {
        var waiting = 0, working = 0, stopped = 0, failed = 0
        for row in self {
            switch row.status {
            case .execution(.waiting, _, _): waiting += 1
            case .execution(.working, _, _): working += 1
            case .execution(.stopped, let failure, _):
                stopped += 1
                if failure { failed += 1 }
            default: break
            }
        }
        return MetaLine.Fact.agentStatus(waiting: waiting, working: working, stopped: stopped, failed: failed)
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
