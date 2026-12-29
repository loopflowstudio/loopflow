import LoopflowDesign
import Loopflow
import SwiftUI

enum SettingsMatch: Identifiable {
    case pane(SettingsPane)
    case chatBusySendMode, chatActivity, appearanceMode, theme, interfaceDensity, mobileAccess
    case chatFindCorner, chatLiveTail, contentSize, codeSize, notifications
    case fileAccess
    case shortcut(DesktopShortcut)
    case setting(ConfigurationDefinition, SettingsPane)

    var pane: SettingsPane {
        switch self {
        case .pane(let pane): pane
        case .chatBusySendMode, .chatActivity, .chatFindCorner, .chatLiveTail, .notifications: .general
        case .appearanceMode, .theme, .interfaceDensity, .contentSize, .codeSize: .appearance
        case .shortcut: .shortcuts
        case .mobileAccess: .mobile
        case .fileAccess: .machines
        case .setting(_, let pane): pane
        }
    }

    var key: String? {
        switch self {
        case .pane: nil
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
        case .fileAccess: "file-access"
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
        case .fileAccess: "File access"
        case .setting(let definition, _): definition.title
        }
    }

    var terms: [String] {
        switch self {
        case .pane(.shortcuts): [title, "Navigation keybindings"]
        case .pane: [title]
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
        case .fileAccess: [title, "Full Disk Access Desktop Documents Downloads Privacy & Security"]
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
        rows += [.chatBusySendMode, .chatActivity, .appearanceMode, .theme, .interfaceDensity, .mobileAccess]
        rows += [.chatFindCorner, .chatLiveTail, .contentSize, .codeSize, .notifications, .fileAccess]
        let shortcuts = WorkAction.all.map(\.shortcut)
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

struct SettingsGroup<Content: View>: View {
    var title: String?
    @ViewBuilder let content: () -> Content

    init(_ title: String? = nil, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let title { SectionHeading(title) }
            content()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// SwiftUI still owns menu selection and the selected-item checkmark.
struct SettingsPicker<Value: Hashable, Choices: View>: View {
    let title: String
    let value: String
    @Binding var selection: Value
    @ViewBuilder let choices: () -> Choices

    var body: some View {
        SettingRow(title) {
            DropdownMenu(value, truncates: true) {
                Picker(title, selection: $selection, content: choices)
                    .pickerStyle(.inline)
            }
            .accessibilityLabel(title)
            .accessibilityValue(value)
        }
    }
}

struct SettingsRule: View {
    @Environment(\.palette) private var palette

    var body: some View {
        Rectangle().fill(palette.border).frame(height: Mark.hairline)
            .padding(.vertical, Spacing.xs)
            .accessibilityHidden(true)
    }
}

extension View {
    func settingsContent(highlighted key: String?) -> some View {
        ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.lg) { self }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(Spacing.lg)
            }
            .task(id: key) {
                guard let key else { return }
                await Task.yield()
                if !Task.isCancelled { proxy.scrollTo(key, anchor: .center) }
            }
        }
        .buttonStyle(LoopflowButtonStyle())
        .toggleStyle(LoopflowToggleStyle())
    }

    func settingsRow(_ key: String, highlighted: String?, scrollAnchor: Bool = true) -> some View {
        modifier(SettingHighlight(selected: key == highlighted, anchor: scrollAnchor ? key : nil))
    }
}

private struct SettingHighlight: ViewModifier {
    let selected: Bool
    let anchor: String?
    @Environment(\.palette) private var palette

    @ViewBuilder func body(content: Content) -> some View {
        let row = content.frame(maxWidth: .infinity, alignment: .leading)
            .padding(Spacing.xs)
            .background(selected ? palette.selectionFill : .clear, in: RoundedRectangle(cornerRadius: CornerRadius.row))
            .accessibilityAddTraits(selected ? .isSelected : [])
        if let anchor { row.id(anchor) } else { row }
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
        if declaration.owner == .personalWave, let wave = scope.work.wave { parts.append(wave.rawValue) }
        if declaration.slot.key != declaration.catalogKey { parts.append(declaration.slot.key) }
        return parts.joined(separator: " · ")
    }

    var body: some View {
        let toggle = booleanToggle
        let subtitle = if let declaration = toggle?.declaration { destinationLabel(for: declaration) }
            else if result.key != nil { result.pane.rawValue }
            else { String?.none }
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            RowChrome(selected: selected, select: open) {
                RowLabel(result.title, subtitle: subtitle)
            } actions: { _ in
                switch result {
                case .mobileAccess:
                    MobileAccessToggle(setup: mobile).labelsHidden().fixedSize()
                        .disabled(mobile.status == nil || mobile.error != nil)
                default:
                    if let toggle {
                        toggle.labelsHidden().fixedSize().accessibilityHint(toggle.declaration.path)
                    }
                }
            }
            if case .setting(let definition, _) = result, definition.lifecycle == "inactive" {
                MetaLine([.init("Inactive")])
            }
            if let declaration = toggle?.declaration, let error = scope.errors[declaration.id] {
                InlineCallout("Setting could not be saved", machine: error.message, tone: .failure)
            }
        }
        .toggleStyle(LoopflowToggleStyle())
    }
}
