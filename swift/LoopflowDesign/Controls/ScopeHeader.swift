import SwiftUI

public struct ScopeHeader<Status: View, Content: View>: View {
    let title: String
    let monogram: String?
    let selected: Bool
    @ViewBuilder let status: () -> Status
    @ViewBuilder let menu: () -> Content
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @State private var hovering = false

    public init(_ title: String, monogram: String? = nil, selected: Bool = false,
                @ViewBuilder status: @escaping () -> Status = { EmptyView() },
                @ViewBuilder menu: @escaping () -> Content) {
        self.title = title
        self.monogram = monogram
        self.selected = selected
        self.status = status
        self.menu = menu
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.row)
        Menu(content: menu) {
            HStack(spacing: Spacing.xs) {
                if let monogram {
                    Text(verbatim: monogram)
                        .font(Typography.meta.bold())
                        .frame(width: 18, height: 18)
                        .background(palette.surfaceElement, in: RoundedRectangle(cornerRadius: CornerRadius.control))
                        .accessibilityHidden(true)
                }
                Text(verbatim: title).font(Typography.textStrong).lineLimit(1)
                status()
                Spacer(minLength: 0)
                Image(systemName: "chevron.down")
                    .font(Typography.meta)
                    .foregroundStyle(palette.textSecondary)
            }
            .foregroundStyle(palette.text)
            .padding(.horizontal, Spacing.sm)
            .frame(minHeight: density.rowHeight)
            .background(selected ? palette.selectionFill : (hovering ? palette.hoverFill : .clear), in: shape)
            .contentShape(shape)
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(title)
    }
}
