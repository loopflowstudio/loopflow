import SwiftUI

public enum WindowHeaderLocation<Destination: Hashable & Sendable>: Equatable, Sendable {
    public struct Crumb: Equatable, Sendable {
        public let destination: Destination
        public let title: String

        public init(_ destination: Destination, _ title: String) {
            self.destination = destination
            self.title = title
        }
    }

    case runningHead([Crumb], title: String)
    case alert(String)
}

public enum WindowHeaderCommand: Sendable {
    case showSidebar, back, forward, retry
}

public struct WindowHeader<Destination: Hashable & Sendable, Signal: View>: View {
    public struct Navigation: Equatable, Sendable {
        public let sidebarCollapsed: Bool
        public let canGoBack: Bool
        public let canGoForward: Bool

        public init(sidebarCollapsed: Bool, canGoBack: Bool, canGoForward: Bool) {
            self.sidebarCollapsed = sidebarCollapsed
            self.canGoBack = canGoBack
            self.canGoForward = canGoForward
        }
    }

    private let location: WindowHeaderLocation<Destination>
    private let navigation: Navigation?
    private let perform: @MainActor (WindowHeaderCommand) -> Void
    private let openCrumb: @MainActor (Destination) -> Void
    private let signal: Signal
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.palette) private var palette

    public init(location: WindowHeaderLocation<Destination>, navigation: Navigation? = nil,
                perform: @escaping @MainActor (WindowHeaderCommand) -> Void, openCrumb: @escaping @MainActor (Destination) -> Void,
                @ViewBuilder signal: () -> Signal) {
        self.location = location
        self.navigation = navigation
        self.perform = perform
        self.openCrumb = openCrumb
        self.signal = signal()
    }

    public var body: some View {
        HStack(spacing: Spacing.sm) {
            if let navigation {
                HStack(spacing: 0) {
                    if navigation.sidebarCollapsed {
                        icon("sidebar.left", "Toggle Sidebar (⌘\\)", .showSidebar)
                            .frame(minWidth: HitTarget.minimum)
                            .frameAnchor(.sidebarToggle)
                    }
                    icon("chevron.left", "Back (⌘[)", .back).disabled(!navigation.canGoBack)
                    icon("chevron.right", "Forward (⌘])", .forward).disabled(!navigation.canGoForward)
                }
            }
            locationSlot
            Spacer(minLength: 0)
            signal
                .fixedSize(horizontal: true, vertical: false)
                .layoutPriority(2)
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
        .padding(.trailing, Spacing.sm)
        .padding(.leading, navigation?.sidebarCollapsed != false && metrics.isMergedTitleBar
                 ? max(Spacing.sm, metrics.leadingControlsMaxX + Spacing.sm) : Spacing.sm)
        .frame(height: metrics.topInset)
        .background(palette.desk)
        .frameAnchor(.header)
    }

    @ViewBuilder private var locationSlot: some View {
        switch location {
        case .runningHead(let crumbs, let title):
            ViewThatFits(in: .horizontal) {
                ForEach(crumbs.indices, id: \.self) { drop in
                    HStack(spacing: Spacing.xs) {
                        trail(crumbs.dropFirst(drop))
                        divider
                        activeTitle(title).fixedSize(horizontal: true, vertical: false)
                    }
                    .fixedSize(horizontal: true, vertical: false)
                }
                activeTitle(title)
            }
        case .alert(let message):
            HStack(spacing: Spacing.xs) {
                WindowAlert(message: message)
                Button("Retry") { perform(.retry) }
                    .buttonStyle(LoopflowButtonStyle(.quiet))
                    .fixedSize()
            }
        }
    }

    private func activeTitle(_ title: String) -> some View {
        Text(verbatim: title)
            .font(Typography.headerTitle)
            .tracking(-0.015 * 14.5)
            .foregroundStyle(palette.text)
            .lineLimit(1)
            .accessibilityAddTraits(.isHeader)
    }

    private func trail(_ crumbs: ArraySlice<WindowHeaderLocation<Destination>.Crumb>) -> some View {
        HStack(spacing: Spacing.xs) {
            ForEach(crumbs.indices, id: \.self) { index in
                if index != crumbs.startIndex { divider }
                Button {
                    openCrumb(crumbs[index].destination)
                } label: {
                    Text(verbatim: crumbs[index].title)
                        .foregroundStyle(palette.textSecondary)
                        .lineLimit(1)
                }
                .help(crumbs[index].title)
            }
        }
    }

    private var divider: some View {
        Text("/").foregroundStyle(palette.textTertiary).accessibilityHidden(true)
    }

    private func icon(_ symbol: String, _ title: String, _ command: WindowHeaderCommand) -> some View {
        RexIconButton(symbol, title) { perform(command) }
    }
}

private struct WindowAlert: View {
    let message: String
    @Environment(\.palette) private var palette
    @State private var presented = false

    var body: some View {
        Button { presented.toggle() } label: {
            Label {
                Text(verbatim: message).lineLimit(1)
            } icon: {
                Image(systemName: "exclamationmark.circle")
            }
            .foregroundStyle(palette.failure)
        }
        .popover(isPresented: $presented) {
            Text(verbatim: message)
                .font(Typography.text)
                .foregroundStyle(palette.text)
                .textSelection(.enabled)
                .padding(Spacing.lg)
                .frame(width: 360, alignment: .leading)
        }
    }
}

public extension WindowHeader where Destination == Never {
    init(title: String, @ViewBuilder signal: () -> Signal) {
        self.init(location: .runningHead([], title: title), perform: { _ in }, openCrumb: { _ in }, signal: signal)
    }
}
