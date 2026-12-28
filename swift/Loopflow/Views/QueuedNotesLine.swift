import LoopflowDesign
import SwiftUI

extension PageReader {
    public func withQueuedNotes(_ comments: ReviewComments, reviewing work: WorkId, owner: WorkId,
                                title: String?, open: @escaping (WorkId) -> Void) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            self
            if owner != work {
                QueuedNotesLine(comments: comments, path: path, destination: title) { open(owner) }
            }
        }
    }
}

struct QueuedNotesLine: View {
    let comments: ReviewComments
    let path: String
    let destination: String?
    let open: () -> Void

    static func countLabel(_ count: Int) -> String? {
        guard count > 0 else { return nil }
        return count == 1 ? "1 note" : "\(count) notes"
    }

    static func sentence(count: Int, destination: String?) -> String? {
        guard let notes = countLabel(count) else { return nil }
        let verb = count == 1 ? "goes" : "go"
        let message = "\(notes) \(verb) with your next message"
        guard let destination, !destination.isEmpty else { return message }
        return "\(message) in \(destination)"
    }

    var body: some View {
        if let message = Self.sentence(count: comments.queued(onPage: path), destination: destination) {
            HStack(spacing: Spacing.xs) {
                MetaText(message).monospacedDigit().lineLimit(2)
                Button("Open", action: open)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
            }
        }
    }
}
