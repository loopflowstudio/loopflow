import SwiftUI

/// A bounded source snapshot. Keep the gutter on the same baseline as the code.
public struct CodeSurface: View {
    private let lines: [Substring]
    private let cursor: Int?
    private let syntax: CodeSyntaxHighlighter
    private let inset: CGFloat
    @Environment(\.palette) private var palette

    public init(source: String, path: String, line: Int?, inset: CGFloat = 0) {
        let content = source.last?.isNewline == true ? source.dropLast() : source[...]
        lines = content.split(omittingEmptySubsequences: false, whereSeparator: \.isNewline)
        syntax = CodeSyntaxHighlighter(path: path, enabled: source.utf8.count <= 1_048_576)
        cursor = line.flatMap { $0 > 0 ? $0 - 1 : nil }
        self.inset = inset
    }

    public var body: some View {
        let metrics = CodeMetrics(maximum: lines.count)
        CodeLineScroll(indices: lines.indices, cursor: cursor, horizontalInset: inset, verticalInset: inset) { index in
            let content = HStack(alignment: .firstTextBaseline, spacing: Spacing.md) {
                metrics.number(index + 1).foregroundStyle(palette.textSecondary)
                syntax.text(lines[index], palette: palette)
                    .textSelection(.enabled)
                    .foregroundStyle(palette.text)
            }
            return (content, index == cursor ? palette.selectionFill : .clear)
        }
    }
}
