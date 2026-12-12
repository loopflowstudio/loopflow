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

    case runningHead([Crumb])
    case alert(String)
}

public enum WindowHeaderCommand: Sendable {
    case showSidebar, back, forward, nextWaiting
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
    private let navigation: Navigation
    private let waiting: Int
    private let working: Int
    private let machineLabel: String
    private let perform: @MainActor (WindowHeaderCommand) -> Void
    private let openCrumb: @MainActor (Destination) -> Void
    private let signal: Signal
    @Environment(\.windowMetrics) private var metrics
    @Environment(\.palette) private var palette

    public init(location: WindowHeaderLocation<Destination>, navigation: Navigation, waiting: Int, working: Int, machineLabel: String,
                perform: @escaping @MainActor (WindowHeaderCommand) -> Void, openCrumb: @escaping @MainActor (Destination) -> Void,
                @ViewBuilder signal: () -> Signal) {
        self.location = location
        self.navigation = navigation
        self.waiting = waiting
        self.working = working
        self.machineLabel = machineLabel
        self.perform = perform
        self.openCrumb = openCrumb
        self.signal = signal()
    }

    public var body: some View {
        HStack(spacing: Spacing.sm) {
            HStack(spacing: 0) {
                if navigation.sidebarCollapsed {
                    icon("sidebar.left", "Toggle Sidebar", .showSidebar)
                        .frame(minWidth: HitTarget.minimum)
                        .frameAnchor(.sidebarToggle)
                }
                icon("chevron.left", "Back", .back).disabled(!navigation.canGoBack)
                icon("chevron.right", "Forward", .forward).disabled(!navigation.canGoForward)
            }
            locationSlot
            Spacer(minLength: 0)
            telemetry
                .layoutPriority(1)
            signal
                .fixedSize(horizontal: true, vertical: false)
                .layoutPriority(2)
        }
        .buttonStyle(.plain)
        .font(Typography.meta)
        .padding(.trailing, Spacing.sm)
        .padding(.leading, navigation.sidebarCollapsed && metrics.isMergedTitleBar
                 ? max(Spacing.sm, metrics.leadingControlsMaxX + Spacing.sm) : Spacing.sm)
        .frame(height: metrics.topInset)
        .background(palette.desk)
        .frameAnchor(.header)
    }

    @ViewBuilder private var locationSlot: some View {
        switch location {
        case .runningHead(let crumbs):
            if !crumbs.isEmpty {
                ViewThatFits(in: .horizontal) {
                    ForEach(crumbs.indices.dropLast(), id: \.self) { drop in
                        trail(crumbs.dropFirst(drop))
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    trail(crumbs.suffix(1))
                }
            }
        case .alert(let message):
            WindowAlert(message: message)
        }
    }

    private func trail(_ crumbs: ArraySlice<WindowHeaderLocation<Destination>.Crumb>) -> some View {
        HStack(spacing: Spacing.xs) {
            ForEach(crumbs.indices, id: \.self) { index in
                if index != crumbs.startIndex { dot("/") }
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

    private var telemetry: some View {
        HStack(spacing: Spacing.xs) {
            if waiting > 0 {
                Button { perform(.nextWaiting) } label: {
                    Text("\(waiting) waiting").foregroundStyle(palette.warning)
                }
                .help("Next Waiting Work")
                .fixedSize()
                dot()
            }
            if working > 0 {
                Text("\(working) working").foregroundStyle(palette.textSecondary).fixedSize()
                dot()
            }
            Text(verbatim: machineLabel).foregroundStyle(palette.textTertiary)
        }
        .font(Typography.meta.monospacedDigit())
        .lineLimit(1)
    }

    private func dot(_ mark: String = "·") -> some View {
        Text(verbatim: mark).foregroundStyle(palette.textTertiary).accessibilityHidden(true)
    }

    private func icon(_ symbol: String, _ title: String, _ command: WindowHeaderCommand) -> some View {
        Button { perform(command) } label: {
            Image(systemName: symbol)
                .foregroundStyle(palette.textSecondary)
                .frame(width: HitTarget.minimum, height: HitTarget.minimum)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(title)
        .help(title)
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
