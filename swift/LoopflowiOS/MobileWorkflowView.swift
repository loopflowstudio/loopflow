import Loopflow
import LoopflowDesign
import LoopflowMobile
import SwiftUI

struct MobileWorkflowView: View {
    let query: RegistryQuery
    let work: WorkId
    let machine: String?
    let primary: RunId?
    let current: Loaded<Run>
    let retry: () -> Void
    let waiting: WaitingStop?
    let open: (String?) -> Void

    var body: some View {
        WorkflowHistory(query: query, work: work, machine: machine, primary: primary,
                        message: machineConnectionMessage) {
            if primary != nil {
                switch current {
                case .loading: StateView("Reading workflow…")
                case .failed(let message):
                    StateView("Workflow unavailable", sentence: message) { Button("Retry", action: retry) }
                case .value(let run): steps(run)
                }
            }
        } steps: { run in
            steps(run)
        }
        .buttonStyle(LoopflowButtonStyle())
        .contentMargins(Spacing.lg, for: .scrollContent)
    }

    @ViewBuilder private func steps(_ run: Run) -> some View {
        Text(verbatim: run.sentence).font(Typography.textStrong)
        ForEach(run.steps.sorted { $0.executionOrdinal < $1.executionOrdinal }, id: \.id) { step in
            RunRail(ordinal: step.executionOrdinal, name: step.name,
                    state: step.state == .running ? "Working" : step.state.rawValue.capitalized,
                    exit: step.exitCode, error: step.error) {
                if let id = step.sessionId {
                    Button("Open conversation") { open(id) }
                }
                if case .checkpoint(let checkpoint) = step.stop {
                    if let machine, waiting?.id == WaitingStop(machine: machine, work: work, checkpoint: checkpoint).id {
                        CheckpointCard(title: "", question: checkpoint.question, detail: "") { open(step.sessionId) }
                    } else {
                        Text(verbatim: checkpoint.question)
                        if let answer = checkpoint.answer { Text(verbatim: answer.answeredValue) }
                    }
                }
            }
        }
    }
}
