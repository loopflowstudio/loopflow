import SwiftUI

/// One full-size stage beside a scrolling list, or under a horizontal shelf.
public struct StudioLayout<Item: Identifiable, Stage: View, Card: View, Footer: View>: View {
    private let items: [Item]
    private let stage: Stage
    private let card: (Item) -> Card
    private let footer: Footer
    @Environment(\.interfaceDensity) private var density

    public init(_ items: [Item], @ViewBuilder stage: () -> Stage,
                @ViewBuilder card: @escaping (Item) -> Card, @ViewBuilder footer: () -> Footer) {
        self.items = items
        self.stage = stage()
        self.card = card
        self.footer = footer()
    }

    public var body: some View {
        GeometryReader { proxy in
            let narrow = proxy.size.width < CanvasLayout.splitWidth
            let split = narrow
                ? AnyLayout(VStackLayout(spacing: Spacing.gutter))
                : AnyLayout(HStackLayout(alignment: .top, spacing: Spacing.gutter))
            split {
                if narrow && !items.isEmpty {
                    let width = (proxy.size.width - 2 * Spacing.gutter) / 3
                    ScrollView(.horizontal) {
                        HStack(alignment: .top, spacing: Spacing.gutter) {
                            ForEach(items) { item in card(item).frame(width: width) }
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
                Pane(isFocused: true) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: Spacing.xl) {
                            stage
                            if narrow { footer }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(density.columnInset)
                    }
                }
                if !narrow {
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: Spacing.gutter) {
                            ForEach(items, content: card)
                            footer.padding(density.textInset)
                        }
                    }
                    .frame(width: 340)
                }
            }
            .environment(\.studioNarrow, narrow)
        }
    }
}

private extension EnvironmentValues {
    @Entry var studioNarrow = false
}

public struct StudioColumns<Leading: View, Trailing: View>: View {
    private let leading: Leading
    private let trailing: Trailing
    @Environment(\.studioNarrow) private var narrow

    public init(@ViewBuilder leading: () -> Leading, @ViewBuilder trailing: () -> Trailing) {
        self.leading = leading()
        self.trailing = trailing()
    }

    public var body: some View {
        let layout = narrow
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: Spacing.xl))
            : AnyLayout(HStackLayout(alignment: .top, spacing: Spacing.xxl))
        layout {
            leading.frame(maxWidth: .infinity, alignment: .leading)
            trailing.frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

public struct StudioSection<Content: View>: View {
    private let title: String
    private let content: Content
    @Environment(\.palette) private var palette

    public init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            SectionHeading(title)
            palette.border.frame(height: Mark.hairline)
            content
        }
    }
}
