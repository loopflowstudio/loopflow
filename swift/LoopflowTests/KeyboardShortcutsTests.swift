import AppKit
import SwiftUI
import Testing
import ViewInspector
@testable import LoopflowMac

@MainActor
struct KeyboardShortcutsTests {
    @Test func overridesFollowActionAndArgumentsAcrossDefaultChanges() throws {
        let suite = "keyboard-shortcut-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = DesktopShortcutStore(defaults: defaults)
        let action = try DesktopAction.named("goto")
        let first = try #require(action.shortcuts.first)
        let second = try #require(action.shortcuts.dropFirst().first)
        let override = DesktopKeyBinding(.character("k"), [.command, .shift])
        #expect(store.assign(override, to: first))
        #expect(store.key(for: second) == second.defaultKey)

        let updated = DesktopShortcut(table: first.table, action: first.action, title: "Jump to Work",
                                      scope: first.scope, defaultKey: .init(.character("1"), .control, args: first.id.args))
        let loaded = DesktopShortcutStore(defaults: defaults)
        #expect(loaded.key(for: updated).sharesChord(with: override))
        #expect(loaded.key(for: updated).args == first.id.args)
        loaded.reset(updated)
        #expect(DesktopShortcutStore(defaults: defaults).key(for: updated) == updated.defaultKey)
    }

    @Test func scopeDistinguishesConflictsFromIntentionalPaneShadowing() throws {
        let suite = "shortcut-conflict-tests-\(UUID())"
        let defaults = try #require(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        let store = DesktopShortcutStore(defaults: defaults)
        let back = try #require(DesktopAction.named("back").shortcuts.first)
        let files = try #require(DesktopAction.named("files-back").shortcuts.first)
        let forward = try #require(DesktopAction.named("forward").shortcuts.first)
        let atlas = try #require(AtlasAction.back.shortcuts.first)
        let commands = [back, files, forward, atlas]
        #expect(!store.assign(.init(.character("m"), []), to: forward))
        #expect(!store.assign(.init(.character("m"), .shift), to: forward))
        #expect(store.key(for: forward) == forward.defaultKey)
        #expect(store.assign(back.defaultKey, to: forward))

        let overlaps = ShortcutConflictDetector.overlaps(for: back, among: commands, store: store)
        #expect(overlaps.map(\.shortcut.id) == [files.id, forward.id])
        #expect(overlaps.map(\.isConflict) == [false, true])
        #expect(ShortcutConflictDetector.overlaps(for: atlas, among: commands, store: store).isEmpty)
    }

    @Test func repositoryKeyDispatchUsesTheOverrideWithTheOriginalArguments() throws {
        let shortcut = try #require(DesktopAction.named("goto").shortcuts.first)
        let store = DesktopShortcutStore.shared
        let original = store.hasOverride(shortcut) ? store.key(for: shortcut) : nil
        defer {
            if let original { store.assign(original, to: shortcut) }
            else { store.reset(shortcut) }
        }
        let flags: NSEvent.ModifierFlags = [.command, .control, .shift]
        let event = try #require(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
            timestamp: 0, windowNumber: 0, context: nil, characters: "K", charactersIgnoringModifiers: "K",
            isARepeat: false, keyCode: 40))
        let captured = try #require(DesktopKeyBinding(event: event))
        #expect(store.assign(captured, to: shortcut))
        let result = DesktopAction.binding(characters: event.charactersIgnoringModifiers, modifiers: flags)
        #expect(result?.0.name == "goto")
        #expect(result?.1 == ["index": "1"])
        #expect(DesktopAction.binding(characters: "1", modifiers: .command) == nil)
    }

    @Test func settingsShowsEachBindingAndExplainsPaneShadowing() throws {
        let shortcuts = AtlasAction.all.flatMap(\.shortcuts) + DesktopAction.all.flatMap(\.shortcuts)
        #expect(Set(shortcuts.map(\.id)).count == shortcuts.count)
        let reference = try KeyboardShortcutsView().inspect()
        let labels = try reference.findAll(ViewType.Text.self).map { try $0.string() }
        for label in ["Atlas", "Repository", "Settings", "Save Task file", "Sidebar Target 9", "Working Task · 9",
                      "Undo Sidebar Triage", "Also used by Previous File Location"] {
            #expect(labels.contains(label))
        }
    }
}
