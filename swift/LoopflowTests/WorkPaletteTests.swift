#if os(macOS)
@testable import LoopflowDesign
import enum LoopflowMobile.WorkListRowStatus
import struct LoopflowMobile.WorkListRow
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow
@testable import LoopflowMac

@Suite("Desktop semantic colors")
struct WorkPaletteTests {
    @Test("Text and indicators retain contrast on actual composited surfaces", arguments: ThemeDefinition.builtins.map(\.id) + ["171924/CAD2EF", "FFF4DF/34291F", "330909/FFEEDD", "404040/808080", "747474/FFFFFF", "888888/000000"])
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
        let text = [palette.text, palette.textSecondary, palette.textTertiary,
                    palette.actionInk, palette.emphasisInk, palette.accentInk,
                    palette.warning, palette.failure, palette.success]
        let minimum = theme.hasPrefix("Contrast") ? 7.0 : 4.5
        let colors = palette.definition
        #expect(colors.textSelectionPaint.over(colors.stage) == colors.textSelectionFill)
        #expect(definition.readabilityErrors.isEmpty, "\(theme): \(definition.readabilityErrors)")
        for selected in colors.selectedTextBackgrounds {
            #expect(colors.textSelectionInk.contrast(selected) >= minimum, "\(theme) selected ink on \(selected.css)")
        }
        let selectionEdge = rgb(palette.selectionEdge, environment)
        for ground in Ground.allCases {
            let base = rgb(colors[ground].color, environment)
            #expect(ratio(selectionEdge, base) >= 3)
            for ink in text {
                #expect(ratio(rgb(ink, environment), base) >= 4.5, "\(theme): \(ink) on \(ground) (\(base))")
            }
        }
        let stage = rgb(colors.stage.color, environment)
        let unfocused = rgb(colors.stageUnfocused.color, environment)
        for ground in Ground.link {
            let base = rgb(colors[ground].color, environment)
            #expect(ratio(rgb(palette.linkInk, environment), base) >= 4.5)
        }
        for ground in Ground.selectedRow {
            let base = rgb(colors[ground].color, environment)
            let selected = composite(rgb(palette.selectionFill, environment), over: base)
            for ink in [palette.text, palette.textSecondary] {
                #expect(ratio(rgb(ink, environment), selected) >= 4.5, "\(theme): \(ink) on selected \(ground)")
            }
            for ink in [palette.selectionEdge, palette.keyboardFocus,
                        palette.warning, palette.failure, palette.success] {
                #expect(ratio(rgb(ink, environment), selected) >= 3, "\(theme): \(ink) on selected \(ground)")
            }
        }
        let well = composite(rgb(palette.codeWell, environment), over: stage)
        let context = DiffSurface.Row(old: 1, new: 1, text: "context")
        let noted = palette.diffLine(context, selected: true)
        #expect(noted.gutter == palette.text)
        #expect(noted.fill == palette.keyboardFocus.opacity(0.24))
        for base in [stage, unfocused, well] {
            let line = composite(rgb(noted.fill, environment), over: base)
            #expect(ratio(rgb(noted.gutter, environment), line) >= 4.5, "\(theme): selected diff line")
        }
        let added = DiffSurface.Row(old: nil, new: 1, text: "added")
        let removed = DiffSurface.Row(old: 1, new: nil, text: "removed")
        for (row, highlight) in [(added, palette.diffAdded), (removed, palette.diffRemoved)] {
            let resting = palette.diffLine(row, selected: false)
            #expect(resting.gutter == palette.textSecondary)
            #expect(resting.fill == highlight.line)
            let word = rgb(highlight.word, environment)
            let line = rgb(resting.fill, environment)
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
        let request = composite(rgb(palette.requestTint, environment), over: stage)
        for inset in [well, request] {
            #expect(ratio(rgb(palette.textTertiary, environment), inset) >= 4.5, "\(theme): metadata on \(inset)")
        }
    }

    @Test("Terminal and app failures name both colors and show the measured contrast before the minimum")
    func contrastMessages() {
        var terminal = ThemeDefinition.light.terminal
        terminal.foreground = ThemeRGB(0x76767F)
        terminal.selectionForeground = terminal.selectionBackground
        terminal.cursor = ThemeRGB(0xDC8A78)
        terminal.cursorText = terminal.cursor
        var colors = LoopflowPalette.light.definition
        colors.warningInk = ThemeRGB(0x966300)
        colors.accentText = colors.accent
        let theme = ThemeDefinition(name: "Broken", palette: LoopflowPalette(colors), terminal: terminal)
        #expect(theme.readabilityErrors == [
            "Terminal foreground on background has 4.49:1 contrast; requires 4.5:1 (#76767F on #FFFFFF).",
            "Terminal selection text on selection has 1.00:1 contrast; requires 4.5:1 (#171615 on #171615).",
            "Terminal cursor text on cursor has 1.00:1 contrast; requires 4.5:1 (#DC8A78 on #DC8A78).",
            "App warning ink on raised surface has 4.22:1 contrast; requires 4.5:1 (#966300 on #E9E9E6).",
            "App button text on button has 1.00:1 contrast; requires 4.5:1 (#8B1E2D on #8B1E2D).",
            "App button text on button hover has 1.17:1 contrast; requires 4.5:1 (#8B1E2D on #781A27).",
            "App button text on button pressed has 1.38:1 contrast; requires 4.5:1 (#8B1E2D on #641620).",
        ])
    }

    private func appError(_ subject: String, _ ink: ThemeRGB, on base: ThemeRGB, requires minimum: String = "4.5") -> String {
        let measured = ThemeRGB.ratioText(ink.contrast(base))
        return "App \(subject) has \(measured) contrast; requires \(minimum):1 (\(ink.css) on \(base.css))."
    }

    @Test("A raised surface that matches body text names every failing ink")
    func pressedSurfaceContrast() {
        var colors = LoopflowPalette.dark.definition
        colors.surfaceElement = colors.text
        let inks = [
            ("text", colors.text), ("secondary text", colors.textSecondary), ("tertiary text", colors.textTertiary),
            ("heading text", colors.emphasisInk), ("action text", colors.accentInk),
            ("warning ink", colors.warningInk), ("error ink", colors.failureInk), ("success ink", colors.successInk),
        ]
        let expected = inks.map { role, ink in
            appError("\(role) on raised surface", ink, on: colors.surfaceElement)
        }
        #expect(colors.readabilityErrors == expected)
    }

    @Test("Unreadable headings name shared grounds once in surface order", arguments: [
        ("Loopflow Light", "stage, background, surface"),
        ("Loopflow Dark", "stage, background"),
        ("Folio", "stage, surface"),
    ])
    func plainGroundContrast(theme: String, stageNames: String) throws {
        var palette = try #require(ThemeDefinition.builtins.first { $0.name == theme }).palette.definition
        palette.emphasisInk = palette.stage
        var grounds = [("desk", palette.desk), (stageNames, palette.stage), ("unfocused stage", palette.stageUnfocused)]
        if palette.background != palette.stage { grounds.append(("background", palette.background)) }
        if palette.surface != palette.stage { grounds.append(("surface", palette.surface)) }
        grounds += [("muted surface", palette.surfaceMuted), ("raised surface", palette.surfaceElement)]

        let expected = grounds.map { name, base in
            appError("heading text on \(name)", palette.emphasisInk, on: base)
        }
        #expect(palette.readabilityErrors == expected)
    }

    @Test("Link failures name only link grounds and group matching colors")
    func linkGroundContrast() throws {
        var light = LoopflowPalette.light.definition
        light.linkInk = light.stage
        #expect(light.readabilityErrors == [
            appError("link text on desk", light.linkInk, on: light.desk),
            appError("link text on stage", light.linkInk, on: light.stage),
            appError("link text on unfocused stage", light.linkInk, on: light.stageUnfocused),
        ])

        var contrast = try #require(ThemeDefinition.builtins.first { $0.name == "Contrast" }).palette.definition
        contrast.linkInk = contrast.stage
        #expect(contrast.readabilityErrors == [
            "App link text on desk, stage, unfocused stage has 1.00:1 contrast; requires 4.5:1 (#000000 on #000000)."
        ])
    }

    @Test("Only the selected row on a sheet or bordered surface fails contrast", arguments: [false, true])
    func selectedRowOffStage(dark: Bool) {
        var colors = (dark ? LoopflowPalette.dark : .light).definition
        if dark {
            colors.selectionFill.opacity = 0.18
        } else {
            colors.background = ThemeRGB(0xE3E3E3)
            colors.textSelectionFill = ThemeRGB(0xBCBCBC)
        }
        let ground: Ground = dark ? .surface : .background
        let base = colors[ground]
        #expect(base != colors.stage)
        #expect(colors.textSecondary.contrast(base) >= 4.5)
        let selected = colors.selectionFill.over(base)
        #expect(colors.readabilityErrors == [
            appError("selected row secondary text on \(ground.name)", colors.textSecondary, on: selected)
        ])
    }

    @Test("A stage shared with a sheet or bordered surface reports each failure once", arguments: [false, true])
    func selectedRowAliases(dark: Bool) {
        var colors = (dark ? LoopflowPalette.dark : .light).definition
        colors.selectionFill.opacity = 0.3
        let selected = colors.selectionFill.over(colors.stage)
        let names = dark ? "stage, background" : "stage, background, surface"
        let errors = colors.readabilityErrors
        #expect(errors.contains(
            appError("selected row secondary text on \(names)", colors.textSecondary, on: selected)
        ))
        if dark {
            #expect(errors.contains(
                appError("selected row focus ring on \(names)", colors.accentInk, on: selected, requires: "3")
            ))
        }
        #expect(Set(errors).count == errors.count)
    }

    @Test("An opaque row merges distinct grounds while keeping each failing status ink")
    func selectedRowStatusInks() {
        var colors = LoopflowPalette.light.definition
        colors.selectionFill = ThemePaint(rgb: ThemeRGB(0xCCCCCC), opacity: 1)
        colors.warningInk = ThemeRGB(0x888888)
        colors.failureInk = colors.warningInk
        colors.successInk = colors.warningInk
        let expected = ["warning ink", "error ink", "success ink"].map { role in
            "App selected row \(role) on desk, stage, unfocused stage, background, surface has 2.20:1 contrast; requires 3:1 (#888888 on #CCCCCC)."
        }
        #expect(colors.readabilityErrors.filter { $0.hasPrefix("App selected row ") } == expected)
    }

    @Test("Tertiary text names both insets and groups matching blends")
    func insetContrast() {
        var colors = LoopflowPalette.light.definition
        colors.textTertiary = colors.stage
        func insetErrors() -> [String] {
            colors.readabilityErrors.filter {
                $0.hasPrefix("App tertiary text on code well") || $0.hasPrefix("App tertiary text on request tint")
            }
        }
        #expect(insetErrors() == [
            "App tertiary text on code well has 1.10:1 contrast; requires 4.5:1 (#FFFFFF on #F3F3F3).",
            "App tertiary text on request tint has 1.19:1 contrast; requires 4.5:1 (#FFFFFF on #EBEBEB).",
        ])

        colors.text = colors.stage
        #expect(insetErrors() == [
            "App tertiary text on code well, request tint has 1.00:1 contrast; requires 4.5:1 (#FFFFFF on #FFFFFF)."
        ])
    }

    @Test("Selection visibility groups identical stages and tints in surface order")
    func textSelectionAliases() throws {
        var colors = try #require(ThemeDefinition.builtins.first { $0.name == "Contrast" }).palette.definition
        colors.textSelectionFill = colors.stage
        colors.diffRemoved = colors.diffAdded
        let errors = colors.readabilityErrors
        #expect(errors.contains(
            "App text selection on desk, stage, unfocused stage has 1.00:1 contrast; requires 1.25:1 (#000000 on #000000)."
        ))
        #expect(errors.contains(
            "App text selection on selected diff line on stage, selected diff line on unfocused stage has 1.00:1 contrast; requires 1.2:1 (#3D3512 on #3D3512)."
        ))
        #expect(errors.contains(
            "App text selection on added line on stage, added line on unfocused stage, " +
            "removed line on stage, removed line on unfocused stage has 1.00:1 contrast; requires 1.2:1 (#001E00 on #001E00)."
        ))
    }

    @Test("An opaque selection reports one selected ink failure across all Desktop backgrounds")
    func opaqueTextSelection() {
        var colors = LoopflowPalette.light.definition
        colors.textSelectionFill = ThemeRGB(0)
        colors.textSelectionInk = colors.textSelectionFill
        let errors = colors.readabilityErrors.filter { $0.hasPrefix("App selected text on ") }
        #expect(errors == [
            "App selected text on desk, stage, unfocused stage, surface, code well, request tint, added word, removed word, " +
            "added line on stage, added line on unfocused stage, removed line on stage, removed line on unfocused stage, " +
            "selected diff line on stage, selected diff line on unfocused stage, cursor row on stage, cursor row on unfocused stage " +
            "has 1.00:1 contrast; requires 4.5:1 (#000000 on #000000)."
        ])
    }

    @Test("Invalid opacity reports an error and clamps row and cursor colors",
          arguments: [(-0.2, 0.0), (1.5, 1.0)])
    func rowOpacityLimits(invalid: Double, limit: Double) {
        var colors = LoopflowPalette.light.definition
        colors.selectionFill = ThemePaint(rgb: ThemeRGB(0x888888), opacity: limit)
        colors.textSelectionFill = colors.stage
        let errors = colors.readabilityErrors
        let backgrounds = colors.selectedTextBackgrounds
        colors.selectionFill.opacity = invalid
        #expect(colors.readabilityErrors == errors + ["App paint opacity must be between 0 and 1."])
        #expect(colors.selectedTextBackgrounds == backgrounds)
    }

    @Test("Matching diff fills report each unreadable ink once")
    func diffWordAliases() {
        var colors = LoopflowPalette.light.definition
        colors.diffAdded = colors.text
        colors.diffRemoved = colors.text
        let errors = colors.readabilityErrors.filter { $0.hasPrefix("App text on ") || $0.hasPrefix("App secondary text on ") }
        #expect(errors == [
            "App text on added word, removed word has 1.00:1 contrast; requires 4.5:1 (#171615 on #171615).",
            "App secondary text on added word, removed word has 2.42:1 contrast; requires 4.5:1 (#565551 on #171615).",
        ])
    }

    @Test("A selected diff line groups identical stages and keeps the well separate")
    func selectedDiffLineAliases() throws {
        var colors = try #require(ThemeDefinition.builtins.first { $0.name == "Contrast" }).palette.definition
        colors.text = ThemeRGB(0x606060)
        colors.accentInk = ThemeRGB(0xFFFFFF)
        let errors = colors.readabilityErrors.filter { $0.hasPrefix("App selected diff line text") }
        #expect(errors == [
            "App selected diff line text on stage, unfocused stage has 1.72:1 contrast; requires 4.5:1 (#606060 on #3D3D3D).",
            "App selected diff line text on code well has 1.62:1 contrast; requires 4.5:1 (#606060 on #414141).",
        ])
    }

    @Test("Composer publishes the well over its inherited ground only when focused", arguments: [false, true])
    @MainActor
    func composerGround(focused: Bool) throws {
        let theme = try #require(ThemeDefinition.builtins.first {
            $0.palette.definition.background != $0.palette.definition.stage
        })
        let colors = theme.palette.definition
        var observed: ThemeRGB?
        let view = Composer(focused: focused) {
            GroundProbe { color, _ in observed = color }
        }
        .ground(.background)
        OffscreenSnapshot.host(view, size: NSSize(width: 320, height: 76), theme: theme, density: .compact)
            .layoutSubtreeIfNeeded()
        #expect(observed == (focused ? colors.codeWell.over(colors.background) : colors.background))
    }

    @Test("A list row inherits the list ground or publishes its own surface")
    @MainActor
    func listRowGround() {
        let theme = ThemeDefinition.dark
        var inherited: ThemeRGB?
        var overridden: ThemeRGB?
        let view = VStack {
            GroundProbe { color, _ in inherited = color }.listRowGround()
            GroundProbe { color, _ in overridden = color }.listRowGround(.surface)
        }
        .ground(.desk)
        OffscreenSnapshot.host(view, size: NSSize(width: 320, height: 100), theme: theme, density: .compact)
            .layoutSubtreeIfNeeded()
        #expect(inherited == theme.palette.definition.desk)
        #expect(overridden == theme.palette.definition.surface)
    }

    @Test("Raising and lowering a row changes its ground without resetting its label")
    @MainActor
    func rowGround() throws {
        let palette = LoopflowPalette.light
        var observed: (ground: ThemeRGB, identity: UUID)?
        func row(raised: Bool) -> some View {
            RowChrome(raised: raised, select: {}) {
                GroundProbe { observed = ($0, $1) }
            }
            .ground(.surfaceMuted)
            .environment(\.palette, palette)
        }
        let host = NSHostingView(rootView: row(raised: false))
        host.frame = NSRect(x: 0, y: 0, width: 180, height: 40)
        host.layoutSubtreeIfNeeded()
        let original = try #require(observed?.identity)
        #expect(observed?.ground == palette.definition.surfaceMuted)
        for raised in [true, false] {
            host.rootView = row(raised: raised)
            host.layoutSubtreeIfNeeded()
            #expect(observed?.ground == (raised ? palette.definition.stageUnfocused : palette.definition.surfaceMuted))
            #expect(observed?.identity == original)
        }
    }

    @Test("A clear shape leaves the stage fallback relative to the inner palette")
    @MainActor
    func clearGround() {
        var observed: ThemeRGB?
        let view = GroundProbe { color, _ in observed = color }
            .environment(\.palette, .light)
            .ground(nil, in: Rectangle())
        OffscreenSnapshot.host(view, size: NSSize(width: 40, height: 40), theme: .dark, density: .compact)
            .layoutSubtreeIfNeeded()
        #expect(observed == LoopflowPalette.light.definition.stage)
    }

    @Test("Floating shadows keep the theme tint at light and dark opacities")
    func floatingShadow() {
        let environment = EnvironmentValues()
        #expect(LoopflowPalette.light.shadow.resolve(in: environment).opacity == 0.12)
        #expect(LoopflowPalette.dark.shadow.resolve(in: environment).opacity == 0.22)

        var colors = LoopflowPalette.light.definition
        colors.shadow = ThemeRGB(0x34291F)
        var expected = colors.shadow.color.resolve(in: environment)
        expected.opacity = 0.12
        #expect(LoopflowPalette(colors).shadow.resolve(in: environment) == expected)
    }

    @Test("The Notice panel wraps messages and diagnostics to three lines within its window")
    @MainActor
    func noticeSize() {
        func size(_ text: String, machine: String? = nil) -> NSSize {
            let pill = NoticePill(notice: Notice(text, machine: machine), center: NoticeCenter(),
                                  palette: .light, widthLimit: 520)
            return NSHostingView(rootView: pill).intrinsicContentSize
        }
        let short = size("Saved")
        #expect(short.width > 0 && short.width < 520)
        #expect(size("Saved", machine: "locked").height > short.height)

        let twoLines = "one\ntwo"
        let threeLines = "one\ntwo\nthree"
        let long = String(repeating: "Cannot confirm. ", count: 20)
        for machine in [nil, long] {
            let three = size(threeLines, machine: machine)
            #expect(size(twoLines, machine: machine).height < three.height)
            let wrapped = size(long, machine: machine)
            #expect(wrapped.width <= 520)
            #expect(wrapped.height == three.height)
        }
        let diagnostic = size("Saved", machine: threeLines)
        #expect(size("Saved", machine: twoLines).height < diagnostic.height)
        #expect(size("Saved", machine: long).height == diagnostic.height)
    }

    @Test("A notice in a separate host paints the presenting window’s palette")
    @MainActor
    func noticeGround() throws {
        let pill = NoticePill(notice: Notice(" "), center: NoticeCenter(), palette: .light)
        func centerColor(in theme: ThemeDefinition) throws -> NSColor {
            let bitmap = try OffscreenSnapshot.render(pill, size: NSSize(width: 100, height: 40), theme: theme, density: .compact)
            return try #require(bitmap.colorAt(x: bitmap.pixelsWide / 2, y: bitmap.pixelsHigh / 2))
        }
        #expect(try centerColor(in: .dark) == centerColor(in: .light))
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

    @Test("Loopflow Dark and Terracotta retain the measured pane lift", arguments: ["Loopflow Dark", "Terracotta"])
    func referenceElevation(name: String) throws {
        let palette = try #require(ThemeDefinition.builtins.first { $0.name == name }).palette.definition
        #expect((1.169...1.181).contains(palette.stage.contrast(palette.desk)))
    }

    @Test("Reference themes retain selection contrast and link ink",
          arguments: ["Loopflow Dark", "Loopflow Light", "Terracotta"])
    func referenceSelection(name: String) throws {
        let palette = try #require(ThemeDefinition.builtins.first { $0.name == name }).palette
        let environment = EnvironmentValues()
        let desk = rgb(palette.definition.desk.color, environment)
        // The measured prototype reports the composited eight-bit swatches.
        let selected = composite(rgb(palette.selectionFill, environment), over: desk)
            .map { ($0 * 255).rounded() / 255 }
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
        #expect(CalloutTone.neutral.ink(in: palette) == palette.textSecondary)
        #expect(CalloutTone.warning.ink(in: palette) == palette.warning)
        #expect(CalloutTone.failure.ink(in: palette) == palette.failure)
        #expect(WorkTone.failure.ink(in: palette) == palette.failure)
        #expect(WorkTone.warning.ink(in: palette) == palette.warning)
    }

    @Test @MainActor func workListRowsUseTheReportedWordAndOmitIdleStatus() throws {
        let rows = try JSONDecoder().decode([WorkExecution].self, from: loadFixtureData("contract_work_executions.json"))
        let idle = try #require(rows.first { $0.status == .idle })
        let row = try WorkListRow(id: "task", title: "Draft", identifier: nil, status: WorkListRowStatus(idle)).inspect()
        #expect(try row.findAll(ViewType.Text.self).map { try $0.string() } == ["Draft"])
        #expect(row.findAll(ViewType.Shape.self) { (try? $0.fixedWidth()) == Spacing.sm }.isEmpty)

        let reported = try #require(rows.first { $0.failed })
        let failed = try WorkFixtureTransport.editing(reported) { $0["status_word"] = "Xyzzy" }
        let palette = LoopflowPalette.dark
        let failure = try WorkListRow(id: "task", title: "Draft", identifier: nil, status: WorkListRowStatus(failed))
            .environment(\.palette, palette).inspect()
        #expect(try failure.find(text: "Xyzzy").attributes().foregroundColor() == palette.failure)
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
        for focused in [false, true] {
            let row = WorkListRow(id: "task", title: "Draft", identifier: nil, status: .execution(word: "Waiting", mark: .filled(.warning), sentence: nil))
                .keyboardFocusRing(focused)
                .modifier(AppAppearance(appearance: appearance))
            let inspected = try row.inspect()
            #expect(try inspected.environment(\.palette).keyboardFocus == palette.keyboardFocus)
            #expect(try inspected.find(text: "Waiting").attributes().foregroundColor() == palette.warning)
            let ring = try inspected.find(ViewType.Shape.self) { (try? $0.strokeStyle()) != nil }
            #expect(try ring.opacity() == (focused ? 1 : 0))
            #expect(try ring.strokeStyle().lineWidth == 2)
            #expect(!ring.allowsHitTesting())
        }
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

private struct GroundProbe: View {
    @Environment(\.ground) private var ground
    @State private var identity = UUID()
    let observe: (ThemeRGB, UUID) -> Void

    var body: some View {
        let _ = observe(ground, identity)
        Color.clear
    }
}
#endif
