import SwiftUI

public struct ModeStrip<Mode: Hashable>: View {
    public struct Item: Identifiable {
        public let id: Mode
        let title: String
        public let symbol: String
        let help: String

        public init(_ id: Mode, _ title: String, symbol: String, shortcut: String? = nil) {
            self.id = id
            self.title = title
            self.symbol = symbol
            self.help = shortcut.map { "\(title) (\($0))" } ?? title
        }
    }

    private let items: [Item]
    private let selection: Mode
    private let select: (Mode) -> Void
    @Environment(\.palette) private var palette

    public init(items: [Item], selection: Mode, select: @escaping (Mode) -> Void) {
        self.items = items
        self.selection = selection
        self.select = select
    }

    public var body: some View {
        #if os(iOS)
        ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) { strip }
                .onChange(of: selection, initial: true) { _, id in reader.scrollTo(id, anchor: .center) }
        }
        .fixedSize(horizontal: false, vertical: true)
        #else
        strip.fixedSize()
        #endif
    }

    private var strip: some View {
        HStack(spacing: Spacing.xxs) {
            ForEach(items) { item in
                let selected = item.id == selection
                Button { select(item.id) } label: {
                    HStack(spacing: Spacing.xs) {
                        Image(systemName: item.symbol)
                        if selected { Text(verbatim: item.title).lineLimit(1) }
                    }
                    .font(Typography.meta)
                    .foregroundStyle(selected ? palette.text : palette.textSecondary)
                    .padding(.horizontal, Spacing.xs)
                    .frame(minWidth: HitTarget.control, minHeight: HitTarget.control)
                    .overlay(alignment: .bottom) {
                        if selected { Rectangle().fill(palette.selectionEdge).frame(height: Mark.spine) }
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(item.title)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .help(item.help)
                .id(item.id)
            }
        }
    }
}
