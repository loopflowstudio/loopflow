import SwiftUI

/// A bounded source snapshot. Keep the gutter on the same baseline as the code.
public struct CodeSurface: View {
    private let lines: [Substring]
    private let line: Int?
    @Environment(\.palette) private var palette

    public init(lines: [Substring], line: Int?) {
        self.lines = lines
        self.line = line
    }

    public var body: some View {
        ScrollViewReader { reader in
            ScrollView([.vertical, .horizontal]) {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(lines.indices, id: \.self) { index in
                        HStack(alignment: .firstTextBaseline, spacing: Spacing.md) {
                            Text(verbatim: String(lines.count)).hidden()
                                .overlay(alignment: .trailing) {
                                    Text(verbatim: String(index + 1)).foregroundStyle(palette.textTertiary)
                                }
                            Text(verbatim: String(lines[index])).textSelection(.enabled)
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
