import SwiftUI

/// Attention tones for status marks and metadata. Omit the tone for neutral text.
public enum WorkTone: Sendable {
    case warning, failure

    public func ink(in palette: LoopflowPalette) -> Color {
        switch self {
        case .warning: palette.warning
        case .failure: palette.failure
        }
    }
}
