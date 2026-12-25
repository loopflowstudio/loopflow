import SwiftUI

/// The empty or failed pane's title, explanation, and available actions.
public struct StateView<Actions: View>: View {
    let title: String
    let sentence: String?
    let machine: String?
    let compact: Bool
    let actions: Actions
    @Environment(\.palette) private var palette

    public init(_ title: String, sentence: String? = nil, machine: String? = nil,
                compact: Bool = false, @ViewBuilder actions: () -> Actions) {
        self.title = title
        self.sentence = sentence
        self.machine = machine
        self.compact = compact
        self.actions = actions()
    }

    public var body: some View {
        if compact {
            Group {
                if Actions.self == EmptyView.self {
                    heading.lineLimit(1)
                } else {
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: Spacing.sm) {
                            heading.fixedSize()
                            actions.fixedSize()
                        }
                        actions.fixedSize()
                    }
                }
            }
            .help(machine ?? sentence ?? title)
            .padding(Spacing.sm)
            .frame(maxWidth: .infinity, alignment: .leading)
        } else {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                heading.fixedSize(horizontal: false, vertical: true)
                if let sentence {
                    Text(verbatim: sentence)
                        .font(Typography.text)
                        .foregroundStyle(palette.textSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let machine {
                    Text(verbatim: machine).font(Typography.mono)
                        .foregroundStyle(palette.textSecondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: 400, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                actions.buttonStyle(LoopflowButtonStyle())
            }
            .padding(Spacing.xl)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }

    private var heading: some View {
        Text(verbatim: title)
            .font(compact ? Typography.text : Typography.lede)
            .foregroundStyle(compact ? palette.textSecondary : palette.text)
            .accessibilityAddTraits(.isHeader)
    }
}

public extension StateView where Actions == EmptyView {
    init(_ title: String, sentence: String? = nil, machine: String? = nil, compact: Bool = false) {
        self.init(title, sentence: sentence, machine: machine, compact: compact) { EmptyView() }
    }
}
