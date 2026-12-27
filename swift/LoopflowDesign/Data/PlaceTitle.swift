import SwiftUI

public struct PlaceTitle: View {
    private let title: String
    @Environment(\.palette) private var palette

    public init(_ title: String) {
        self.title = title
    }

    public var body: some View {
        Text(verbatim: title)
            .serif(.repository)
            .foregroundStyle(palette.text)
            .lineLimit(1)
    }
}
