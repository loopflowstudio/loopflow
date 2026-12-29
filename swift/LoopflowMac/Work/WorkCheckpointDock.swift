import Loopflow
import LoopflowDesign
import SwiftUI

extension WorkStore {
    func checkoutCallout(for work: WorkId, notices: NoticeCenter,
                         openRepositories: (() -> Void)? = nil) -> MissingCheckoutCallout? {
        MissingCheckoutCallout(for: work, refusals: refusals, report: { self.machines[$0] },
                               machineName: { $0 == self.localMachineId ? "this Mac" : self.machineName($0) },
                               openRepositories: openRepositories) { repository, path, machine in
            let move = RepositoryChange.relocate(repository: repository, path: path)
            _ = try await self.transport.changeRepositories(move, on: machine)
            notices.post(Notice("Reconnected \(self.projection.title(for: .work(repository)))"))
        }
    }
}

struct WorkCheckpointDock: View {
    let store: WorkStore
    let notices: NoticeCenter
    let stop: WaitingStop
    let focusRequest: Int?
    var inRepositories = false
    let steer: () -> Void

    var body: some View {
        let report = store.projection.states[stop.work]?.first {
            $0.machine == stop.machine && $0.value.primaryRun?.id == stop.checkpoint.runId
        }
        VStack(spacing: 0) {
            card(report)
            store.checkoutCallout(for: stop.work, notices: notices,
                                  openRepositories: inRepositories ? nil : store.openRepositoriesWindow)
        }
    }

    @ViewBuilder private func card(_ report: WorkTreeProjection.Report<WorkExecution>?) -> some View {
        if let report {
            WorkRunRead(store: store, report: report) { run in
                WorkCheckpointCard(store: store, notices: notices, stop: stop, detail: detail(for: run), focusRequest: focusRequest, steer: steer)
            }
        } else {
            WorkCheckpointCard(store: store, notices: notices, stop: stop, detail: detail(for: nil), focusRequest: focusRequest, steer: steer)
        }
    }

    private func detail(for run: Run?) -> String {
        let step = run?.steps.first { $0.id == stop.checkpoint.runStepId }?.name
        return [step, run.map(workFlowName), store.localMachineId == stop.machine ? nil : store.machineName(stop.machine)]
            .compactMap { $0 }.joined(separator: " · ")
    }
}

private struct WorkCheckpointCard: View {
    let store: WorkStore
    let notices: NoticeCenter
    let stop: WaitingStop
    let detail: String
    let focusRequest: Int?
    let steer: () -> Void

    var body: some View {
        let reply = store.checkpointReply(for: stop)
        let connected = store.isLive(stop.machine)
        let checkpoint = stop.checkpoint
        let waiting = store.projection.answeringCheckpoint(for: stop.work, selected: stop.id) != nil
        let choices = checkpoint.options.map { connected || reply?.sentence != nil ? $0.label : "Hold answer · \($0.label)" }
        CheckpointCard(question: checkpoint.question, detail: detail, answer: .init(
            options: choices,
            receipt: reply?.sentence ?? (waiting ? nil : "This checkpoint is no longer waiting."),
            allowsAnswer: waiting && (reply?.state ?? .ready) == .ready,
            focusRequest: focusRequest,
            select: { index in
                Task { await store.answerCheckpoint(checkpoint.options[index].value, at: stop, notices: notices) }
            },
            steer: steer,
            action: action(for: reply, connected: connected)
        ))
    }

    private func action(for reply: CheckpointReply?, connected: Bool) -> (title: String, enabled: Bool, run: () -> Void)? {
        guard let reply else { return nil }
        if case .held = reply.state { return ("Cancel", true, reply.cancelHeldAnswer) }
        if reply.needsReadback {
            return ("Check status", connected && !reply.isChecking, { Task { await store.readCheckpoint(reply, notices: notices) } })
        }
        return nil
    }
}

struct EmptyWorkSession: View {
    let window: WorkWindow
    let selection: ViewAddress.Place
    let checkpoint: WaitingStop?
    let focusRequest: Int?
    let focused: Bool
    let visible: Bool
    let destinationSwitcher: AnyView?
    let zoomed: Bool
    let toggleZoom: () -> Void
    @State private var steerFocus = 0

    var body: some View {
        Pane(isFocused: focused, isVisible: visible) {
            VStack(spacing: 0) {
                PaneHeader(label: "Conversation", focused: focused, titleControl: destinationSwitcher) {
                    if destinationSwitcher == nil {
                        RexIconButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                  zoomed ? "Restore panes (⇧⌘↩)" : "Zoom conversation (⇧⌘↩)", action: toggleZoom)
                    }
                }
                StateView("No conversation yet").frame(maxWidth: .infinity, maxHeight: .infinity)
                if let checkpoint {
                    WorkCheckpointDock(store: window.store, notices: window.notices, stop: checkpoint, focusRequest: focusRequest) { steerFocus += 1 }
                }
                WorkSessionComposerView(window: window, selection: selection, focusRequest: steerFocus)
            }
        }
    }
}
