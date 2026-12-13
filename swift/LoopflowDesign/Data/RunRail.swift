import SwiftUI

/// A single executed step. The caller supplies any available navigation.
public struct RunRail<Links: View>: View {
    let ordinal: UInt64
    let name: String
    let state: String
    let exit: Int32?
    let error: String?
    let links: Links
    @Environment(\.palette) private var palette

    public init(ordinal: UInt64, name: String, state: String, exit: Int32?, error: String?,
                @ViewBuilder links: () -> Links) {
        self.ordinal = ordinal
        self.name = name
        self.state = state
        self.exit = exit
        self.error = error
        self.links = links()
    }

    public var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: Spacing.md) {
            Text(verbatim: String(ordinal)).font(Typography.meta).foregroundStyle(palette.textSecondary)
            VStack(alignment: .leading, spacing: Spacing.xs) {
                HStack(alignment: .firstTextBaseline) {
                    Text(verbatim: name).font(Typography.textStrong)
                    Spacer()
                    Text(verbatim: state + (exit.map { " · Exit \($0)" } ?? ""))
                        .font(Typography.meta).foregroundStyle(palette.textSecondary)
                }
                if let error {
                    Text(verbatim: error).font(Typography.mono).foregroundStyle(palette.failure).textSelection(.enabled)
                }
                links
            }
        }
    }
}
