import SwiftUI

/// Measure the actual monospaced face so the gutter follows font scaling.
struct CodeMetrics {
    let digits: Int

    init(maximum: Int) { digits = String(maximum).count }

    func number(_ value: Int?, palette: LoopflowPalette) -> some View {
        Text(verbatim: String(repeating: "0", count: digits)).hidden()
            .overlay(alignment: .trailing) {
                Text(verbatim: value.map(String.init) ?? "").foregroundStyle(palette.textTertiary)
            }
    }
}
