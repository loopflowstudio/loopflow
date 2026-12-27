import SwiftUI

public struct DiffSurface: View {
    public struct Row: Sendable {
        public let old: Int?
        public let new: Int?
        public struct Span: Sendable {
            let text: String
            let changed: Bool

            public init(_ text: String, changed: Bool) {
                self.text = text
                self.changed = changed
            }
        }

        private let spans: [Span]
        public var text: String { spans.map(\.text).joined() }
        public var isHunk: Bool { old == nil && new == nil }

        public init(old: Int?, new: Int?, text: String) {
            self.init(old: old, new: new, spans: [Span(text, changed: false)])
        }

        public init(old: Int?, new: Int?, spans: [Span]) {
            self.old = old
            self.new = new
            self.spans = spans
        }

        public func change(in palette: LoopflowPalette) -> (marker: String, highlight: DiffHighlight?) {
            switch (old, new) {
            case (nil, .some): ("+", palette.diffAdded)
            case (.some, nil): ("−", palette.diffRemoved)
            default: (" ", nil)
            }
        }

        public func code(wordFill: Color?) -> Text {
            guard let wordFill, spans.contains(where: \.changed) else {
                let value = text
                return Text(verbatim: value.isEmpty ? " " : value)
            }
            var value = AttributedString()
            for span in spans {
                var part = AttributedString(span.text)
                if span.changed { part.backgroundColor = wordFill }
                value.append(part)
            }
            return Text(value)
        }
    }

    let rows: [Row]
    let maximum: Int
    let cursor: Int?
    let selected: Set<Int>
    let select: (Int) -> Void
    @Environment(\.palette) private var palette

    public init(rows: [Row], maximum: Int, cursor: Int?, selected: Set<Int>, select: @escaping (Int) -> Void) {
        self.rows = rows
        self.maximum = maximum
        self.cursor = cursor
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
                            line(at: index, metrics: metrics, width: viewport.size.width)
                                .contentShape(Rectangle())
                                .onTapGesture { select(index) }
                        }
                    }
                    .font(Typography.mono)
                }
                .defaultScrollAnchor(.topLeading, for: .alignment)
                .onChange(of: cursor, initial: true) { _, index in
                    if let index, rows.indices.contains(index) { proxy.scrollTo(index, anchor: UnitPoint(x: 0, y: 0.5)) }
                }
            }
        }
    }

    private func line(at index: Int, metrics: CodeMetrics, width: CGFloat) -> some View {
        let row = rows[index]
        let (marker, highlight) = row.change(in: palette)
        let noted = selected.contains(index)
        let paint = palette.diffLine(highlight, selected: noted)
        let fill = if noted { paint.fill }
        else if cursor == index { palette.selectionFill }
        else if row.isHunk { palette.codeWell }
        else { paint.fill }
        return HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            if !row.isHunk {
                metrics.number(row.old, ink: paint.gutter)
                metrics.number(row.new, ink: paint.gutter)
                Text(verbatim: marker + " ")
                    .foregroundStyle(paint.gutter)
            }
            row.code(wordFill: highlight?.word)
                .textSelection(.enabled)
                .foregroundStyle(row.isHunk ? palette.textSecondary : palette.text)
        }
        .fixedSize()
        .frame(minWidth: width, alignment: .leading)
        .padding(.vertical, Spacing.xxs)
        .background(fill)
    }
}
