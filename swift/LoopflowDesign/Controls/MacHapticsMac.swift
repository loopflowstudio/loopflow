#if os(macOS)
import AppKit

@MainActor
public enum MacHaptics {
    case paneStageFocused
    case submissionConfirmed

    public func play(reduceMotion: Bool) {
        play(reduceMotion: reduceMotion, systemReduceMotion: NSWorkspace.shared.accessibilityDisplayShouldReduceMotion) {
            NSHapticFeedbackManager.defaultPerformer.perform($0, performanceTime: .now)
        }
    }

    func play(reduceMotion: Bool, systemReduceMotion: Bool,
              perform: (NSHapticFeedbackManager.FeedbackPattern) -> Void) {
        guard !reduceMotion, !systemReduceMotion else { return }
        perform(self == .paneStageFocused ? .alignment : .levelChange)
    }
}
#endif
