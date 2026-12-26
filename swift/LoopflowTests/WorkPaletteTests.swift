#if os(macOS)
@testable import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMac

@Suite("Desktop semantic colors")
struct WorkPaletteTests {
    @Test("Text and indicators retain contrast on actual composited surfaces", arguments: ThemeDefinition.builtins.map(\.id) + ["171924/CAD2EF", "FFF4DF/34291F", "330909/FFEEDD", "747474/FFFFFF", "888888/000000"])
    func contrast(theme: String) throws {
        let definition: ThemeDefinition
        let builtin = ThemeDefinition.builtins.first { $0.id == theme }
        if let builtin { definition = builtin }
        else {
            let pair = theme.split(separator: "/")
            definition = try ThemeFile.parse(Data("background=\(pair[0])\nforeground=\(pair[1])".utf8), name: theme).theme
        }
        let dark = definition.isDark
        let palette = definition.palette
        var environment = EnvironmentValues()
        environment.colorScheme = dark ? .dark : .light
        let surfaces = [palette.desk, palette.stage, palette.stageUnfocused, palette.background, palette.surface, palette.surfaceMuted, palette.surfaceElement]
        let text = [palette.text, palette.textSecondary, palette.textTertiary,
                    palette.actionInk, palette.emphasisInk, palette.accentInk, palette.working,
                    palette.available, palette.warning, palette.failure, palette.success]
        for tone in [WorkTone.running, .done, .available, .warning, .failure, .stopped] {
            #expect(ratio(rgb(tone.text(in: palette), environment), rgb(tone.fill(in: palette), environment)) >= 4.5)
        }
        let workSelection = rgb(palette.workSelectedFill, environment)
        for ink in [palette.workSelectedText, palette.workSelectedSecondaryText] {
            #expect(ratio(rgb(ink, environment), workSelection) >= 4.5)
        }
        #expect(definition.terminal.readabilityErrors.isEmpty)
        for surface in surfaces {
            let base = rgb(surface, environment)
            #expect(ratio(rgb(palette.selectionEdge, environment), base) >= 3)
            for ink in text {
                #expect(ratio(rgb(ink, environment), base) >= 4.5, "\(theme): \(ink) on \(base)")
            }
        }
        for surface in [palette.desk, palette.stage, palette.stageUnfocused] {
            let base = rgb(surface, environment)
            let selected = composite(rgb(palette.selectionFill, environment), over: base)
            #expect(ratio(rgb(palette.linkInk, environment), base) >= 4.5)
            for ink in [palette.text, palette.textSecondary] {
                #expect(ratio(rgb(ink, environment), selected) >= 4.5, "\(theme): \(ink) on selection")
            }
            for ink in [palette.selectionEdge, palette.keyboardFocus, palette.working, palette.available,
                        palette.warning, palette.failure, palette.success, palette.stoppedTone.ink] {
                #expect(ratio(rgb(ink, environment), selected) >= 3, "\(theme): \(ink) on selection")
            }
        }
        let stage = rgb(palette.stage, environment)
        let well = composite(rgb(palette.codeWell, environment), over: stage)
        let minimum = theme.hasPrefix("Contrast") ? 7.0 : 4.5
        for highlight in [palette.diffAdded, palette.diffRemoved] {
            let word = rgb(highlight.word, environment)
            let line = rgb(highlight.line, environment)
            let wash = composite(line, over: stage)
            let cardWash = composite(line, over: well)
            #expect(word[3] == 1)
            if builtin != nil {
                #expect(ratio(word, stage) >= 1.5, "\(theme): word on stage")
                #expect(ratio(word, wash) >= 1.25, "\(theme): word on changed line")
            }
            for ink in [palette.text, palette.textSecondary] {
                let foreground = rgb(ink, environment)
                #expect(ratio(foreground, word) >= minimum, "\(theme): \(ink) on highlighted word")
                #expect(ratio(foreground, wash) >= 4.5, "\(theme): \(ink) on changed line")
                #expect(ratio(foreground, cardWash) >= 4.5, "\(theme): \(ink) on diff card")
            }
        }
        for tint in [palette.commandBarBase, palette.requestTint, palette.codeWell] {
            let inset = composite(rgb(tint, environment), over: stage)
            #expect(ratio(rgb(palette.textTertiary, environment), inset) >= 4.5, "\(theme): metadata on \(inset)")
        }
    }

    @Test("Neutral buttons step farther from rest on hover and press", arguments: ThemeDefinition.builtins.map(\.id))
    func neutralPressRamp(theme: String) throws {
        let palette = try #require(ThemeDefinition.builtins.first { $0.id == theme }).palette.definition
        let rest = LoopflowButtonStyle.neutralFill(in: palette, hovering: false, pressed: false)
        let hover = LoopflowButtonStyle.neutralFill(in: palette, hovering: true, pressed: false)
        let press = LoopflowButtonStyle.neutralFill(in: palette, hovering: true, pressed: true)
        #expect(rest == palette.surface)
        #expect(hover == palette.surfaceMuted)
        #expect(press == palette.surfaceElement)
        #expect(LoopflowButtonStyle.neutralFill(in: palette, hovering: false, pressed: true) == press)
        #expect(0 < abs(hover.luminance - rest.luminance))
        #expect(abs(hover.luminance - rest.luminance) < abs(press.luminance - rest.luminance))
    }

    @Test("Contrast dark distinguishes pane focus by its outline")
    func contrastDarkFocus() throws {
        let palette = try #require(ThemeDefinition.builtins.first { $0.name == "Contrast" }).palette
        let base = palette.definition.stage
        #expect(palette.definition.stageUnfocused == base)
        #expect(palette.definition.desk == base)
        #expect(palette.paneFocusedBorder == palette.borderActive)
        let environment = EnvironmentValues()
        #expect(ratio(rgb(palette.paneFocusedBorder, environment), base.channels)
            > ratio(rgb(palette.border, environment), base.channels))
    }

    @Test("Folio reference themes retain the measured lift and neutral spine",
          arguments: ["Loopflow Dark", "Loopflow Light", "Terracotta"])
    func referenceElevation(name: String) throws {
        let palette = try #require(ThemeDefinition.builtins.first { $0.name == name }).palette
        let environment = EnvironmentValues()
        let desk = rgb(palette.desk, environment)
        // The measured prototype reports the composited eight-bit swatches.
        let selected = composite(rgb(palette.selectionFill, environment), over: desk)
            .map { ($0 * 255).rounded() / 255 }
        #expect((1.169...1.181).contains(ratio(rgb(palette.stage, environment), desk)))
        #expect((1.279...1.415).contains(ratio(selected, desk)))
        #expect(ratio(rgb(palette.selectionEdge, environment), selected) >= 9.8)
        #expect(palette.linkInk == (name == "Terracotta" ? palette.accentInk : palette.text))
        #expect(palette.linkInk != palette.failure)
    }

    @Test("Selection, focus, links and failures have independent roles", arguments: [false, true])
    func independentRoles(dark: Bool) {
        let palette: LoopflowPalette = dark ? .dark : .light
        #expect(palette.linkInk == palette.text)
        #expect(palette.linkHover == palette.text)
        #expect(palette.actionInk != palette.emphasisInk)
        #expect(palette.selectionEdge != palette.failure)
        #expect(palette.keyboardFocus != palette.selectionEdge)
        #expect(palette.keyboardFocus != palette.failure)
        #expect(WorkTone.failure.ink(in: palette) == palette.failure)
        #expect(WorkTone.warning.ink(in: palette) == palette.warning)
        #expect(WorkTone.available.ink(in: palette) == palette.textSecondary)
        #expect(palette.available != palette.warning, "availability is not a warning")
        #expect(WorkTone.running.ink(in: palette) == palette.working)
    }

    @Test("Available stays quiet in a theme with vivid availability ink")
    @MainActor
    func quietAvailability() throws {
        let contents = "background=171924\nforeground=CAD2EF\nloopflow-available-ink=#FF8CF0"
        let palette = try ThemeFile.parse(Data(contents.utf8), name: "Vivid").theme.palette
        #expect(palette.available != palette.textSecondary)
        #expect(WorkTone.available.ink(in: palette) == palette.textSecondary)

        let available = try StatusMark("Available", tone: .available).environment(\.palette, palette).inspect()
        #expect(try available.find(text: "Available").attributes().foregroundColor() == palette.textSecondary)
        let row = try TaskRow(id: "task", title: "Draft", identifier: nil, status: .program(.idle)) { EmptyView() }
            .environment(\.palette, palette).inspect()
        #expect(try row.find(text: "Available").attributes().foregroundColor() == palette.textSecondary)
        let busy = try StatusMark("Busy", tone: .running).inspect()
        let lens = try StatusMark(nil, tone: .neutral, detail: "Inactive").inspect()
        for (view, expected) in [(available, 0), (row, 0), (busy, 1), (lens, 1)] {
            let dots = view.findAll(ViewType.Shape.self) { (try? $0.fixedWidth()) == Spacing.sm }.count
            #expect(dots == expected)
        }
    }

    @Test("Status chip colors follow the supplied palette, independently of native appearance")
    func chipPalette() {
        var environment = EnvironmentValues()
        environment.colorScheme = .light
        for tone in [WorkTone.running, .done, .available, .warning, .failure, .stopped] {
            let darkFill = rgb(tone.fill(in: .dark), environment)
            let lightFill = rgb(tone.fill(in: .light), environment)
            #expect(darkFill != lightFill)
            #expect(ratio(rgb(tone.text(in: .dark), environment), darkFill) >= 4.5)
            #expect(ratio(rgb(tone.text(in: .light), environment), lightFill) >= 4.5)
        }
    }

    @Test("Status wording, selection and focus survive every appearance", arguments: ThemeFixture.allCases)
    @MainActor
    func statusWithSelectionAndFocus(theme: ThemeFixture) throws {
        let appearance = AppearanceStore(paths: .temporary(), systemDark: false)
        try theme.preview(in: appearance)
        let palette = appearance.effectiveTheme.palette
        #expect(palette.selectionEdge != palette.failure)
        #expect(palette.keyboardFocus != palette.selectionEdge)
        #expect(palette.keyboardFocus != palette.failure)
        for (state, label) in [(ProgramStatusState.working, "Busy"), (.blocked, "Blocked"),
                               (.error, "Error"), (.done, "Finished"), (.idle, "Available")] {
            let report = ProgramStatusReport(state: state, id: nil, kind: nil, progress: nil,
                                             app: nil, title: nil, msg: nil)
            for focused in [false, true] {
                    let view = try #require(StatusMark(status: ProgramStatusRecords(seen: true, records: [report])))
                        .keyboardFocusRing(focused)
                        .modifier(AppAppearance(appearance: appearance))
                    let inspected = try view.inspect()
                    #expect(try inspected.environment(\.palette).keyboardFocus == palette.keyboardFocus)
                    #expect(try inspected.find(text: label).string() == label)
                    let shapes = inspected.findAll(ViewType.Shape.self)
                    let ring = try #require(shapes.first { (try? $0.opacity()) != nil })
                    #expect(try ring.opacity() == (focused ? 1 : 0))
                    #expect(try ring.strokeStyle().lineWidth == 2)
                    #expect(!ring.allowsHitTesting())
                }
        }
        #expect(StatusMark(status: ProgramStatusRecords(seen: false, records: [])) == nil)
    }

    private func rgb(_ color: Color, _ environment: EnvironmentValues) -> [Double] {
        let resolved = color.resolve(in: environment)
        return [Double(resolved.red), Double(resolved.green), Double(resolved.blue), Double(resolved.opacity)]
    }

    private func composite(_ foreground: [Double], over background: [Double]) -> [Double] {
        (0..<3).map { foreground[$0] * foreground[3] + background[$0] * (1 - foreground[3]) } + [1]
    }

    private func ratio(_ a: [Double], _ b: [Double]) -> Double {
        func luminance(_ color: [Double]) -> Double {
            let linear = color.prefix(3).map { $0 <= 0.04045 ? $0 / 12.92 : pow(($0 + 0.055) / 1.055, 2.4) }
            return linear[0] * 0.2126 + linear[1] * 0.7152 + linear[2] * 0.0722
        }
        let first = luminance(a), second = luminance(b)
        return (max(first, second) + 0.05) / (min(first, second) + 0.05)
    }
}
#endif
