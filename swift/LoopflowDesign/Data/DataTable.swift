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
                let alignment: Alignment = column.numeric ? .trailing : .leading
                Text(verbatim: column.title)
                    .frame(width: column.width, alignment: alignment)
                    .frame(maxWidth: column.width == nil ? .infinity : nil, alignment: alignment)
            }
        }
        .font(Typography.meta)
        .foregroundStyle(palette.textSecondary)
        .padding(.bottom, Spacing.xs)
        .overlay(alignment: .bottom) { palette.border.frame(height: Mark.hairline) }
    }
}

/// A lazy table whose columns are chosen from the complete dataset before rows mount.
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
        VStack(alignment: .leading, spacing: Spacing.sm) {
            DataTableHeader(columns: columns)
            LazyVStack(alignment: .leading, spacing: Spacing.sm) {
                ForEach(rows) { row in
                    HStack(alignment: .top, spacing: Spacing.md) {
                        ForEach(columns) { column in
                            let alignment: Alignment = column.numeric ? .topTrailing : .topLeading
                            cell(row, column.id)
                                .font(column.numeric ? Typography.text.monospacedDigit() : Typography.text)
                                .frame(width: column.width, alignment: alignment)
                                .frame(maxWidth: column.width == nil ? .infinity : nil, alignment: alignment)
                        }
                    }
                }
            }
        }
    }
}
