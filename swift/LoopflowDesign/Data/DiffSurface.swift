import SwiftUI

public struct DiffSurface: View {
    public struct Row: Sendable {
        public let old: Int?
        public let new: Int?
        private let spans: [(text: String, changed: Bool)]
        public var text: String { spans.count == 1 ? spans[0].text : spans.map(\.text).joined() }
        public var isHunk: Bool { old == nil && new == nil }

        public init(old: Int?, new: Int?, text: String) {
            self.init(old: old, new: new, spans: [(text, false)])
        }

        public init(old: Int?, new: Int?, spans: [(text: String, changed: Bool)]) {
            self.old = old
            self.new = new
            self.spans = spans
        }

        fileprivate func code(wordFill: Color?) -> AttributedString {
            var value = AttributedString()
            for span in spans {
                var part = AttributedString(span.text)
                if span.changed { part.backgroundColor = wordFill }
                value.append(part)
            }
            return value.characters.isEmpty ? AttributedString(" ") : value
        }
    }

    let rows: [Row]
    let maximum: Int
    let cursor: Int?
    let selected: Set<Int>
    let inset: CGFloat
    let select: ((Int) -> Void)?
    @Environment(\.palette) private var palette

    public init(rows: [Row], maximum: Int, cursor: Int? = nil, selected: Set<Int> = [],
                inset: CGFloat = 0, select: ((Int) -> Void)? = nil) {
        self.rows = rows
        self.maximum = maximum
        self.cursor = cursor
        self.selected = selected
        self.inset = inset
        self.select = select
    }

    public var body: some View {
        let metrics = CodeMetrics(maximum: maximum)
        CodeLineScroll(indices: rows.indices, cursor: cursor) { index, width in
            let row = line(at: index, metrics: metrics, width: width)
            if let select {
                row.contentShape(Rectangle()).onTapGesture { select(index) }
            } else {
                row
            }
        }
    }

    private func line(at index: Int, metrics: CodeMetrics, width: CGFloat) -> some View {
        let row = rows[index]
        let paint = palette.diffLine(row, selected: selected.contains(index), cursor: cursor == index)
        return HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            if !row.isHunk {
                metrics.number(row.old)
                metrics.number(row.new)
                Text(verbatim: paint.marker + " ")
            }
            HighlightedText(paint.code)
                .textSelection(.enabled)
                .foregroundStyle(row.isHunk ? palette.textSecondary : palette.text)
        }
        .foregroundStyle(paint.gutter)
        .codeLine(width: width, inset: inset, fill: paint.fill)
    }
}

public extension LoopflowPalette {
    func diffLine(_ row: DiffSurface.Row, selected: Bool, cursor: Bool = false)
        -> (marker: String, code: AttributedString, fill: Color, gutter: Color) {
        let (marker, highlight): (String, DiffHighlight?) = switch (row.old, row.new) {
        case (nil, .some): ("+", diffAdded)
        case (.some, nil): ("−", diffRemoved)
        default: (" ", nil)
        }
        let fill = if selected { keyboardFocus.opacity(PaletteDefinition.selectedLineOpacity) }
        else if cursor { selectionFill }
        else if row.isHunk { codeWell }
        else { highlight?.line ?? .clear }
        return (marker, row.code(wordFill: highlight?.word), fill, selected ? text : textSecondary)
    }
}
