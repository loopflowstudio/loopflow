import LoopflowDesign
import SwiftUI

struct ChatCheckpointCard: View {
    let checkpoint: Checkpoint
    let model: SessionChatModel
    let connected: Bool
    let shortcuts: Bool
    let answer: (CheckpointOption) async -> Void

    var body: some View {
        CheckpointCard(question: checkpoint.question, detail: "", answer: .init(
            options: checkpoint.options.map(\.label),
            allowsAnswer: connected && model.awaitingFirstLive == nil,
            shortcuts: shortcuts,
            select: { index in Task { await answer(checkpoint.options[index]) } },
            steer: { model.steerInstead(of: checkpoint) }
        ))
    }
}

public struct MobileCheckpointReceiptView: View {
    public let reply: CheckpointReply
    public let connected: Bool
    public let notices: NoticeCenter
    public let read: CheckpointReply.Read
    @Environment(\.palette) private var palette

    public init(reply: CheckpointReply, connected: Bool, notices: NoticeCenter,
                read: @escaping CheckpointReply.Read) {
        self.reply = reply
        self.connected = connected
        self.notices = notices
        self.read = read
    }

    public var body: some View {
        if let sentence = reply.sentence {
            HStack(spacing: Spacing.sm) {
                Text(verbatim: sentence)
                    .foregroundStyle(palette.textSecondary)
                if reply.needsReadback {
                    Button("Check status") { Task { await reply.checkStatus(notices: notices, read: read) } }
                        .buttonStyle(LoopflowButtonStyle(.neutral))
                        .disabled(!connected || reply.isChecking)
                }
            }
            .font(Typography.meta)
            .task(id: connected && reply.needsReadback) {
                if connected && reply.needsReadback { await reply.checkStatus(notices: notices, read: read) }
            }
        }
    }
}
