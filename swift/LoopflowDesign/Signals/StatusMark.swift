import SwiftUI

/// A status phrase, or a single dot beside a name that already identifies the work.
public struct StatusMark: View {
    let phrase: String?
    let tone: WorkTone
    /// The tooltip, and what VoiceOver reads when there is no phrase.
    let detail: String?
    @Environment(\.palette) private var palette

    public init(_ phrase: String?, tone: WorkTone, detail: String? = nil) {
        self.phrase = phrase
        self.tone = tone
        self.detail = detail
    }

    public var body: some View {
        let ink = tone.ink(in: palette)
        HStack(spacing: Spacing.sm) {
            if phrase == nil || !tone.isQuiet {
                Circle().fill(ink).frame(width: Spacing.sm, height: Spacing.sm)
            }
            if let phrase {
                Text(verbatim: phrase)
                    .font(tone.isQuiet ? Typography.meta : Typography.text)
                    .foregroundStyle(ink)
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
        }
        .help(Text(verbatim: detail ?? phrase ?? ""))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Text(verbatim: phrase ?? detail ?? ""))
        .accessibilityHidden(phrase == nil && detail == nil)
    }
}

public struct StatusDot: View {
    public enum Mark {
        case filled(WorkTone), hollow, muted, none
    }

    let mark: Mark
    @Environment(\.palette) private var palette

    public init(_ mark: Mark) { self.mark = mark }

    public var body: some View {
        Group {
            switch mark {
            case .filled(.warning):
                Circle().fill(palette.warning).frameAnchor(.warningMark)
            case .filled(.failure):
                Circle().fill(palette.failure).frameAnchor(.failureMark)
            case .filled(let tone):
                Circle().fill(tone.ink(in: palette))
            case .hollow:
                Circle().strokeBorder(palette.textSecondary, lineWidth: 1.5).frameAnchor(.workingMark)
            case .muted: Circle().fill(palette.textTertiary)
            case .none: Color.clear
            }
        }
        .frame(width: 6, height: 6)
        .frame(width: 8)
    }
}
