import SwiftUI

/// Shared tones for status marks, chips, and callouts.
public enum WorkTone: Sendable {
    case available, warning, failure, stopped, neutral

    public var isQuiet: Bool { self == .available || self == .stopped || self == .neutral }

    public func ink(in palette: LoopflowPalette) -> Color {
        switch self {
        case .available, .stopped: palette.textSecondary
        case .neutral: palette.textTertiary
        default: style(in: palette).ink
        }
    }

    private func style(in palette: LoopflowPalette) -> ThemeTone {
        switch self {
        case .available: palette.availableTone
        case .warning: palette.warningTone
        case .failure: palette.failureTone
        case .stopped, .neutral: palette.stoppedTone
        }
    }
    public func fill(in palette: LoopflowPalette) -> Color { self == .neutral ? .clear : style(in: palette).fill }
    public func stroke(in palette: LoopflowPalette) -> Color { style(in: palette).stroke }
    public func text(in palette: LoopflowPalette) -> Color { style(in: palette).text }
}
