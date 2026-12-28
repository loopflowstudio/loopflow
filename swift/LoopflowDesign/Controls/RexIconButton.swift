import SwiftUI

public struct RexIconButton: View {
    private let symbol: String
    private let title: String
    private let action: () -> Void
    @Environment(\.palette) private var palette
    @Environment(\.isEnabled) private var enabled
    @Environment(\.isFocused) private var focused
    @State private var hovering = false

    public init(_ symbol: String, _ title: String, action: @escaping () -> Void) {
        self.symbol = symbol
        self.title = title
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 13))
                .foregroundStyle(!enabled ? palette.textTertiary : hovering ? palette.text : palette.textSecondary)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .background(enabled && hovering ? palette.hoverFill : .clear,
                            in: RoundedRectangle(cornerRadius: CornerRadius.control))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .overlay {
            if !enabled {
                // Keep a second click on a just-disabled action from opening the row.
                Color.clear
                    .contentShape(Rectangle())
                    .onTapGesture {}
                    .environment(\.isEnabled, true)
                    .accessibilityHidden(true)
            }
        }
        .onHover { hovering = $0 }
        .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
        .accessibilityLabel(title)
        .help(title)
    }
}
