import SwiftUI

public struct Chip: View {
    private let label: String
    private let tone: WorkTone
    private let action: (@MainActor () -> Void)?
    @Environment(\.palette) private var palette

    public init(_ label: String, tone: WorkTone, action: (@MainActor () -> Void)? = nil) {
        self.label = label
        self.tone = tone
        self.action = action
    }

    public var body: some View {
        if let action {
            Button(action: action) { badge }
                .buttonStyle(.plain)
        } else {
            badge
        }
    }

    private var badge: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        let quiet = tone == .neutral
        return Text(verbatim: label)
            .font(Typography.meta.monospacedDigit())
            .foregroundStyle(quiet ? palette.textSecondary : tone.text(in: palette))
            .lineLimit(1)
            .padding(.horizontal, Spacing.sm)
            .padding(.vertical, Spacing.xs)
            .background(quiet ? .clear : tone.fill(in: palette), in: shape)
            .ground(quiet ? \.surface : nil, in: shape)
            .overlay { shape.strokeBorder(quiet ? palette.border : tone.stroke(in: palette), lineWidth: Mark.hairline) }
            .contentShape(shape)
    }
}
