import LoopflowDesign
import SwiftUI

public struct QueuedNotesLine: View {
    private let comments: ReviewComments
    private let path: String
    private let destination: String?
    private let open: () -> Void

    public init(comments: ReviewComments, path: String, destination: String?, open: @escaping () -> Void) {
        self.comments = comments
        self.path = path
        self.destination = destination
        self.open = open
    }

    static func countLabel(_ count: Int) -> String {
        count == 1 ? "1 note" : "\(count) notes"
    }

    static func sentence(count: Int, destination: String?) -> String? {
        guard count > 0 else { return nil }
        let verb = count == 1 ? "goes" : "go"
        let message = "\(countLabel(count)) \(verb) with your next message"
        guard let destination, !destination.isEmpty else { return message }
        return "\(message) in \(destination)"
    }

    public var body: some View {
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
