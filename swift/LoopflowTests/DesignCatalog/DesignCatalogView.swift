#if os(macOS)
import LoopflowDesign
@testable import Loopflow
@testable import LoopflowMac
import SwiftUI

/// These specimens compile against the same public controls as the apps.
struct DesignCatalogView: View {
    enum Page: String, CaseIterable {
        case foundations, chrome = "frame-and-chrome", controls, companion, repositories, shelf, themes = "theme-contact-sheet"

        var size: CGSize {
            switch self {
            case .foundations: CGSize(width: 720, height: 300)
            case .chrome: CGSize(width: 820, height: 410)
            case .controls: CGSize(width: 720, height: 1460)
            case .companion: CGSize(width: 980, height: 640)
            case .repositories: CGSize(width: 1120, height: 576)
            case .shelf: CGSize(width: 820, height: 762)
            case .themes: CGSize(width: 1000, height: 690)
            }
        }

        var title: String {
            switch self {
            case .foundations: "Foundations"
            case .chrome: "Frame and chrome"
            case .controls: "Controls"
            case .companion: "Companion and navigation"
            case .repositories: "Repository usage"
            case .shelf: "Repository shelf"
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
    @Environment(\.interfaceDensity) private var density
    @Environment(\.palette) private var palette

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xl) {
            Text(page.title).font(Typography.lede)

            switch page {
            case .foundations: foundations
            case .chrome: chrome
            case .controls: controls
            case .companion: companion
            case .repositories, .shelf: repositories
            case .themes: themes
            }
        }
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .padding(Spacing.xl)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .ground(.desk)
    }

    private struct SampleRepository: Identifiable {
        let id: String
        let status: [MetaLine.Fact]
        let total: String
        let bars: [UsageButterfly.Bar?]
    }

    private static let sampleAgentStatus = MetaLine.Fact.agentStatus(waiting: 1, working: 2, stopped: 0, failed: 0)
    private let samples: [Double] = [10, 4, 0, 0, 2, 12, 18, 14, 29, 64, 56, 83, 71, 27, 32,
                                     30, 58, 75, 90, 34, 66, 79, 52, 24, 39, 69, 45, 62, 28, 14]
    private var month: [UsageButterfly.Bar?] {
        samples.map { value in
            value == 0 ? nil
                : UsageButterfly.Bar(above: value, below: value * 0.05)
        }
    }

    private var repositories: some View {
        let others = [
            SampleRepository(id: "manabot", status: Self.sampleAgentStatus,
                             total: "178M tokens", bars: month),
            SampleRepository(id: "metronome", status: [.init("1 stopped", tone: .failure)],
                             total: "42K tokens", bars: samples.reversed().map { .init(above: $0, below: $0 * 0.2) }),
            SampleRepository(id: "cadenza", status: [.init("No sessions yet")], total: "No tokens this month", bars: []),
        ]
        return StudioLayout(others) {
            VStack(alignment: .leading, spacing: Spacing.md) {
                PlaceTitle("loopflow")
                Text("16.5B tokens in 7,106 turns, 95% from cache").monospacedDigit()
                UsageButterfly(bars: Array(month.prefix(24)),
                               ticks: [.init(0, "Midnight"), .init(6, "6 am"), .init(12, "Noon"),
                                       .init(18, "6 pm"), .init(23, "11 pm")],
                               label: "Last 24 hours")
                Text("Above the line, tokens from cache. Below it, new tokens at 10 times the height.")
                    .metadataStyle(palette)
                UsageBrush(bars: month, shaded: (29.0 / 30)...1, label: "Last day of the month")
                StudioColumns {
                    StudioSection("Waiting for you") { Text("Approve the release notes") }
                } trailing: {
                    StudioSection("Setup") { Text("~/src/loopflow").font(Typography.mono) }
                }
            }
        } card: { repo in
            RepositoryCard(title: repo.id, status: repo.status, total: repo.total, bars: repo.bars) {}
        } footer: {
            Text("3 set aside").metadataStyle(palette)
        }
    }

    private var foundations: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(spacing: Spacing.sm) {
                swatch("Desk", .desk)
                swatch("Stage", .stage, border: palette.paneFocusedBorder)
                swatch("Unfocused", .stageUnfocused)
                swatch("Surface", .surface)
                swatch("Muted", .surfaceMuted)
                swatch("Element", .surfaceElement)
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
            frame(location: .runningHead([.init("all", "All repositories"), .init("delivery", "Delivery")], title: "Record one Run"))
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
                swatch("Neutral · Rest", .surface)
                swatch("Hover", .surfaceMuted)
                swatch("Pressed", .surfaceElement)
            }
            HStack(spacing: Spacing.sm) {
                Button("Cancel") {}.buttonStyle(LoopflowButtonStyle(.neutral))
                Button("Options") {}.buttonStyle(LoopflowButtonStyle(.quiet))
                Button("Continue") {}.buttonStyle(LoopflowButtonStyle(.accent))
                Button("Complete") {}.buttonStyle(LoopflowButtonStyle(.success))
                Button("Remove") {}.buttonStyle(LoopflowButtonStyle(.destructive))
            }
            HStack(spacing: Spacing.md) {
                ScopeHeader("All repositories") { Text("All repositories") }
                ScopeHeader("loopflow", isRepository: true) { Text("loopflow") }
                ScopeHeader("platform", selected: true) { StatusDot(.hollow) } menu: { Text("platform") }
            }
            HStack(spacing: Spacing.sm) {
                FilterChip("Waiting", count: 3, selected: true) {}
                FilterChip("Working", count: 2, selected: false) {}
                SegmentedSwitch(items: Mode.items, selection: .chat, select: { _ in })
                InputField.trigger("Search Work", shortcut: "⌘K") {}
                    .frame(width: 200)
                RexIconButton("gearshape", "Settings (⌘,)") {}
            }
            HStack(spacing: Spacing.sm) {
                InputField("Reply", text: .constant("Review the changes\nbefore merging"), lines: .growing(1...6))
                InputField.search("Search Work", text: .constant("Release"))
                    .frame(width: 124)
            }
            InputField.code("Agent overrides", text: .constant("agents:\n  - codex"))
                .frame(height: 65)
            SettingRow("Live tail", description: "Follow new conversation output.") {
                Toggle("Live tail", isOn: .constant(true))
                    .toggleStyle(LoopflowToggleStyle())
                    .labelsHidden()
                    .fixedSize()
            }
            VStack(spacing: Spacing.xs) {
                HStack(spacing: Spacing.md) {
                    RowChrome(select: {}) {
                        RowLabel("Appearance", leading: {
                            Image(systemName: SettingsPane.appearance.symbol).frame(width: HitTarget.minimum)
                                .accessibilityHidden(true)
                        })
                    }
                    RowChrome(select: {}) {
                        RowLabel("All Work", trailing: { Keycap(WorkAction.portfolio.defaultKey.display) })
                    }
                }
                HStack(spacing: Spacing.md) {
                    RowChrome(selected: true, select: {}) {
                        RowLabel("Mobile access", subtitle: "This Mac")
                    } actions: { _ in
                        Toggle("Mobile access", isOn: .constant(true))
                            .toggleStyle(LoopflowToggleStyle())
                            .labelsHidden()
                            .fixedSize()
                    }
                    RowChrome(select: {}) {
                        RowLabel("Release notes", subtitle: "Studio Mac", trailing: { StatusDot(.filled(.warning)) })
                            .accessibilityValue("Waiting · Studio Mac")
                    } actions: { _ in
                        RexIconButton("checkmark", "Complete") {}
                    }
                }
            }
            HStack(spacing: Spacing.md) {
                RowChrome(raised: true, select: {}) {
                    RepositoryRow("loopflow", facts: [.init("1 waiting", tone: .warning), .init("3 working")],
                                  bars: Array(month.prefix(24)))
                }
                RowChrome(select: {}) {
                    WorkSummaryRow("delivery", facts: [.init("1 failed", tone: .failure), .init("1 stopped"), .init("9 open")]) {
                        StatusDot(.filled(.failure))
                    }
                }
            }
            WorkRow("Release notes", depth: 1, parent: true, expanded: false, selected: true, select: {}, disclose: {}) {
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
            AgentsDrawer(["Release notes", "Publish docs", "Build Desktop"], id: \.self,
                         facts: Self.sampleAgentStatus, expanded: .constant(true)) { title in
                switch title {
                case "Release notes": AgentRow(title, mark: .filled(.warning), sentence: "Waiting for review.") {}
                case "Publish docs": AgentRow(title, mark: .hollow, sentence: "Running design on desktop.", harness: "Claude") {}
                default: AgentRow(title, mark: .hollow, sentence: "Running implement on code.",
                                  harness: "Codex · gpt-6.2-sol", machine: "Studio Mac") {}
                }
            }
            AgentsDrawer(["Check release artifacts"], id: \.self, facts: [.init("1 working")],
                         expanded: .constant(true)) { title in
                AgentRow(title, mark: .hollow, sentence: "Running verify on release-candidate.",
                         harness: "Antigravity · gemini-4-neon-high", machine: "Studio Mac") {}
            }
            .frame(width: 400)
            CheckpointCard(title: "Release notes", question: "Publish the release notes?", detail: "Review · Desktop") {}
            InlineCallout("Connection unavailable", machine: "Stream closed.", tone: .failure) {
                Button("Retry") {}
            }
            InlineCallout("Rename unconfirmed", failure: .sentence(
                "The request may have gone through. Inspect the affected work before retrying.",
                machine: "database is locked"))
            NoticePill(notice: Notice("Note may not have been saved. Inspect the affected work before retrying.",
                                      machine: "database is locked"),
                       center: NoticeCenter(), palette: palette)
            InlineCallout("Session feed closed", tone: .neutral)
            StateView("No matching Work", compact: true)
        }
    }

    private var companion: some View {
        VStack(spacing: Spacing.lg) {
            GeometryReader { geometry in
                let layout = CanvasLayout(size: geometry.size, density: density, focused: .companion,
                                          zoomed: false, sessionCount: 1, primarySplitRatio: 0.5,
                                          sessionSplitRatio: 0.5, shellHeightRatio: nil)
                HStack(spacing: Spacing.gutter) {
                    Pane(isFocused: false) {
                        VStack(alignment: .leading, spacing: Spacing.md) {
                            PaneHeader(label: "Transport.swift", focused: false) {}
                            CodeSurface(source: """
                                func resume() async throws {
                                    let socket = try await connect()
                                    try await socket.handshake()
                                }
                                """, path: "Transport.swift", line: 3)
                            RunRail(ordinal: 1, name: "verify", state: "Succeeded", exit: 0, error: nil) {}
                            RunRail(ordinal: 2, name: "review", state: "Waiting", exit: nil, error: nil) {
                                Button("Open conversation") {}.buttonStyle(LoopflowButtonStyle(.quiet))
                            }
                        }
                        .padding(Spacing.md)
                    }
                    .frame(width: layout.frames[.conversation]?.width)
                    Pane(isFocused: true) {
                        VStack(alignment: .leading, spacing: Spacing.md) {
                            ModeStrip(items: CompanionMode.items(for: WorkId("task_catalog")), selection: .changes) { _ in }
                            DiffSurface(rows: [
                                .init(old: nil, new: nil, text: "@@ -98,3 +98,4 @@"),
                                .init(old: 98, new: 98, text: "func resume() async throws {"),
                                .init(old: 99, new: nil, text: "    try await connect()"),
                                .init(old: nil, new: 99, spans: [
                                    ("    ", false),
                                    ("let socket = ", true),
                                    ("try await connect()", false)
                                ]),
                                .init(old: nil, new: 100, text: "    try await socket.handshake()"),
                                .init(old: 100, new: 101, text: "}")
                            ], maximum: 101, cursor: 0, selected: [2, 3]) { _ in }
                            CheckpointOptionButton("Keep the handshake") {}
                            DeckTabBar([(0, "Work"), (1, "Chat"), (2, "Companion")], selection: 2) { _ in }
                        }
                        .padding(Spacing.md)
                    }
                }
            }
            PaletteShell(search: .constant("resume"), placeholder: "Search", rows: [
                .init("Resume after sleep", symbol: "doc.text", detail: "Connections"),
                .init("Resume workflow", symbol: "play"),
                .init("resume", note: "north/resume", symbol: "doc.text", detail: "Work"),
                .init("Resume interrupted workspace synchronization after an extended network outage",
                      note: "south/resume", symbol: "doc.text", detail: "Work")
            ], selection: 0, message: nil, choose: { _ in }, cancel: {})
            .frame(height: 180)
        }
    }

    private var themes: some View {
        let columns = Array(repeating: GridItem(.flexible(), spacing: Spacing.sm), count: 4)
        return LazyVGrid(columns: columns, spacing: Spacing.sm) {
            ForEach(ThemeDefinition.builtins) { theme in
                let colors = theme.palette
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    Text(theme.name).font(Typography.textStrong).foregroundStyle(colors.text)
                    MetaLine(Self.sampleAgentStatus).monospacedDigit()
                }
                .padding(Spacing.sm)
                .frame(maxWidth: .infinity, minHeight: 80, alignment: .leading)
                .ground(.stage, in: RoundedRectangle(cornerRadius: CornerRadius.pane))
                .overlay {
                    RoundedRectangle(cornerRadius: CornerRadius.pane)
                        .strokeBorder(colors.paneFocusedBorder, lineWidth: Mark.hairline)
                }
                .padding(Spacing.gutter)
                .ground(.desk)
                .environment(\.palette, colors)
            }
        }
    }

    private func swatch(_ label: String, _ token: Ground, border: Color? = nil) -> some View {
        Text(label)
            .font(Typography.meta)
            .frame(maxWidth: .infinity, minHeight: 38)
            .ground(token)
            .overlay { Rectangle().strokeBorder(border ?? palette.border, lineWidth: Mark.hairline) }
    }
}
#endif
