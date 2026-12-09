import SwiftUI
import CoreText

public enum Spacing {
    public static let xxs: CGFloat = 2
    public static let xs: CGFloat = 4
    public static let sm: CGFloat = 8
    public static let md: CGFloat = 12
    public static let lg: CGFloat = 16
    public static let xl: CGFloat = 20
    public static let xxl: CGFloat = 24
    public static let xxxl: CGFloat = 32
}

public enum HitTarget {
    public static let minimum: CGFloat = 24
    public static let comfortable: CGFloat = 32
    public static let touch: CGFloat = 44
    /// A button's or a row's height on this platform.
    #if os(iOS)
    public static let control: CGFloat = touch
    #else
    public static let control: CGFloat = minimum
    #endif
}

public enum ZIndex {
    public static let base: Double = 0
    public static let dropdown: Double = 100
    public static let modal: Double = 200
    public static let toast: Double = 300
    public static let tooltip: Double = 400
}

public enum CornerRadius {
    /// Buttons, fields, chips.
    public static let control: CGFloat = 3
    /// Rows and their selection.
    public static let row: CGFloat = 2
    public static let container: CGFloat = 4
    public static let pane: CGFloat = 6
    /// Popovers, palettes, sheets.
    public static let floating: CGFloat = 8
}

public enum Mark {
    public static let hairline: CGFloat = 1
    public static let spine: CGFloat = 2
    /// The bottom edge of a keycap.
    public static let keycapBase: CGFloat = 2
    public static let tick = CGSize(width: 2, height: 8)
}

public enum InterfaceDensity: String, CaseIterable, Sendable {
    case compact, comfortable

    public static let columnMax: CGFloat = 720
    static let composerWritingHeight: CGFloat = 40
    public var title: String { rawValue.capitalized }
    public var stripHeight: CGFloat { self == .compact ? 32 : 38 }
    public var columnInset: CGFloat { self == .compact ? Spacing.lg : Spacing.xl }
    public var textInset: CGFloat { self == .compact ? Spacing.md : 14 }
    public var turnGap: CGFloat { self == .compact ? Spacing.sm : Spacing.md }
    public var requestPadV: CGFloat { self == .compact ? Spacing.xs : 7 }
    public var controlHeight: CGFloat { self == .compact ? HitTarget.minimum : 28 }
    public var rowHeight: CGFloat { self == .compact ? 24 : 32 }
    public var slipHeight: CGFloat { self == .compact ? 20 : 26 }
}

public extension EnvironmentValues {
    @Entry var interfaceDensity: InterfaceDensity = .compact
}

public extension UserDefaults {
    static let interfaceDensityKey = "interfaceDensity"
}

public extension View {
    /// A keycap's bottom edge.
    func keycapBase(_ color: Color) -> some View {
        overlay(alignment: .bottom) {
            Rectangle().fill(color).frame(height: Mark.keycapBase).allowsHitTesting(false)
        }
    }

    func tabSelection(_ selected: Bool, palette: LoopflowPalette) -> some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.control)
        return foregroundStyle(selected ? palette.text : palette.textSecondary)
            .background(selected ? palette.selectionFill : .clear)
            .overlay(alignment: .bottom) {
                if selected { Rectangle().fill(palette.selectionEdge).frame(height: Mark.spine) }
            }
            .clipShape(shape)
            .contentShape(shape)
    }

    func readingColumn(_ density: InterfaceDensity) -> some View {
        padding(.horizontal, density.columnInset)
            .frame(maxWidth: InterfaceDensity.columnMax)
            .frame(maxWidth: .infinity)
    }

    func persistedInterfaceDensity() -> some View {
        modifier(PersistedInterfaceDensity())
    }
}

private struct PersistedInterfaceDensity: ViewModifier {
    @AppStorage(UserDefaults.interfaceDensityKey) private var density = InterfaceDensity.compact

    func body(content: Content) -> some View {
        content.environment(\.interfaceDensity, density)
    }
}

/// Bundled faces (see `AppFontRegistration`): Old Standard TT Regular, Atkinson
/// Hyperlegible Next Regular / Italic / SemiBold / SemiBold Italic, Spline Sans
/// Mono Regular / Bold / Italic / Bold Italic. Request only those; any other
/// weight is synthesized by CoreText and renders heavier than the design.
///
/// The ramp (DESIGN.md), serif on two steps and applied only with `.serif(_:)`.
/// The step names are the same on each platform; iPhone steps follow Dynamic Type.
///
/// | step        | face                | Mac | iPhone |
/// |-------------|---------------------|-----|--------|
/// | display     | Old Standard        | 34  | 34     |
/// | title       | Old Standard        | 26  | 26     |
/// | lede        | Atkinson 600        | 17  | 20     |
/// | paneTitle   | Atkinson 600        | 15  | 17     |
/// | text        | Atkinson 400        | 13  | 17     |
/// | textStrong  | Atkinson 600        | 13  | 17     |
/// | meta        | Atkinson 400        | 11  | 13     |
/// | mono        | Spline Sans Mono    | 12  | 14     |
/// | terminal    | Spline Sans Mono    | 13  | 12     |
public enum Typography {
    public static let serifFamily = "Old Standard TT"
    public static let sansFamily = "Atkinson Hyperlegible Next"
    public static let monoFamily = "Spline Sans Mono"

    // Select bundled faces by PostScript name; family/weight matching can choose
    // an account-installed face that is unavailable inside the app sandbox.
    // AppKit and UIKit fields name them too.
    public static let serifFace = "OldStandardTT-Regular"
    public static let sansFace = "AtkinsonHyperlegibleNext-Regular"
    public static let sansStrongFace = "AtkinsonHyperlegibleNext-SemiBold"
    public static let monoFace = "SplineSansMono-Regular"

    /// A document's first heading; the text typed in New Task.
    public static let lede = rampFont(sansStrongFace, mac: 17, iPhone: 20, .title3)
    /// Everything else.
    public static let text = rampFont(sansFace, mac: textSize, iPhone: iPhoneTextSize, .body)
    /// The selected row's title.
    public static let textStrong = rampFont(sansStrongFace, mac: textSize, iPhone: iPhoneTextSize, .body)
    public static let paneTitleSize: CGFloat = 15
    /// Counts, times, secondary facts.
    public static let meta = rampFont(sansFace, mac: metaSize, iPhone: 13, .footnote)
    public static let metaSize: CGFloat = 11
    /// Keycaps and telemetry numerals.
    public static let metaMono = rampFont(monoFace, mac: metaSize, iPhone: 13, .footnote)
    /// Inline IDs, paths, commands.
    public static let monoSize: CGFloat = 12
    public static let mono = rampFont(monoFace, mac: monoSize, iPhone: 14, .subheadline)
    /// The Mac text step in points for AppKit fields.
    public static let textSize: CGFloat = 13
    /// The iPhone body step before Dynamic Type scaling in UIKit fields.
    static let iPhoneTextSize: CGFloat = 17
    /// Ghostty's `font-size` default; the person's configuration replaces it on the Mac.
    #if os(iOS)
    public static let terminalSize: CGFloat = 12
    #else
    public static let terminalSize: CGFloat = 13
    #endif
}

/// A sans or mono step: fixed on the Mac, following Dynamic Type's `style` on iPhone.
private func rampFont(_ face: String, mac: CGFloat, iPhone: CGFloat, _ style: Font.TextStyle) -> Font {
    #if os(iOS)
    .custom(face, size: iPhone, relativeTo: style)
    #else
    if let font = AppFontRegistration.font(face, size: mac) { return Font(font) }
    return .system(size: mac, weight: face == Typography.sansStrongFace ? .semibold : .regular,
                   design: face == Typography.monoFace ? .monospaced : .default)
    #endif
}

public struct TypographyScale: Equatable, Sendable {
    public static let contentSizeKey = "contentSize"
    public static let codeSizeKey = "codeSize"
    public static let contentRange = 11...20
    public static let codeRange = 11...18
    public static let defaultContentSize = 13
    public static let defaultCodeSize = 12

    public let contentSize: Int
    public let codeSize: Int

    public init(contentSize: Int = Self.defaultContentSize, codeSize: Int = Self.defaultCodeSize) {
        self.contentSize = min(max(contentSize, Self.contentRange.lowerBound), Self.contentRange.upperBound)
        self.codeSize = min(max(codeSize, Self.codeRange.lowerBound), Self.codeRange.upperBound)
    }

    public var paneTitleSize: CGFloat { max(Typography.paneTitleSize, CGFloat(contentSize + 2)) }
    public var paneTitle: Font {
        rampFont(Typography.sansStrongFace, mac: paneTitleSize, iPhone: 17, .headline)
    }
    public var paneTitleTracking: CGFloat { -0.01 * paneTitleSize }
    public var content: Font {
        rampFont(Typography.sansFace, mac: CGFloat(contentSize), iPhone: Typography.iPhoneTextSize, .body)
    }
    public var contentStrong: Font {
        rampFont(Typography.sansStrongFace, mac: CGFloat(contentSize), iPhone: Typography.iPhoneTextSize, .body)
    }
    public var heading: Font {
        rampFont(Typography.sansStrongFace, mac: max(17, paneTitleSize), iPhone: 20, .title3)
    }
    public var code: Font {
        rampFont(Typography.monoFace, mac: CGFloat(codeSize), iPhone: 14, .subheadline)
    }
}

public extension EnvironmentValues {
    @Entry var typographyScale = TypographyScale()
}

private struct PersistedTypographyScale: ViewModifier {
    @AppStorage(TypographyScale.contentSizeKey) private var contentSize = TypographyScale.defaultContentSize
    @AppStorage(TypographyScale.codeSizeKey) private var codeSize = TypographyScale.defaultCodeSize

    func body(content: Content) -> some View {
        content.environment(\.typographyScale, TypographyScale(contentSize: contentSize, codeSize: codeSize))
    }
}

private struct ScaledDesktopFont: ViewModifier {
    @Environment(\.typographyScale) private var scale
    let key: KeyPath<TypographyScale, Font>

    func body(content: Content) -> some View { content.font(scale[keyPath: key]) }
}

private struct ScaledPaneTitle: ViewModifier {
    @Environment(\.typographyScale) private var scale

    func body(content: Content) -> some View {
        content.font(scale.paneTitle).tracking(scale.paneTitleTracking)
    }
}

public extension View {
    func scaledPaneTitle() -> some View { modifier(ScaledPaneTitle()) }
    func persistedTypographyScale() -> some View { modifier(PersistedTypographyScale()) }
    func contentFont() -> some View { modifier(ScaledDesktopFont(key: \.content)) }
    func contentStrongFont() -> some View { modifier(ScaledDesktopFont(key: \.contentStrong)) }
    func contentHeadingFont() -> some View { modifier(ScaledDesktopFont(key: \.heading)) }
    func codeFont() -> some View { modifier(ScaledDesktopFont(key: \.code)) }
}

/// The two serif steps. They are not `Font` values: serif is set only through
/// `.serif(_:)`, which applies the face with common ligatures off ("fl" stays two
/// letters in "Loopflow") and its −3% tracking together.
public enum SerifStep: Sendable {
    /// Wave name, "What do you want?".
    case display
    /// Task title in the Brief, dashboard name, state titles.
    case title

    public var size: CGFloat {
        switch self {
        case .display: 34
        case .title: 26
        }
    }

    var textStyle: Font.TextStyle {
        switch self {
        case .display: .largeTitle
        case .title: .title
        }
    }
}

public extension View {
    /// The serif face at a ramp step, ligatures off and tracked −3%.
    func serif(_ step: SerifStep) -> some View {
        modifier(Serif(step))
    }
}

private struct Serif: ViewModifier {
    let step: SerifStep
    /// Dynamic Type's factor for the step; 1 on the Mac, which has none.
    @ScaledMetric private var scale: CGFloat

    init(_ step: SerifStep) {
        self.step = step
        _scale = ScaledMetric(wrappedValue: 1, relativeTo: step.textStyle)
    }

    func body(content: Content) -> some View {
        let size = step.size * scale
        let font = AppFontRegistration.font(Typography.serifFace, size: size, commonLigaturesOff: true)
        content.font(font.map { Font($0) } ?? .system(size: size, design: .serif)).tracking(-0.03 * size)
    }
}

/// Motion tokens. Reduce-motion zeroes every one of them.
public enum DesignAnimation {
    /// Hover, chip and disclosure chevrons: 100 ms.
    public static func fast(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeOut(duration: 0.1)
    }

    /// Panel open, row selection, pane focus dim: 160 ms.
    public static func standard(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeInOut(duration: 0.16)
    }

    /// Sidebar collapse and split creation: 240 ms.
    public static func panel(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .easeInOut(duration: 0.24)
    }

    /// Pane reorder only.
    public static func spring(_ reduceMotion: Bool) -> Animation? {
        reduceMotion ? nil : .spring(response: 0.3, dampingFraction: 0.7)
    }
}

public extension View {
    func accessibleButton(_ label: String, hint: String? = nil) -> some View {
        self
            .accessibilityLabel(label)
            .accessibilityHint(hint ?? "")
            .accessibilityAddTraits(.isButton)
    }

    func accessibleToggle(_ label: String, isOn: Bool) -> some View {
        self
            .accessibilityLabel(label)
            .accessibilityValue(isOn ? "On" : "Off")
            .accessibilityAddTraits(.isButton)
    }

    func minHitTarget() -> some View {
        frame(minWidth: HitTarget.minimum, minHeight: HitTarget.minimum)
    }

    func keyboardFocusRing(_ isFocused: Bool, cornerRadius: CGFloat = CornerRadius.row) -> some View {
        modifier(KeyboardFocusRing(isFocused: isFocused, cornerRadius: cornerRadius))
    }
}

private struct KeyboardFocusRing: ViewModifier {
    let isFocused: Bool
    let cornerRadius: CGFloat
    @Environment(\.palette) private var palette

    func body(content: Content) -> some View {
        content.overlay {
            RoundedRectangle(cornerRadius: cornerRadius)
                .strokeBorder(palette.keyboardFocus, lineWidth: 2)
                .padding(-Spacing.xs)
                .opacity(isFocused ? 1 : 0)
                .allowsHitTesting(false)
        }
    }
}

