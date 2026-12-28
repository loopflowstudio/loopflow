import SwiftUI

public struct InlineCallout<Actions: View>: View {
    let sentence: String
    let detail: String?
    let machine: String?
    let tone: WorkTone
    let actions: Actions
    @Environment(\.palette) private var palette

    public init(_ sentence: String, detail: String? = nil, machine: String? = nil,
                tone: WorkTone = .failure, @ViewBuilder actions: () -> Actions) {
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
                Text(verbatim: machine).font(Typography.mono)
                    .foregroundStyle(palette.textSecondary)
                    .textSelection(.enabled)
            }
            actions.buttonStyle(LoopflowButtonStyle())
        }
        .fixedSize(horizontal: false, vertical: true)
        .padding(Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.surface, in: shape)
        .overlay { shape.strokeBorder(palette.border, lineWidth: Mark.hairline).allowsHitTesting(false) }
    }
}

public extension InlineCallout where Actions == EmptyView {
    init(_ sentence: String, detail: String? = nil, machine: String? = nil, tone: WorkTone = .failure) {
        self.init(sentence, detail: detail, machine: machine, tone: tone) { EmptyView() }
    }
}
