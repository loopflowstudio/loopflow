import LoopflowDesign
import SwiftUI

public struct TaskRowStatus: Equatable, Sendable {
    public let word: String
    /// Nil sets the word in the row's secondary ink.
    public let tone: WorkTone?
    /// What a tooltip or VoiceOver reads.
    public let detail: String?
    /// A pending creation can also show its explanation below the status.
    public let line: String?

    /// What the Machine running the Task says of it.
    public static func execution(_ status: WorkExecutionStatus, failed: Bool = false, sentence: String?) -> TaskRowStatus {
        let tone: WorkTone? = switch status {
        case .waiting: .warning
        case .stopped where failed: .failure
        case .working, .stopped, .idle: nil
        }
        return TaskRowStatus(word: status.rawValue.capitalized, tone: tone, detail: sentence, line: nil)
    }

    public static func pending(_ word: String, tone: WorkTone? = nil, detail: String? = nil) -> TaskRowStatus {
        TaskRowStatus(word: word, tone: tone, detail: detail, line: detail)
    }

    /// The Task's reading says it cannot be opened; `reasons` say why.
    public static func unavailable(_ reasons: [String]) -> TaskRowStatus {
        TaskRowStatus(word: "Unavailable", tone: nil, detail: reasons.joined(separator: "\n"), line: nil)
    }
}

/// The full title, then the ID and Run status. Selection uses the host's fill.
public struct TaskRow<Trailing: View>: View {
    let id: String
    let title: String
    let identifier: String?
    /// Opens the Task's issue; without one the identifier is plain text.
    let link: URL?
    let status: TaskRowStatus?
    let auto: Bool
    let context: String?
    let selected: Bool
    let muted: Bool
    let trailing: Trailing
    @Environment(\.palette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize

    /// - Parameters:
    ///   - id: names the row's accessibility identifiers.
    ///   - auto: the Task's auto setting is on.
    ///   - muted: the row belongs to another Wave than the one selected.
    public init(id: String, title: String, identifier: String?, link: URL? = nil, status: TaskRowStatus?,
                auto: Bool = false, context: String? = nil, selected: Bool = false, muted: Bool = false,
                @ViewBuilder trailing: () -> Trailing) {
        self.id = id
        self.title = title
        self.identifier = identifier
        self.link = link
        self.status = status
        self.auto = auto
        self.context = context
        self.selected = selected
        self.muted = muted
        self.trailing = trailing()
    }

    private var secondary: Color { selected ? palette.workSelectedSecondaryText : palette.textSecondary }

    public var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(title)
                .font(selected ? Typography.textStrong : Typography.text)
                .foregroundStyle(selected ? palette.workSelectedText : muted ? palette.textSecondary : palette.text)
                .fixedSize(horizontal: false, vertical: true)
                .allowsHitTesting(false)
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                identifierText
                if let status { word(status) }
                if auto {
                    Text("Auto")
                        .help("Auto is on: the run continues through breakpoints and lands the Task")
                        .accessibilityIdentifier("work-task-auto-\(id)")
                }
                if let context, !typeSize.isAccessibilitySize {
                    Text(context)
                }
                Spacer(minLength: 0)
                trailing
            }
            .font(Typography.meta)
            .foregroundStyle(secondary)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
            if let context, typeSize.isAccessibilitySize {
                Text(context)
                    .font(Typography.meta)
                    .foregroundStyle(secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let line = status?.line {
                Text(verbatim: line)
                    .font(Typography.text)
                    .foregroundStyle(secondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    .allowsHitTesting(false)
                    .accessibilityIdentifier("work-task-ask-\(id)")
            }
        }
        .padding(.vertical, Spacing.sm)
        .padding(.horizontal, Spacing.md)
        .frame(maxWidth: .infinity, minHeight: HitTarget.control, alignment: .leading)
    }

    /// The whole row opens the Task; the ID's link stays above the target.
    public func opening(_ action: @escaping () -> Void) -> some View {
        background {
            Button(action: action) { Color.clear.contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .accessibilityLabel(title)
                .accessibilityIdentifier("task-row-open-\(id)")
        }
    }

    private func word(_ status: TaskRowStatus) -> some View {
        let detail = Text(verbatim: status.detail ?? "")
        return Text(verbatim: status.word)
            .fontWeight(selected && status.tone != nil ? .semibold : nil)
            .foregroundStyle(selected ? palette.workSelectedText : status.tone?.ink(in: palette) ?? secondary)
            .help(detail)
            .accessibilityHint(detail)
            .accessibilityIdentifier("work-task-condition-\(id)")
    }

    @ViewBuilder private var identifierText: some View {
        if let identifier {
            if let link {
                // Above the row selection target: the issue link never selects Work.
                Link(destination: link) {
                    Text(verbatim: identifier).foregroundStyle(selected ? palette.workSelectedText : palette.linkInk)
                }
                    .buttonStyle(WorkLinkStyle())
                    .help(link.absoluteString)
                    .accessibilityLabel("Open Task \(identifier)")
                    .accessibilityIdentifier("work-task-link-\(id)")
                    .fixedSize()
            } else {
                Text(verbatim: identifier)
                    .accessibilityIdentifier("work-task-id-\(id)")
            }
        }
    }
}

extension TaskRow where Trailing == EmptyView {
    public init(id: String, title: String, identifier: String?, link: URL? = nil, status: TaskRowStatus?,
                auto: Bool = false, context: String? = nil, selected: Bool = false, muted: Bool = false) {
        self.init(id: id, title: title, identifier: identifier, link: link, status: status, auto: auto,
                  context: context, selected: selected, muted: muted) { EmptyView() }
    }
}

/// A link in running text: secondary ink, underlined under the pointer or keyboard focus.
public struct WorkLinkStyle: ButtonStyle {
    @Environment(\.palette) private var palette
    @Environment(\.isFocused) private var focused
    @State private var hovering = false

    public init() {}

    public func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(hovering || focused ? palette.linkHover : palette.linkInk)
            .underline(hovering || focused)
            .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
            .onHover { hovering = $0 }
    }
}
