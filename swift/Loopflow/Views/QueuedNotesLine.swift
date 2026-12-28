import LoopflowDesign
import SwiftUI

extension PageReader {
    public func withQueuedNotes(_ comments: ReviewComments, destination: String?,
                                action: QueuedNotesLine.Action?) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            self
            if let action {
                QueuedNotesLine(comments: comments, place: .page(path: path, destination: destination), action: action)
            }
        }
    }
}

public struct QueuedNotesLine: View {
    public enum Place {
        case page(path: String, destination: String?)
        case terminal
    }

    public struct Action {
        let title: String
        let enabled: Bool
        let help: String?
        let run: () -> Void

        public init(_ title: String, enabled: Bool = true, help: String? = nil, run: @escaping () -> Void) {
            self.title = title
            self.enabled = enabled
            self.help = help
            self.run = run
        }
    }

    let comments: ReviewComments
    let place: Place
    let action: Action

    public init(comments: ReviewComments, place: Place, action: Action) {
        self.comments = comments
        self.place = place
        self.action = action
    }

    static func countLabel(_ count: Int) -> String? {
        guard count > 0 else { return nil }
        return count == 1 ? "1 note" : "\(count) notes"
    }

    static func sentence(count: Int, place: Place) -> String? {
        guard let notes = countLabel(count) else { return nil }
        switch place {
        case .terminal:
            return "\(notes) ready for your next message"
        case .page(_, let destination):
            let verb = count == 1 ? "goes" : "go"
            let message = "\(notes) \(verb) with your next message"
            guard let destination, !destination.isEmpty else { return message }
            return "\(message) in \(destination)"
        }
    }

    private var count: Int {
        switch place {
        case .page(let path, _): comments.queued(onPage: path)
        case .terminal: comments.items.count
        }
    }

    public var body: some View {
        if let message = Self.sentence(count: count, place: place) {
            HStack(spacing: Spacing.xs) {
                MetaText(message).monospacedDigit().lineLimit(2)
                Button(action.title, action: action.run)
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
                    .disabled(!action.enabled)
                    .help(action.help ?? action.title)
            }
        }
    }
}
