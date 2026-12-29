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
            candidate.textSelectionInk = ink ?? candidate.textSelectionFill.contrastingText
            if candidate.textSelectionContrasts.allSatisfy({ $0.ink.contrast($0.base) >= $0.ratio }) {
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
        let opacity = rowOpacity ?? PaletteDefinition.selectionOpacity(dark: dark)
        let fixedTint = roles[\.selectionFill.rgb] ?? roles[\.text]
        // Reserve the strongest possible text tint until we know the derived text color.
        let reservedFill = ThemePaint(rgb: fixedTint ?? textEnd, opacity: opacity)
        func canRead(_ color: ThemeRGB) -> Bool { textEnd.contrast(color) >= 4.55 }

        let groundEnd = ThemeRGB(textEnd.hex ^ 0xFFFFFF)
        let surfaceTint = ThemePaint(rgb: textEnd, opacity: 0.025)
        let elementTint = ThemePaint(rgb: textEnd, opacity: 0.07)
        // Move the app background only as far as needed for readable text on every highlight.
        let background = (0...255).lazy.map {
            base.mixed(with: groundEnd, amount: Double($0) / 255)
        }.first { ground in
            let surface = surfaceTint.over(ground)
            guard canRead(elementTint.over(ground)), canRead(reservedFill.over(ground)),
                  canRead(reservedFill.over(surface)) else { return false }
            let stage = dark ? ground : surface
            let desk = Self.desk(for: stage)
            let lines = PaletteDefinition.selectedDiffLines(stage: stage, desk: desk, text: textEnd, accentInk: textEnd)
            return canRead(reservedFill.over(desk)) && lines.allSatisfy(canRead)
        } ?? groundEnd
        let surface = surfaceTint.over(background)
        let muted = background.mixed(with: textEnd, amount: 0.045)
        let element = elementTint.over(background)
        let stage = dark ? background : surface
        let desk = Self.desk(for: stage)
        let stageUnfocused = stage.mixed(with: desk, amount: 0.5)
        let selectedRowGrounds = [desk, stageUnfocused, surface, background]
        let grounds = selectedRowGrounds + [muted, element]
        let reservedRows = selectedRowGrounds.map(reservedFill.over)
        let seed = quiet(indexed[4], retaining: 0.55)
        let accentInk = seed.readable(on: grounds, dark: lightInk)
            .readable(on: reservedRows, dark: lightInk, ratio: 3)
        let lines = PaletteDefinition.selectedDiffLines(stage: stage, desk: desk, text: textEnd, accentInk: accentInk)
        // Reserve contrast for highlights before deriving text.
        let diffAdded = diffFill(seed: indexed[2], stage: stage, inks: [textEnd])
        let diffRemoved = diffFill(seed: indexed[1], stage: stage, inks: [textEnd])
        let textGrounds = grounds + [diffAdded, diffRemoved]
        let foreground = quiet(ink, retaining: 0.15)
        let text = foreground.readable(on: textGrounds + reservedRows + lines, dark: lightInk)
        let selectionFill = ThemePaint(rgb: fixedTint ?? text, opacity: opacity)
        let selectedRows = selectionFill == reservedFill ? reservedRows : selectedRowGrounds.map(selectionFill.over)
        let insets = PaletteDefinition.insetGrounds(stage: stage, text: roles[\.text] ?? text).map(\.rgb)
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
                if canRead(candidate) { fill = candidate; break }
            }
            let ink = seed.readable(on: grounds + [fill], dark: lightInk)
                .readable(on: selectedRows, dark: lightInk, ratio: 3)
            return ThemeTone(inkRGB: ink, fillRGB: fill)
        }
        var palette = PaletteDefinition(
            isDark: dark, desk: desk, background: background, surface: surface, surfaceMuted: muted, surfaceElement: element,
            border: background.mixed(with: secondary, amount: 0.22),
            borderStrong: background.mixed(with: secondary, amount: 0.4), borderActive: accentInk,
            text: text, textSecondary: secondary, textTertiary: tertiary, linkInk: text,
            accent: accent, accentHover: accentHover, accentPressed: accentPressed, accentInk: accentInk,
            accentText: accentText, emphasisInk: text,
            textSelectionFill: stage, textSelectionInk: text,
            shadow: indexed[0], selectionFill: selectionFill,
            workingTone: tone(indexed[4], retaining: 0.25), warningTone: tone(indexed[3]),
            availableTone: tone(indexed[5]),
            failureTone: tone(indexed[1]), successTone: tone(indexed[2]), stoppedTone: tone(secondary),
            diffAdded: diffAdded, diffRemoved: diffRemoved
        )

        // Fit omitted roles once, against the colors the theme will actually paint.
        for (path, value) in roles { palette[keyPath: path] = value }
        if roles[\.desk] == nil, palette.stage != stage { palette.desk = Self.desk(for: palette.stage) }
        if roles[\.linkInk] == nil { palette.linkInk = palette.text }
        let inks = [palette.text, palette.textSecondary]
        if roles[\.diffAdded] == nil {
            palette.diffAdded = diffFill(seed: indexed[2], stage: palette.stage, inks: inks)
        }
        if roles[\.diffRemoved] == nil {
            palette.diffRemoved = diffFill(seed: indexed[1], stage: palette.stage, inks: inks)
        }
        if roles[\.textSelectionFill] == nil {
            palette.textSelectionFill = textSelectionFill(for: palette, ink: roles[\.textSelectionInk])
        }
        if roles[\.textSelectionInk] == nil {
            palette.textSelectionInk = palette.text.readable(
                on: palette.selectedTextBackgrounds, dark: palette.textSelectionFill.prefersLightText
            )
        }
        return palette
    }
}
