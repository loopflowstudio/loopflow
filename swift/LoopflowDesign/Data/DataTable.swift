import SwiftUI

public struct DataTableColumn<Field: Hashable>: Identifiable {
    public let id: Field
    public let title: String
    public let numeric: Bool
    public let width: CGFloat?

    public init(_ id: Field, _ title: String, numeric: Bool = false, width: CGFloat? = nil) {
        self.id = id
        self.title = title
        self.numeric = numeric
        self.width = width
    }
}

public struct DataTableHeader<Field: Hashable>: View {
    let columns: [DataTableColumn<Field>]
    @Environment(\.palette) private var palette

    public init(columns: [DataTableColumn<Field>]) {
        self.columns = columns
    }

    public var body: some View {
        HStack(spacing: Spacing.md) {
            ForEach(columns) { column in
                Text(verbatim: column.title)
                    .frame(width: column.width)
                    .frame(maxWidth: column.width == nil ? .infinity : nil,
                           alignment: column.numeric ? .trailing : .leading)
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
        .padding(.bottom, Spacing.xs)
        .overlay(alignment: .bottom) { palette.border.frame(height: Mark.hairline) }
    }
}

/// A lazy grid whose columns are chosen from the complete dataset before rows mount.
public struct DataTable<Row: Identifiable, Field: Hashable, Cell: View>: View {
    public typealias Column = DataTableColumn<Field>

    let rows: [Row]
    let columns: [Column]
    @ViewBuilder let cell: (Row, Field) -> Cell

    public init(_ rows: [Row], columns: [Column], @ViewBuilder cell: @escaping (Row, Field) -> Cell) {
        self.rows = rows
        self.columns = columns
        self.cell = cell
    }

    public var body: some View {
        LazyVGrid(columns: columns.map {
            GridItem($0.width.map(GridItem.Size.fixed) ?? .flexible(minimum: 0), spacing: Spacing.md,
                     alignment: $0.numeric ? .topTrailing : .topLeading)
        }, spacing: Spacing.sm) {
            Section {
                ForEach(rows) { row in
                    ForEach(columns) { column in
                        cell(row, column.id)
                            .font(column.numeric ? Typography.text.monospacedDigit() : Typography.text)
                            .frame(maxWidth: .infinity, alignment: column.numeric ? .topTrailing : .topLeading)
                    }
                }
            } header: {
                DataTableHeader(columns: columns)
            }
        }
    }
}
