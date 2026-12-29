#if os(macOS)
import LoopflowDesign
import AppKit
import Foundation
import Loopflow
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowMac

@Suite("Settings navigation and preferences", .serialized)
@MainActor
struct SettingsWorkflowTests {
    @Test func sidebarSeparatesPersonalPreferencesFromProjectConfiguration() throws {
        var navigation = SettingsNavigation()
        let appearance = AppearanceStore(paths: .temporary(), systemDark: false)
        let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                                    appearance: appearance, checkout: nil)
        let sidebar = { try window.inspect().find(viewWithId: "settings-sidebar") }
        let panes = try sidebar()
        for pane in SettingsPane.allCases {
            _ = try panes.find(viewWithId: pane).find(text: pane.rawValue)
        }
        try panes.find(viewWithId: SettingsPane.agents).find(ViewType.Button.self).tap()
        #expect(navigation.pane == .agents)

        navigation.search = "shortcuts"
        let filtered = try sidebar()
        #expect(filtered.findAll(RexIconButton.self).count == 1)
        try filtered.find(InputField.self).find(RexIconButton.self).button().tap()
        #expect(navigation.search.isEmpty)
        _ = try sidebar().find(viewWithId: SettingsPane.appearance)

        navigation.search = "theme"
        try sidebar().find(InputField.self).callOnExitCommand()
        #expect(navigation.search.isEmpty)

        navigation.search = "  CuTs "
        let results = try sidebar()
        #expect(try results.find(text: "Shortcuts").string() == "Shortcuts")
        #expect(throws: (any Error).self) { try results.find(text: "Appearance") }
        try results.find(ViewType.TextField.self).callOnSubmit()
        _ = try window.inspect().find(KeyboardShortcutsView.self)

        navigation.open(.mobile)
        _ = try window.inspect().find(MobileSettings.self)
        navigation.open(.machines)
        _ = try window.inspect().find(ScopedSettings.self)
        navigation.open(.project)
        _ = try window.inspect().find(text: "Choose a checkout to edit its settings.")
        navigation.open(.appearance)
        #expect(navigation.search.isEmpty)
        _ = try window.inspect().find(ThemeChooser.self)
    }

    private func enableAutomaticSubstitutions() -> [String: Any] {
        LoopflowDesign.bootstrapLoopflowApp()
        let defaults = UserDefaults.standard
        let domain = UserDefaults.argumentDomain
        let previous = defaults.volatileDomain(forName: domain)
        var enabled = previous
        enabled["NSAutomaticQuoteSubstitutionEnabled"] = true
        enabled["NSAutomaticDashSubstitutionEnabled"] = true
        enabled["NSAutomaticTextReplacementEnabled"] = true
        enabled["NSAutomaticSpellingCorrectionEnabled"] = true
        defaults.setVolatileDomain(enabled, forName: domain)
        return previous
    }

    @Test(arguments: [InputField.Lines.one, .growing(1...6)])
    func fieldsKeepTypedTextVerbatimWhenFocused(lines: InputField.Lines) throws {
        let previous = enableAutomaticSubstitutions()
        defer { UserDefaults.standard.setVolatileDomain(previous, forName: UserDefaults.argumentDomain) }

        let (baseline, rawHost) = CompanionFixture.mount(TextField("Raw", text: .constant("")).textFieldStyle(.plain))
        defer { baseline.contentView = nil }
        rawHost.layoutSubtreeIfNeeded()
        let raw = try #require(rawHost.firstDescendant(ofType: NSTextField.self))
        try #require(baseline.makeFirstResponder(raw))
        let shared = try #require(raw.currentEditor() as? NSTextView)
        let replacement = shared.isAutomaticTextReplacementEnabled
        defer { shared.isAutomaticTextReplacementEnabled = replacement }

        // A previous InputField may have cleared replacement in another window.
        try #require(baseline.makeFirstResponder(nil))
        shared.isAutomaticTextReplacementEnabled = true
        try #require(baseline.makeFirstResponder(raw))
        try #require(shared.isAutomaticTextReplacementEnabled)
        try #require(shared.isAutomaticSpellingCorrectionEnabled)
        let underlines = shared.isContinuousSpellCheckingEnabled
        try #require(baseline.makeFirstResponder(nil))

        var draft = ""
        let field = InputField("Note", text: Binding(get: { draft }, set: { draft = $0 }), lines: lines)
        let (window, host) = CompanionFixture.mount(field)
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        let input = try #require(host.firstDescendant(ofType: NSTextField.self) { $0.isEditable })
        try #require(window.makeFirstResponder(input))
        let editor = try #require(input.currentEditor() as? NSTextView)
        #expect(editor === shared)
        #expect(!editor.isAutomaticQuoteSubstitutionEnabled)
        #expect(!editor.isAutomaticDashSubstitutionEnabled)
        #expect(!editor.isAutomaticTextReplacementEnabled)
        #expect(!editor.isAutomaticSpellingCorrectionEnabled)
        #expect(editor.isContinuousSpellCheckingEnabled == underlines)

        let note = #"omw "auth probe" --stack"#
        editor.insertText(note, replacementRange: NSRange(location: 0, length: 0))
        #expect(draft == note)
    }

    @Test func editorsKeepTypedTextVerbatimAndOnlyCodeUsesMono() throws {
        let previous = enableAutomaticSubstitutions()
        defer { UserDefaults.standard.setVolatileDomain(previous, forName: UserDefaults.argumentDomain) }

        var yaml = "agents:\n  - codex"
        let fields = VStack(spacing: 0) {
            TextEditor(text: .constant("Raw"))
            InputField("Note", text: .constant("Prose"), lines: .editor)
            InputField.code("Agents", text: Binding(get: { yaml }, set: { yaml = $0 }))
        }
        let host = OffscreenSnapshot.host(fields, size: CGSize(width: 320, height: 195), theme: .dark, density: .compact)
        host.layoutSubtreeIfNeeded()

        let raw = try #require(host.firstDescendant(ofType: NSTextView.self) { $0.string == "Raw" })
        let prose = try #require(host.firstDescendant(ofType: NSTextView.self) { $0.string == "Prose" })
        let code = try #require(host.firstDescendant(ofType: NSTextView.self) { $0.string == yaml })
        for editor in [raw, prose, code] {
            let usesDefaults = editor === raw
            #expect(editor.isAutomaticQuoteSubstitutionEnabled == usesDefaults)
            #expect(editor.isAutomaticDashSubstitutionEnabled == usesDefaults)
            #expect(editor.isAutomaticTextReplacementEnabled == usesDefaults)
            #expect(editor.isAutomaticSpellingCorrectionEnabled == usesDefaults)
        }
        #expect(prose.isContinuousSpellCheckingEnabled == raw.isContinuousSpellCheckingEnabled)
        #expect(prose.font?.fontName != Typography.monoFace)
        #expect(code.font?.fontName == Typography.monoFace)

        let args = #"args: ["--fast"]"#
        code.insertText(args, replacementRange: NSRange(location: 0, length: yaml.utf16.count))
        #expect(yaml == args)
    }

    @Test func appSearchFindsLocalPreferencesWithoutWaitingForTheCatalog() throws {
        var navigation = SettingsNavigation()
        let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                                    appearance: AppearanceStore(paths: .temporary(), systemDark: false),
                                    checkout: nil)
        let matches: [(String, SettingsMatch)] = [
            ("Queue", .chatBusySendMode), ("Essential", .chatActivity), ("theme", .theme),
            ("comfortable", .interfaceDensity), ("QR", .mobileAccess),
            ("File access", .fileAccess), ("Full Disk Access", .fileAccess),
            ("Desktop", .fileAccess), ("Privacy", .fileAccess),
            ("Find position", .chatFindCorner), ("Live tail", .chatLiveTail),
            ("Content size", .contentSize), ("Code size", .codeSize), ("Notifications", .notifications),
            ("Next Waiting Work", .shortcut(WorkAction.nextWaiting.shortcut)),
        ]
        for (query, result) in matches {
            navigation.search = query
            let sidebar = try window.inspect().find(viewWithId: "settings-sidebar")
            try sidebar.find(ViewType.TextField.self).callOnSubmit()
            #expect(navigation.pane == result.pane)
            let detail = try window.inspect().find(viewWithId: "settings-detail")
            try #require((try? detail.find(viewWithId: result.id)) != nil, "Missing setting for \(query) (\(result.id))")
        }
        navigation.search = "appear"
        navigation.move(1, in: navigation.matches(in: []))
        let sidebar = try window.inspect().find(viewWithId: "settings-sidebar")
        try sidebar.find(ViewType.TextField.self).callOnSubmit()
        #expect(navigation.highlightedKey == SettingsMatch.appearanceMode.id)

    }

    @Test func interfaceDensityChangesGeometryWithoutChangingTheTypeRamp() {
        #expect(EnvironmentValues().interfaceDensity == .compact)
        #expect(InterfaceDensity.allCases.map(\.stripHeight) == [32, 38])
        #expect(InterfaceDensity.allCases.map(\.controlHeight) == [24, 28])
        #expect(InterfaceDensity.allCases.map(\.columnInset) == [16, 20])
        #expect(InterfaceDensity.allCases.map(\.textInset) == [12, 14])
        #expect(InterfaceDensity.allCases.map(\.turnGap) == [8, 12])
        #expect(InterfaceDensity.allCases.map(\.requestPadV) == [4, 7])
        #expect(Typography.paneTitleSize > Typography.textSize)
        #expect(Typography.textSize > Typography.metaSize)
    }

    private func waitFor(_ condition: () -> Bool, sourceLocation: SourceLocation = #_sourceLocation) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !condition() {
            try #require(ContinuousClock.now < deadline, sourceLocation: sourceLocation)
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    @Test func resettingASavedPickerChoiceRevealsItsSourceAndUndoRestoresIt() async throws {
        try await withThemeServer { location, paths in
            let repo = paths.config.deletingLastPathComponent().appending(path: "project")
            let folder = repo.appending(path: ".lf")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("merge_method: squash\n".utf8).write(to: folder.appending(path: "config.yaml"))
            let model = ScopedSettingsModel(location: location)
            model.select(checkout: repo.path)
            let notices = NoticeCenter()
            let pane = ScopedSettings(model: model, pane: .project, checkouts: [repo.path], projects: SettingsProjects(), notices: notices)
            func row() throws -> InspectableView<ViewType.ClassifiedView> {
                try pane.inspect().find(viewWithId: "merge_method")
            }
            async let _: Void = model.observe()
            try await waitFor { model.file != nil }
            let rebase = ConfigurationScope.Authored.present(.string("rebase"))
            try row().find(ViewType.Picker.self).select(value: rebase)
            try await waitFor { !model.saving && model.file?.slots["merge_method"]?.declared == rebase }
            let picker = try row().find(ViewType.Picker.self)
            #expect(try picker.selectedValue(ConfigurationScope.Authored.self) == rebase)
            #expect(throws: (any Error).self) { try picker.find(text: "Rebase (from My repository settings)") }

            #expect(model.file?.owner == .personalRepository)
            #expect(throws: (any Error).self) { try pane.inspect().find(text: "Save in") }
            #expect(throws: (any Error).self) { try row().find(button: "Move to Shared Repository…") }
            _ = try row().find(text: "Rebase · My repository settings")

            try row().find(button: "Reset").tap()
            try await waitFor { !model.saving && model.file?.slots["merge_method"]?.declared == .absent }
            let inherited = try row().find(ViewType.Picker.self)
            #expect(try inherited.selectedValue(ConfigurationScope.Authored.self) == .absent)
            _ = try inherited.find(text: "Squash (from Shared repository settings)")
            #expect(throws: (any Error).self) { try row().find(button: "Reset") }
            try #require(notices.current?.action).perform()
            try await waitFor { model.file?.slots["merge_method"]?.declared == rebase }
            #expect(try row().find(ViewType.Picker.self).selectedValue(ConfigurationScope.Authored.self) == rebase)
            #expect(try String(contentsOf: folder.appending(path: "config.yaml"), encoding: .utf8) == "merge_method: squash\n")
            #expect(try String(contentsOf: folder.appending(path: "config.local.yaml"), encoding: .utf8).contains("rebase"))
        }
    }

    @Test func personalAndProjectSettingsRecoverAfterServerRestart() async throws {
        let root = URL(fileURLWithPath: "/tmp/lf-reconnect-\(UUID().uuidString.prefix(8))").resolvingSymlinksInPath()
        let repo = root.appending(path: "project")
        let home = root.appending(path: "home")
        for folder in [repo.appending(path: ".lf"), home] {
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }
        defer { try? FileManager.default.removeItem(at: root) }
        let config = repo.appending(path: ".lf/config.yaml")
        try Data("chrome: true\n".utf8).write(to: config)
        let lf = try BuiltLf(home: home, cwd: repo)
        _ = try await lf.run(["work", "ls", "--all", "--json"])
        let server = LocalServerFixture(lf)
        // Only the test starts the server, so Settings can open while it is offline.
        let location = ServerLocation(startsServer: false) { try await lf.run($0) }
        let personal = ScopedSettingsModel(location: location)
        let project = ScopedSettingsModel(location: location)
        project.select(checkout: repo.path)

        do {
            async let _: Void = personal.observe()
            async let _: Void = project.observe()
            try await waitFor { personal.reading.failure != nil && project.reading.failure != nil }
            _ = try await server.status()
            try await waitFor { personal.file != nil && project.file != nil }
            let personalPath = try #require(personal.file).path
            #expect(!personal.catalogue.isEmpty && !project.catalogue.isEmpty)
            #expect(project.reading.value?.settings["chrome"]?.value == .bool(true))

            await server.stop()
            try await waitFor { personal.reading.failure != nil && project.reading.failure != nil }
            #expect(personal.editsDisabled && project.editsDisabled)
            #expect(personal.file?.path == personalPath)
            #expect(project.reading.value?.settings["chrome"]?.value == .bool(true))

            try Data("chrome: false\n".utf8).write(to: config)
            _ = try await server.status()
            try await waitFor { !personal.editsDisabled && !project.editsDisabled }
            let chrome = try #require(project.file?.declaration("chrome"))
            #expect(project.reading.value?.settings["chrome"]?.value == .bool(false))
            #expect(chrome.slot.declared == .absent)
            #expect(await project.apply(.set("true"), to: chrome, notices: NoticeCenter(), manager: nil))
            #expect(project.reading.value?.settings["chrome"]?.value == .bool(true))
            let override = try #require(project.file?.declaration("chrome"))
            #expect(await project.apply(.reset, to: override, notices: NoticeCenter(), manager: nil))
            #expect(project.file?.slots["chrome"]?.declared == .absent)
            #expect(try String(contentsOf: config, encoding: .utf8) == "chrome: false\n")
        } catch { await server.stop(); throw error }
        await server.stop()
    }

    @Test func personalCheckoutKeepsItsDestinationThroughValidationAndGlobalMachineEdits() async throws {
        try await withThemeServer { location, paths in
            let home = paths.config.deletingLastPathComponent().resolvingSymlinksInPath()
            let repo = home.appending(path: "project")
            let folder = repo.appending(path: ".lf")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("chrome: null\n".utf8).write(to: folder.appending(path: "config.local.yaml"))
            let model = ScopedSettingsModel(location: location)
            model.select(checkout: repo.path)
            let notices = NoticeCenter()
            let personal = ScopedSettingsModel(location: location)
            var navigation = SettingsNavigation()
            let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                appearance: AppearanceStore(paths: .temporary(), systemDark: false), checkout: repo.path, personal: personal, project: model)
            func pane(_ pane: SettingsPane) throws -> ScopedSettings {
                navigation.open(pane)
                return try window.inspect().find(ScopedSettings.self).actualView()
            }
            async let _: Void = model.observe()
            async let _: Void = personal.observe()
            let deadline = ContinuousClock.now + .seconds(10)
            while model.file == nil || personal.file == nil {
                try #require(model.reading.failure == nil && ContinuousClock.now < deadline,
                             "\(model.reading.failure ?? "Waiting for the checkout")")
                try await Task.sleep(for: .milliseconds(20))
            }
            let local = try #require(model.file)
            let agents = try pane(.project).inspect()
            _ = try agents.find(text: "Effective agent order")
            let chrome = try agents.find(viewWithId: "chrome").find(ViewType.Picker.self)
            _ = try chrome.find(text: "Explicit null")
            for (key, label) in [("land", "GitHub PR"), ("auto", "On"), ("merge_method", "Squash"), ("codex.service_tier", "Standard")] {
                let picker = try agents.find(viewWithId: key).find(ViewType.Picker.self)
                _ = try picker.find(text: label)
                #expect(throws: (any Error).self) { try picker.find(text: "Explicit null") }
            }
            #expect(try chrome.selectedValue(ConfigurationScope.Authored.self) == .present(.null))

            let defaultGraph = try #require(local.declaration("wave.graph"))
            #expect(await !model.apply(.set("no-such-graph"), to: defaultGraph, notices: notices, manager: nil))
            let graph = try pane(.project).inspect().find(viewWithId: "wave.graph")
            let typo = try #require(model.errors[defaultGraph.id])
            _ = try graph.find(text: typo.message)
            #expect(!typo.isConflict)
            #expect(try !graph.find(ViewType.TextField.self).isDisabled())

            let machine = try agents.find(viewWithId: "machine").find(ScopedSettingRow.self).actualView()
            #expect(machine.declaration.owner == .personalRepository)
            _ = try agents.find(button: "Open file…")
            let config = try local.prepareForOpening()
            #expect(try String(contentsOf: config, encoding: .utf8) == "chrome: null\n")
            let global = try #require(personal.file)
            let globalURL = try global.prepareForOpening()
            #expect(globalURL.resolvingSymlinksInPath() == home.appending(path: "config.yaml").resolvingSymlinksInPath())
            #expect(FileManager.default.fileExists(atPath: globalURL.path))
            navigation.search = "logs.linear_requests"
            let logResult = try window.inspect().find(viewWithId: "logs").find(ViewType.Toggle.self)
            #expect(try !logResult.isOn())
            try logResult.tap()
            try await waitFor {
                !personal.saving && personal.file?.slots["logs"]?.declared.value?["linear_requests"] == .bool(true)
            }
            #expect(try pane(.general).inspect().find(viewWithId: "logs").find(ViewType.Toggle.self).isOn())
            navigation.search = "yolo"
            let results = try window.inspect().find(viewWithId: "settings-sidebar")
            let globalResult = try results.find(viewWithId: "yolo")
            _ = try globalResult.find(text: ConfigurationDestination.personalGlobal.title)
            try globalResult.find(ViewType.Button.self).tap()
            #expect(navigation.pane == .agents && navigation.highlightedKey == "yolo")
            navigation.search = "yolo"
            try window.inspect().find(viewWithId: "settings-sidebar").find(viewWithId: "project.yolo").find(ViewType.Button.self).tap()
            #expect(navigation.pane == .project && navigation.highlightedKey == "yolo")
            #expect(model.file?.owner == .personalRepository)
            let machines = try pane(.machines).inspect()
            _ = try machines.find(button: "Open ~/.lf/config.yaml")
            #expect(machines.findAll(ViewType.TextEditor.self).isEmpty)
            #expect(try pane(.agents).model.file?.owner == .personalGlobal)
            let hub = try machines.find(viewWithId: "hub").find(ScopedSettingRow.self).actualView()
            #expect(hub.declaration.owner == .personalGlobal)
            let machineID = "home_11111111111111111111111111111111"
            let saved = await personal.apply(.set(machineID), to: hub.declaration, notices: notices, manager: nil)
            try #require(saved, "\(personal.errors[hub.declaration.id]?.message ?? personal.reading.failure ?? "Plan hub unavailable")")
            #expect(notices.current?.text == "Saved Plan hub")
            #expect(model.file?.path == local.path)
            #expect(model.file?.hasOverrides == true)
            #expect(try String(contentsOf: home.appending(path: "config.yaml"), encoding: .utf8).contains(machineID))
            #expect(model.errors[defaultGraph.id] != nil)
            #expect(await model.apply(.set("code"), to: defaultGraph, notices: notices, manager: nil))
            #expect(model.errors.isEmpty)

            for enabled in [true, false] {
                let chrome = try #require(model.file?.declaration("chrome"))
                #expect(await model.apply(.set(String(enabled)), to: chrome, notices: notices, manager: nil))
                let picker = try pane(.project).inspect().find(viewWithId: "chrome").find(ViewType.Picker.self)
                #expect(try picker.selectedValue(ConfigurationScope.Authored.self) == .present(.bool(enabled)))
            }
            let onDisk = try #require(model.file?.declaration("chrome"))
            #expect(await model.apply(.set("null"), to: onDisk, notices: notices, manager: nil))
            #expect(model.file?.slots["chrome"]?.declared == .present(.null))
            let fresh = try #require(model.file?.declaration("chrome"))
            #expect(await model.apply(.reset, to: fresh, notices: notices, manager: nil))
            #expect(model.file?.slots["chrome"]?.declared == .absent)

            // An unset control shows the value in effect and where it comes from.
            _ = try pane(.project).inspect().find(viewWithId: "chrome").find(text: "On (Default)")
            #expect(try pane(.general).inspect().find(viewWithId: "repo_root").find(ScopedSettingRow.self).actualView().unsetText == "~/src (Default)")
            let agentsPane = try pane(.agents)
            #expect(try agentsPane.inspect().find(viewWithId: "default_agent").find(ScopedSettingRow.self).actualView().unsetText == "First in fallback order (Default)")
            #expect(await personal.apply(.set("claude"), to: try #require(personal.file?.declaration("default_agent")), notices: notices, manager: nil))
            #expect(personal.reading.value?.settings["agent"]?.value == .string("claude"))
            #expect(try agentsPane.inspect().find(viewWithId: "agent").find(ScopedSettingRow.self).actualView().unsetText == "Use starting preference (Default)")
            #expect(try agentsPane.inspect().find(viewWithId: "yolo").find(ScopedSettingRow.self).actualView().unsetText == "On (Default)")
            let retries = try #require(personal.catalogue.first { $0.key == "automation" })
            let before = try #require(personal.file?.declaration(retries.key))
            #expect(await personal.apply(retries.integerChange("3", in: before), to: before, notices: notices, manager: nil))
            let edited = try #require(personal.file?.declaration(retries.key))
            #expect(edited.slot.declared.value?["retries"] == .integer(3))
            #expect(await personal.apply(retries.integerChange("  ", in: edited), to: edited, notices: notices, manager: nil))
            #expect(personal.file?.slots[retries.key]?.declared == .absent)
            #expect(notices.current?.text == "Reset Automatic retries")
            for settings in [SettingsPane.general, .agents, .machines, .project] {
                let rows = try pane(settings).inspect().findAll(ScopedSettingRow.self).map { try $0.actualView() }
                #expect(!rows.isEmpty)
                #expect(rows.allSatisfy { !$0.unsetText.contains("Inherited") })
                #expect(throws: (any Error).self) { try pane(settings).inspect().find(text: "Inherited") }
            }
        }
    }

    @Test(.requiresDisplay) func searchScrollsBetweenProjectSectionsInACompactWindow() async throws {
        try await withThemeServer { location, paths in
            _ = NSApplication.shared
            let model = ScopedSettingsModel(location: location)
            model.select(checkout: paths.config.deletingLastPathComponent().path)
            let notices = NoticeCenter()
            func pane(_ key: String?) -> ScopedSettings {
                ScopedSettings(model: model, pane: .project, checkouts: [], projects: SettingsProjects(), notices: notices, highlightedKey: key)
            }
            let window = NSWindow(contentRect: CGRect(x: 0, y: 0, width: 520, height: 240),
                                  styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            window.alphaValue = 0
            let host = NSHostingView(rootView: pane(nil))
            window.contentView = host
            window.orderBack(nil)
            defer { window.contentView = nil; window.close() }

            @MainActor func scrollView(in view: NSView) -> NSScrollView? {
                if let scroll = view as? NSScrollView { return scroll }
                return view.subviews.lazy.compactMap { scrollView(in: $0) }.first
            }
            @MainActor func waitFor(_ condition: @MainActor () -> Bool) async throws {
                let deadline = ContinuousClock.now + .seconds(5)
                while !condition() {
                    try #require(ContinuousClock.now < deadline)
                    try await Task.sleep(for: .milliseconds(20))
                    window.layoutIfNeeded()
                }
            }
            async let _: Void = model.observe()
            try await waitFor {
                guard let scroll = scrollView(in: host), let document = scroll.documentView else { return false }
                return model.file != nil && document.bounds.height > scroll.contentSize.height
            }
            let scroll = try #require(scrollView(in: host))
            let document = try #require(scroll.documentView)
            host.rootView = pane("configuration-file")
            try await waitFor { scroll.documentVisibleRect.maxY >= document.bounds.maxY - 45 }
            host.rootView = pane("agent")
            try await waitFor { scroll.documentVisibleRect.maxY < document.bounds.midY + scroll.contentSize.height / 2 }
        }
    }

    @Test func fileAccessOffersSystemSettingsUnlessGrantedOrUnlinked() throws {
        let readings = try JSONDecoder().decode([FileAccess].self, from: loadFixtureData("contract_file_access.json"))
        let model = ScopedSettingsModel()
        let view = MachineFileAccess(model: model, highlightedKey: nil)
        for access in readings {
            model.fileAccess = .success(access)
            let row = try view.inspect().find(viewWithId: SettingsMatch.fileAccess.id)
            _ = try row.find(text: access.sentence)
            #expect(((try? row.find(InlineCallout<EmptyView>.self)) != nil) == access.warning)
            let offersSettings = (try? row.find(button: "Open System Settings")) != nil
            #expect(offersSettings == (access.fullDisk != .granted && access.settingsURL != nil))
        }
        model.fileAccess = .success(nil)
        #expect(try view.inspect().findAll(ViewType.Text.self).isEmpty)
    }

    @Test(.requiresDisplay) func fileAccessReadsTheLocalMachineOnAppearAndActivation() async throws {
        try await withThemeServer { location, _ in
            let model = ScopedSettingsModel(location: location)
            let view = MachineFileAccess(model: model, highlightedKey: nil)
            _ = NSApplication.shared
            let window = NSWindow(contentViewController: NSHostingController(rootView: view))
            window.isReleasedWhenClosed = false
            window.alphaValue = 0
            window.orderBack(nil)
            defer { window.close() }

            try await waitFor { model.fileAccess != nil }
            let first = try #require(try model.fileAccess?.get())
            #expect(!first.sentence.isEmpty)
            model.fileAccess = nil
            NotificationCenter.default.post(name: NSApplication.didBecomeActiveNotification, object: NSApp)
            try await waitFor { model.fileAccess != nil }
            #expect(try model.fileAccess?.get() == first)
        }
    }

    @Test func machineRowsShowAnUnansweredConnectionAndAnEndedRental() async throws {
        let root = FileManager.default.temporaryDirectory.appending(path: "settings-machines-\(UUID())")
        let bin = root.appending(path: "bin")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let id = "home_11111111111111111111111111111111"
        let ssh = bin.appending(path: "ssh")
        func answering(_ script: String) throws {
            try Data("#!/bin/sh\n\(script)\n".utf8).write(to: ssh)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: ssh.path)
        }
        try answering("echo 'lf 0.16.0'\necho '\(id)'")
        let lf = try BuiltLf(home: root, overriding: ["PATH": bin.path + ":/usr/bin:/bin"])
        _ = try await lf.run(["machine", "add", "builder", "--json"])
        try answering("echo 'host is down' >&2\nexit 255")
        let server = LocalServerFixture(lf)
        let location = server.location()
        let checks = MachineConnectionChecks()
        do {
            let scope = try await ServerClient.read(.configScope(directory: nil, workId: nil, target: .general), location: location)
                .decode(ConfigurationScope.self)
            let declaration = try #require(scope.files.first?.slots["machines"]?.declared)
            let pane = MachineConnections(location: location, declaration: declaration, connections: checks)
            _ = try MachineConnectionRow(name: "builder", health: .checking).inspect().find(text: "Checking…")
            await checks.refresh(declaration, location: location)
            _ = try pane.inspect().find(text: "builder")
            _ = try pane.inspect().find(text: "Connection error")

            // Seed the ended rental while the fixture server has no SQLite connection.
            await server.stop()
            _ = try await lf.run([root.appending(path: "loopflow.db").path, """
                INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
                VALUES('rent_test','code','daytona','fixture',0,'{"vcpus":4,"memory_gb":8,"disk_gb":10,"gpu":null,"spot":false}',
                    '0.24','1.00',4000000000,'ended',1,'\(id)')
                """], executable: "/usr/bin/sqlite3")
            let restartedLocation = server.location()
            await checks.refresh(declaration, location: restartedLocation)
            let restartedPane = MachineConnections(location: restartedLocation, declaration: declaration, connections: checks)
            _ = try restartedPane.inspect().find(text: "Ended rental")
        } catch { await server.stop(); throw error }
        await server.stop()
    }

    @Test func typographyClampsIndependentlyAndKeepsPaneTitlesAboveContent() {
        let small = TypographyScale(contentSize: 0, codeSize: 99)
        #expect(small.contentSize == 11)
        #expect(small.codeSize == 18)
        let large = TypographyScale(contentSize: 99, codeSize: 0)
        #expect(large.contentSize == 20)
        #expect(large.codeSize == 11)
        for size in TypographyScale.contentRange {
            let scale = TypographyScale(contentSize: size)
            #expect(scale.paneTitleSize >= CGFloat(size + 2))
            #expect(scale.codeSize == TypographyScale.defaultCodeSize)
        }
    }
}
#endif
