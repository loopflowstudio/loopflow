import Foundation

/// Convert terminal colors into the complete app contract at the import boundary.
/// State selects semantic roles; ANSI values supply seeds, never activity.
enum GhosttyThemeMapping {
    typealias RoleOverrides = [WritableKeyPath<PaletteDefinition, ThemeRGB>: ThemeRGB]

    static func desk(for stage: ThemeRGB) -> ThemeRGB {
        let black = ThemeRGB(0)
        for step in 0...255 {
            let candidate = stage.mixed(with: black, amount: Double(step) / 255)
            if stage.contrast(candidate) >= 1.17 { return candidate }
        }
        // A stage close to black has less than 1.17:1 of room beneath it.
        return black
    }

    private static func quiet(_ color: ThemeRGB, retaining amount: Double) -> ThemeRGB {
        let channels = color.channels
        let gray = UInt32((channels[0] * 0.2126 + channels[1] * 0.7152 + channels[2] * 0.0722) * 255)
        return ThemeRGB(gray << 16 | gray << 8 | gray).mixed(with: color, amount: amount)
    }

    private static func diffFill(seed: ThemeRGB, stage: ThemeRGB, inks: [ThemeRGB]) -> ThemeRGB {
        let muted = quiet(seed, retaining: 0.6)
        var fill = stage
        for step in 1...100 {
            let candidate = stage.mixed(with: muted, amount: Double(step) / 100)
            guard inks.allSatisfy({ $0.contrast(candidate) >= 4.52 }) else { break }
            fill = candidate
            if fill.contrast(stage) >= 1.5 { break }
        }
        return fill
    }

    private static func textSelectionFill(for palette: PaletteDefinition, ink: ThemeRGB?) -> ThemeRGB {
        let stage = palette.stage
        let end = stage.contrastingText
        var candidate = palette
        // Prefer the usual 18% highlight. Back off for legibility on diff words
        // before trying stronger fills for grounds with too little contrast.
        for percent in (1...18).reversed() + (19...100) {
            candidate.textSelectionFill = stage.mixed(with: end, amount: Double(percent) / 100)
            let foreground = ink ?? candidate.textSelectionFill.contrastingText
            if candidate.desktopTextSelections.allSatisfy({
                $0.selected.contrast($0.ground) >= $0.visibility && foreground.contrast($0.selected) >= 4.5
            }) && candidate.mobileTextSelectionGrounds.allSatisfy({
                candidate.mobileTextSelection(on: $0.rgb).contrast($0.rgb) >= PaletteDefinition.textSelectionVisibility
            }) {
                return candidate.textSelectionFill
            }
        }
        return stage.mixed(with: end, amount: 0.18)
    }

    static func palette(
        background base: ThemeRGB, foreground ink: ThemeRGB, indexed: [ThemeRGB], dark: Bool,
        roles: RoleOverrides, rowOpacity: Double?
    ) -> PaletteDefinition {
        let textEnd = base.contrastingText
        let lightInk = textEnd.hex != 0
        let opacity = PaletteDefinition.selectionOpacity(dark: dark)
        let groundEnd = ThemeRGB(textEnd.hex ^ 0xFFFFFF)
        // Near middle gray there may be no readable ink on the derived overlays.
        // Move only the app ground far enough to make room for the full paint.
        let background = (0...255).lazy.map {
            base.mixed(with: groundEnd, amount: Double($0) / 255)
        }.first { ground in
            let stage = dark ? ground : ground.mixed(with: textEnd, amount: 0.025)
            let desk = Self.desk(for: stage)
            let lines = PaletteDefinition.selectedDiffLines(stage: stage, desk: desk, text: textEnd, accentInk: textEnd)
            return lines.allSatisfy { textEnd.contrast($0) >= 4.55 } && [stage, desk].allSatisfy {
                textEnd.contrast($0.mixed(with: textEnd, amount: opacity)) >= 4.55
            }
        } ?? groundEnd
        func surfaceStep(_ amount: Double) -> ThemeRGB {
            // Near middle gray, retain one readable text polarity across the ladder.
            for step in stride(from: Int(amount * 1000), through: 0, by: -1) {
                let value = background.mixed(with: textEnd, amount: Double(step) / 1000)
                if textEnd.contrast(value) >= 4.55 { return value }
            }
            return background
        }
        let surface = surfaceStep(0.025)
        let muted = surfaceStep(0.045)
        let element = surfaceStep(0.07)
        let stage = dark ? background : surface
        let desk = Self.desk(for: stage)
        let stageUnfocused = stage.mixed(with: desk, amount: 0.5)
        let stageGrounds = [desk, stage, stageUnfocused]
        let grounds = [background, surface, muted, element, desk, stageUnfocused]
        let seed = quiet(indexed[4], retaining: 0.55)
        let accentInk = seed.readable(on: grounds, dark: lightInk)
        let lines = PaletteDefinition.selectedDiffLines(stage: stage, desk: desk, text: textEnd, accentInk: accentInk)
        // Reserve contrast for highlights before deriving text.
        let diffAdded = diffFill(seed: indexed[2], stage: stage, inks: [textEnd])
        let diffRemoved = diffFill(seed: indexed[1], stage: stage, inks: [textEnd])
        let textGrounds = grounds + [diffAdded, diffRemoved]
        let foreground = quiet(ink, retaining: 0.15)
        let overlays = stageGrounds.map { $0.mixed(with: textEnd, amount: opacity) }
        let text = foreground.readable(on: textGrounds + overlays + lines, dark: lightInk)
        let selectedRows = stageGrounds.map { $0.mixed(with: text, amount: opacity) }
        let insets = PaletteDefinition.insetGrounds(stage: stage, text: text).map(\.rgb)
        let secondary = foreground.mixed(with: background, amount: 0.22).readable(on: textGrounds + selectedRows, dark: lightInk)
        let tertiary = foreground.mixed(with: background, amount: 0.38).readable(on: grounds + insets, dark: lightInk)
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
        var palette = PaletteDefinition(
            isDark: dark, desk: desk, background: background, surface: surface, surfaceMuted: muted, surfaceElement: element,
            border: background.mixed(with: secondary, amount: 0.22),
            borderStrong: background.mixed(with: secondary, amount: 0.4), borderActive: accentInk,
            text: text, textSecondary: secondary, textTertiary: tertiary, linkInk: text,
            accent: accent, accentHover: accentHover, accentPressed: accentPressed, accentInk: accentInk,
            accentText: accentText, emphasisInk: text,
            textSelectionFill: stage, textSelectionInk: text,
            shadow: indexed[0], selectionFill: ThemePaint(rgb: text, opacity: opacity),
            workingTone: tone(indexed[4], retaining: 0.25), warningTone: tone(indexed[3]),
            availableTone: tone(indexed[5]),
            failureTone: tone(indexed[1]), successTone: tone(indexed[2]), stoppedTone: tone(secondary),
            diffAdded: diffAdded, diffRemoved: diffRemoved
        )

        // Fit omitted roles once, against the colors the theme will actually paint.
        for (path, value) in roles { palette[keyPath: path] = value }
        if roles[\.desk] == nil, palette.stage != stage { palette.desk = Self.desk(for: palette.stage) }
        if roles[\.linkInk] == nil { palette.linkInk = palette.text }
        if roles[\.selectionFill.rgb] == nil { palette.selectionFill.rgb = palette.text }
        let inks = [palette.text, palette.textSecondary]
        if roles[\.diffAdded] == nil {
            palette.diffAdded = diffFill(seed: indexed[2], stage: palette.stage, inks: inks)
        }
        if roles[\.diffRemoved] == nil {
            palette.diffRemoved = diffFill(seed: indexed[1], stage: palette.stage, inks: inks)
        }
        if let rowOpacity { palette.selectionFill.opacity = rowOpacity }
        if roles[\.textSelectionFill] == nil {
            palette.textSelectionFill = textSelectionFill(for: palette, ink: roles[\.textSelectionInk])
        }
        if roles[\.textSelectionInk] == nil {
            let selections = palette.desktopTextSelections.map(\.selected)
            palette.textSelectionInk = palette.text.readable(on: selections, dark: palette.textSelectionFill.prefersLightText)
        }
        return palette
    }
}
