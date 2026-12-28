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

        fileprivate var hasChanges: Bool { spans.contains(where: \.changed) }

        fileprivate var plainCode: Text {
            let value = text
            return Text(verbatim: value.isEmpty ? " " : value)
        }

        fileprivate func code(wordFill: Color?) -> Text {
            guard let wordFill, hasChanges else { return plainCode }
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
    @State private var contentWidth: CGFloat = 0

    // LazyVStack takes its width from the first row, usually a short hunk header.
    private struct LineWidth: PreferenceKey {
        static let defaultValue: CGFloat = 0
        static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
            value = max(value, nextValue())
        }
    }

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
            let width = max(viewport.size.width, contentWidth)
            ScrollViewReader { proxy in
                ScrollView([.vertical, .horizontal]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(rows.indices, id: \.self) { index in
                            line(at: index, metrics: metrics, width: width)
                                .contentShape(Rectangle())
                                .onTapGesture { select(index) }
                        }
                    }
                    .font(Typography.mono)
                    .onPreferenceChange(LineWidth.self) { contentWidth = $0 }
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
        let paint = palette.diffLine(row, selected: selected.contains(index), cursor: cursor == index)
        return HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
            if !row.isHunk {
                metrics.number(row.old)
                metrics.number(row.new)
                Text(verbatim: paint.marker + " ")
            }
            row.plainCode
                .textSelection(.enabled)
                .foregroundStyle(row.isHunk ? palette.textSecondary : palette.text)
                .background {
                    // TextKit removes attributed backgrounds inside a selection.
                    if row.hasChanges {
                        paint.code.foregroundStyle(.clear).accessibilityHidden(true)
                    }
                }
        }
        .foregroundStyle(paint.gutter)
        .fixedSize()
        .overlay {
            GeometryReader { proxy in
                Color.clear.preference(key: LineWidth.self, value: proxy.size.width)
            }
            .allowsHitTesting(false)
        }
        .frame(minWidth: width, alignment: .leading)
        .padding(.vertical, Spacing.xxs)
        .background(paint.fill)
    }
}

public extension LoopflowPalette {
    func diffLine(_ row: DiffSurface.Row, selected: Bool, cursor: Bool = false)
        -> (marker: String, code: Text, fill: Color, gutter: Color) {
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
