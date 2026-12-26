import AppKit
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowMac

@MainActor
struct KeyboardShortcutsTests {
    @Test func overridesSurviveADefaultChange() throws {
        let suite = "keyboard-shortcut-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = DesktopShortcutStore(defaults: defaults)
        let first = WorkAction.numbered[0].shortcut
        let override = DesktopKeyBinding(.character("k"), [.command, .shift])
        #expect(store.assign(override, to: first))
        #expect(store.key(for: WorkAction.numbered[1].shortcut) == WorkAction.numbered[1].defaultKey)

        let updated = DesktopShortcut(table: first.table, action: first.action, title: "Jump to Work",
                                      scope: first.scope, defaultKey: .init(.character("1"), .control))
        let loaded = DesktopShortcutStore(defaults: defaults)
        #expect(loaded.key(for: updated).sharesChord(with: override))
        loaded.reset(updated)
        #expect(DesktopShortcutStore(defaults: defaults).key(for: updated) == updated.defaultKey)
    }

    @Test func closeWindowIsReservedEvenForSavedOverrides() throws {
        let suite = "shortcut-close-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let back = WorkAction.back.shortcut
        let close = DesktopKeyBinding(.character("w"), .command)
        defaults.set(try JSONEncoder().encode([back.id: close]), forKey: "desktopShortcutOverrides")
        let store = DesktopShortcutStore(defaults: defaults)
        #expect(!store.assign(close, to: back))
        #expect(WorkAction.all.allSatisfy { !store.key(for: $0.shortcut).sharesChord(with: close) })
    }

    @Test func typingKeysAreRefusedAndSharedChordsConflict() throws {
        let suite = "shortcut-conflict-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = DesktopShortcutStore(defaults: defaults)
        let back = WorkAction.back.shortcut
        let forward = WorkAction.forward.shortcut
        #expect(!store.assign(.init(.character("m"), []), to: forward))
        #expect(!store.assign(.init(.character("m"), .shift), to: forward))
        #expect(store.key(for: forward) == forward.defaultKey)
        #expect(store.assign(back.defaultKey, to: forward))

        let overlaps = store.overlaps(for: back, among: [back, forward])
        #expect(overlaps.map(\.shortcut.id) == [forward.id])
        #expect(overlaps.map(\.isConflict) == [true])
    }

    @Test func settingsShowsEachBinding() throws {
        let shortcuts = WorkAction.all.map(\.shortcut)
        #expect(Set(shortcuts.map(\.id)).count == shortcuts.count)
        let reference = try KeyboardShortcutsView().inspect()
        let labels = try reference.findAll(ViewType.Text.self).map { try $0.string() }
        for label in ["Desktop", "Settings", "Close Window", "Sidebar Target 9", "Undo Sidebar Triage"] {
            #expect(labels.contains(label))
        }
    }
}
