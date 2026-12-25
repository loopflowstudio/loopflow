        let directory = URL(fileURLWithPath: output, isDirectory: true)
        LoopflowDesign.bootstrapLoopflowApp()
        try await withThemeServer { location, paths in
            let store = try await AppearanceStore.loaded(paths: paths, systemDark: false, location: location)
            store.importTheme(URL(fileURLWithPath: "/Applications/Ghostty.app/Contents/Resources/ghostty/themes/Catppuccin Latte"))
            try #require(store.canApply && store.diagnostics.count == 4)
            var captures = [OffscreenSnapshot]()
            @MainActor func snapshot(_ theme: ThemeDefinition, _ width: Int, _ height: Int, _ scene: String) throws {
                let view = SettingsWindow(navigation: .constant(SettingsNavigation(pane: .appearance)),
                                          appearance: store, checkout: nil)
                let bitmap = try OffscreenSnapshot.render(view, size: NSSize(width: width, height: height),
                                                          theme: theme, density: density)
                let file = "\(scene)-\(OffscreenSnapshot.slug(theme.name)).png"
                captures.append(try OffscreenSnapshot.write(bitmap, file: file, surface: scene, group: "desktop",
                    view: "LoopflowMac.SettingsWindow", theme: theme, density: density, in: directory))
            }
            for theme in themes { try snapshot(theme, 960, 620, "editor") }
            try snapshot(store.effectiveTheme, 760, 560, "preview")
            await store.apply()
            try #require(store.entries(for: .light).yours.map(\.name) == ["Catppuccin Latte"])
            try snapshot(store.effectiveTheme, 960, 1060, "applied")
            try OffscreenSnapshot.writeManifest(captures, in: directory)
        }
