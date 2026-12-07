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

    /// A program's report: its text, literal; the tooltip lists every bounded record.
    public init?(status: ProgramStatusRecords) {
        guard let report = status.summary else { return nil }
        self.init(report.displayText, tone: report.state.workTone, detail: status.records.map { record in
            let source = ProgramStatusReport.displaySafe(record.id ?? "Program")
            let app = status.app(for: record).map { " (\(ProgramStatusReport.displaySafe($0)))" } ?? ""
            let title = record.title.map { " · \(ProgramStatusReport.displaySafe($0))" } ?? ""
            return "\(source)\(app): \(record.displayText)\(title)"
        }.joined(separator: "\n"))
    }

    /// A Wave's or Task's operating state, as a dot beside its name.
    public init(lens: WaveLens) {
        self.init(nil, tone: lens.color.tone, detail: lens.reason)
    }
}
