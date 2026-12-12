import Foundation

/// Convert terminal colors into the complete app contract at the import boundary.
/// State selects semantic roles; ANSI values supply seeds, never activity.
public enum GhosttyThemeMapping {
    /// The bar a theme gets when it states none: the accent, mixed into the ground in
    /// dark themes, then moved away from its text until the second text level reads.
    public static func titlebar(accent: ThemeRGB, background: ThemeRGB, dark: Bool) -> ThemeRGB {
        let bar = dark ? accent.mixed(with: background, amount: 0.65) : accent
        let text = bar.contrastingText, end = ThemeRGB(text.hex ^ 0xFFFFFF)
        for step in 0...255 {
            let value = bar.mixed(with: end, amount: Double(step) / 255)
            let secondary = value.mixed(with: text, amount: PaletteDefinition.titlebarSecondaryOpacity)
            // The same 0.02 margin over 4.5 that `readable(on:)` keeps.
            if secondary.contrast(value) >= 4.52 { return value }
        }
        return end
    }

    static func desk(for stage: ThemeRGB) -> ThemeRGB {
        let black = ThemeRGB(0)
        for step in 0...255 {
            let candidate = stage.mixed(with: black, amount: Double(step) / 255)
            if stage.contrast(candidate) >= 1.17 { return candidate }
        }
        // A stage close to black has less than 1.17:1 of room beneath it.
        return black
    }

    public static func palette(_ terminal: TerminalPalette, appearance: Bool? = nil) -> PaletteDefinition {
        let textEnd = terminal.background.contrastingText
        let lightInk = textEnd.hex != 0
        let dark = appearance ?? lightInk
        let opacity = PaletteDefinition.selectionOpacity(dark: dark)
        let groundEnd = ThemeRGB(textEnd.hex ^ 0xFFFFFF)
        // Near middle gray there may be no readable ink on the derived overlays.
        // Move only the app ground far enough to make room for the full paint.
        let background = (0...255).lazy.map {
            terminal.background.mixed(with: groundEnd, amount: Double($0) / 255)
        }.first { ground in
            let stage = dark ? ground : ground.mixed(with: textEnd, amount: 0.025)
            return [stage, Self.desk(for: stage)].allSatisfy {
                textEnd.contrast($0.mixed(with: textEnd, amount: opacity)) >= 4.55
            }
        } ?? groundEnd
        func quiet(_ color: ThemeRGB, retaining amount: Double) -> ThemeRGB {
            let channels = color.channels
            let gray = UInt32((channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722) * 255)
            return ThemeRGB(gray << 16 | gray << 8 | gray).mixed(with: color, amount: amount)
        }
        func surface(_ amount: Double) -> ThemeRGB {
            // Near middle gray, retain one readable text polarity across the ladder.
            for step in stride(from: Int(amount * 1000), through: 0, by: -1) {
                let value = background.mixed(with: textEnd, amount: Double(step) / 1000)
                if textEnd.contrast(value) >= 4.55 { return value }
            }
            return background
        }
        let surfaces = [background, surface(0.025), surface(0.045), surface(0.07)]
        let stage = dark ? background : surfaces[1]
        let desk = Self.desk(for: stage)
        let stageUnfocused = stage.mixed(with: desk, amount: 0.5)
        let stageGrounds = [desk, stage, stageUnfocused]
        let grounds = surfaces + [desk, stageUnfocused]
        let foreground = quiet(terminal.foreground, retaining: 0.15)
        let text = foreground.readable(on: grounds + stageGrounds.map { $0.mixed(with: textEnd, amount: opacity) },
                                       dark: lightInk)
        let selected = stageGrounds.map { $0.mixed(with: text, amount: opacity) }
        let insets = [PaletteDefinition.wellOpacity, PaletteDefinition.requestOpacity].map {
            stage.mixed(with: text, amount: $0)
        }
        let secondary = foreground.mixed(with: background, amount: 0.22).readable(on: grounds + selected, dark: lightInk)
        let tertiary = foreground.mixed(with: background, amount: 0.38).readable(on: grounds + insets, dark: lightInk)
        let seed = quiet(terminal.indexed[4], retaining: 0.55)
        let accentInk = seed.readable(on: grounds, dark: lightInk)
        // A solid control needs its own ramp; readable accent text is not its fill.
        let accentText = ThemeRGB(0xFAF8F5)
        let accent = seed.readable(on: [accentText], dark: false)
        let accentHover = accent.mixed(with: ThemeRGB(0), amount: 0.12)
        let accentPressed = accent.mixed(with: ThemeRGB(0), amount: 0.24)
        func tone(_ seed: ThemeRGB, retaining chroma: Double = 0.6) -> ThemeTone {
            let seed = quiet(seed, retaining: chroma)
            var fill = background
            for step in stride(from: 7, through: 0, by: -1) {
                let candidate = background.mixed(with: seed, amount: Double(step) / 100)
                if textEnd.contrast(candidate) >= 4.55 { fill = candidate; break }
            }
            return ThemeTone(inkRGB: seed.readable(on: grounds + [fill], dark: lightInk), fillRGB: fill)
        }
        // Large Work rows keep the accepted filled geometry, independently of terminal selection.
        let selectedFill = background.mixed(with: seed, amount: 0.16)
            .readable(on: surfaces, dark: lightInk, ratio: 3)
        let selectedDark = selectedFill.prefersLightText
        let selectedText = foreground.readable(on: [selectedFill], dark: selectedDark)
        return PaletteDefinition(
            isDark: dark, desk: desk, background: background, surface: surfaces[1], surfaceMuted: surfaces[2], surfaceElement: surfaces[3],
            border: background.mixed(with: secondary, amount: 0.22),
            borderStrong: background.mixed(with: secondary, amount: 0.4), borderActive: accentInk,
            text: text, textSecondary: secondary, textTertiary: tertiary, linkInk: text,
            accent: accent, accentHover: accentHover, accentPressed: accentPressed, accentInk: accentInk,
            accentText: accentText,
            titlebar: titlebar(accent: accent, background: background, dark: dark), emphasisInk: text,
            workSelectedFill: selectedFill, workSelectedText: selectedText,
            workSelectedSecondaryText: selectedText.mixed(with: selectedFill, amount: 0.16).readable(on: [selectedFill], dark: selectedDark),
            shadow: terminal.indexed[0], selectionFill: ThemePaint(rgb: text, opacity: opacity),
            workingTone: tone(terminal.indexed[4], retaining: 0.25), warningTone: tone(terminal.indexed[3]),
            availableTone: tone(terminal.indexed[5]),
            failureTone: tone(terminal.indexed[1]), successTone: tone(terminal.indexed[2]), stoppedTone: tone(secondary)
        )
    }
}
