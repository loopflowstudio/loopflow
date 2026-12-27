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
        scrollingStrip
        #else
        ViewThatFits(in: .horizontal) {
            strip.fixedSize()
            scrollingStrip
        }
        #endif
    }

    private var scrollingStrip: some View {
        ScrollViewReader { reader in
            ScrollView(.horizontal, showsIndicators: false) { strip }
                .defaultScrollAnchor(.center, for: .alignment)
                .onChange(of: selection, initial: true) { _, id in reader.scrollTo(id, anchor: .center) }
        }
        .fixedSize(horizontal: false, vertical: true)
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

/// Home and the Work deck both keep every destination named.
public struct DeckTabBar<Tab: Hashable>: View {
    private let tabs: [(Tab, String)]
    private let selection: Tab
    private let select: (Tab) -> Void
    @Environment(\.palette) private var palette

    public init(_ tabs: [(Tab, String)], selection: Tab, select: @escaping (Tab) -> Void) {
        self.tabs = tabs
        self.selection = selection
        self.select = select
    }

    public var body: some View {
        ViewThatFits(in: .horizontal) {
            bar
            ScrollViewReader { reader in
                ScrollView(.horizontal, showsIndicators: false) { bar }
                    .fixedSize(horizontal: false, vertical: true)
                    .onChange(of: selection, initial: true) { _, tab in reader.scrollTo(tab, anchor: .center) }
            }
        }
        .background(palette.stage)
    }

    private var bar: some View {
        HStack(spacing: 0) {
            ForEach(tabs, id: \.0) { tab, name in
                let selected = selection == tab
                Button { select(tab) } label: {
                    Text(verbatim: name)
                        .font(selected ? Typography.textStrong : Typography.text)
                        .foregroundStyle(selected ? palette.text : palette.textSecondary)
                        .fixedSize(horizontal: true, vertical: false)
                        .padding(.horizontal, Spacing.sm)
                        .frame(maxWidth: .infinity, minHeight: HitTarget.touch)
                        .overlay(alignment: .bottom) {
                            if selected { Rectangle().fill(palette.selectionEdge).frame(height: Mark.spine) }
                        }
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? .isSelected : [])
                .id(tab)
                .accessibilityIdentifier("mobile-tab-\(name.lowercased())")
            }
        }
    }
}
