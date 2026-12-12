import LoopflowDesign
import Loopflow
import SwiftUI

extension EnvironmentValues {
    /// Dashboard slots: an empty state reads as one line sized to the slot.
    @Entry var compactPanes = false
}

/// A pane with nothing to show, or one whose read failed: what happened in a
/// title, one sentence, then buttons for what to do next. `machine` is
/// the Machine's message as it came; a state that has one is a failure.
/// At most one action is `.accent`; the rest take the neutral button.
/// In a dashboard slot it is one line: the title and the buttons, the buttons
/// alone when both do not fit, or the title cut short when there are none.
struct EmptyState<Actions: View>: View {
    let title: String
    let sentence: String?
    let machine: String?
    let titleFont: Font?
    @ViewBuilder let actions: Actions
    @Environment(\.compactPanes) private var compact
    @Environment(\.palette) private var palette

    /// About 52 characters of `Typography.text`.
    private static var measure: CGFloat { 400 }

    init(title: String, sentence: String? = nil, machine: String? = nil, titleFont: Font? = nil,
         @ViewBuilder actions: () -> Actions) {
        self.title = title
        self.sentence = sentence
        self.machine = machine
        self.titleFont = titleFont
        self.actions = actions()
    }

    var body: some View {
        if compact {
            Group {
                if Actions.self == EmptyView.self {
                    // Nothing to press: the title stays, cut short where the slot ends.
                    Text(title).foregroundStyle(palette.text).lineLimit(1).truncationMode(.tail)
                } else {
                    // A narrow slot keeps the action rather than a clipped title.
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: Spacing.sm) {
                            Text(title).foregroundStyle(palette.text).fixedSize()
                            buttons.fixedSize()
                        }
                        buttons.fixedSize()
                    }
                }
            }
            .font(Typography.text)
            .help(machine ?? sentence ?? title)
            .padding(Spacing.sm)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                titleView
                    .fixedSize(horizontal: false, vertical: true)
                if let sentence {
                    Text(sentence).font(Typography.text).foregroundStyle(palette.text).lineSpacing(Spacing.xs)
                        .frame(maxWidth: Self.measure, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let machine {
                    Text(machine).font(Typography.mono).foregroundStyle(palette.textSecondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: Self.measure, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                buttons.padding(.top, Spacing.sm)
            }
            .padding(Spacing.xxxl)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder private var titleView: some View {
        if let titleFont {
            Text(title).font(titleFont).foregroundStyle(palette.text)
        } else {
            Text(title).serif(.title).foregroundStyle(palette.emphasisInk)
        }
    }

    private var buttons: some View {
        HStack(spacing: Spacing.sm) { actions }.buttonStyle(LoopflowButtonStyle())
    }
}

extension EmptyState where Actions == EmptyView {
    init(title: String, sentence: String? = nil, machine: String? = nil) {
        self.init(title: title, sentence: sentence, machine: machine) { EmptyView() }
    }
}

extension View {
    /// A list or section with nothing in it: one sentence in the secondary ink.
    /// The serif title belongs to the pane's `EmptyState`, one to a screen.
    func emptyLine() -> some View { modifier(EmptyLine()) }
}

private struct EmptyLine: ViewModifier {
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        content.font(Typography.text).foregroundStyle(palette.textSecondary)
    }
}

/// What failed, in a sentence, and the Machine's message as it came.
struct Failure: Equatable {
    let what: String
    let machine: String
}

/// A failure beside content that stays on screen: what failed, strong in the
/// failure ink, the Machine's message in mono and selectable, then the way to
/// try again as the neutral button. One row where it fits; in a narrow pane the message goes under
/// what failed, so it wraps at the pane's width and not beside it. A caller
/// that asks for one line keeps the row, cut short.
struct FailureLine<Actions: View>: View {
    let failure: Failure
    @ViewBuilder let actions: Actions
    @Environment(\.palette) private var palette
    @Environment(\.lineLimit) private var lineLimit

    init(_ failure: Failure, @ViewBuilder actions: () -> Actions) {
        self.failure = failure
        self.actions = actions()
    }

    init(_ what: String, machine: String, @ViewBuilder actions: () -> Actions) {
        self.init(Failure(what: what, machine: machine), actions: actions)
    }

    var body: some View {
        if lineLimit == 1 {
            row
        } else {
            ViewThatFits(in: .horizontal) {
                row
                VStack(alignment: .leading, spacing: Spacing.xs) { parts }
            }
        }
    }

    private var row: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) { parts }
    }

    @ViewBuilder
    private var parts: some View {
        Text(failure.what).font(Typography.textStrong).foregroundStyle(palette.failure)
            .fixedSize(horizontal: false, vertical: true)
        Text(failure.machine).font(Typography.mono).foregroundStyle(palette.textSecondary)
            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        actions.buttonStyle(LoopflowButtonStyle())
    }
}

extension FailureLine where Actions == EmptyView {
    init(_ failure: Failure) {
        self.init(failure) { EmptyView() }
    }

    init(_ what: String, machine: String) {
        self.init(Failure(what: what, machine: machine))
    }
}
