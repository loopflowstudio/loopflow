import Loopflow
import LoopflowDesign
import SwiftUI

public enum WorkListRowStatus: Equatable, Sendable {
    case execution(word: String, mark: StatusDot.Mark, sentence: String?)
    case pending(String, reason: String? = nil)
    case unavailable(String)

    public init?(_ execution: WorkExecution) {
        guard let word = execution.statusWord else { return nil }
        self = .execution(word: word, mark: execution.statusMark, sentence: execution.sentence)
    }

    public var word: String {
        switch self {
        case .execution(let word, _, _), .pending(let word, _): word
        case .unavailable: "Unavailable"
        }
    }

    public var mark: StatusDot.Mark {
        if case .execution(_, let mark, _) = self { return mark }
        return .none
    }

    public var tone: WorkTone? {
        switch self {
        case .execution(_, .filled(let tone), _): tone
        case .pending(_, .some): .warning
        default: nil
        }
    }

    public var detail: String? {
        switch self {
        case .execution(_, _, let detail), .pending(_, let detail): detail
        case .unavailable(let reason): reason
        }
    }
}

public struct WorkListRow: View {
    let id: String
    let title: String
    let identifier: String?
    let status: WorkListRowStatus?
    let auto: Bool
    let context: String?
    let openCount: Int?
    let selected: Bool
    @Environment(\.palette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize

    public init(id: String, title: String, identifier: String?, status: WorkListRowStatus?,
                auto: Bool = false, context: String? = nil, openCount: Int? = nil, selected: Bool = false) {
        self.id = id
        self.title = title
        self.identifier = identifier
        self.status = status
        self.auto = auto
        self.context = context
        self.openCount = openCount
        self.selected = selected
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                Text(title)
                    .font(openCount == nil ? Typography.text : Typography.textStrong)
                    .foregroundStyle(palette.text)
                    .fixedSize(horizontal: false, vertical: true)
                    .allowsHitTesting(false)
                if let openCount {
                    Spacer(minLength: 0)
                    Text("\(openCount) open").monospacedDigit()
                    Image(systemName: "chevron.right").accessibilityHidden(true)
                }
            }
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                if let identifier {
                    Text(verbatim: identifier)
                        .accessibilityIdentifier("work-row-id-\(id)")
                }
                if let status {
                    let detail = Text(verbatim: status.detail ?? "")
                    Text(verbatim: status.word)
                        .foregroundStyle(status.tone?.ink(in: palette) ?? palette.textSecondary)
                        .help(detail)
                        .accessibilityHint(detail)
                        .accessibilityIdentifier("work-row-condition-\(id)")
                }
                if auto {
                    Text("Auto")
                        .help("Auto is on: the run continues through breakpoints and lands the Task")
                        .accessibilityIdentifier("work-row-auto-\(id)")
                }
                if let context, !typeSize.isAccessibilitySize {
                    Text(context)
                }
                Spacer(minLength: 0)
            }
            .font(Typography.meta)
            .foregroundStyle(palette.textSecondary)
            .lineLimit(typeSize.isAccessibilitySize ? nil : 1)
            if let context, typeSize.isAccessibilitySize {
                Text(context)
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if case .pending(_, let reason?) = status {
                Text(verbatim: reason)
                    .font(Typography.text)
                    .foregroundStyle(palette.textSecondary)
                    .lineLimit(typeSize.isAccessibilitySize ? nil : 2)
                    .allowsHitTesting(false)
                    .accessibilityIdentifier("work-row-ask-\(id)")
            }
        }
        .padding(.vertical, Spacing.sm)
        .padding(.horizontal, Spacing.md)
        .frame(maxWidth: .infinity, minHeight: HitTarget.control, alignment: .leading)
        .background(selected ? palette.selectionFill : .clear)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    public func opening(_ action: @escaping () -> Void) -> some View {
        background {
            Button(action: action) { Color.clear.contentShape(Rectangle()) }
                .buttonStyle(.plain)
                .accessibilityLabel(title)
                .accessibilityIdentifier("work-row-open-\(id)")
        }
    }
}
