import SwiftUI

/// The one button: as tall as the platform's control (24 pt on the Mac, 44 pt
/// on iPhone), `text`, radius `control`. Neutral by default; `.quiet` for subtle
/// inline/toolbar actions; one `.accent` per surface for what the surface is for;
/// `.success` for completing work; `.destructive` for an action that ends the work.
/// On iPhone the accent button fills the width it is offered.
public struct LoopflowButtonStyle: ButtonStyle {
    public enum Role: Sendable { case neutral, quiet, accent, success, destructive }

    let role: Role
    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.paneHeaderControls) private var paneHeaderControls
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.isFocused) private var focused
    @State private var hovering = false

    public init(_ role: Role = .neutral) { self.role = role }

    #if os(iOS)
    private static let accentFills = true
    private var height: CGFloat { HitTarget.control }
    #else
    private static let accentFills = false
    private var height: CGFloat { density.controlHeight }
    #endif

    public func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        let inHeader = paneHeaderControls && role == .quiet
        return configuration.label
            .font(role == .accent || role == .success ? Typography.textStrong : (role == .quiet ? Typography.meta : Typography.text))
            .foregroundStyle(ink)
            .lineLimit(1)
            .padding(.horizontal, Spacing.sm)
            .frame(maxWidth: role == .accent && Self.accentFills ? .infinity : nil,
                   minHeight: inHeader ? HitTarget.paneControl : height)
            .background(shape.fill(fill(pressed: configuration.isPressed)))
            .overlay(shape.strokeBorder(stroke, lineWidth: role == .quiet ? 0 : Mark.hairline))
            .frame(minHeight: inHeader ? HitTarget.control : nil)
            .contentShape(shape)
            .onHover { hovering = $0 }
            .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
    }

    private var ink: Color {
        guard isEnabled else { return palette.textTertiary }
        return switch role {
        case .neutral: palette.text
        case .quiet: hovering ? palette.text : palette.textSecondary
        case .accent: palette.accentText
        case .success: palette.definition.successTone.inkRGB.contrastingText.color
        case .destructive: palette.failure
        }
    }

    private var stroke: Color {
        guard isEnabled else { return role == .quiet ? .clear : palette.border }
        return switch role {
        case .neutral: palette.borderStrong
        case .quiet: .clear
        case .accent: palette.accent
        case .success: palette.success
        case .destructive: palette.failure
        }
    }

    static func neutralFill(in palette: PaletteDefinition, hovering: Bool, pressed: Bool) -> ThemeRGB {
        if pressed { return palette.surfaceElement }
        return hovering ? palette.surfaceMuted : palette.surface
    }

    private func fill(pressed: Bool) -> Color {
        guard isEnabled else { return .clear }
        if role == .quiet { return pressed ? palette.selectionFill : (hovering ? palette.hoverFill : .clear) }
        if role == .accent { return pressed ? palette.accentPressed : (hovering ? palette.accentHover : palette.accent) }
        if role == .success {
            let base = palette.definition.successTone.inkRGB
            let shift = ThemeRGB(base.contrastingText.hex ^ 0xFFFFFF)
            if pressed { return base.mixed(with: shift, amount: 0.16).color }
            if hovering { return base.mixed(with: shift, amount: 0.08).color }
            return base.color
        }
        return Self.neutralFill(in: palette.definition, hovering: hovering, pressed: pressed).color
    }
}
