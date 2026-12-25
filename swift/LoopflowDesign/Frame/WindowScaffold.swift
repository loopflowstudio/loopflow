import SwiftUI

public struct WindowScaffold<Header: View, SidebarHeader: View, Sidebar: View, Canvas: View>: View {
    private let sidebarVisible: Bool
    private let header: Header
    private let sidebarHeader: SidebarHeader
    private let sidebar: Sidebar
    private let canvas: Canvas
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.palette) private var palette

    public init(sidebarVisible: Bool, header: Header,
                @ViewBuilder sidebarHeader: () -> SidebarHeader,
                @ViewBuilder sidebar: () -> Sidebar, @ViewBuilder canvas: () -> Canvas) {
        self.sidebarVisible = sidebarVisible
        self.header = header
        self.sidebarHeader = sidebarHeader()
        self.sidebar = sidebar()
        self.canvas = canvas()
    }

    public var body: some View {
        HStack(spacing: Spacing.gutter) {
            if sidebarVisible {
                sidebar
                    .padding(.top, metrics.topInset)
                    .overlay(alignment: .topLeading) {
                        sidebarHeader.frame(height: metrics.topInset)
                    }
            }
            VStack(spacing: 0) {
                header
                canvas
                    .padding([.trailing, .bottom], Spacing.gutter)
                    .padding(.leading, sidebarVisible ? 0 : Spacing.gutter)
            }
        }
        .background(palette.desk)
        .containerShape(UnevenRoundedRectangle(
            topLeadingRadius: 0, bottomLeadingRadius: metrics.bottomTrailingCornerRadius,
            bottomTrailingRadius: metrics.bottomTrailingCornerRadius, topTrailingRadius: 0))
    }
}

public extension WindowScaffold where SidebarHeader == EmptyView {
    init(sidebarVisible: Bool, header: Header,
         @ViewBuilder sidebar: () -> Sidebar, @ViewBuilder canvas: () -> Canvas) {
        self.init(sidebarVisible: sidebarVisible, header: header,
                  sidebarHeader: { EmptyView() }, sidebar: sidebar, canvas: canvas)
    }
}
