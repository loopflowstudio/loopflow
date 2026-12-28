import SwiftUI

public struct StatusDot: View {
    public enum Mark: Equatable, Sendable {
        case filled(WorkTone), hollow, muted, none

        public var tone: WorkTone? {
            if case .filled(let tone) = self { return tone }
            return nil
        }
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
