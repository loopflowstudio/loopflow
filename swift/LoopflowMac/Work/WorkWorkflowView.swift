import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkWorkflowView: View {
    let store: WorkStore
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
                if let report, report.cachedAt != nil { InlineCallout(workEvidence(report)) }
                WorkflowHistory(store: store, work: work, machine: active, primary: report?.value.primaryRun)
                    .id(active)
            } else { StateView("No Machine available") }
        }
        .padding(Spacing.lg)
    }
}

private struct WorkflowHistory: View {
    let store: WorkStore
    let work: WorkId
    let machine: String
    let primary: RunStatus?
    @State private var entries: [ListedRun] = []
    @State private var loading = true
    @State private var selected: RunId?
    @State private var cursor: RunId?
    @State private var next: RunId?
    @State private var failure: String?
    @State private var attempt = 0
    @State private var prior: Reading<Run> = .loading

    private struct Page: Hashable {
        let primary: RunId?
        let cursor: RunId?
        let attempt: Int
    }

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: Spacing.lg) {
                if selected != nil {
                    Button("Back to Workflow") { self.selected = nil }.buttonStyle(LoopflowButtonStyle(.quiet))
                    if let run = prior.value { steps(run) }
                    else if let failure = prior.failure {
                        StateView("Workflow unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
                    } else { StateView("Reading workflow…") }
                } else {
                    if let primary {
                        let position = WorkTreeProjection.RunPosition(machine: machine, status: primary)
                        let reading = store.runReading(at: position)
                        Group {
                            if let run = reading?.value { steps(run) }
                            else if let failure = reading?.failure {
                                StateView("Workflow unavailable", sentence: failure) {
                                    Button("Retry") { Task { await store.readRun(at: position) } }
                                }
                            } else { StateView(reading == nil ? "Workflow unavailable" : "Reading workflow…") }
                        }
                        .task(id: position) { await store.readRun(at: position) }
                    }
                    if !entries.isEmpty {
                        SectionHeading("Earlier workflows")
                        ForEach(entries, id: \.runId) { entry in
                            Button(entry.sentence) { prior = .loading; selected = entry.runId }
                                .buttonStyle(LoopflowButtonStyle(.quiet))
                        }
                    }
                    if let failure {
                        StateView("History unavailable", sentence: failure) { Button("Retry") { attempt += 1 } }
                    } else if let next {
                        Button("Show more") { cursor = next }.buttonStyle(LoopflowButtonStyle())
                    } else if entries.isEmpty && primary == nil {
                        StateView(loading ? "Reading history…" : "No workflows yet")
                    }
                }
            }
        }
        .onChange(of: primary?.id) { cursor = nil; selected = nil; entries = [] }
        .task(id: Page(primary: primary?.id, cursor: cursor, attempt: attempt)) {
            failure = nil
            loading = true
            defer { if !Task.isCancelled { loading = false } }
            do {
                let page = try await store.transport.runs(for: work, on: machine, after: cursor)
                try Task.checkCancellation()
                if cursor == nil { entries = [] }
                var seen = Set(entries.map(\.runId))
                entries += page.entries.filter { $0.runId != primary?.id && seen.insert($0.runId).inserted }
                next = page.next
            } catch {
                if !Task.isCancelled { failure = error.localizedDescription }
            }
        }
        .task(id: Page(primary: selected, cursor: nil, attempt: attempt)) {
            guard let selected else { return }
            do {
                let run = try await store.transport.run(selected, on: machine)
                if !Task.isCancelled { prior = .available(run) }
            } catch {
                if !Task.isCancelled { prior = .loading.failed(error.localizedDescription) }
            }
        }
    }

    @ViewBuilder private func steps(_ run: Run) -> some View {
        Text(workFlowName(run)).font(Typography.textStrong)
        Text(run.sentence).font(Typography.text)
        ForEach(run.steps.sorted { $0.executionOrdinal < $1.executionOrdinal }, id: \.id) { step in
            RunRail(ordinal: step.executionOrdinal, name: step.name, state: step.state.rawValue.capitalized,
                    exit: step.exitCode, error: step.error) {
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
