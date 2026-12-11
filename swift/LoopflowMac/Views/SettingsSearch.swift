import Loopflow
import SwiftUI

enum SettingsMatch: Identifiable {
    case pane(SettingsPane)
    case autosave, chatBusySendMode, chatActivity, appearanceMode, theme, interfaceDensity, mobileAccess
    case chatFindCorner, chatLiveTail, contentSize, codeSize, notifications
    case shortcut(DesktopShortcut)
    case setting(ConfigurationDefinition, SettingsPane)

    var pane: SettingsPane {
        switch self {
        case .pane(let pane): pane
        case .autosave, .chatBusySendMode, .chatActivity, .chatFindCorner, .chatLiveTail, .notifications: .general
        case .appearanceMode, .theme, .interfaceDensity, .contentSize, .codeSize: .appearance
        case .shortcut: .shortcuts
        case .mobileAccess: .mobile
        case .setting(_, let pane): pane
        }
    }

    var key: String? {
        switch self {
        case .pane: nil
        case .autosave: UserDefaults.taskFileAutosaveKey
        case .chatBusySendMode: UserDefaults.chatBusySendModeKey
        case .chatActivity: UserDefaults.chatActivityKey
        case .appearanceMode: "appearance-mode"
        case .theme: "theme"
        case .interfaceDensity: UserDefaults.interfaceDensityKey
        case .chatFindCorner: ChatFindCorner.defaultsKey
        case .chatLiveTail: UserDefaults.chatLiveTailKey
        case .contentSize: TypographyScale.contentSizeKey
        case .codeSize: TypographyScale.codeSizeKey
        case .notifications: AttentionNotificationService.enabledKey
        case .shortcut(let shortcut): shortcut.settingsKey
        case .mobileAccess: "mobile-access"
        case .setting(let definition, _): definition.key
        }
    }

    var id: String {
        if case .setting(let definition, .project) = self, definition.pane != .project {
            return "project." + definition.key
        }
        return key ?? pane.rawValue
    }

    var title: String {
        switch self {
        case .pane(let pane): pane.rawValue
        case .autosave: "Autosave Task Files"
        case .chatBusySendMode: "Send while Chat is busy"
        case .chatActivity: "Activity"
        case .appearanceMode: "Appearance mode"
        case .theme: "Theme"
        case .interfaceDensity: "Interface density"
        case .chatFindCorner: "Find position"
        case .chatLiveTail: "Live tail"
        case .contentSize: "Content size"
        case .codeSize: "Code size"
        case .notifications: "Notifications"
        case .shortcut(let shortcut): shortcut.title
        case .mobileAccess: "Mobile access"
        case .setting(let definition, _): definition.title
        }
    }

    var terms: [String] {
        switch self {
        case .pane(.shortcuts): [title, "Navigation keybindings"]
        case .pane: [title]
        case .autosave: [title, id, "Save Task files automatically"]
        case .chatBusySendMode: [title, id, "Steer Queue Option Enter busy-send"]
        case .chatActivity: [title, id, "Chat Grouped Full Essential transcript detail"]
        case .chatFindCorner: [title, id, "Chat transcript search corner"]
        case .chatLiveTail: [title, id, "Chat running terminal output"]
        case .contentSize, .codeSize: [title, id, "Typography font size"]
        case .notifications: [title, id, "Waiting macOS alerts checkpoints"]
        case .shortcut(let shortcut):
            [title, id, shortcut.table.rawValue, "Keyboard shortcut"]
        case .appearanceMode: [title, "System Light Dark"]
        case .theme: [title, "Customize or import a theme"]
        case .interfaceDensity: [title, "Compact Comfortable"]
        case .mobileAccess: [title, "Tailscale iPhone pairing QR code and Machine address"]
        case .setting(let definition, _):
            [title, definition.key, definition.description, definition.lifecycle, definition.section?.rawValue,
             definition.editedField.map { definition.key + "." + $0 }].compactMap { $0 } + definition.shorthands
        }
    }
}

extension SettingsNavigation {
    @MainActor func matches(in catalogue: [ConfigurationDefinition]) -> [SettingsMatch] {
        let query = search.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return [] }
        var rows = SettingsPane.allCases.map(SettingsMatch.pane)
        rows += [.autosave, .chatBusySendMode, .chatActivity, .appearanceMode, .theme, .interfaceDensity, .mobileAccess]
        rows += [.chatFindCorner, .chatLiveTail, .contentSize, .codeSize, .notifications]
        let shortcuts = WorkAction.all.map(\.shortcut) + DesktopAction.all.flatMap(\.shortcuts)
        let bindings = Dictionary(grouping: shortcuts, by: \.settingsKey)
        rows += shortcuts.filter { bindings[$0.settingsKey]?.first?.id == $0.id }.map(SettingsMatch.shortcut)
        for definition in catalogue where !definition.isContainer && definition.pane != .appearance {
            rows += definition.panes.map { .setting(definition, $0) }
        }
        let found = rows.filter { row in
            var terms = row.terms
            if case .shortcut(let shortcut) = row {
                terms += (bindings[shortcut.settingsKey] ?? []).map { DesktopShortcutStore.shared.key(for: $0).display }
            }
            if case .theme = row, let theme = catalogue.first(where: { $0.key == row.key }) {
                terms += SettingsMatch.setting(theme, .appearance).terms
            }
            return terms.contains { $0.localizedCaseInsensitiveContains(query) }
        }
        // A query naming a row's key or title exactly leads, so Return opens that row.
        let named = { (row: SettingsMatch) in
            [row.key, row.title].contains { $0?.caseInsensitiveCompare(query) == .orderedSame }
        }
        return found.filter(named) + found.filter { !named($0) }
    }
}

extension View {
    func settingsForm(highlighted key: String?) -> some View {
        ScrollViewReader { proxy in
            self.formStyle(.grouped)
                .task(id: key) {
                    guard let key else { return }
                    await Task.yield()
                    if !Task.isCancelled { proxy.scrollTo(key, anchor: .center) }
                }
        }
    }

    @ViewBuilder func settingsRow(_ key: String, highlighted: String?, scrollAnchor: Bool = true) -> some View {
        let row = background(key == highlighted ? Color.accentColor.opacity(0.18) : .clear,
                   in: RoundedRectangle(cornerRadius: CornerRadius.row))
            .accessibilityAddTraits(key == highlighted ? .isSelected : [])
        if scrollAnchor { row.id(key) } else { row }
    }
}

struct SettingsSearchRow: View {
    let result: SettingsMatch
    let scope: ScopedSettingsModel
    let mobile: MobileSetup
    let notices: NoticeCenter
    let manager: UndoManager?
    let selected: Bool
    let open: () -> Void

    private var booleanToggle: ScopedBooleanToggle? {
        guard case .setting(let definition, _) = result, case .toggle = definition.control,
              let declaration = scope.file?.declaration(definition.key),
              let effective = scope.reading.value?.settings[definition.key] else { return nil }
        return ScopedBooleanToggle(model: scope, definition: definition, effective: effective, declaration: declaration,
                                   notices: notices, manager: manager)
    }

    private func destinationLabel(for declaration: SettingDeclaration) -> String {
        var parts = [declaration.owner?.title ?? declaration.path]
        if declaration.owner != .personalGlobal, let checkout = scope.work.checkout {
            parts.append(URL(fileURLWithPath: checkout).lastPathComponent)
        }
        if declaration.owner?.isWave == true, let wave = scope.work.wave { parts.append(wave.rawValue) }
        if declaration.slot.key != declaration.catalogKey { parts.append(declaration.slot.key) }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        let toggle = booleanToggle
        HStack {
            Button(action: open) {
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    Text(result.title)
                    if case .setting(let definition, _) = result, definition.lifecycle == "inactive" {
                        Text("Inactive").font(Typography.meta).foregroundStyle(.secondary)
                    }
                    if let declaration = toggle?.declaration {
                        Text(destinationLabel(for: declaration))
                            .font(Typography.meta).foregroundStyle(.secondary)
                            .help(declaration.path)
                        if let error = scope.errors[declaration.id] {
                            Text(error.message).font(Typography.meta).foregroundStyle(.secondary)
                        }
                    } else if result.key != nil {
                        Text(result.pane.rawValue).font(Typography.meta).foregroundStyle(.secondary)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityAddTraits(selected ? .isSelected : [])
            switch result {
            case .autosave:
                AutosaveToggle(notices: notices, undoManager: manager).labelsHidden()
            case .mobileAccess:
                MobileAccessToggle(setup: mobile).labelsHidden()
                    .disabled(mobile.status == nil || mobile.error != nil)
            default:
                if let toggle {
                    toggle.labelsHidden().accessibilityHint(toggle.declaration.path)
                }
            }
        }
    }
}
