import SwiftUI

struct CodeLineScroll<Row: View>: View {
    let indices: Range<Int>
    let cursor: Int?
    var verticalInset: CGFloat = 0
    @ViewBuilder let row: (Int, CGFloat) -> Row
    @State private var contentWidth: CGFloat = 0

    var body: some View {
        GeometryReader { viewport in
            let width = max(viewport.size.width, contentWidth)
            ScrollViewReader { proxy in
                ScrollView([.vertical, .horizontal]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(indices, id: \.self) { index in
                            row(index, width)
                        }
                    }
                    .font(Typography.mono)
                    .padding(.vertical, verticalInset)
                    .onPreferenceChange(LineWidth.self) { contentWidth = $0 }
                }
                .defaultScrollAnchor(.topLeading, for: .alignment)
                .onChange(of: cursor, initial: true) { _, index in
                    if let index, indices.contains(index) {
                        proxy.scrollTo(index, anchor: UnitPoint(x: 0, y: 0.5))
                    }
                }
            }
        }
    }
}

// LazyVStack takes its width from the first row. Measure each line before
// stretching its background to the widest visible line or the viewport.
private struct LineWidth: PreferenceKey {
    static let defaultValue: CGFloat = 0
    static func reduce(value: inout CGFloat, nextValue: () -> CGFloat) {
        value = max(value, nextValue())
    }
}

extension View {
    func codeLine(width: CGFloat, inset: CGFloat, fill: Color) -> some View {
        fixedSize()
            .padding(.horizontal, inset)
            .overlay {
                GeometryReader { proxy in
                    Color.clear.preference(key: LineWidth.self, value: proxy.size.width)
                }
                .allowsHitTesting(false)
            }
            .frame(minWidth: width, alignment: .leading)
            .padding(.vertical, Spacing.xxs)
            .background(fill)
    }
}
