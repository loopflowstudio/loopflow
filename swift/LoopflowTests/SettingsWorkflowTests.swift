#if os(macOS)
import AppKit
import Foundation
import Loopflow
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowMac

@Suite("Settings navigation and preferences")
@MainActor
struct SettingsWorkflowTests {
    @Test func sidebarSeparatesPersonalPreferencesFromProjectConfiguration() throws {
        var navigation = SettingsNavigation()
        let appearance = AppearanceStore(paths: .temporary(), systemDark: false)
        let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                                    appearance: appearance, checkout: nil, portfolio: PortfolioService())
        let split = try window.inspect().find(ViewType.NavigationSplitView.self)
        let sidebar = try split.sidebarView()
        #expect(try sidebar.findAll(ViewType.Label.self).map { try $0.title().find(ViewType.Text.self).string() } ==
            ["General", "Appearance", "Shortcuts", "Agents", "Machines", "Mobile", "Project & Wave Config"])
        #expect(sidebar.findAll(ViewType.Divider.self).count == 2)
        _ = try split.detailView().find(ViewType.Toggle.self) { toggle in
            try toggle.labelView().text().string() == "Autosave Task Files"
        }

        navigation.search = "  CuTs "
        let results = try window.inspect().find(ViewType.NavigationSplitView.self).sidebarView()
        #expect(try results.find(text: "Shortcuts").string() == "Shortcuts")
        #expect(throws: (any Error).self) { try results.find(text: "Appearance") }
        try results.find(ViewType.TextField.self).callOnSubmit()
        let detail = try window.inspect().find(ViewType.NavigationSplitView.self).detailView()
        _ = try detail.find(KeyboardShortcutsView.self)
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

    @Test func appSearchFindsLocalPreferencesWithoutWaitingForTheCatalog() throws {
        var navigation = SettingsNavigation()
        let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                                    appearance: AppearanceStore(paths: .temporary(), systemDark: false),
                                    checkout: nil, portfolio: PortfolioService())
        let matches: [(String, SettingsMatch)] = [
            ("automatically", .autosave), ("Queue", .chatBusySendMode), ("Essential", .chatActivity), ("theme", .theme),
            ("comfortable", .interfaceDensity), ("QR", .mobileAccess),
            ("Find position", .chatFindCorner), ("Live tail", .chatLiveTail),
            ("Content size", .contentSize), ("Code size", .codeSize), ("Notifications", .notifications),
            ("Next Work That Needs Me", .shortcut(try #require(AtlasAction.needsMe.shortcuts.first))),
            ("Previous File Location", .shortcut(try #require(DesktopAction.named("files-back").shortcuts.first))),

        ]
        for (query, result) in matches {
            navigation.search = query
            let sidebar = try window.inspect().find(ViewType.NavigationSplitView.self).sidebarView()
            try sidebar.find(ViewType.TextField.self).callOnSubmit()
            #expect(navigation.pane == result.pane)
            let detail = try window.inspect().find(ViewType.NavigationSplitView.self).detailView()
            _ = try detail.find(viewWithId: result.id)
        }
        navigation.search = "appear"
        navigation.move(1, in: navigation.matches(in: []))
        let sidebar = try window.inspect().find(ViewType.NavigationSplitView.self).sidebarView()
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

    @Test(arguments: [true, false])
    func autosaveWritesTheTaskFilePreferenceAndUndoRestoresItsPreviousState(keyboard: Bool) throws {
        let suite = "loopflow-settings-\(UUID().uuidString)"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let notices = NoticeCenter()
        let manager = UndoManager()
        manager.groupsByEvent = false
        manager.beginUndoGrouping()
        let view = AutosaveToggle(notices: notices, undoManager: manager, defaults: defaults)
        let toggle = try view.inspect().find(ViewType.Toggle.self)
        #expect(try toggle.isOn())
        try toggle.tap()
        manager.endUndoGrouping()
        #expect(!defaults.savesTaskFilesAutomatically)
        #expect(try !AutosaveToggle(notices: notices, undoManager: manager, defaults: defaults).inspect().find(ViewType.Toggle.self).isOn())
        let undo = try #require(notices.current?.action)
        #expect(undo.title == "Undo")
        if keyboard { manager.undo() } else { undo.perform() }
        #expect(defaults.savesTaskFilesAutomatically)
        #expect(defaults.object(forKey: "taskFilesAutosave") == nil)
    }

    private func waitFor(_ condition: () -> Bool, sourceLocation: SourceLocation = #_sourceLocation) async throws {
        let deadline = ContinuousClock.now + .seconds(10)
        while !condition() {
            try #require(ContinuousClock.now < deadline, sourceLocation: sourceLocation)
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    @Test func legacyWaveSettingsDoNotOfferASharedFileEdit() async throws {
        try await withThemeServer { location, paths in
            let repo = paths.config.deletingLastPathComponent().appending(path: "project").resolvingSymlinksInPath()
            let wave = repo.appending(path: ".lf/wave/scan")
            try FileManager.default.createDirectory(at: wave, withIntermediateDirectories: true)
            let goal = wave.appending(path: "GOAL.md")
            let yaml = wave.appending(path: "config.yaml")
            let original = "---\nid: 6155f18a-1b7f-418c-9af3-8d6fa5ce4989\nagent: codex\n---\nKeep scanning.\n"
            try Data(original.utf8).write(to: goal)
            let model = ScopedSettingsModel(location: location)
            model.select(checkout: repo.path, wave: "scan")
            async let _: Void = model.observe()
            try await waitFor { model.file != nil }
            let mine = try #require(model.file)
            #expect(mine.owner == .personalWave)
            #expect(throws: RegistryQueryError.self) { try mine.prepareForOpening() }

            model.destination = .sharedWave
            #expect(model.file == nil)
            #expect(!FileManager.default.fileExists(atPath: yaml.path))
            #expect(try String(contentsOf: goal, encoding: .utf8) == original)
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
            let pane = ScopedSettings(model: model, pane: .project, checkouts: [repo.path], waves: [], notices: notices)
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

            model.destination = .sharedRepository
            #expect(try row().find(ViewType.Picker.self).selectedValue(ConfigurationScope.Authored.self) == .present(.string("squash")))
            _ = try row().find(text: "Rebase · My repository settings")

            model.destination = .personalRepository
            try row().find(button: "Reset").tap()
            try await waitFor { !model.saving && model.file?.slots["merge_method"]?.declared == .absent }
            let inherited = try row().find(ViewType.Picker.self)
            #expect(try inherited.selectedValue(ConfigurationScope.Authored.self) == .absent)
            _ = try inherited.find(text: "Squash (from Shared repository settings)")
            #expect(throws: (any Error).self) { try row().find(button: "Reset") }
            try #require(notices.current?.action).perform()
            try await waitFor { model.file?.slots["merge_method"]?.declared == rebase }
            #expect(try row().find(ViewType.Picker.self).selectedValue(ConfigurationScope.Authored.self) == rebase)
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
        _ = try await lf.run(["desktop", "portfolio", "--json"])
        let server = LocalServerFixture(lf)
        // Only the test starts the server, so Settings can open while it is offline.
        let location = ServerLocation(startsServer: false) { try await lf.run($0) }
        let personal = ScopedSettingsModel(location: location)
        let project = ScopedSettingsModel(location: location)
        project.select(checkout: repo.path)
        project.destination = .sharedRepository

        do {
            async let _: Void = personal.observe()
            async let _: Void = project.observe()
            try await waitFor { personal.reading.failure != nil && project.reading.failure != nil }
            _ = try await server.status()
            try await waitFor { personal.file != nil && project.file != nil }
            let personalPath = try #require(personal.file).path
            #expect(!personal.catalogue.isEmpty && !project.catalogue.isEmpty)
            #expect(project.file?.slots["chrome"]?.declared == .present(.bool(true)))

            await server.stop()
            try await waitFor { personal.reading.failure != nil && project.reading.failure != nil }
            #expect(personal.editsDisabled && project.editsDisabled)
            #expect(personal.file?.path == personalPath)
            #expect(project.file?.slots["chrome"]?.declared == .present(.bool(true)))

            try Data("chrome: false\n".utf8).write(to: config)
            _ = try await server.status()
            try await waitFor { !personal.editsDisabled && !project.editsDisabled }
            let chrome = try #require(project.file?.declaration("chrome"))
            #expect(chrome.slot.declared == .present(.bool(false)))
            #expect(await project.apply(.reset, to: chrome, notices: NoticeCenter(), manager: nil))
            #expect(project.file?.slots["chrome"]?.declared == .absent)
            #expect(try !String(contentsOf: config, encoding: .utf8).contains("chrome"))
        } catch { await server.stop(); throw error }
        await server.stop()
    }

    @Test func sharedCheckoutKeepsItsDestinationThroughValidationAndGlobalMachineEdits() async throws {
        try await withThemeServer { location, paths in
            let home = paths.config.deletingLastPathComponent().resolvingSymlinksInPath()
            let repo = home.appending(path: "project")
            let folder = repo.appending(path: ".lf")
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            try Data("chrome: null\n".utf8).write(to: folder.appending(path: "config.yaml"))
            let model = ScopedSettingsModel(location: location)
            model.select(checkout: repo.path)
            let notices = NoticeCenter()
            let personal = ScopedSettingsModel(location: location)
            var navigation = SettingsNavigation()
            let window = SettingsWindow(navigation: Binding(get: { navigation }, set: { navigation = $0 }),
                appearance: AppearanceStore(paths: .temporary(), systemDark: false), checkout: repo.path,
                portfolio: PortfolioService(), personal: personal, project: model)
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
            try pane(.project).inspect().find(ViewType.Picker.self).select(value: ConfigurationDestination.sharedRepository)
            let shared = try #require(model.file)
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

            let defaultGraph = try #require(shared.declaration("wave.graph"))
            #expect(await !model.apply(.set("no-such-graph"), to: defaultGraph, notices: notices, manager: nil))
            let graph = try pane(.project).inspect().find(viewWithId: "wave.graph")
            let typo = try #require(model.errors[defaultGraph.id])
            _ = try graph.find(text: typo.message)
            #expect(typo.recovery == nil)
            #expect(try !graph.find(ViewType.TextField.self).isDisabled())

            _ = try agents.find(button: "Switch Save in to My repository settings")
            _ = try agents.find(button: "Open file…")
            let config = try shared.prepareForOpening()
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
            let results = try window.inspect().find(ViewType.NavigationSplitView.self).sidebarView()
            let globalResult = try results.find(viewWithId: "yolo")
            _ = try globalResult.find(text: ConfigurationDestination.personalGlobal.title)
            try globalResult.find(ViewType.Button.self).tap()
            #expect(navigation.pane == .agents && navigation.highlightedKey == "yolo")
            navigation.search = "yolo"
            try results.find(viewWithId: "project.yolo").find(ViewType.Button.self).tap()
            #expect(navigation.pane == .project && navigation.highlightedKey == "yolo")
            #expect(model.file?.owner == .sharedRepository)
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
            #expect(model.destination == .sharedRepository)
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
            // A null default names what decides instead, from the catalogue.
            _ = try pane(.project).inspect().find(viewWithId: "chrome").find(text: "Claude's own setting (Default)")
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
                ScopedSettings(model: model, pane: .project, checkouts: [], waves: [], notices: notices, highlightedKey: key)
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

    @Test func machineRowsShowTheServedIdentityCheckAndEndedRental() async throws {
        let wire = try JSONDecoder().decode([String: JSONValue].self, from: loadFixtureData("machine_status.json"))
        let sample = try #require(JSONDecoder().decode([MachineConnectionStatus].self, from: JSONEncoder().encode(wire["status"])).first)
        let id = sample.machine.id
        let read = ServedRead.machineStatus(machine: id)
        #expect(try JSONDecoder().decode(JSONValue.self, from: JSONEncoder().encode(read)) == wire["read"])
        let root = FileManager.default.temporaryDirectory.appending(path: "settings-machines-\(UUID())")
        let bin = root.appending(path: "bin")
        try FileManager.default.createDirectory(at: bin, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let ssh = bin.appending(path: "ssh")
        func answering(_ id: String) throws {
            try Data("#!/bin/sh\necho 'lf 0.16.0'\necho '\(id)'\n".utf8).write(to: ssh)
            try FileManager.default.setAttributes([.posixPermissions: 0o755], ofItemAtPath: ssh.path)
        }
        try answering(id)
        let lf = try BuiltLf(home: root, overriding: ["PATH": bin.path + ":/usr/bin:/bin"])
        _ = try await lf.run(["machine", "add", "builder", "--json"])
        let server = LocalServerFixture(lf)
        let location = server.location()
        let checks = MachineConnectionChecks()
        do {
            let scope = try await ServerClient.read(.configScope(directory: nil, wave: nil, target: .general), location: location)
                .decode(ConfigurationScope.self)
            let declaration = try #require(scope.files.first?.slots["machines"]?.declared)
            let pane = MachineConnections(location: location, declaration: declaration, connections: checks)
            _ = try MachineConnectionRow(name: "builder", health: .checking).inspect().find(text: "Checking…")
            await checks.refresh(declaration, location: location)
            _ = try pane.inspect().find(text: "builder")
            _ = try pane.inspect().find(text: "Reachable")
            try answering("home_22222222222222222222222222222222")
            await checks.refresh(declaration, location: location)
            let wrongHost = try pane.inspect()
            _ = try wrongHost.find(text: "Connection error")
            #expect(try wrongHost.findAll(ViewType.Text.self).contains { try $0.string().contains("identity changed") })
            _ = try await lf.run([root.appending(path: "loopflow.db").path, """
                INSERT INTO rentals(id,ondemand,provider,provider_name,by_hand,hardware,usd_per_hour,cap_usd,deadline,state,created_at,machine_id)
                VALUES('rent_test','code','daytona','fixture',0,'{"vcpus":4,"memory_gb":8,"disk_gb":10,"gpu":null,"spot":false}',
                    '0.24','1.00',4000000000,'ended',1,'\(id)')
                """], executable: "/usr/bin/sqlite3")
            await checks.refresh(declaration, location: location)
            _ = try pane.inspect().find(text: "Ended rental")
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
        #expect(large.appKitCodeFont.pointSize == 11)
        for size in TypographyScale.contentRange {
            let scale = TypographyScale(contentSize: size)
            #expect(scale.paneTitleSize >= CGFloat(size + 2))
            #expect(scale.codeSize == TypographyScale.defaultCodeSize)
        }
    }
}
#endif
