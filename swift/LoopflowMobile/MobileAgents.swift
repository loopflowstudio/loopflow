import Foundation
import Loopflow
import LoopflowDesign

public enum AgentSnippet: Equatable, Sendable {
    case live(String)
    case cached(String, asOf: Date)
    case none
}

public extension MobileTaskRow {
    var agentLabel: String? {
        guard let execution = visibleExecution, execution.status == .working else { return nil }
        return execution.agent?.label
    }

    func agentMachineLabel(pairedMachine: String, machines: [String: MachineReport]) -> String? {
        guard let id = primaryRun?.machine ?? location?.machineId ?? owner,
              StructuredIdentity.prefixed(id, "home_") != StructuredIdentity.prefixed(pairedMachine, "home_")
        else { return nil }
        return machines[id]?.displayName ?? MachineReport.unnamed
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
        var counts = WorkScopes.Rollup<WorkExecution>()
        for execution in lazy.compactMap(\.visibleExecution) {
            counts.include(execution)
        }
        return MetaLine.Fact.agentStatus(waiting: counts.waiting, working: counts.working,
                                         stopped: counts.stopped, failed: counts.failed)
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
