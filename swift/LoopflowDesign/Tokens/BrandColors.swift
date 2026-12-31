import SwiftUI

/// A complete theme record. Every field is required when decoding; no view defaults.
public struct PaletteDefinition: Equatable, Sendable {
    public var isDark: Bool
    public var desk: ThemeRGB
    public var background: ThemeRGB
    public var surface: ThemeRGB
    public var surfaceMuted: ThemeRGB
    public var surfaceElement: ThemeRGB
    public var border: ThemeRGB
    public var borderStrong: ThemeRGB
    public var borderActive: ThemeRGB
    public var text: ThemeRGB
    public var textSecondary: ThemeRGB
    public var textTertiary: ThemeRGB
    public var linkInk: ThemeRGB
    public var accent: ThemeRGB
    public var accentHover: ThemeRGB
    public var accentPressed: ThemeRGB
    public var accentInk: ThemeRGB
    public var accentText: ThemeRGB
    public var emphasisInk: ThemeRGB
    public var textSelectionFill: ThemeRGB
    public var textSelectionInk: ThemeRGB
    public var shadow: ThemeRGB
    public var selectionFill: ThemePaint
    public var warningInk: ThemeRGB
    public var failureInk: ThemeRGB
    public var successInk: ThemeRGB
    public var diffAdded: ThemeRGB
    public var diffRemoved: ThemeRGB
}

typealias NamedGround = (name: String, rgb: ThemeRGB)

private extension [NamedGround] {
    func mergedByColor() -> [NamedGround] {
        var groups: [NamedGround] = []
        for ground in self {
            if let index = groups.firstIndex(where: { $0.rgb == ground.rgb }) {
                groups[index].name += ", \(ground.name)"
            } else {
                groups.append(ground)
            }
        }
        return groups
    }
}

public struct ThemePaint: Equatable, Sendable {
    public var rgb: ThemeRGB
    public var opacity: Double
    public var color: Color { rgb.color.opacity(opacity) }

    func over(_ ground: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: rgb, amount: min(1, max(0, opacity)))
    }

    fileprivate func over(_ grounds: [NamedGround]) -> [NamedGround] {
        grounds.map { name, base in (name, over(base)) }
    }
}

public struct DiffHighlight: Sendable {
    public let word: Color
    static let lineOpacity = 0.45
    public var line: Color { word.opacity(Self.lineOpacity) }
}

/// SwiftUI projection of a complete theme. Aliases deliberately share one role.
public struct LoopflowPalette: Sendable {
    public let definition: PaletteDefinition
    public init(_ definition: PaletteDefinition) { self.definition = definition }
    public var isDark: Bool { definition.isDark }
    public var paneFocusedBorder: Color { definition.stage == definition.desk ? borderActive : stageEdge }
    public var stageEdge: Color { text.opacity(isDark ? 0.16 : 0.20) }
    public var requestTint: Color { text.opacity(PaletteDefinition.requestOpacity) }
    var codeWell: Color { definition.codeWell.color }
    public var border: Color { definition.border.color }
    public var borderStrong: Color { definition.borderStrong.color }
    public var borderActive: Color { definition.borderActive.color }
    public var text: Color { definition.text.color }
    public var textSecondary: Color { definition.textSecondary.color }
    public var textTertiary: Color { definition.textTertiary.color }
    public var accent: Color { definition.accent.color }
    public var accentHover: Color { definition.accentHover.color }
    public var accentPressed: Color { definition.accentPressed.color }
    public var accentInk: Color { definition.accentInk.color }
    public var accentText: Color { definition.accentText.color }
    public var emphasisInk: Color { definition.emphasisInk.color }
    public var shadow: Color { definition.shadow.color.opacity(isDark ? 0.22 : 0.12) }
    public var diffAdded: DiffHighlight { DiffHighlight(word: definition.diffAdded.color) }
    public var diffRemoved: DiffHighlight { DiffHighlight(word: definition.diffRemoved.color) }
    public var warning: Color { definition.warningInk.color }
    public var failure: Color { definition.failureInk.color }
    public var success: Color { definition.successInk.color }
    public var selectionFill: Color { definition.selectionFill.color }
    public var hoverFill: Color { selectionFill.opacity(0.5) }
    public var selectionEdge: Color { text }
    public var keyboardFocus: Color { accentInk }
    public var inlineCodeFill: Color { codeWell }
    public var findMatch: Color { keyboardFocus.opacity(0.45) }
    public var linkInk: Color { definition.linkInk.color }
    public var linkHover: Color { text }
    public var actionInk: Color { textSecondary }

    /// iOS WebKit ignores ::selection and blends at 20% in both appearances.
    public static func reviewPageSelectionTint(for scheme: ColorScheme) -> Color {
        let page = (scheme == .dark ? dark : light).definition
        let channels = page.background.mixedChannels(with: page.textSelectionFill, amount: 1 / 0.20)
        return Color(.sRGB, red: channels[0], green: channels[1], blue: channels[2])
    }

    public static var light: Self { ThemeDefinition.light.palette }
    public static var dark: Self { ThemeDefinition.dark.palette }
}

public struct PaletteKey: EnvironmentKey {
    public static let defaultValue = LoopflowPalette.light
}

public extension EnvironmentValues {
    var palette: LoopflowPalette {
        get { self[PaletteKey.self] }
        set { self[PaletteKey.self] = newValue }
    }
}

extension PaletteDefinition {
    public var stage: ThemeRGB { isDark ? background : surface }
    public var stageUnfocused: ThemeRGB { stage.mixed(with: desk, amount: 0.5) }

    /// Keep as much of the underlying color as possible. Each channel bounds
    /// how far we can extrapolate from the stage through the requested fill.
    public var textSelectionPaint: ThemePaint {
        var alpha = 0.0
        for (base, fill) in zip(stage.channels, textSelectionFill.channels) {
            if fill < base { alpha = max(alpha, (base - fill) / base) }
            if fill > base { alpha = max(alpha, (fill - base) / (1 - base)) }
        }
        let rgb = alpha == 0 ? stage : stage.mixed(with: textSelectionFill, amount: 1 / alpha)
        return ThemePaint(rgb: rgb, opacity: alpha)
    }

    private var mobileSelectionOpacity: Double { isDark ? 0.35 : 0.20 }

    /// UIKit overlays its tint at 35% in dark appearance and 20% in light.
    /// Extrapolate from the ground through the desired fill, clipping unreachable channels.
    func textSelectionTint(on ground: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: textSelectionFill, amount: 1 / mobileSelectionOpacity)
    }

    private func namedGrounds(_ grounds: [Ground]) -> [NamedGround] {
        grounds.map { ($0.name, self[$0]) }
    }

    private var mobileTextSelectionGrounds: [NamedGround] {
        namedGrounds([.background, .surface]) + [
            ("stage code well", codeWell.over(stage)),
            ("background code well", codeWell.over(background)),
        ]
    }

    func mobileTextSelection(on ground: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: textSelectionTint(on: ground), amount: mobileSelectionOpacity)
    }

    static func insetGrounds(stage: ThemeRGB, text: ThemeRGB) -> [NamedGround] {
        [
            ("code well", codeWell(text: text).over(stage)),
            ("request tint", stage.mixed(with: text, amount: requestOpacity)),
        ]
    }

    private var textSelectionGrounds: [NamedGround] {
        namedGrounds([.desk, .stage, .stageUnfocused, .surface]) + Self.insetGrounds(stage: stage, text: text)
    }

    private var diffWords: [NamedGround] {
        [("added word", diffAdded), ("removed word", diffRemoved)]
    }

    private var textSelectionTints: [NamedGround] {
        let stages = namedGrounds([.stage, .stageUnfocused])
        let tints = [
            ("added line", ThemePaint(rgb: diffAdded, opacity: DiffHighlight.lineOpacity)),
            ("removed line", ThemePaint(rgb: diffRemoved, opacity: DiffHighlight.lineOpacity)),
            ("selected diff line", ThemePaint(rgb: accentInk, opacity: Self.selectedLineOpacity)),
            ("cursor row", selectionFill),
        ]
        return diffWords + tints.flatMap { label, paint in
            stages.map { name, base in ("\(label) on \(name)", paint.over(base)) }
        }
    }

    var selectedTextBackgrounds: [ThemeRGB] {
        let paint = textSelectionPaint
        return (textSelectionGrounds + textSelectionTints).map { paint.over($0.rgb) }
    }

    var textSelectionContrasts: [(label: String, ink: ThemeRGB, base: ThemeRGB, ratio: Double)] {
        var checks: [(String, ThemeRGB, ThemeRGB, Double)] = []
        let paint = textSelectionPaint
        let grounds = textSelectionGrounds
        let tints = textSelectionTints
        for (surfaces, visibility) in [(grounds, 1.25), (tints, 1.2)] {
            for (name, ground) in surfaces.mergedByColor() {
                checks.append(("text selection on \(name)", paint.over(ground), ground, visibility))
            }
        }
        for (name, selected) in paint.over(grounds + tints).mergedByColor() {
            checks.append(("selected text on \(name)", textSelectionInk, selected, 4.5))
        }
        for (name, ground) in mobileTextSelectionGrounds.mergedByColor() {
            checks.append(("Mobile text selection on \(name)", mobileTextSelection(on: ground), ground, 1.25))
        }
        return checks
    }

    static let selectedLineOpacity = 0.24
    static let requestOpacity = 0.085

    static func selectionOpacity(dark: Bool) -> Double { dark ? 0.12 : 0.13 }

    var codeWell: ThemePaint { Self.codeWell(text: text) }

    private static func codeWell(text: ThemeRGB) -> ThemePaint {
        ThemePaint(rgb: text, opacity: 0.05)
    }

    static func selectedDiffLines(
        stage: ThemeRGB, desk: ThemeRGB, text: ThemeRGB, accentInk: ThemeRGB
    ) -> [NamedGround] {
        let tint = ThemePaint(rgb: accentInk, opacity: selectedLineOpacity)
        return tint.over([
            (Ground.stage.name, stage),
            (Ground.stageUnfocused.name, stage.mixed(with: desk, amount: 0.5)),
            ("code well", codeWell(text: text).over(stage)),
        ])
    }

    public var readabilityErrors: [String] {
        var errors: [String] = []
        func check(_ label: String, _ ink: ThemeRGB, on base: ThemeRGB, ratio: Double = 4.5) {
            if let error = ink.contrastError("App \(label)", on: base, requires: ratio) {
                errors.append(error)
            }
        }
        func check(_ inks: [(String, ThemeRGB)], indicators: [(String, ThemeRGB)] = [], on grounds: [NamedGround]) {
            for (surfaces, base) in grounds.mergedByColor() {
                for (role, ink) in inks {
                    check("\(role) on \(surfaces)", ink, on: base)
                }
                for (role, ink) in indicators {
                    check("\(role) on \(surfaces)", ink, on: base, ratio: 3)
                }
            }
        }
        let textInks = [("text", text), ("secondary text", textSecondary)]
        let statusInks = [("warning ink", warningInk), ("error ink", failureInk), ("success ink", successInk)]
        check(textInks + [
            ("tertiary text", textTertiary),
            ("heading text", emphasisInk),
            ("action text", accentInk),
        ] + statusInks, on: namedGrounds(Ground.allCases))
        check([("link text", linkInk)], on: namedGrounds(Ground.link))

        let indicators = [("focus ring", accentInk)] + statusInks
        check(
            textInks.map { role, ink in ("selected row \(role)", ink) },
            indicators: indicators.map { role, ink in ("selected row \(role)", ink) },
            on: selectionFill.over(namedGrounds(Ground.selectedRow))
        )
        check([("tertiary text", textTertiary)], on: Self.insetGrounds(stage: stage, text: text))
        for (label, ink, base, ratio) in textSelectionContrasts {
            check(label, ink, on: base, ratio: ratio)
        }
        check("button text on button", accentText, on: accent)
        check("button text on button hover", accentText, on: accentHover)
        check("button text on button pressed", accentText, on: accentPressed)
        let lines = Self.selectedDiffLines(stage: stage, desk: desk, text: text, accentInk: accentInk)
        check([("selected diff line text", text)], on: lines)
        check(textInks, on: diffWords)
        if !(0...1).contains(selectionFill.opacity) {
            errors.append("App paint opacity must be between 0 and 1.")
        }
        return errors
    }
}
