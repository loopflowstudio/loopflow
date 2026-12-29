#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

@Suite("Verbatim typing", .serialized)
@MainActor
struct VerbatimTypingTests {
    private func expectVerbatimTyping(_ editor: NSTextView) {
        #expect(!editor.isAutomaticQuoteSubstitutionEnabled)
        #expect(!editor.isAutomaticDashSubstitutionEnabled)
        #expect(!editor.isAutomaticTextReplacementEnabled)
        #expect(!editor.isAutomaticSpellingCorrectionEnabled)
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
        // Another window may already have disabled replacement on the shared editor.
        let shared = try #require(raw.cell?.fieldEditor(for: raw) as? NSTextView)
        let replacement = shared.isAutomaticTextReplacementEnabled
        defer { shared.isAutomaticTextReplacementEnabled = replacement }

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
        expectVerbatimTyping(editor)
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

    @Test func composerKeepsTypedTextVerbatim() throws {
        let previous = enableAutomaticSubstitutions()
        defer { UserDefaults.standard.setVolatileDomain(previous, forName: UserDefaults.argumentDomain) }

        var draft = ""
        let composer = ChatComposerInputMac(
            text: Binding(get: { draft }, set: { draft = $0 }), focusRequest: UUID(),
            selectionChanged: { _ in }, handleKey: { _, _ in false },
            attachPaste: { _ in false }, attachImages: { _ in }
        )
        let (window, host) = CompanionFixture.mount(composer)
        defer { window.contentView = nil }
        host.layoutSubtreeIfNeeded()
        let editor = try #require(host.firstDescendant(ofType: ChatComposerInputMac.Editor.self))
        try #require(window.makeFirstResponder(editor))
        expectVerbatimTyping(editor)
        let command = #"lf worktree create "auth probe" --stack"#
        editor.insertText(command, replacementRange: editor.selectedRange())
        #expect(draft == command)
    }

    #if canImport(GhosttyKit)
    @Test func terminalFindBarKeepsTypedTextVerbatim() throws {
        _ = NSApplication.shared
        let terminal = GhosttyMetalView(terminal: .session("find", machineId: "fixture"))
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 500, height: TerminalSearchBar.height),
                              styleMask: .borderless, backing: .buffered, defer: false)
        window.contentView = terminal.searchBar
        defer { window.contentView = nil }
        terminal.searchBar.open(needle: "")
        terminal.searchBar.layoutSubtreeIfNeeded()
        let field = try #require(terminal.searchBar.firstDescendant(ofType: NSSearchField.self) {
            $0.accessibilityIdentifier() == "terminal-find-field"
        })
        try #require(window.makeFirstResponder(field))
        let editor = try #require(field.currentEditor() as? NSTextView)
        editor.isAutomaticQuoteSubstitutionEnabled = true
        editor.isAutomaticDashSubstitutionEnabled = true
        editor.isAutomaticTextReplacementEnabled = true
        editor.isAutomaticSpellingCorrectionEnabled = true

        let restore = preservePasteboard(NSPasteboard(name: .find))
        defer { restore() }
        editor.insertText("omw", replacementRange: editor.selectedRange())
        expectVerbatimTyping(editor)
        #expect(terminal.searchBar.query == "omw")
    }
    #endif
}
#endif
