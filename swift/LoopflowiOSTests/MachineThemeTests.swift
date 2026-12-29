import CoreText
import Foundation
@testable import Loopflow
import SwiftUI
import ViewInspector
import UIKit
import XCTest
@testable import LoopflowDesign
@testable import LoopflowiOS
import LoopflowMobile

@MainActor
final class MachineThemeTests: XCTestCase {
    private let machineID = "machine-theme-\(UUID().uuidString)"

    override func tearDown() {
        UserDefaults.standard.removeObject(forKey: "theme-\(machineID)")
    }

    func testDesignFrameworkOwnsThePhoneThemesAndFonts() throws {
        let bundle = Bundle.loopflowDesignResources
        XCTAssertEqual(bundle.bundleURL.lastPathComponent, "LoopflowDesign.framework")
        let fonts = bundle.urls(forResourcesWithExtension: "ttf", subdirectory: "Fonts") ?? []
        let catalogue = try XCTUnwrap(bundle.url(forResource: "Catalogue", withExtension: nil, subdirectory: "Themes"))
        XCTAssertEqual(fonts.count, 9)
        XCTAssertEqual(try ThemeFile.directory(catalogue).count, 24)
        XCTAssertEqual(ThemeDefinition.builtins.count, 24)
        XCTAssertEqual(ThemeDefinition.builtins.filter(\.isDark).count, 12)

        LoopflowDesign.bootstrapLoopflowApp()
        let atkinson = CTFontCreateWithName(Typography.sansFace as CFString, Typography.iPhoneTextSize, nil)
        XCTAssertEqual(CTFontCopyPostScriptName(atkinson) as String, Typography.sansFace)
        let fontURL = try XCTUnwrap(CTFontCopyAttribute(atkinson, kCTFontURLAttribute) as? URL)
        XCTAssertTrue(fonts.map(\.standardizedFileURL).contains(fontURL.standardizedFileURL))
    }

    private func builtin(_ name: String) throws -> ThemeDefinition {
        try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == name })
    }

    private func captureThemes() throws -> [ThemeDefinition] {
        try [.light, .dark, builtin("Terracotta"), builtin("Terracotta Light")]
    }

    private func themed(_ view: some View, _ theme: ThemeDefinition) -> some View {
        view.environment(\.theme, theme).environment(\.palette, theme.palette)
            .environment(\.colorScheme, theme.colorScheme)
    }

    private func selectAll(in window: UIWindow) async throws {
        if let editor = window.firstView(UITextView.self) {
            XCTAssertTrue(editor.becomeFirstResponder())
            await Task.yield()
            editor.selectAll(nil)
            XCTAssertEqual(editor.selectedRange.length, editor.text.utf16.count)
        } else {
            let field = try XCTUnwrap(window.firstView(UITextField.self))
            XCTAssertTrue(field.becomeFirstResponder())
            field.selectAll(nil)
        }
    }

    func testFollowUpSelectionOnMobileStage() async throws {
        let client = try HeldServer(machineID: machineID).client()
        let review = try await client.query.workReview(WorkId(HeldServer.repository), after: nil, on: machineID)
        let row = try XCTUnwrap(review.landed.first { !$0.open })
        let landing = ReviewLanding(row: row, parent: nil, proofMachine: nil, mergeCommit: nil,
                                    retainedPages: [], followUps: [])
        let form = FollowUpForm(item: landing, kind: .followUp, file: { _ in }, close: {})
            .padding().ground(\.stage)
        for theme in try captureThemes() {
            let image = try await capturePixels(themed(form, theme), name: "selection-follow-up-\(theme.name)") { window in
                let field = try XCTUnwrap(window.firstView(UITextField.self))
                XCTAssertTrue(field.becomeFirstResponder())
                assertTyping(field, .prose)
                field.insertText("Check offline recovery")
                field.selectAll(nil)
            }
            try checkSelection(image, theme: theme)
        }
    }

    func testInputsAreLiteralUnlessProse() async throws {
        var note = "Note"
        var instructions = "Work"
        let fields = VStack {
            TextField("Raw", text: .constant("Single"))
            TextField("Raw", text: .constant("Vertical"), axis: .vertical)
            TextEditor(text: .constant("Raw"))
            InputField("Title", text: .constant("Title"))
            InputField("Note", text: Binding(get: { note }, set: { note = $0 }), lines: .growing(1...6))
                .prose()
            InputField("Work instructions", text: Binding(get: { instructions }, set: { instructions = $0 }),
                       lines: .editor, style: .bare)
                .prose()
            InputField.search("Search", text: .constant("Search"))
            InputField.code("Agents", text: .constant("Code"))
        }
        try await capture(fields, name: "input-punctuation") { window in
            let command = #"lf worktree create "auth probe" --stack"#
            @MainActor func check(_ input: UIView & UIKeyInput, _ expected: TypingTraits, line: UInt = #line) {
                XCTAssertTrue(input.becomeFirstResponder(), line: line)
                input.selectAll(nil)
                input.insertText(command)
                assertTyping(input, expected, line: line)
            }

            @MainActor func field(_ text: String) throws -> UITextField {
                try XCTUnwrap(window.firstView(UITextField.self) { $0.text == text })
            }
            @MainActor func editor(_ text: String) throws -> UITextView {
                try XCTUnwrap(window.firstView(UITextView.self) { $0.text == text })
            }
            try check(field("Single"), .raw)
            try check(editor("Vertical"), .raw)
            try check(editor("Raw"), .raw)
            try check(field("Title"), .literal)
            try check(field("Search"), .literal)
            try check(editor("Code"), .literal)
            try check(editor(note), .prose)
            try await Self.until { note == command }
            try check(editor(instructions), .prose)
            XCTAssertEqual(instructions, command)
        }
    }

    func testInputFieldSelectionFollowsItsGround() async throws {
        let text = Binding.constant("Review the changes before merging")
        for theme in try captureThemes() {
            func check(_ field: some View, _ name: String, bare: Bool = false) async throws {
                let image = try await capturePixels(themed(field.tint(theme.palette.text), theme),
                                              name: "selection-\(name)-\(theme.name)", interact: selectAll)
                try checkSelection(image, theme: theme, bare: bare)
            }
            let field = InputField("Instructions", text: text)
            try await check(field.padding().ground(\.stage), "well")
            try await check(field.padding().ground(theme.isDark ? \.surface : \.background), "off-stage")
            try await check(InputField("Reply", text: text, lines: .growing(1...6), style: .bare)
                .padding().ground(\.stage), "growing", bare: true)
            try await check(InputField("Work instructions", text: text, lines: .editor, style: .bare)
                .frame(height: 170).padding().modifier(BorderedSurface()).padding().ground(\.background),
                "editor", bare: true)
        }
    }

    private func switchTheme<Content: View>(_ view: Content, in window: UIWindow) async throws {
        try XCTUnwrap(window.rootViewController as? UIHostingController<Content>).rootView = view
        window.layoutIfNeeded()
        // UIKit repaints the active selection on the next frame after tintColor changes.
        let update = UIUpdateLink(view: window)
        update.addAction(to: .afterUpdateComplete) { link, _ in link.isEnabled = false }
        update.requiresContinuousUpdates = true
        update.isEnabled = true
        defer { update.isEnabled = false }
        try await Self.until { !update.isEnabled }
    }

    func testUnpublishedGroundFollowsThemeSwitch() async throws {
        func field(_ theme: ThemeDefinition) -> some View {
            // Paint the stage without publishing it to exercise the environment default.
            themed(InputField("Reply", text: .constant("Review the changes"), style: .bare)
                .padding().background(theme.palette.definition.stage.color), theme)
        }
        let theme = try builtin("Terracotta")
        let image = try await capturePixels(field(.dark), name: "selection-default-\(theme.name)") { window in
            try await self.selectAll(in: window)
            try await self.switchTheme(field(theme), in: window)
        }
        try checkSelection(image, theme: theme)
    }

    func testListRowGroundPaintsTheFieldAndItsSelection() async throws {
        for theme in try [ThemeDefinition.dark, builtin("Terracotta Light")] {
            let colors = theme.palette.definition
            for raised in [false, true] {
                let ground = raised ? colors.surface : colors.background
                let list = List {
                    InputField("Instructions", text: .constant("Review the changes"), style: .bare)
                        .listRowGround(raised ? \.surface : nil)
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .ground(\.background)

                var frame = CGRect.zero
                let name = raised ? "surface" : "inherited"
                let image = try await capturePixels(themed(list, theme), name: "selection-row-\(name)-\(theme.name)") { window in
                    try await self.selectAll(in: window)
                    let field = try XCTUnwrap(window.firstView(UITextField.self))
                    frame = field.convert(field.bounds, to: window)
                }
                // Only sample inside the bare field, away from the list background.
                let field = try crop(image, to: frame)
                try checkColor(field, fill: ground, theme: theme)
                try checkColor(field, fill: colors.mobileTextSelection(on: ground), theme: theme)
            }
        }
    }

    func testListSearchCoversScrollingContentWithItsGround() async throws {
        let theme = try builtin("Terracotta Light")
        let list = theme.palette.text.ignoresSafeArea()
            .modifier(MobileListSearch(prompt: "Repository name or path", text: .constant("Loopflow")))
            .ground(\.background)
        var strip = CGRect.zero
        let image = try await capturePixels(themed(list, theme), name: "selection-repository-\(theme.name)") { window in
            let search = try XCTUnwrap(window.firstView(UITextField.self))
            XCTAssertTrue(search.becomeFirstResponder())
            search.selectAll(nil)
            // Sample the inset beside the field, where list content would otherwise show through.
            let frame = search.convert(search.bounds, to: window)
            strip = CGRect(x: 0, y: frame.minY, width: Spacing.lg, height: frame.height)
        }
        try checkSelection(image, theme: theme)
        try checkColor(crop(image, to: strip), fill: theme.palette.definition.background, theme: theme)
    }

    private func crop(_ image: UIImage, to frame: CGRect) throws -> UIImage {
        let pixels = frame.applying(CGAffineTransform(scaleX: image.scale, y: image.scale))
        return UIImage(cgImage: try XCTUnwrap(image.cgImage?.cropping(to: pixels)))
    }

    func testWorkSearchSelectionFollowsTheMachineTheme() async throws {
        let feed = TaskFeed(client: try HeldServer(machineID: machineID).client())
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until { feed.loaded }
        let work = NavigationStack {
            TaskListView(feed: feed, machineMenu: .fixture, open: { _ in }, scope: nil, active: nil,
                         agentsExpanded: .constant(false), stepIn: { _ in })
        }
        for theme in try captureThemes() {
            feed.search = ""
            let image = try await capturePixels(themed(work, theme), name: "selection-search-\(theme.name)") { window in
                let search = try XCTUnwrap(window.firstView(UITextField.self))
                let prompt = try XCTUnwrap(search.attributedPlaceholder)
                XCTAssertEqual(prompt.string, "Search Work")
                XCTAssertEqual(prompt.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? UIColor,
                               UIColor(theme.palette.textSecondary))
                XCTAssertEqual(search.returnKeyType, .search)
                XCTAssertTrue(search.becomeFirstResponder())
                search.insertText("Loopflow")
                try await Self.until { feed.search == "Loopflow" }
                search.selectAll(nil)
            }
            try checkSelection(image, theme: theme)
        }
    }

    func testTaskFileViewRendersCodeSurfaceAcrossThemes() async throws {
        let server = try HeldServer(machineID: machineID)
        let client = server.client()
        let task = try await client.task(id: HeldServer.task(1))
        let steps = (1...12).map { index in
            """
            func step\(index)() async throws {
                // Restore the previous session
                let attempt = \(index)
                try await reconnect(attempt)
                log("Connection restored after retrying the previous request")
            }

            """
        }
        await server.showFile("Reconnect.swift", content: steps.joined(separator: "\n"))
        await server.showFile("Version.swift", content: "let version = 2\n")
        await server.showFile("Empty.swift", content: "")

        func file(_ path: String, line: Int? = nil) -> some View {
            let sheet = MobileSheetStack()
            sheet.present(.file(path: path, line: line))
            return MobileSheetContainerView(stack: sheet) { _ in
                TaskFileView(client: client, task: task, path: path, line: line)
            }
        }
        for theme in try captureThemes() {
            let long = file("Reconnect.swift", line: 39)
            var viewport = CGRect.zero
            let image = try await capturePixels(themed(long, theme), name: "task-file-\(theme.name)") { window in
                try await Self.until {
                    guard let scroll = window.firstView(UIScrollView.self, matching: {
                        $0.contentOffset.y > 0 && $0.contentSize.width > $0.bounds.width
                    }) else { return false }
                    viewport = scroll.convert(scroll.bounds, to: window)
                    return true
                }
            }
            let palette = theme.palette.definition
            // Sample both edges at the vertical center, clear of the gutter and the cited text.
            for x in [viewport.minX, viewport.maxX - Spacing.md] {
                let edge = CGRect(x: x, y: viewport.midY - Spacing.sm, width: Spacing.md, height: 2 * Spacing.sm)
                try checkColor(crop(image, to: edge), fill: palette.selectionFill.over(palette.stage), theme: theme)
            }
            try await capture(themed(file("Version.swift"), theme), name: "task-file-short-\(theme.name)")
            try await capture(themed(file("Empty.swift"), theme), name: "task-file-empty-\(theme.name)")
        }
    }

    func testTaskDiffViewRendersDiffSurfaceAcrossThemes() async throws {
        let server = try HeldServer(machineID: machineID)
        let path = HeldServer.changedPath
        await server.showTruncatedHunk("""
            @@ -40,5 +40,6 @@
             func reconnect() async throws {
            -    let mode = Mode.offline
            +    let mode = Mode.automatic
                 try await connect(mode)
            +    log("Connection restored after retrying the previous request")
             }
            """)
        let client = server.client()
        let task = try await client.task(id: HeldServer.task(1))
        let sheet = MobileSheetStack()
        sheet.present(.diff(path: path, line: 42))
        let view = MobileSheetContainerView(stack: sheet) { _ in
            TaskDiffView(client: client, task: task, path: path, line: 42, sheet: sheet, machine: client.machineID)
        }
        for theme in try captureThemes() {
            let image = try await capturePixels(themed(view, theme), name: "task-diff-\(theme.name)") { window in
                try await Self.until {
                    window.firstView(UIScrollView.self) { $0.contentSize.width > $0.bounds.width } != nil
                }
            }
            let palette = theme.palette.definition
            try checkColor(image, fill: palette.diffRemoved, theme: theme)
            try checkColor(image, fill: palette.diffAdded, theme: theme)
            try checkColor(image, fill: palette.selectionFill.over(palette.stage), theme: theme)
        }
    }

    func testDiffNoteSelectionIncludesTheCodeWell() async throws {
        let file = try XCTUnwrap(ReviewDiff.parse("""
        diff --git a/main.swift b/main.swift
        --- a/main.swift
        +++ b/main.swift
        @@ -1 +1 @@
        -let version = 1
        +let version = 2

        """).files.first)
        let comments = ReviewComments()
        comments.select(path: file.path, side: .new, revision: "head", line: 1, extend: false)
        comments.draft = "Check the version number"
        let diff = ChatTurnDiffFile(file: file, before: "base", after: "head", comments: comments, canNote: true)
            .padding().codeWell().padding().ground(\.stage)
        for theme in try captureThemes() {
            let image = try await capturePixels(themed(diff, theme), name: "selection-note-\(theme.name)") { window in
                try await self.selectAll(in: window)
                let note = try XCTUnwrap(window.firstView(UITextView.self) { $0.isFirstResponder })
                assertTyping(note, .prose)
            }
            try checkSelection(image, theme: theme)
        }
    }

    func testComposerSelectionFollowsTheMachineTheme() async throws {
        let model = SessionChatModel()
        model.draft = "Review the changes before merging"
        let actions = SessionChatActions(steer: { _, _, _ in throw CancellationError() },
            loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in })
        let composer = ChatComposerControls(model: model, actions: actions, canSend: true, modelSwitcher: nil)
        func chat(_ theme: ThemeDefinition) -> some View {
            themed(composer.padding().ground(\.surface).tint(theme.palette.text), theme)
        }
        let range = NSRange(location: 7, length: 11)
        for theme in try captureThemes() {
            let initial: ThemeDefinition = theme.isDark ? .dark : .light
            let image = try await capturePixels(chat(initial), name: "selection-chat-\(theme.name)") { window in
                let editor = try XCTUnwrap(window.firstView(ChatComposerInputIOS.Editor.self))
                XCTAssertTrue(editor.becomeFirstResponder())
                editor.selectedRange = range
                if theme != initial { try await self.switchTheme(chat(theme), in: window) }
                XCTAssertTrue(editor.isFirstResponder)
                XCTAssertEqual(editor.selectedRange, range)
            }
            try checkSelection(image, theme: theme, bare: true)
        }
    }

    func testReviewSelectionFollowsThePageAppearance() {
        for theme in [ThemeDefinition.light, .dark] {
            var environment = EnvironmentValues()
            environment.colorScheme = theme.colorScheme
            let tint = LoopflowPalette.reviewPageSelectionTint(for: theme.colorScheme).resolve(in: environment)
            let page = theme.palette.definition
            let channels = [tint.red, tint.green, tint.blue].map(Double.init)
            // WebKit composites the tint at 20% opacity over the page background.
            let fill = zip(channels, page.background.channels).map { ink, background in
                0.2 * ink + 0.8 * background
            }
            for (actual, expected) in zip(fill, page.textSelectionFill.channels) {
                XCTAssertEqual(actual, expected, accuracy: 0.000001, theme.name)
            }
        }
    }

    private func checkSelection(_ image: UIImage, theme: ThemeDefinition, bare: Bool = false) throws {
        // Terracotta Light clips the blue channel on its bare stage and surface.
        let clipped = bare && theme.name == "Terracotta Light"
        let fill = clipped ? ThemeRGB(0xD8C2BA) : theme.palette.definition.textSelectionFill
        try checkColor(image, fill: fill, theme: theme)
    }

    private func checkColor(_ image: UIImage, fill: ThemeRGB, theme: ThemeDefinition) throws {
        let width = Int(image.size.width), height = Int(image.size.height)
        let space = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.draw(try XCTUnwrap(image.cgImage), in: CGRect(origin: .zero, size: image.size))
        let bytes = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        let rgb = fill.channels.map { Int(($0 * 255).rounded()) }
        // A word-sized patch excludes stray antialiased glyph pixels.
        var count = 0
        for i in stride(from: 0, to: width * height * 4, by: 4) {
            if abs(Int(bytes[i]) - rgb[0]) <= 1 && abs(Int(bytes[i + 1]) - rgb[1]) <= 1
                && abs(Int(bytes[i + 2]) - rgb[2]) <= 1 {
                count += 1
                if count > 300 { return }
            }
        }
        XCTFail("Expected a patch of \(fill.css) for \(theme.name)")
    }

    func testCountTypographyUsesEqualDigitWidths() {
        func width(_ digits: String, tabular: Bool) -> CGFloat {
            let font = tabular ? Typography.meta.monospacedDigit() : Typography.meta
            let label = Text(verbatim: digits).font(font).fixedSize().dynamicTypeSize(.large)
            return UIHostingController(rootView: label).sizeThatFits(in: CGSize(width: 320, height: 100)).width
        }
        XCTAssertLessThan(width("11111111", tabular: false), width("88888888", tabular: false))
        XCTAssertEqual(width("11111111", tabular: true), width("88888888", tabular: true), accuracy: 0.5)
    }

    private func answer(_ value: String?, files: [[String: String]] = []) throws -> RawJSON {
        let declaration: [String: Any] = [
            "path": "/m/.lf/config.yaml", "key": "theme", "value": value as Any,
            "lifecycle": "next_read", "themes": files
        ]
        return RawJSON(try JSONSerialization.data(withJSONObject: declaration))
    }

    func testPersonalAndGhosttyColorsSurviveOfflineLaunch() throws {
        let raw = try answer("light:Catppuccin Latte,dark:Night", files: [
            ["name": "Catppuccin Latte", "source": "personal",
             "text": "background=eff1f5\nforeground=4c4f69\npalette=4=1e66f5\nloopflow-working-ink=123456"],
            ["name": "Night", "source": "ghostty", "text": "background=171924\nforeground=cad2ef"]
        ])
        let connection = MachineConnection()
        let client = try HeldServer(machineID: machineID).client()
        connection.connect(client)
        connection.rememberTheme(raw, from: client)
        let light = connection.theme(dark: false)
        XCTAssertEqual(light.palette.definition.background.hex, 0xEFF1F5)
        XCTAssertEqual(light.palette.definition.workingTone.inkRGB.hex, 0x123456)
        XCTAssertEqual(light.terminal.indexed[4].hex, 0x1E66F5)
        XCTAssertEqual(connection.theme(dark: true).terminal.background.hex, 0x171924)

        let relaunched = MachineConnection()
        relaunched.connect(try HeldServer(machineID: machineID).client())
        XCTAssertEqual(relaunched.theme(dark: false), light)
        XCTAssertEqual(relaunched.theme(dark: true).name, "Night")
    }

    func testReplacedConnectionCannotOverwriteTheSameMachinesCache() throws {
        let connection = MachineConnection()
        let server = try HeldServer(machineID: machineID)
        let old = server.client()
        connection.connect(old)
        connection.connect(server.client())
        connection.rememberTheme(try answer("Fig"), from: old)
        XCTAssertNil(UserDefaults.standard.object(forKey: "theme-\(machineID)"))
        XCTAssertEqual(connection.theme(dark: true), .dark)
    }

    func testOldStringCacheAndUnreadableOrUnknownSidesDrawLoopflow() throws {
        UserDefaults.standard.set("Fig", forKey: "theme-\(machineID)")
        let connection = MachineConnection()
        let client = try HeldServer(machineID: machineID).client()
        connection.connect(client)
        XCTAssertEqual(connection.theme(dark: true), .dark)
        let files = [
            ["name": "Broken", "source": "personal", "text": "background=ffffff\nforeground=000000\nloopflow-text=ffffff"]
        ]
        connection.rememberTheme(try answer("Broken", files: files), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertEqual(connection.theme(dark: true), .light)
        connection.rememberTheme(try answer("light:Broken,dark:Fig", files: files), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertEqual(connection.theme(dark: true).name, "Fig")
        connection.rememberTheme(try answer("light:Fig Leaf,dark:Unknown"), from: client)
        XCTAssertEqual(connection.theme(dark: false).name, "Fig Leaf")
        XCTAssertEqual(connection.theme(dark: true), .dark)
        connection.rememberTheme(try answer(nil), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertNil(connection.themeNotice)
    }

    func testOfflineNoticeSurvivesFailedChecksAndClearsOnSameNameRepair() async throws {
        let server = try HeldServer(machineID: machineID)
        let connection = MachineConnection()
        let client = server.client()
        connection.connect(client)
        let broken = try answer("light:Fig Leaf,dark:Night", files: [
            ["name": "Night", "source": "personal", "text": "broken"]
        ])
        connection.rememberTheme(broken, from: client)
        let notice = try XCTUnwrap(connection.themeNotice)
        XCTAssertEqual(connection.theme(dark: true), .dark)
        XCTAssertEqual(notice.problems.first?.fix(in: notice.places), "Repair or remove “Night” in your Machine’s themes folder.")

        let relaunched = MachineConnection()
        relaunched.connect(server.client(control: { throw URLError(.notConnectedToInternet) }))
        XCTAssertEqual(relaunched.themeNotice, notice)
        let offline = await relaunched.refreshTheme()
        XCTAssertNotNil(offline)
        XCTAssertEqual(relaunched.themeNotice, notice)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Fig Leaf")

        relaunched.connect(server.client())
        defer { relaunched.feed?.invalidate() }
        let old = RawJSON(Data(#"{"path":"/m/.lf/config.yaml","key":"theme","value":"Fig","lifecycle":"next_read"}"#.utf8))
        await server.showTheme(old)
        let legacy = await relaunched.refreshTheme()
        XCTAssertEqual(legacy, "Update lf on your Machine to check theme files.")
        XCTAssertEqual(relaunched.themeNotice, notice)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Fig Leaf")
        XCTAssertEqual(UserDefaults.standard.data(forKey: "theme-\(machineID)"), broken.bytes)

        await server.showTheme(try answer("light:Fig Leaf,dark:Night", files: [
            ["name": "Night", "source": "personal", "text": "background=171924\nforeground=cad2ef"]
        ]))
        let repair = await relaunched.refreshTheme()
        XCTAssertNil(repair)
        XCTAssertNil(relaunched.themeNotice)
        XCTAssertEqual(relaunched.theme(dark: true).name, "Night")
        connection.connect(try HeldServer(machineID: machineID).client())
        XCTAssertNil(connection.themeNotice)
        XCTAssertEqual(connection.theme(dark: true).name, "Night")
    }

    func testMachineMenuAndNoticeFollowThePairing() throws {
        let root = MachineConnectionView()
        let client = try HeldServer(machineID: machineID).client()
        root.connection.connect(client)
        root.connection.rememberTheme(try answer("Onxy"), from: client)
        let deck = try root.inspect().find(MobileDeckView.self).actualView()
        deck.deck.homePage = .work
        try deck.inspect().find(button: "Theme problem").tap()
        root.connection.connect(try HeldServer(machineID: UUID().uuidString).client())
        XCTAssertNil(root.connection.themeNotice)
        let other = try root.inspect().find(MobileDeckView.self).actualView()
        other.deck.homePage = .work
        XCTAssertThrowsError(try other.inspect().find(button: "Theme problem"))
    }

    func testThemeProblemAcrossAppearances() async throws {
        XCTAssertNotNil(UIImage(systemName: "desktopcomputer.trianglebadge.exclamationmark"))
        let raw = try answer("light:Broken,dark:Onxy", files: [
            ["name": "Broken", "source": "personal", "text": "background=ffffff\nforeground=000000\nloopflow-accent-text=ffffff\nloopflow-accent=ffffff"],
            ["name": "Loopflow Dark", "source": "personal", "text": "broken"]
        ])
        let root = MachineConnectionView()
        let client = try HeldServer(machineID: machineID).client()
        root.connection.connect(client)
        root.connection.rememberTheme(raw, from: client)
        let deck = try root.inspect().find(MobileDeckView.self).actualView()
        let notice = try XCTUnwrap(root.connection.themeNotice)
        XCTAssertEqual(notice.problems.count, 3)
        let feed = deck.feed
        defer { try? feed.forget() }
        await feed.start()
        try await Self.until(for: .seconds(3)) { feed.loaded }
        let sheet = MachineThemeNoticeView(notice: notice, check: root.connection.refreshTheme)
        let labels = try sheet.inspect().findAll(ViewType.Text.self).map { try $0.string() }
        for problem in notice.problems {
            XCTAssertTrue(labels.contains(problem.sentence))
            XCTAssertTrue(labels.contains(problem.fix(in: notice.places)))
            if let detail = problem.detail { XCTAssertTrue(labels.contains(detail)) }
        }
        let list = try deck.inspect().find(TaskListView.self).actualView()
        let work = NavigationStack { list }
        for theme in try captureThemes() {
            try await capture(themed(sheet, theme), name: "theme-problem-sheet-\(theme.name)")
            try await capture(themed(work, theme), name: "theme-problem-worklist-\(theme.name)")
        }
    }
}
