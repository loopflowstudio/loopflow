import SwiftUI

/// Verbatim output shared by failure surfaces. The host supplies selection or Copy.
public struct MachineDiagnostic: View {
    private let text: String
    @Environment(\.palette) private var palette

    public init(_ text: String) { self.text = text }

    public var body: some View {
        Text(verbatim: text)
            .font(Typography.mono)
            .foregroundStyle(palette.textSecondary)
    }
}

public enum CalloutTone: Sendable {
    case failure, warning, neutral

    func ink(in palette: LoopflowPalette) -> Color {
        switch self {
        case .failure: palette.failure
        case .warning: palette.warning
        case .neutral: palette.textSecondary
        }
    }
}

public struct InlineCallout<Actions: View>: View {
    let sentence: String
    let detail: String?
    let machine: String?
    let tone: CalloutTone
    let actions: Actions
    @Environment(\.palette) private var palette

    public init(_ sentence: String, detail: String? = nil, machine: String? = nil,
                tone: CalloutTone, @ViewBuilder actions: () -> Actions = { EmptyView() }) {
        self.sentence = sentence
        self.detail = detail
        self.machine = machine
        self.tone = tone
        self.actions = actions()
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.container)
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(verbatim: sentence)
                .font(Typography.textStrong)
                .foregroundStyle(tone.ink(in: palette))
            if let detail {
                Text(verbatim: detail).font(Typography.meta).foregroundStyle(palette.textSecondary)
                    .textSelection(.enabled)
            }
            if let machine {
                MachineDiagnostic(machine)
                    .textSelection(.enabled)
            }
            actions.buttonStyle(LoopflowButtonStyle())
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .ground(.surface, in: shape)
        .overlay { shape.strokeBorder(palette.border, lineWidth: Mark.hairline).allowsHitTesting(false) }
    }
}
