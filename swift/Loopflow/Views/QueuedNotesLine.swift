import LoopflowDesign
import SwiftUI

extension PageReader {
    public func withQueuedNotes(_ comments: ReviewComments, reviewing work: WorkId, owner: WorkId,
                                title: String?, open: @escaping (WorkId) -> Void, showChat: (() -> Void)? = nil) -> some View {
        let ownPage = owner == work
        let action: (() -> Void)? = ownPage ? showChat : { open(owner) }
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            self
            if let action {
                QueuedNotesLine.page(comments, path: path, destination: ownPage ? nil : title,
                                     button: ownPage ? "Chat" : "Open", action: action)
            }
        }
    }
}

public struct QueuedNotesLine: View {
    let title: String
    let message: () -> String?
    let action: () -> Void

    static func page(_ comments: ReviewComments, path: String, destination: String?,
                     button: String, action: @escaping () -> Void) -> Self {
        Self(title: button, message: {
            sentence(count: comments.queued(onPage: path), destination: destination)
        }, action: action)
    }

    public static func terminal(_ comments: ReviewComments, insert: @escaping () -> Void) -> some View {
        QueuedNotesLine(title: "Insert", message: {
            countLabel(comments.items.count).map { "\($0) ready for your next message" }
        }, action: insert)
    }

    static func countLabel(_ count: Int) -> String? {
        guard count > 0 else { return nil }
        return count == 1 ? "1 note" : "\(count) notes"
    }

    public static func sentence(count: Int, destination: String?) -> String? {
        guard let notes = countLabel(count) else { return nil }
        let verb = count == 1 ? "goes" : "go"
        let message = "\(notes) \(verb) with your next message"
        guard let destination, !destination.isEmpty else { return message }
        return "\(message) in \(destination)"
    }

    public var body: some View {
        if let message = message() {
            HStack(spacing: Spacing.xs) {
                MetaText(message).monospacedDigit().lineLimit(2)
                Button(title, action: action)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
            }
        }
    }
}
