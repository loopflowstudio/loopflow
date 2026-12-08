import AppKit
import Loopflow
import Observation

struct DesktopShortcut: Identifiable {
    enum Table: String, Codable { case atlas, repository }

    struct ID: Codable, Hashable {
        let table: Table
        let action: String
        let args: [String: String]
        let alternate: String?
    }

    let table: Table
    let action: String
    let title: String
    let scope: DesktopActionScope
    let defaultKey: DesktopKeyBinding

    var id: ID { ID(table: table, action: action, args: defaultKey.args, alternate: defaultKey.alternate) }
    var settingsKey: String { "shortcut.\(table.rawValue).\(action)" }
}

@MainActor @Observable
final class DesktopShortcutStore {
    static let shared = DesktopShortcutStore()
    private static let storageKey = "desktopShortcutOverrides"

    private let defaults: UserDefaults
    private var overrides: [DesktopShortcut.ID: DesktopKeyBinding]

    init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        overrides = defaults.data(forKey: Self.storageKey).flatMap {
            try? JSONDecoder().decode([DesktopShortcut.ID: DesktopKeyBinding].self, from: $0)
        } ?? [:]
    }

    var hasOverrides: Bool { !overrides.isEmpty }

    func key(for shortcut: DesktopShortcut) -> DesktopKeyBinding {
        guard let key = overrides[shortcut.id] else { return shortcut.defaultKey }
        return DesktopKeyBinding(key.key, key.modifiers, args: shortcut.id.args, alternate: shortcut.id.alternate)
    }

    func hasOverride(_ shortcut: DesktopShortcut) -> Bool { overrides[shortcut.id] != nil }

    @discardableResult
    func assign(_ key: DesktopKeyBinding, to shortcut: DesktopShortcut) -> Bool {
        guard !key.modifiers.intersection([.command, .control, .option]).isEmpty else { return false }
        overrides[shortcut.id] = key.sharesChord(with: shortcut.defaultKey) ? nil : key
        save()
        return true
    }

    func reset(_ shortcut: DesktopShortcut) {
        overrides[shortcut.id] = nil
        save()
    }

    private func save() {
        defaults.set(try? JSONEncoder().encode(overrides), forKey: Self.storageKey)
    }
}

enum ShortcutConflictDetector {
    struct Overlap {
        let shortcut: DesktopShortcut
        let isConflict: Bool
    }

    @MainActor
    static func overlaps(
        for selected: DesktopShortcut, among shortcuts: [DesktopShortcut], store: DesktopShortcutStore
    ) -> [Overlap] {
        let key = store.key(for: selected)
        return shortcuts.compactMap { other in
            guard other.id != selected.id, other.table == selected.table,
                  key.sharesChord(with: store.key(for: other)) else { return nil }
            return Overlap(shortcut: other, isConflict: selected.scope == other.scope)
        }
    }
}
