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
    public var workingTone: ThemeTone
    public var warningTone: ThemeTone
    public var availableTone: ThemeTone
    public var failureTone: ThemeTone
    public var successTone: ThemeTone
    public var stoppedTone: ThemeTone
    public var diffAdded: ThemeRGB
    public var diffRemoved: ThemeRGB
}

public struct ThemePaint: Equatable, Sendable {
    public var rgb: ThemeRGB
    public var opacity: Double
    public var color: Color { rgb.color.opacity(opacity) }

    func over(_ ground: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: rgb, amount: opacity)
    }
}

public struct ThemeTone: Equatable, Sendable {
    public var inkRGB: ThemeRGB
    public var fillRGB: ThemeRGB
    public var ink: Color { inkRGB.color }
    public var fill: Color { fillRGB.color }
    public var stroke: Color { ink }
    public var text: Color { ink }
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
    public var desk: Color { definition.desk.color }
    public var stage: Color { definition.stage.color }
    public var stageUnfocused: Color { definition.stageUnfocused.color }
    public var paneFocusedBorder: Color { definition.stage == definition.desk ? borderActive : stageEdge }
    public var stageEdge: Color { text.opacity(isDark ? 0.16 : 0.20) }
    public var commandBarBase: Color { text.opacity(PaletteDefinition.wellOpacity) }
    public var requestTint: Color { text.opacity(PaletteDefinition.requestOpacity) }
    public var codeWell: Color { commandBarBase }
    public var background: Color { definition.background.color }
    public var surface: Color { definition.surface.color }
    public var surfaceMuted: Color { definition.surfaceMuted.color }
    public var surfaceElement: Color { definition.surfaceElement.color }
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
    public var shadow: Color { definition.shadow.color }
    public var workingTone: ThemeTone { definition.workingTone }
    public var warningTone: ThemeTone { definition.warningTone }
    public var availableTone: ThemeTone { definition.availableTone }
    public var failureTone: ThemeTone { definition.failureTone }
    public var successTone: ThemeTone { definition.successTone }
    public var stoppedTone: ThemeTone { definition.stoppedTone }
    public var diffAdded: DiffHighlight { DiffHighlight(word: definition.diffAdded.color) }
    public var diffRemoved: DiffHighlight { DiffHighlight(word: definition.diffRemoved.color) }
    public var working: Color { workingTone.ink }
    public var warning: Color { warningTone.ink }
    /// A conversation available for you to work in; never a warning.
    public var available: Color { availableTone.ink }
    public var failure: Color { failureTone.ink }
    public var success: Color { successTone.ink }
    public var selectionFill: Color { definition.selectionFill.color }
    public var hoverFill: Color { selectionFill.opacity(0.5) }
    public var selectionEdge: Color { text }
    public var keyboardFocus: Color { accentInk }
    public var linkInk: Color { definition.linkInk.color }
    public var linkHover: Color { text }
    public var actionInk: Color { textSecondary }
    public var actionHover: Color { surfaceElement }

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
    /// The ground inside a code well painted over the stage, including expanded Chat diffs.
    public var stageWell: ThemeRGB { well(on: stage) }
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

    private var mobileTextSelectionGrounds: [(name: String, rgb: ThemeRGB)] {
        [("background", background), ("surface", surface),
         ("stage code well", stageWell), ("background code well", well(on: background))]
    }

    func mobileTextSelection(on ground: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: textSelectionTint(on: ground), amount: mobileSelectionOpacity)
    }

    static func insetGrounds(stage: ThemeRGB, text: ThemeRGB) -> [(name: String, rgb: ThemeRGB)] {
        [
            ("code well", stage.mixed(with: text, amount: wellOpacity)),
            ("request tint", stage.mixed(with: text, amount: requestOpacity)),
        ]
    }

    private var textSelectionGrounds: [(name: String, rgb: ThemeRGB)] {
        [
            ("desk", desk),
            ("stage", stage),
            ("unfocused stage", stageUnfocused),
            ("surface", surface),
        ] + Self.insetGrounds(stage: stage, text: text)
    }

    private var textSelectionTints: [(name: String, rgb: ThemeRGB)] {
        var tints = [("added word", diffAdded), ("removed word", diffRemoved)]
        for (name, base) in [("stage", stage), ("unfocused stage", stageUnfocused)] {
            tints.append(("added line on \(name)", base.mixed(with: diffAdded, amount: DiffHighlight.lineOpacity)))
            tints.append(("removed line on \(name)", base.mixed(with: diffRemoved, amount: DiffHighlight.lineOpacity)))
            tints.append(("note line on \(name)", base.mixed(with: accentInk, amount: Self.selectedLineOpacity)))
            tints.append(("cursor row on \(name)", selectionFill.over(base)))
        }
        return tints
    }

    var selectedTextBackgrounds: [ThemeRGB] {
        let paint = textSelectionPaint
        return (textSelectionGrounds + textSelectionTints).map { paint.over($0.rgb) }
    }

    var textSelectionContrasts: [(label: String, ink: ThemeRGB, base: ThemeRGB, ratio: Double)] {
        var checks: [(String, ThemeRGB, ThemeRGB, Double)] = []
        let paint = textSelectionPaint
        for (grounds, visibility) in [(textSelectionGrounds, 1.25), (textSelectionTints, 1.2)] {
            for (name, ground) in grounds {
                let selected = paint.over(ground)
                checks.append(("text selection on \(name)", selected, ground, visibility))
                checks.append(("selected text on \(name)", textSelectionInk, selected, 4.5))
            }
        }
        for (name, ground) in mobileTextSelectionGrounds {
            checks.append(("Mobile text selection on \(name)", mobileTextSelection(on: ground), ground, 1.25))
        }
        return checks
    }

    static let selectedLineOpacity = 0.24
    static let wellOpacity = 0.05
    static let requestOpacity = 0.085

    static func selectionOpacity(dark: Bool) -> Double { dark ? 0.12 : 0.13 }

    func well(on ground: ThemeRGB) -> ThemeRGB {
        Self.well(on: ground, text: text)
    }

    private static func well(on ground: ThemeRGB, text: ThemeRGB) -> ThemeRGB {
        ground.mixed(with: text, amount: wellOpacity)
    }

    static func selectedDiffLines(stage: ThemeRGB, desk: ThemeRGB, text: ThemeRGB, accentInk: ThemeRGB) -> [ThemeRGB] {
        let unfocused = stage.mixed(with: desk, amount: 0.5)
        let well = well(on: stage, text: text)
        return [stage, unfocused, well].map { $0.mixed(with: accentInk, amount: selectedLineOpacity) }
    }

    public var readabilityErrors: [String] {
        let surfaces = [desk, stage, stageUnfocused, background, surface, surfaceMuted, surfaceElement]
        let tones = [workingTone, warningTone, availableTone, failureTone, successTone, stoppedTone]
        var errors: [String] = []
        func check(_ label: String, _ ink: ThemeRGB, on base: ThemeRGB, ratio: Double = 4.5) {
            if ink.contrast(base) < ratio {
                errors.append("App \(label) requires \(ratio):1 contrast (\(ink.css) on \(base.css)).")
            }
        }
        let opacity = min(1, max(0, selectionFill.opacity))
        for base in Set(surfaces).sorted(by: { $0.hex < $1.hex }) {
            for ink in [text, textSecondary, textTertiary, emphasisInk, accentInk, workingTone.inkRGB,
                        warningTone.inkRGB, availableTone.inkRGB, failureTone.inkRGB, successTone.inkRGB] {
                check("text", ink, on: base)
            }
        }
        for base in [desk, stage, stageUnfocused] {
            check("link text", linkInk, on: base)
            let selected = base.mixed(with: selectionFill.rgb, amount: opacity)
            check("selected row text", text, on: selected)
            check("selected row secondary text", textSecondary, on: selected)
            for tone in tones {
                check("selected status glyph", tone.inkRGB, on: selected, ratio: 3)
            }
        }
        for (_, ground) in Self.insetGrounds(stage: stage, text: text) {
            check("inset text", textTertiary, on: ground)
        }
        for (label, ink, base, ratio) in textSelectionContrasts {
            check(label, ink, on: base, ratio: ratio)
        }
        check("button text", accentText, on: accent)
        check("hover button text", accentText, on: accentHover)
        check("pressed button text", accentText, on: accentPressed)
        for tone in tones {
            check("status text", tone.inkRGB, on: tone.fillRGB)
        }
        for line in Self.selectedDiffLines(stage: stage, desk: desk, text: text, accentInk: accentInk) {
            check("selected diff line text", text, on: line)
        }
        for (name, fill) in [("Added", diffAdded), ("Removed", diffRemoved)] {
            if text.contrast(fill) < 4.5 || textSecondary.contrast(fill) < 4.5 {
                errors.append("App diff text requires 4.5:1 contrast on \(name) (\(fill.css)).")
            }
        }
        if !(0...1).contains(selectionFill.opacity) {
            errors.append("App paint opacity must be between 0 and 1.")
        }
        return errors
    }
}
