import SwiftUI

public struct CheckpointCard: View {
    private let title: String
    private let question: String
    private let detail: String
    private let open: () -> Void
    @Environment(\.palette) private var palette

    public init(title: String, question: String, detail: String, open: @escaping () -> Void) {
        self.title = title
        self.question = question
        self.detail = detail
        self.open = open
    }

    public var body: some View {
        Button(action: open) {
            HStack(spacing: Spacing.sm) {
                StatusDot(.filled(.warning)).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Text(verbatim: title).font(Typography.textStrong)
                    Text(verbatim: question).font(Typography.text)
                    Text(verbatim: detail).font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
                .lineLimit(1)
                Spacer(minLength: Spacing.xs)
                Image(systemName: "arrow.up.right").accessibilityHidden(true)
            }
        }
        .buttonStyle(LoopflowButtonStyle(.quiet))
        .help("\(title) · \(question) · \(detail)")
    }
}
