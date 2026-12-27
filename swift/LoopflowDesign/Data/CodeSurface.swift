import SwiftUI

/// A bounded source snapshot. Keep the gutter on the same baseline as the code.
public struct CodeSurface: View {
    private let lines: [Substring]
    private let line: Int?
    private let syntax: CodeSyntaxHighlighter
    @Environment(\.palette) private var palette

    public init(source: String, path: String, line: Int?) {
        lines = source.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        syntax = CodeSyntaxHighlighter(path: path, enabled: source.utf8.count <= 1_048_576)
        self.line = line
    }

    public var body: some View {
        let metrics = CodeMetrics(maximum: lines.count)
        ScrollViewReader { reader in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { index in
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.md) {
                            metrics.number(index + 1).foregroundStyle(palette.textSecondary)
                            syntax.text(lines[index], palette: palette).textSelection(.enabled)
                        }
                        .fixedSize()
                        .background(index + 1 == line ? palette.selectionFill : .clear)
                    }
                }
                .font(Typography.mono)
                .padding(Spacing.md)
            }
            .defaultScrollAnchor(.topLeading, for: .alignment)
            .onChange(of: line, initial: true) { _, line in
                if let line, line > 0, lines.indices.contains(line - 1) {
                    reader.scrollTo(line - 1, anchor: UnitPoint(x: 0, y: 0.5))
                }
            }
        }
    }
}
