#if os(macOS)
import AppKit
import Loopflow
import LoopflowDesign
import Testing
@testable import LoopflowMac

@MainActor
struct WorkMemoryViewTests {
    @Test func savingAFocusedEditorKeepsTheNoteVerbatimWithoutACheckout() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        let fixture = try WorkCLIFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        try await fixture.prepare()
        let created = try await fixture.json(["work", "create", "--name", "probe", "--json"])
        let task = try #require(created["task"] as? [String: Any])
        let id = try #require(task["id"] as? String)
        let repository = try #require(task["parent_id"] as? String)
        try FileManager.default.removeItem(at: fixture.repo)
        let lf = try BuiltLf(home: fixture.root)
        let server = LocalServerFixture(lf)
        do {
            let view = WorkMemoryView(repository: WorkId(repository), work: WorkId(id),
                                      name: "Probe", query: lf.query(server))
            let size = NSSize(width: 620, height: 560)
            let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless,
                                  backing: .buffered, defer: false)
            let host = OffscreenSnapshot.host(view, size: size, theme: .dark, density: .compact)
            window.contentView = host
            defer { window.contentView = nil }
            let command = #"lf worktree create "auth probe" --stack"#
            try await host.submitMemoryNote(command)
            try await host.waitForAX("Add note")
            try await host.waitForAX(command)
        } catch {
            await server.stop()
            throw error
        }
        await server.stop()
    }
}

extension NSView {
    var memoryEditor: NSTextView? {
        firstDescendant(ofType: NSTextView.self) { $0.isEditable && !$0.isFieldEditor }
    }

    func submitMemoryNote(_ note: String) async throws {
        func press(_ label: String) async throws {
            try await eventually("enabled \(label)") {
                self.window?.layoutIfNeeded()
                return self.axElement(label)?.value(forKey: "accessibilityEnabled") as? Bool == true
            }
            try await pressAX(label)
        }

        try await press("Add note")
        try await waitForAX("Save note")
        let editor = try #require(memoryEditor)
        try #require(window?.makeFirstResponder(editor) == true)
        editor.insertText(note, replacementRange: editor.selectedRange())
        try await press("Save note")
    }
}
#endif
