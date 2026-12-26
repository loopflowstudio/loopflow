import SwiftUI

public struct DiffSurface: View {
    public struct Row: Sendable {
        public let old: Int?
        public let new: Int?
        public let text: String
        public var isHunk: Bool { old == nil && new == nil }

        public init(old: Int?, new: Int?, text: String) {
            self.old = old
            self.new = new
            self.text = text
        }
    }

    let rows: [Row]
    let maximum: Int
    let selected: Int?
    let select: (Int) -> Void
    @Environment(\.palette) private var palette

    public init(rows: [Row], maximum: Int, selected: Int?, select: @escaping (Int) -> Void) {
        self.rows = rows
        self.maximum = maximum
        self.selected = selected
        self.select = select
    }

    public var body: some View {
        let metrics = CodeMetrics(maximum: maximum)
        GeometryReader { viewport in
            ScrollViewReader { proxy in
                ScrollView([.vertical, .horizontal]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(rows.indices, id: \.self) { index in
                            let row = rows[index]
                            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                                if !row.isHunk {
                                    metrics.number(row.old, palette: palette)
                                    metrics.number(row.new, palette: palette)
                                    Text(verbatim: row.old == nil ? "+ " : row.new == nil ? "− " : "  ")
                                        .foregroundStyle(row.old == nil ? palette.success : palette.failure)
                                }
                                Text(verbatim: row.text).textSelection(.enabled)
                                    .foregroundStyle(row.isHunk ? palette.textSecondary : palette.text)
                            }
                            .fixedSize()
                            .frame(minWidth: viewport.size.width, alignment: .leading)
                            .padding(.vertical, Spacing.xxs)
                            .background(fill(row, selected: selected == index))
                            .contentShape(Rectangle())
                            .onTapGesture { select(index) }
                        }
                    }
                    .font(Typography.mono)
                }
                .defaultScrollAnchor(.topLeading, for: .alignment)
                .onChange(of: selected, initial: true) { _, index in
                    if let index, rows.indices.contains(index) { proxy.scrollTo(index, anchor: UnitPoint(x: 0, y: 0.5)) }
                }
            }
        }
    }

    private func fill(_ row: Row, selected: Bool) -> Color {
        if selected { return palette.selectionFill }
        if row.isHunk { return palette.codeWell }
        if row.old == nil { return palette.successTone.fill }
        if row.new == nil { return palette.failureTone.fill }
        return .clear
    }
}
