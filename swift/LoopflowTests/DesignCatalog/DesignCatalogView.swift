#if os(macOS)
import LoopflowDesign
import SwiftUI

/// These specimens compile against the same public controls as the apps.
struct DesignCatalogView: View {
    enum Page: String, CaseIterable {
        case foundations, chrome = "frame-and-chrome", controls, themes = "theme-contact-sheet"

        var size: CGSize {
            switch self {
            case .foundations: CGSize(width: 720, height: 300)
            case .chrome: CGSize(width: 820, height: 410)
            case .controls: CGSize(width: 720, height: 700)
            case .themes: CGSize(width: 1000, height: 690)
            }
        }

        var title: String {
            switch self {
            case .foundations: "Foundations"
            case .chrome: "Frame and chrome"
            case .controls: "Controls"
            case .themes: "Bundled themes"
            }
        }
    }

    enum Mode: String, CaseIterable {
        case chat = "Chat", tui = "TUI"

        static var items: [SegmentedSwitch<Self>.Item] { allCases.map { .init($0, $0.rawValue) } }
    }

    private struct Checkout: Identifiable {
        let id: String
        let branch: String
        let pullRequest: String?
    }

    let page: Page
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xl) {
            Text(page.title).font(Typography.lede)

            switch page {
            case .foundations: foundations
            case .chrome: chrome
            case .controls: controls
            case .themes: themes
            }
        }
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .padding(Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .background(palette.desk)
    }

    private var foundations: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(spacing: Spacing.sm) {
                swatch("Desk", palette.desk)
                swatch("Stage", palette.stage, border: palette.paneFocusedBorder)
                swatch("Unfocused", palette.stageUnfocused)
                swatch("Surface", palette.surface)
                swatch("Muted", palette.surfaceMuted)
                swatch("Element", palette.surfaceElement)
            }

            Text("Review the release brief")
                .serif(.title)
                .foregroundStyle(palette.emphasisInk)
            Text("Atkinson Hyperlegible Next").font(Typography.text)
            Text("11 waiting · 24 working")
                .font(Typography.meta.monospacedDigit())
                .foregroundStyle(palette.textSecondary)
            Text("swift/LoopflowDesign/Frame").font(Typography.mono)
        }
    }

    private var chrome: some View {
        VStack(spacing: Spacing.lg) {
            frame(location: .runningHead([.init("all", "All Work"), .init("delivery", "Delivery")], title: "Record one Run"))
            frame(location: .alert("Work list unavailable · Stream closed."))
        }
    }

    private func frame(location: WindowHeaderLocation<String>) -> some View {
        WindowScaffold(sidebarVisible: false, header: WindowHeader(location: location,
            navigation: .init(sidebarCollapsed: true, canGoBack: true, canGoForward: false),
            perform: { _ in }, openCrumb: { _ in }) {
                StatusDot(.filled(.warning))
            }) {
            EmptyView()
        } canvas: {
            HStack(spacing: Spacing.gutter) {
                Pane(isFocused: true) {
                    PaneHeader(leading: .modes(title: "Session", items: Mode.items, selection: .chat),
                               focused: true, select: { _ in }) {
                        PaneOptionsMenu("Pane options") { Button("Open in…") {} }
                    }
                }
                Pane(isFocused: false) {
                    PaneHeader(label: "Brief", focused: false) {
                        Button("Attend") {}.buttonStyle(LoopflowButtonStyle(.quiet))
                    }
                }
            }
        }
        .overlay { Rectangle().strokeBorder(palette.border, lineWidth: Mark.hairline) }
    }

    private var controls: some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            HStack(spacing: Spacing.sm) {
                swatch("Neutral · Rest", palette.surface)
                swatch("Hover", palette.surfaceMuted)
                swatch("Pressed", palette.surfaceElement)
            }
            HStack(spacing: Spacing.sm) {
                Button("Cancel") {}.buttonStyle(LoopflowButtonStyle(.neutral))
                Button("Options") {}.buttonStyle(LoopflowButtonStyle(.quiet))
                Button("Continue") {}.buttonStyle(LoopflowButtonStyle(.accent))
                Button("Complete") {}.buttonStyle(LoopflowButtonStyle(.success))
                Button("Remove") {}.buttonStyle(LoopflowButtonStyle(.destructive))
            }
            HStack(spacing: Spacing.sm) {
                FilterChip("Waiting", count: 3, selected: true) {}
                FilterChip("Working", count: 2, selected: false) {}
                SegmentedSwitch(items: Mode.items, selection: .chat, select: { _ in })
                InputField("Search Work", text: .constant(""), leadingIcon: "magnifyingglass", trailingHint: "⌘K")
                    .frame(width: 200)
                RexIconButton("gearshape", "Settings (⌘,)") {}
            }
            SettingRow("Live tail", description: "Follow new conversation output.") {
                Toggle("Live tail", isOn: .constant(true))
                    .toggleStyle(LoopflowToggleStyle())
                    .labelsHidden()
                    .fixedSize()
            }
            TreeRow("Release notes", depth: 1, expanded: nil, selected: true, select: {}, disclose: {}) {
                StatusDot(.hollow)
            } facts: {
                MetaLine([.init("Working"), .init("Studio Mac")]).fixedSize()
            } actions: { _ in EmptyView() }
            DataTable([Checkout(id: "Loopflow", branch: "main", pullRequest: nil)],
                      columns: [.init("checkout", "Checkout"), .init("branch", "Branch"), .init("pr", "Pull request")]) { checkout, field in
                switch field {
                case "checkout": Text(verbatim: checkout.id)
                case "branch": Text(verbatim: checkout.branch)
                default: Text(verbatim: checkout.pullRequest ?? "")
                }
            }
            Composer {
                HStack(spacing: Spacing.xs) {
                    InputField("Steer Release notes", text: .constant(""))
                    RexIconButton("arrow.up", "Send") {}
                }
                .padding(Spacing.sm)
            }
            CheckpointCard(title: "Release notes", question: "Publish the release notes?", detail: "Review · Desktop") {}
            InlineCallout("Connection unavailable", machine: "Stream closed.") {
                Button("Retry") {}
            }
            StateView("No matching Work", compact: true)
        }
    }

    private var themes: some View {
        let columns = Array(repeating: GridItem(.flexible(), spacing: Spacing.sm), count: 4)
        return LazyVGrid(columns: columns, spacing: Spacing.sm) {
            ForEach(ThemeDefinition.builtins) { theme in
                let colors = theme.palette
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    Text(theme.name).font(Typography.textStrong).foregroundStyle(colors.text)
                    HStack(spacing: Spacing.xs) {
                        Chip("Waiting · 1", tone: .warning)
                        Chip("Working · 2", tone: .neutral)
                    }
                }
                .padding(Spacing.sm)
                .frame(maxWidth: .infinity, minHeight: 80, alignment: .leading)
                .background(colors.stage, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
                .overlay {
                    RoundedRectangle(cornerRadius: CornerRadius.pane)
                        .strokeBorder(colors.paneFocusedBorder, lineWidth: Mark.hairline)
                }
                .padding(Spacing.gutter)
                .background(colors.desk)
                .environment(\.palette, colors)
            }
        }
    }

    private func swatch(_ label: String, _ fill: Color, border: Color? = nil) -> some View {
        Text(label)
            .font(Typography.meta)
            .frame(maxWidth: .infinity, minHeight: 38)
            .background(fill)
            .overlay { Rectangle().strokeBorder(border ?? palette.border, lineWidth: Mark.hairline) }
    }
}
#endif
