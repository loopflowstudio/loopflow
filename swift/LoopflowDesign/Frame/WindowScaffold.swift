import SwiftUI

public struct WindowScaffold<Header: View, Sidebar: View, Canvas: View>: View {
    private let sidebarVisible: Bool
    private let header: Header
    private let sidebar: Sidebar
    private let canvas: Canvas
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.palette) private var palette

    public init(sidebarVisible: Bool, header: Header,
                @ViewBuilder sidebar: () -> Sidebar, @ViewBuilder canvas: () -> Canvas) {
        self.sidebarVisible = sidebarVisible
        self.header = header
        self.sidebar = sidebar()
        self.canvas = canvas()
    }

    public var body: some View {
        HStack(spacing: 0) {
            if sidebarVisible {
                sidebar.padding(.top, metrics.topInset)
                DeskSeamTicks(vertical: true)
                    .frame(width: Spacing.gutter)
                    .padding(.top, metrics.topInset)
                    .padding(.bottom, Spacing.gutter)
            }
            VStack(spacing: 0) {
                header
                canvas
                    .padding([.trailing, .bottom], Spacing.gutter)
                    .padding(.leading, sidebarVisible ? 0 : Spacing.gutter)
            }
        }
        .coordinateSpace(.named(WindowScaffoldSpace.window))
        .background(palette.desk)
        .containerShape(UnevenRoundedRectangle(
            topLeadingRadius: 0, bottomLeadingRadius: metrics.bottomTrailingCornerRadius,
            bottomTrailingRadius: metrics.bottomTrailingCornerRadius, topTrailingRadius: 0))
    }
}

struct HairlineDivider: View {
    let ink: Color

    var body: some View {
        Rectangle().fill(ink).frame(height: Mark.hairline).accessibilityHidden(true)
    }
}
