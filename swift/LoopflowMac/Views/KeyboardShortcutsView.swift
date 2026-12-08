import AppKit
import Loopflow
import SwiftUI

/// The Settings pane and the standalone window share the same bindings.
struct KeyboardShortcutsView: View {
    var highlightedKey: String?
    @State private var capturing: DesktopShortcut.ID?
    @State private var captureError: String?
    @Environment(\.palette) private var palette

    var body: some View {
        Form {
            Section("Atlas") {
                rows(AtlasAction.all.flatMap(\.shortcuts))
            }
            Section("Repository") {
                rows(DesktopAction.all.flatMap(\.shortcuts))
            }
            Section("Built-in") {
                LabeledContent("Open repository", value: DesktopKeyBinding.openRepository.display)
                LabeledContent("Settings", value: DesktopKeyBinding.settings.display)
                LabeledContent("Repository navigator", value: DesktopKeyBinding.repositoryNavigator.display)
                LabeledContent("Repository sidebar", value: DesktopKeyBinding.repositorySidebar.display)
                LabeledContent("Task actions", value: DesktopKeyBinding.taskActions.display)
                LabeledContent("Save Task file", value: DesktopKeyBinding.saveTaskFile.display)
            }
        }
        .settingsForm(highlighted: highlightedKey)
        .frame(minWidth: 380, minHeight: 400)
        .background {
            if let capturing {
                ShortcutCapture { event in
                    if event.keyCode == 53 {
                        self.capturing = nil
                    } else if let key = DesktopKeyBinding(event: event) {
                        capture(key, id: capturing)
                    } else {
                        captureError = "Choose a letter, number, punctuation key, Return, Tab, or arrow."
                    }
                }
                .frame(width: 0, height: 0)
            }
        }
    }

    private func rows(_ shortcuts: [DesktopShortcut]) -> some View {
        ForEach(shortcuts) { shortcut in
            let store = DesktopShortcutStore.shared
            let key = store.key(for: shortcut)
            let editing = capturing == shortcut.id
            VStack(alignment: .leading, spacing: Spacing.xs) {
                LabeledContent {
                    Button(editing ? "Press a shortcut…" : key.display) {
                        captureError = nil
                        capturing = editing ? nil : shortcut.id
                    }
                    .accessibilityLabel("Change \(shortcut.title) shortcut")
                    .accessibilityValue(editing ? "Listening" : key.display)
                    if store.hasOverride(shortcut) {
                        Button("Reset") {
                            store.reset(shortcut)
                            if editing { capturing = nil }
                        }
                        .accessibilityLabel("Reset \(shortcut.title) shortcut")
                    }
                } label: {
                    Text(verbatim: ([shortcut.title] + shortcut.id.args.sorted { $0.key < $1.key }.map { $0.value.capitalized })
                        .joined(separator: " · "))
                }
                if editing, let captureError {
                    Text(captureError).font(Typography.meta).foregroundStyle(palette.warning)
                }
                let overlaps = ShortcutConflictDetector.overlaps(for: shortcut, among: shortcuts, store: store)
                ForEach(overlaps, id: \.shortcut.id) { overlap in
                    Text(overlap.isConflict ? "Conflicts with \(overlap.shortcut.title)" : "Also used by \(overlap.shortcut.title)")
                        .font(Typography.meta)
                        .foregroundStyle(overlap.isConflict ? palette.warning : palette.textSecondary)
                }
            }
            .settingsRow(shortcut.settingsKey, highlighted: highlightedKey,
                         scrollAnchor: shortcuts.first { $0.action == shortcut.action }?.id == shortcut.id)
        }
    }

    private func capture(_ key: DesktopKeyBinding, id: DesktopShortcut.ID) {
        let shortcuts = AtlasAction.all.flatMap(\.shortcuts) + DesktopAction.all.flatMap(\.shortcuts)
        guard let shortcut = shortcuts.first(where: { $0.id == id }) else { capturing = nil; return }
        if DesktopShortcutStore.shared.assign(key, to: shortcut) {
            capturing = nil
        } else {
            captureError = "Include Command, Control, or Option so this shortcut stays clear of typing."
        }
    }
}

/// A local monitor takes the chord before menus or the focused control can consume it.
private struct ShortcutCapture: NSViewRepresentable {
    let capture: (NSEvent) -> Void

    func makeNSView(context: Context) -> CaptureView { CaptureView() }

    func updateNSView(_ view: CaptureView, context: Context) { view.capture = capture }

    final class CaptureView: NSView {
        var capture: ((NSEvent) -> Void)?
        private var monitor: Any?

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            if let monitor { NSEvent.removeMonitor(monitor) }
            monitor = nil
            guard window != nil else { return }
            monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
                guard let self, let window = self.window, window.acceptsPaneEvent(from: event.window) else { return event }
                if !event.isARepeat { self.capture?(event) }
                return nil
            }
        }
    }
}
