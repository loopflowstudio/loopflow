import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkWorkflowView: View {
    let store: WorkStore
    let query: RegistryQuery
    let work: WorkId
    let machine: String?

    var body: some View {
        let reports = store.projection.states[work] ?? []
        let active = machine ?? reports.first(where: { $0.value.primaryRun != nil })?.machine
            ?? reports.first?.machine ?? store.localMachineId
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if reports.count > 1 || (machine != nil && !reports.contains(where: { $0.machine == machine })) {
                DropdownMenu(active.map(store.machineName) ?? "Choose a Machine", truncates: true) {
                    ForEach(reports, id: \.machine) { report in
                        Button(report.label) {
                            store.navigate(to: .init(place: store.canvas, target: .workflow(machineId: report.machine)))
                        }
                    }
                }
            }
            if let active {
                let report = reports.first { $0.machine == active }
                if let report, report.cachedAt != nil {
                    InlineCallout(workEvidence(report)) { Button("Retry") { store.retryFleet() } }
                }
                let primary = report?.value.primaryRun
                WorkflowHistory(query: query, work: work, machine: active, primary: primary?.id, cachedAt: report?.cachedAt) {
                    if let primary { current(primary, on: active) }
                } steps: { run in
                    steps(run, machine: active)
                }
                .id(primary?.id)
                .id(active)
                .buttonStyle(LoopflowButtonStyle(.quiet))
            } else { StateView("No Machine available") }
        }
        .padding(Spacing.lg)
    }

    private func current(_ status: RunStatus, on machine: String) -> some View {
        let position = WorkTreeProjection.RunPosition(machine: machine, status: status)
        let reading = store.runReading(at: position)
        return Group {
            if let run = reading?.value { steps(run, machine: machine) }
            else if let failure = reading?.failure {
                StateView("Workflow unavailable", sentence: failure) {
                    Button("Retry") { Task { await store.readRun(at: position) } }
                }
            } else { StateView(reading == nil ? "Workflow unavailable" : "Reading workflow…") }
        }
        .task(id: position) { await store.readRun(at: position) }
        .onChange(of: store.isLive(machine)) { _, live in
            if live { Task { await store.readRun(at: position) } }
        }
    }

    @ViewBuilder private func steps(_ run: Run, machine: String) -> some View {
        Text(workFlowName(run)).font(Typography.textStrong)
        Text(run.sentence).font(Typography.text)
        ForEach(run.steps.sorted { $0.executionOrdinal < $1.executionOrdinal }, id: \.id) { step in
            RunRail(step: step) {
                if let id = step.sessionId {
                    Button("Open Conversation") {
                        store.navigate(to: .init(place: .session(machineId: machine, id: id)))
                    }.buttonStyle(LoopflowButtonStyle(.quiet))
                }
                if case .checkpoint(let checkpoint) = step.stop {
                    let stop = WaitingStop(machine: machine, work: work, checkpoint: checkpoint)
                    if store.projection.answeringCheckpoint(for: work, selected: stop.id) != nil {
                        CheckpointCard(title: "", question: checkpoint.question, detail: "") { store.focusCheckpoint(stop) }
                    } else {
                        Text(checkpoint.question)
                        if let answer = checkpoint.answer { Text(answer.answeredValue) }
                    }
                    if let path = checkpoint.pagePath {
                        Button("Open full page") {
                            store.navigate(to: .init(place: store.canvas, target: .page(machineId: machine,
                                workspace: run.workspaceId, path: path)))
                        }.buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                }
            }
        }
    }
}
