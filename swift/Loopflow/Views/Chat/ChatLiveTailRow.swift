import SwiftUI

struct ChatLiveTailRow: View {
    let lines: [String]

    @Environment(\.palette) private var palette
    @Environment(\.interfaceDensity) private var density
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var target = ""
    @State private var shown: String?

    var body: some View {
        let text = lines.joined(separator: "\n")
        VStack(alignment: .leading, spacing: Spacing.xxs) {
            Text("Live tail").font(Typography.meta)
            let visible = reduceMotion || !text.hasPrefix(target) ? text : shown ?? text
            Text(verbatim: text)
                .fixedSize(horizontal: false, vertical: true)
                .foregroundStyle(.clear)
                .overlay(alignment: .topLeading) {
                    Text(verbatim: visible).accessibilityHidden(true)
                }
                .codeFont()
        }
        .foregroundStyle(palette.textSecondary)
        .padding(.leading, density.textInset)
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .leading) { Rectangle().fill(palette.borderStrong).frame(width: Mark.hairline) }
        .padding(.horizontal, density.textInset)
        .task(id: text) {
            let previous = target
            target = text
            // The full text reserves its space. Only a growing suffix is
            // revealed across frames, without changing the scroll geometry.
            guard let start = Self.revealStart(text, after: previous, shown: shown, reduceMotion: reduceMotion) else {
                shown = text
                return
            }
            let growth = text.count - start
            for frame in 1...4 {
                do { try await Task.sleep(for: .milliseconds(15)) } catch { return }
                shown = String(text.prefix(start + growth * frame / 4))
            }
        }
    }

    static func revealStart(_ text: String, after previous: String, shown: String?, reduceMotion: Bool) -> Int? {
        guard !reduceMotion, !previous.isEmpty, text != previous, text.hasPrefix(previous) else { return nil }
        return shown?.count ?? previous.count
    }
}
