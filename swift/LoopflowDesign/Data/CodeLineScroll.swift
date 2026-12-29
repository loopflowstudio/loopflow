import SwiftUI

struct CodeLineScroll<Row: View>: View {
    let indices: Range<Int>
    let cursor: Int?
    let horizontalInset: CGFloat
    var verticalInset: CGFloat = 0
    var select: ((Int) -> Void)?
    let row: (Int) -> (content: Row, fill: Color)
    @State private var contentWidth: CGFloat = 0

    var body: some View {
        GeometryReader { viewport in
            let width = max(viewport.size.width, contentWidth)
            ScrollViewReader { proxy in
                ScrollView([.vertical, .horizontal]) {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(indices, id: \.self) { index in
                            line(at: index, width: width)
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

    @ViewBuilder private func line(at index: Int, width: CGFloat) -> some View {
        let (content, fill) = row(index)
        let line = content.fixedSize()
            .padding(.horizontal, horizontalInset)
            .overlay {
                GeometryReader { proxy in
                    Color.clear.preference(key: LineWidth.self, value: proxy.size.width)
                }
                .allowsHitTesting(false)
            }
            .frame(minWidth: width, alignment: .leading)
            .padding(.vertical, Spacing.xxs)
            .background(fill)
        if let select {
            line.contentShape(Rectangle()).onTapGesture { select(index) }
        } else {
            line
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
