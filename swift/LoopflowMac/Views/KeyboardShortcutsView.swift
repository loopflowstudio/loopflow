import LoopflowDesign
import AppKit
import Loopflow
import SwiftUI

/// The Settings pane and the standalone window share the same bindings.
struct KeyboardShortcutsView: View {
    var highlightedKey: String?
    @State private var capturing: DesktopShortcut?
    @State private var captureError: String?
    @Environment(\.palette) private var palette

    var body: some View {
        Group {
            SettingsGroup("Desktop") {
                rows(WorkAction.all.map(\.shortcut))
            }
            SettingsGroup("Built-in") {
                SettingRow("Close Window") { Keycap(DesktopKeyBinding.closeWindow.display) }
                SettingRow("Settings") { Keycap(DesktopKeyBinding.settings.display) }
            }
        }
        .settingsContent(highlighted: highlightedKey)
        .frame(minWidth: 380, minHeight: 400)
        .background {
            if let capturing {
                ShortcutCapture { event in
                    if event.keyCode == 53 {
                        self.capturing = nil
                        return
                    }
                    guard let key = DesktopKeyBinding(event: event) else {
                        captureError = "Choose a letter, number, punctuation key, Return, Tab, or arrow."
                        return
                    }
                    guard DesktopShortcutStore.shared.assign(key, to: capturing) else {
                        captureError = "Include Command, Control, or Option so this shortcut stays clear of typing."
                        return
                    }
                    self.capturing = nil
                }
                .frame(width: 0, height: 0)
            }
        }
    }

    private func rows(_ shortcuts: [DesktopShortcut]) -> some View {
        ForEach(shortcuts) { shortcut in
            let store = DesktopShortcutStore.shared
            let key = store.key(for: shortcut)
            let editing = capturing?.id == shortcut.id
            let title = ([shortcut.title] + shortcut.id.args.sorted { $0.key < $1.key }.map { $0.value.capitalized })
                .joined(separator: " · ")
            SettingRow(title) {
                HStack(spacing: Spacing.xs) {
                    Button {
                        captureError = nil
                        capturing = editing ? nil : shortcut
                    } label: {
                        if editing { Text("Press a shortcut…") } else { Keycap(key.display) }
                    }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .accessibilityLabel("Change \(shortcut.title) shortcut")
                    .accessibilityValue(editing ? "Listening" : key.display)
                    if store.hasOverride(shortcut) {
                        Button("Reset") {
                            store.reset(shortcut)
                            if editing { capturing = nil }
                        }
                        .accessibilityLabel("Reset \(shortcut.title) shortcut")
                    }
                }
            } details: {
                if editing, let captureError {
                    Text(captureError).font(Typography.meta).foregroundStyle(palette.warning)
                }
                let overlaps = store.overlaps(for: shortcut, among: shortcuts)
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
                if DesktopKeyBinding.closeWindow.matches(event) { return event }
                if !event.isARepeat { self.capture?(event) }
                return nil
            }
        }
    }
}
