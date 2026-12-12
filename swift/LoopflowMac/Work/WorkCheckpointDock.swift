import Loopflow
import LoopflowDesign
import SwiftUI

struct WorkCheckpointDock: View {
    let store: WorkStore
    let stop: WaitingStop
    let focusRequest: Int?
    let steer: () -> Void

    var body: some View {
        let report = store.projection.states[stop.work]?.first {
            $0.machine == stop.machine && $0.value.primaryRun?.id == stop.checkpoint.runId
        }
        if let report {
            WorkRunRead(store: store, report: report, content: card)
        } else {
            card(nil)
        }
    }

    private func card(_ run: Run?) -> some View {
        let reply = store.checkpointReply(for: stop)
        let connected = store.isLive(stop.machine)
        let checkpoint = stop.checkpoint
        let waiting = store.projection.answeringCheckpoint(for: stop.work, selected: stop.id) != nil
        let choices = checkpoint.options.map { connected || reply?.sentence != nil ? $0.label : "Hold answer · \($0.label)" }
        let step = run?.steps.first { $0.id == checkpoint.runStepId }?.name
        let detail = [step, run.map(workFlowName), store.localMachineId == stop.machine ? nil : store.machineName(stop.machine)]
            .compactMap { $0 }.joined(separator: " · ")
        return CheckpointCard(question: checkpoint.question, detail: detail, answer: .init(
            options: choices,
            receipt: reply?.sentence ?? (waiting ? nil : "This checkpoint is no longer waiting."),
            allowsAnswer: waiting && reply?.receipt == nil && reply?.heldValue == nil,
            focusRequest: focusRequest,
            select: { index in
                Task { await store.answerCheckpoint(checkpoint.options[index].value, at: stop) }
            },
            steer: steer,
            action: action(for: reply, connected: connected)
        ))
    }

    private func action(for reply: CheckpointReply?, connected: Bool) -> (title: String, enabled: Bool, run: () -> Void)? {
        guard let reply else { return nil }
        if reply.heldValue != nil { return ("Cancel", true, reply.cancelHeldAnswer) }
        if reply.needsReadback {
            return ("Check status", connected && !reply.isChecking, { Task { await store.readCheckpoint(reply) } })
        }
        return nil
    }
}

struct EmptyWorkSession: View {
    let store: WorkStore
    let selection: WorkPageSelection
    let checkpoint: WaitingStop?
    let focusRequest: Int?
    let zoomed: Bool
    let toggleZoom: () -> Void
    @State private var steerFocus = 0

    var body: some View {
        Pane(isFocused: true) {
            VStack(spacing: 0) {
                PaneHeader(label: "Conversation", focused: true) {
                    RexIconButton(zoomed ? "arrow.down.right.and.arrow.up.left" : "arrow.up.left.and.arrow.down.right",
                                  zoomed ? "Restore panes (⇧⌘↩)" : "Zoom conversation (⇧⌘↩)", action: toggleZoom)
                }
                StateView("No conversation yet").frame(maxWidth: .infinity, maxHeight: .infinity)
                if let checkpoint {
                    WorkCheckpointDock(store: store, stop: checkpoint, focusRequest: focusRequest) { steerFocus += 1 }
                }
                WorkSessionComposerView(store: store, selection: selection, focusRequest: steerFocus)
            }
        }
    }
}
