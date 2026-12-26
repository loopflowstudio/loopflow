import AppKit
import Loopflow
import Observation
import SwiftUI

extension NSWindow {
    func acceptsPaneEvent(from eventWindow: NSWindow?) -> Bool {
        isKeyWindow && eventWindow === self && attachedSheet == nil
    }
}

/// A default key and the arguments pressing it supplies (⌘2 is `goto index=2`).
struct DesktopKeyBinding: Codable, Equatable {
    enum Key: RawRepresentable, Codable, Equatable {
        case character(Character), `return`, tab, left, right, up, down

        init?(rawValue: String) {
            switch rawValue {
            case "return": self = .return
            case "tab": self = .tab
            case "left": self = .left
            case "right": self = .right
            case "up": self = .up
            case "down": self = .down
            default:
                guard rawValue.count == 1, let character = rawValue.first else { return nil }
                self = .character(character)
            }
        }

        var rawValue: String {
            switch self {
            case .character(let character): String(character)
            case .return: "return"
            case .tab: "tab"
            case .left: "left"
            case .right: "right"
            case .up: "up"
            case .down: "down"
            }
        }
    }
    let key: Key
    private let modifierBits: UInt
    var modifiers: NSEvent.ModifierFlags { .init(rawValue: modifierBits) }
    static let supportedModifiers: NSEvent.ModifierFlags = [.command, .shift, .option, .control]
    let args: [String: String]
    let alternate: String?

    init(_ key: Key, _ modifiers: NSEvent.ModifierFlags, args: [String: String] = [:], alternate: String? = nil) {
        self.key = key; self.modifierBits = modifiers.rawValue; self.args = args; self.alternate = alternate
    }

    init?(event: NSEvent) {
        let key: Key
        switch event.specialKey {
        case .leftArrow: key = .left
        case .rightArrow: key = .right
        case .upArrow: key = .up
        case .downArrow: key = .down
        default:
            if event.keyCode == 36 || event.keyCode == 76 { key = .return }
            else if event.keyCode == 48 { key = .tab }
            else if let characters = event.charactersIgnoringModifiers?.lowercased(),
                    characters.count == 1, let character = characters.first,
                    characters.unicodeScalars.allSatisfy({ !CharacterSet.controlCharacters.contains($0) }),
                    event.specialKey == nil {
                key = .character(character)
            } else { return nil }
        }
        self.init(key, event.modifierFlags.intersection(Self.supportedModifiers))
    }

    func sharesChord(with other: Self) -> Bool {
        key == other.key && modifiers == other.modifiers
    }

    var display: String {
        let symbols: [(NSEvent.ModifierFlags, String)] = [(.control, "⌃"), (.option, "⌥"), (.shift, "⇧"), (.command, "⌘")]
        let prefix = symbols.filter { modifiers.contains($0.0) }.map(\.1).joined()
        return switch key {
        case .character(" "): prefix + "Space"
        case .character(let character):
            if modifiers.isEmpty { String(character) }
            else if modifiers == .shift { String(character).uppercased() }
            else { prefix + String(character).uppercased() }
        case .return: prefix + "↩"
        case .tab: prefix + "⇥"
        case .left: prefix + "←"
        case .right: prefix + "→"
        case .up: prefix + "↑"
        case .down: prefix + "↓"
        }
    }

    var keyEquivalent: KeyEquivalent {
        switch key {
        case .character(let character): KeyEquivalent(character)
        case .return: .return
        case .tab: .tab
        case .left: .leftArrow
        case .right: .rightArrow
        case .up: .upArrow
        case .down: .downArrow
        }
    }

    var eventModifiers: EventModifiers {
        var result: EventModifiers = []
        if modifiers.contains(.command) { result.insert(.command) }
        if modifiers.contains(.shift) { result.insert(.shift) }
        if modifiers.contains(.option) { result.insert(.option) }
        if modifiers.contains(.control) { result.insert(.control) }
        return result
    }

    func matches(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.intersection(Self.supportedModifiers) == modifiers else { return false }
        let characters = event.charactersIgnoringModifiers
        return switch key {
        case .character(let character): characters?.lowercased() == String(character)
        case .return: event.keyCode == 36 || event.keyCode == 76
        // ⌃⇧⇥ arrives as backtab.
        case .tab: characters == "\t" || characters == "\u{19}"
        case .left: event.specialKey == .leftArrow
        case .right: event.specialKey == .rightArrow
        case .up: event.specialKey == .upArrow
        case .down: event.specialKey == .downArrow
        }
    }
}

extension DesktopKeyBinding {
    static let closeWindow = Self(.character("w"), .command)
    static let settings = Self(.character(","), .command)
}

extension View {
    func keyboardShortcut(_ binding: DesktopKeyBinding) -> some View {
        keyboardShortcut(binding.keyEquivalent, modifiers: binding.eventModifiers)
    }
}

/// The window an action runs in and, for pane actions, the addressed pane:
/// the focused one for keys and menus, an exact target for scripts.

struct DesktopShortcut: Identifiable {
    enum Table: String, Codable { case work }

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
        }?.filter { !$0.value.sharesChord(with: .closeWindow) } ?? [:]
    }

    func key(for shortcut: DesktopShortcut) -> DesktopKeyBinding {
        guard let key = overrides[shortcut.id] else { return shortcut.defaultKey }
        return DesktopKeyBinding(key.key, key.modifiers, args: shortcut.id.args, alternate: shortcut.id.alternate)
    }

    func hasOverride(_ shortcut: DesktopShortcut) -> Bool { overrides[shortcut.id] != nil }

    @discardableResult
    func assign(_ key: DesktopKeyBinding, to shortcut: DesktopShortcut) -> Bool {
        guard !key.sharesChord(with: .closeWindow),
              !key.modifiers.intersection([.command, .control, .option]).isEmpty else { return false }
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

    struct Overlap {
        let shortcut: DesktopShortcut
        let isConflict: Bool
    }

    func overlaps(for selected: DesktopShortcut, among shortcuts: [DesktopShortcut]) -> [Overlap] {
        let selectedKey = key(for: selected)
        return shortcuts.compactMap { other in
            guard other.id != selected.id, other.table == selected.table,
                  selectedKey.sharesChord(with: key(for: other)) else { return nil }
            return Overlap(shortcut: other, isConflict: selected.scope == other.scope)
        }
    }
}
