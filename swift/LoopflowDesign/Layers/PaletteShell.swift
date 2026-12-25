import SwiftUI

/// One keyboard selection and scroll position for search and held switching.
public struct PaletteShell: View {
    public struct Row: Equatable, Sendable {
        public let title: String
        let note: String?
        let symbol: String
        public let detail: String

        public init(_ title: String, note: String? = nil, symbol: String, detail: String = "") {
            self.title = title
            self.note = note
            self.symbol = symbol
            self.detail = detail
        }
    }

    private let search: Binding<String>?
    private let placeholder: String
    private let rows: [Row]
    private let selection: Int
    private let message: String?
    private let choose: (Int) -> Void
    private let cancel: () -> Void
    @FocusState private var focused: Bool
    @Environment(\.palette) private var palette

    public init(search: Binding<String>?, placeholder: String, rows: [Row], selection: Int, message: String?,
                choose: @escaping (Int) -> Void, cancel: @escaping () -> Void) {
        self.search = search
        self.placeholder = placeholder
        self.rows = rows
        self.selection = selection
        self.message = message
        self.choose = choose
        self.cancel = cancel
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: CornerRadius.floating)
        ZStack {
            Rectangle().fill(.black.opacity(0.12)).onTapGesture(perform: cancel)
            VStack(spacing: Spacing.sm) {
                if let search {
                    InputField(placeholder, text: search,
                               leadingIcon: "magnifyingglass", focus: $focused)
                        .onAppear { focused = true }
                }
                if !rows.isEmpty {
                    ScrollViewReader { proxy in
                        ScrollView {
                            LazyVStack(spacing: 0) {
                                ForEach(rows.indices, id: \.self) { index in
                                    PaletteRowView(
                                        item: rows[index],
                                        index: index,
                                        selected: index == selection,
                                        choose: choose
                                    )
                                    .equatable()
                                }
                            }
                        }
                        .onChange(of: selection, initial: true) { _, index in
                            if rows.count > 10 { proxy.scrollTo(index) }
                        }
                    }
                    .frame(height: CGFloat(min(rows.count, 10)) * HitTarget.comfortable)
                }
                if let message {
                    Text(verbatim: message).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(Spacing.sm)
                }
            }
            .padding(Spacing.sm)
            .frame(width: search == nil ? 420 : 540)
            .background(palette.stage, in: shape)
            .overlay { shape.strokeBorder(palette.borderStrong, lineWidth: Mark.hairline).allowsHitTesting(false) }
        }
        .font(Typography.text)
    }
}

private struct PaletteRowView: View, Equatable {
    let item: PaletteShell.Row
    let index: Int
    let selected: Bool
    let choose: (Int) -> Void
    @Environment(\.palette) private var palette

    nonisolated static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.item == rhs.item && lhs.index == rhs.index && lhs.selected == rhs.selected
    }

    var body: some View {
        Button { choose(index) } label: {
            HStack(spacing: Spacing.sm) {
                Image(systemName: item.symbol).frame(width: HitTarget.minimum)
                Text(verbatim: item.title).truncationMode(.middle)
                if let note = item.note {
                    Text(verbatim: note).font(Typography.meta).foregroundStyle(palette.textSecondary)
                        .truncationMode(.tail)
                }
                Spacer(minLength: Spacing.sm)
                Text(verbatim: item.detail).font(Typography.meta).foregroundStyle(palette.textSecondary).fixedSize()
            }
            .foregroundStyle(palette.text)
            .lineLimit(1)
            .padding(.horizontal, Spacing.sm)
            .frame(height: HitTarget.comfortable)
            .background(selected ? palette.selectionFill : .clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: item.note.map { "\(item.title), \($0)" } ?? item.title))
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}
