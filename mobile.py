from pathlib import Path
p=Path("swift/LoopflowiOSTests/MachineThemeTests.swift")
s=p.read_text().replace('        return [.light, .dark, terracotta]', '''        let terracottaLight = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta Light" })
        return [.light, .dark, terracotta, terracottaLight]''')
a=s.index('        let theme = try XCTUnwrap',s.index('    func testFollowUp'))
b=s.index('    func testWorkSearch',a)
s=s[:a]+r'''        let form = FollowUpForm(item: landing, kind: .followUp, file: { _ in }, close: {})
            .padding().ground(\.stage)
        for theme in try captureThemes() {
            let image = try await capture(themed(form, theme), name: "selection-follow-up-\(theme.name)") { window in
                let field = try XCTUnwrap(window.firstView(UITextField.self))
                XCTAssertTrue(field.becomeFirstResponder())
                field.insertText("Check offline recovery")
                field.selectAll(nil)
            }
            try checkSelection(image, theme: theme)
        }
    }

    func testInputFieldSelectionFollowsItsGround() async throws {
        let text = Binding.constant("Review the changes before merging")
        for theme in try captureThemes() {
            func check(_ field: some View, _ name: String, bare: Bool = false) async throws {
                let image = try await capture(themed(field.tint(theme.palette.text), theme),
                                              name: "selection-\(name)-\(theme.name)", interact: selectAll)
                // Terracotta Light clips the blue channel on its bare stage and surface.
                let clipped = bare && theme.name == "Terracotta Light"
                try checkSelection(image, theme: theme, expected: clipped ? ThemeRGB(0xD8C2BA) : nil)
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

    private func switchTheme<Content: View>(_ view: Content, in window: UIWindow) throws {
        try XCTUnwrap(window.rootViewController as? UIHostingController<Content>).rootView = view
    }

    func testUnpublishedGroundFollowsThemeSwitch() async throws {
        func field(_ theme: ThemeDefinition) -> some View {
            // Paint the stage without publishing it to exercise the environment default.
            themed(InputField("Reply", text: .constant("Review the changes"), style: .bare)
                .padding().background(theme.palette.stage), theme)
        }
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let image = try await capture(field(.dark), name: "selection-default-\(theme.name)") { window in
            try await self.selectAll(in: window)
            try self.switchTheme(field(theme), in: window)
        }
        try checkSelection(image, theme: theme)
    }

    func testListSearchCoversScrollingContentWithItsGround() async throws {
        let theme = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta Light" })
        let list = theme.palette.text.ignoresSafeArea()
            .modifier(MobileListSearch(prompt: "Repository name or path", text: .constant("Loopflow")))
            .ground(\.background)
        var barY = CGFloat.zero
        let image = try await capture(themed(list, theme), name: "selection-repository-\(theme.name)") { window in
            let search = try XCTUnwrap(window.firstView(UITextField.self))
            barY = search.convert(search.bounds, to: window).midY
            try await self.selectAll(in: window)
        }
        try checkSelection(image, theme: theme)
        // Sample the inset beside the field, where list content would otherwise show through.
        let strip = CGRect(x: 0, y: barY - 16, width: Spacing.sm, height: 32)
        let pixels = try XCTUnwrap(image.cgImage?.cropping(to: strip.applying(
            CGAffineTransform(scaleX: image.scale, y: image.scale))))
        try checkColor(UIImage(cgImage: pixels), fill: theme.palette.definition.background, theme: theme)
    }

'''+s[b:]
s=s.replace('        let terracottaLight = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta Light" })\n        for theme in try captureThemes() + [terracottaLight] {','        for theme in try captureThemes() {')
s=s.replace(r'.padding().background(theme.palette.codeWell).padding().background(theme.palette.stage)',r'.padding().codeWell(in: Rectangle()).padding().ground(\.stage)')
s=s.replace('composer.padding().background(theme.palette.surface)',r'composer.padding().ground(\.surface)')
s=s.replace('''        func switchTheme<Content: View>(_ view: Content, in window: UIWindow) throws {
            try XCTUnwrap(window.rootViewController as? UIHostingController<Content>).rootView = view
        }
''','')
s=s.replace('try switchTheme(chat(theme)', 'try self.switchTheme(chat(theme)')
s=s.replace('        let width = Int(image.size.width)', '''        try checkColor(image, fill: expected ?? theme.palette.definition.textSelectionFill, theme: theme)
    }

    private func checkColor(_ image: UIImage, fill: ThemeRGB, theme: ThemeDefinition) throws {
        let width = Int(image.size.width)''').replace('        let fill = expected ?? theme.palette.definition.textSelectionFill\n','').replace('Expected a selection in ','Expected a patch of ')
p.write_text(s)
