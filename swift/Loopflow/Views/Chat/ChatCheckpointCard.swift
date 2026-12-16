import LoopflowDesign
import SwiftUI

struct ChatCheckpointCard: View {
    let checkpoint: Checkpoint
    let model: SessionChatModel
    let shortcuts: Bool
    let answer: (CheckpointOption) async -> Void

    var body: some View {
        CheckpointCard(question: checkpoint.question, detail: "", answer: .init(
            options: checkpoint.options.map(\.label),
            allowsAnswer: model.canAnswerCheckpoint,
            shortcuts: shortcuts,
            select: { index in Task { await answer(checkpoint.options[index]) } },
            steer: { model.steerInstead(of: checkpoint) }
        ))
    }
}
