import SwiftUI

public extension EnvironmentValues {
    @Entry var dismissGhostHint: @MainActor () -> Void = {}
}

public extension View {
    /// Show an existing shortcut after the pointer settles over its control.
    @ViewBuilder func ghostHint(_ label: String, shortcut: String?) -> some View {
        #if os(macOS)
        if let shortcut, !shortcut.isEmpty {
            modifier(GhostHintTarget(label: label, shortcut: shortcut))
        } else {
            self
        }
        #else
        self
        #endif
    }
}
