import LoopflowDesign
import AppKit
import Loopflow
import Observation

/// Mode plus the Light and Dark theme names. Both names live in memory;
/// the config states only what the mode uses.
struct AppearanceSelection: Equatable {
    var mode: AppearanceMode = .system
    var light = ThemeDefinition.light.name
    var dark = ThemeDefinition.dark.name

    func name(dark: Bool) -> String { dark ? self.dark : light }
    mutating func setName(_ name: String, dark: Bool) { if dark { self.dark = name } else { light = name } }
    func isDark(systemDark: Bool) -> Bool { mode == .dark || (mode == .system && systemDark) }

    /// System writes the pair; Light or Dark writes only that side's name.
    var configValue: String {
        switch mode {
        case .system: return "light:\(light),dark:\(dark)"
        case .light: return light
        case .dark: return dark
        }
    }
}

struct ThemeDeclaration: Decodable {
    let file: ConfigurationFileValue
    let entries: [ConfigurationEntry]?

    private enum CodingKeys: String, CodingKey { case entries }

    init(from decoder: Decoder) throws {
        file = try ConfigurationFileValue(from: decoder)
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        // Older servers omit entries. Their theme can be displayed, but editing needs the checked slot.
        entries = fields.contains(.entries) ? try fields.decode([ConfigurationEntry].self, forKey: .entries) : nil
    }
}

/// One personal theme file being edited. A nil theme stages removal of that file.
private struct ThemeDraft {
    let name: String
    var theme: ThemeDefinition?
    var selection: AppearanceSelection
    var original: [ConfigurationEntry]?
    var diagnostics: [String] = []
}

/// All windows share one theme choice from `theme:` in `~/.lf/config.yaml`, your theme files and
/// a live preview while editing a theme file.
@MainActor @Observable
final class AppearanceStore {
    static let shared = AppearanceStore(paths: .standard, watches: true,
                                        publish: { try GhosttyManager.shared.applyTheme($0, retaining: $1) })
    let paths: ThemePaths
    private(set) var selection = AppearanceSelection()
    private(set) var library: ThemeLibrary
    private var resolved: ThemeChoice.Resolved
    private var declaration: [ConfigurationEntry]? = []
    private var draft: ThemeDraft?
    private(set) var previewSide: AppearanceMode = .light
    private(set) var effectiveTheme = ThemeDefinition.light
    private(set) var systemDark: Bool
    var diagnostics: [String] { draft?.diagnostics ?? [] }
    var places: ThemeNotice.Places {
        .onMachine(config: configPath ?? "~/.lf/config.yaml", themes: paths.themes.path, ghostty: paths.ghostty?.path)
    }
    var themeNotice: ThemeNotice? { ThemeNotice(resolved.problems, places: places) }
    var otherUnparsed: [ThemeLibrary.Unparsed] {
        library.unparsed.filter { !resolved.problems.contains(.unparsed($0)) }
    }
    private var actionFailure: FailureText?
    private var migrationFailure: FailureText?
    var failure: FailureText? { actionFailure ?? migrationFailure }
    /// The server couldn't read or write `theme:`; choosing again sends the same request.
    private(set) var readFailure: FailureText?
    @ObservationIgnored private let location: ServerLocation
    private(set) var saving = false
    @ObservationIgnored private var reading = UUID()
    @ObservationIgnored private let publish: (ThemeDefinition, String) throws -> Void
    @ObservationIgnored private var observation: NSKeyValueObservation?
    @ObservationIgnored private var watcher: Timer?
    @ObservationIgnored private var fingerprint: [String] = []
    /// Where the server keeps `theme:`, as its last answer said.
    private(set) var configPath: String?

    init(paths: ThemePaths, systemDark: Bool? = nil, watches: Bool = false, location: ServerLocation = .shared,
         publish: @escaping (ThemeDefinition, String) throws -> Void = { _, _ in }) {
        self.location = location
        self.paths = paths
        self.publish = publish
        self.systemDark = systemDark ?? (NSApplication.shared.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua)
        let (library, migrationFailure) = Self.loadLibrary(paths)
        self.library = library
        self.migrationFailure = migrationFailure
        resolved = ThemeChoice.resolve(nil, in: library)
        effectiveTheme = resolved.theme(dark: self.systemDark)
        previewSide = self.systemDark ? .dark : .light
        do { try publish(effectiveTheme, effectiveTheme.id) } catch { actionFailure = FailureText(error) }
        if systemDark == nil {
            observation = NSApplication.shared.observe(\.effectiveAppearance) { [weak self] _, _ in
                Task { @MainActor [weak self] in
                    self?.setSystemDark(NSApplication.shared.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua)
                }
            }
        }
        if watches {
            Task { await reload() }
            watcher = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
                Task { @MainActor [weak self] in await self?.reloadIfChanged() }
            }
        }
    }

    // MARK: Reading

    var current: AppearanceSelection { draft?.selection ?? selection }
    private var currentLibrary: ThemeLibrary {
        guard let draft else { return library }
        var result = library
        result[draft.name, from: .personal] = draft.theme
        return result
    }
    var removingTheme: String? { draft.flatMap { $0.theme == nil ? $0.name : nil } }
    var editing: Bool { draft != nil }
    var selectedName: String { current.name(dark: previewSide == .dark) }
    var selectedTheme: ThemeDefinition {
        let library = currentLibrary
        return library.resolve(selectedName) ?? ThemeChoice.resolve(nil, in: library).theme(dark: previewSide == .dark)
    }
    func entries(for side: AppearanceMode) -> (builtins: [ThemeDefinition], yours: [ThemeDefinition]) {
        let library = currentLibrary
        let dark = side == .dark
        // Overrides keep the bundled theme’s position and side in the chooser.
        let builtins = ThemeDefinition.builtins.filter { $0.isDark == dark }.map {
            library[$0.name, from: .personal] ?? $0
        }
        let others = library.fileNames.subtracting(ThemeDefinition.builtins.map(\.name))
        let yours = others.compactMap(library.resolve).filter { $0.isDark == dark }.sorted { $0.name < $1.name }
        return (builtins, yours)
    }
    var canDelete: Bool { currentLibrary[selectedName, from: .personal] != nil }
    var deleteRevertsToBuiltin: Bool { canDelete && currentLibrary.isBuiltin(selectedName) }
    var draftErrors: [String] { draft?.theme?.readabilityErrors ?? [] }
    var canApply: Bool { editing && !saving && draftErrors.isEmpty }
    func themeName(for side: AppearanceMode) -> String { current.name(dark: side == .dark) }

    private static func loadLibrary(_ paths: ThemePaths) -> (ThemeLibrary, FailureText?) {
        var failure: FailureText?
        do { _ = try ThemeFile.migrateRetiredRoles(in: paths.themes) }
        catch { failure = .machine("\(paths.themes.path): \(error.localizedDescription)") }
        var library = ThemeLibrary()
        library.read(paths.themes, from: .personal)
        if let ghostty = paths.ghostty { library.read(ghostty, from: .ghostty) }
        return (library, failure)
    }

    func reload() async {
        let generation = UUID()
        reading = generation
        let observedFiles = currentFingerprint()
        let answer: ThemeDeclaration
        do {
            answer = try await ServerClient.configuration(.configTheme(value: nil), location: location).decode(ThemeDeclaration.self)
        } catch {
            if reading == generation { readFailure = FailureText(error) }
            return
        }
        guard reading == generation else { return }
        fingerprint = observedFiles
        (library, migrationFailure) = Self.loadLibrary(paths)
        apply(answer)
    }

    func apply(_ answer: ThemeDeclaration) {
        readFailure = nil
        configPath = answer.file.path
        let previous = selection
        declaration = answer.entries
        resolved = ThemeChoice.resolve(answer.file.text, in: library)
        switch resolved.selection {
        case .system(let light, let dark):
            selection = AppearanceSelection(light: light, dark: dark)
        case .pinned(let name, let dark):
            // A single name leaves the other side in session memory.
            selection.mode = dark ? .dark : .light
            selection.setName(name, dark: dark)
        }
        if draft == nil {
            if selection != previous { previewSide = selection.isDark(systemDark: systemDark) ? .dark : .light }
            update()
        }
    }

    private func currentFingerprint() -> [String] {
        let config = configPath.map { [URL(fileURLWithPath: $0)] } ?? []
        let files = config + [paths.themes, paths.ghostty].compactMap { $0 }.flatMap { (try? ThemeFile.directory($0)) ?? [] }
        return files.map { url in
            let values = try? url.resourceValues(forKeys: [.contentModificationDateKey, .fileSizeKey])
            return "\(url.path)|\(values?.contentModificationDate?.timeIntervalSince1970 ?? 0)|\(values?.fileSize ?? -1)"
        }
    }

    /// A failed read retries every tick: until the server answers, its config path is unknown, so
    /// there is no file to watch, and updating the older build should clear the banner on its own.
    private func reloadIfChanged() async {
        guard !saving else { return }
        let latest = currentFingerprint()
        guard latest != fingerprint || readFailure != nil else { return }
        await reload()
    }

    // MARK: Editor

    func setSystemDark(_ dark: Bool) {
        guard systemDark != dark else { return }
        systemDark = dark
        if draft == nil {
            previewSide = selection.isDark(systemDark: dark) ? .dark : .light
            update()
        }
    }

    func customize(side: AppearanceMode? = nil) {
        guard !editing else { return }
        if let side { previewSide = side }
        let theme = selectedTheme
        draft = ThemeDraft(name: theme.name, theme: theme, selection: selection, original: declaration)
        update()
    }

    func editTheme(_ edit: (inout PaletteDefinition, inout TerminalPalette) -> Void) {
        if !editing { customize() }
        guard let theme = draft?.theme else { return }
        var palette = theme.palette.definition
        var terminal = theme.terminal
        edit(&palette, &terminal)
        draft?.theme = ThemeDefinition(name: theme.name, palette: LoopflowPalette(palette), terminal: terminal)
        update()
    }

    /// Removing a personal override reveals its built-in. Other names return to the default for that side.
    func deleteTheme() {
        guard canDelete else { return }
        customize()
        let builtin = library.isBuiltin(selectedName)
        draft?.theme = nil
        if !builtin {
            let dark = previewSide == .dark
            draft?.selection.setName((dark ? ThemeDefinition.dark : .light).name, dark: dark)
        }
        update()
    }

    func importTheme(_ url: URL) {
        do {
            let file = try ThemeFile.read(url)
            let theme = file.theme
            var choice = selection
            previewSide = theme.isDark ? .dark : .light
            if choice.mode != .system { choice.mode = previewSide }
            choice.setName(theme.name, dark: theme.isDark)
            draft = ThemeDraft(name: theme.name, theme: theme, selection: choice, original: declaration,
                               diagnostics: file.diagnostics)
            update()
        } catch { actionFailure = FailureText(error) }
    }

    // MARK: Writing

    func applyMode(_ mode: AppearanceMode, notices: NoticeCenter? = nil, manager: UndoManager? = nil) async {
        var choice = selection
        choice.mode = mode
        await choose(choice, side: choice.isDark(systemDark: systemDark) ? .dark : .light, notices: notices, manager: manager)
    }

    func selectTheme(_ name: String, notices: NoticeCenter, manager: UndoManager?) async {
        guard let theme = library.resolve(name) else {
            actionFailure = .sentence("No theme named “\(name)”.")
            return
        }
        let errors = theme.readabilityErrors
        guard errors.isEmpty else {
            actionFailure = .machine(errors.joined(separator: "\n"))
            return
        }
        let side: AppearanceMode = theme.isDark ? .dark : .light
        var choice = selection
        if choice.mode != .system { choice.mode = side }
        choice.setName(name, dark: theme.isDark)
        await choose(choice, side: side, notices: notices, manager: manager)
    }

    private func choose(_ choice: AppearanceSelection, side: AppearanceMode, notices: NoticeCenter?, manager: UndoManager?) async {
        guard !saving, !editing else { return }
        saving = true
        reading = UUID()
        defer { saving = false }
        do {
            let receipt = try await save(choice, original: declaration)
            previewSide = side
            didSave(choice)
            guard receipt.before != receipt.after else { return }
            let undo = Notice.Action.undo("Change Theme", manager: manager, target: self) { [weak notices] store in
                Task {
                    do {
                        _ = try await store.edit(.restore(receipt.before), expected: receipt.after)
                        notices?.clear(key: "theme")
                    } catch {
                        let failure = FailureText(error)
                        await store.reload()
                        store.readFailure = failure
                        notices?.post(Notice("Theme change couldn’t be undone", failure: failure, key: "theme"))
                        return
                    }
                    await store.reload()
                }
            }
            notices?.post(Notice("Theme saved", key: "theme", action: undo))
        } catch {
            await reload()
            readFailure = FailureText(error)
        }
    }

    private func edit(_ change: ConfigurationChange, expected: [ConfigurationEntry]) async throws -> ConfigurationEditReceipt {
        try await ServerClient.edit(change, destination: .object(["kind": .string("personal_global")]),
                                    key: "theme", expected: expected, location: location)
    }

    private func save(_ choice: AppearanceSelection, original: [ConfigurationEntry]?) async throws -> ConfigurationEditReceipt {
        guard let original else {
            throw RegistryQueryError("Update the Machine’s server to edit themes from Settings.")
        }
        let receipt = try await edit(.set(JSONValue.string(choice.configValue).settingsYAML), expected: original)
        declaration = receipt.after
        return receipt
    }

    func apply() async {
        guard let draft, canApply else { return }
        saving = true
        reading = UUID()
        defer { saving = false }
        do {
            let url = paths.themes.appendingPathComponent(draft.name)
            if let theme = draft.theme {
                try FileManager.default.createDirectory(at: paths.themes, withIntermediateDirectories: true)
                try Data(ThemeFile.text(theme).utf8).write(to: url, options: .atomic)
            } else if FileManager.default.fileExists(atPath: url.path) {
                try FileManager.default.removeItem(at: url)
            }
            _ = try await save(draft.selection, original: draft.original)
        } catch {
            await reload()
            if readFailure == nil { self.draft?.original = declaration }
            actionFailure = FailureText(error)
            return
        }
        self.draft = nil
        (library, migrationFailure) = Self.loadLibrary(paths)
        didSave(draft.selection)
    }

    private func didSave(_ choice: AppearanceSelection) {
        readFailure = nil
        selection = choice
        resolved = ThemeChoice.resolve(choice.configValue, in: library)
        update()
    }

    func cancel() {
        draft = nil
        previewSide = selection.isDark(systemDark: systemDark) ? .dark : .light
        update()
    }

    private func update() {
        actionFailure = nil
        let saved = resolved.theme(dark: systemDark)
        var theme = saved
        if let draft {
            theme = draft.theme ?? selectedTheme
            guard theme.readabilityErrors.isEmpty else { return }
        }
        if AppTestMode.forcesLightAppearance { theme = .light }
        do {
            if effectiveTheme != theme { try publish(theme, saved.id) }
            effectiveTheme = theme
        } catch { actionFailure = FailureText(error) }
    }
}
