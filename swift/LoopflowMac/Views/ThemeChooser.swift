import LoopflowDesign
import AppKit
import SwiftUI
import Loopflow

struct ThemeChooser: View {
    let appearance: AppearanceStore
    let notices: NoticeCenter
    var highlightedKey: String?
    @Environment(\.undoManager) private var undoManager
    @Environment(\.palette) private var palette
    @AppStorage(UserDefaults.interfaceDensityKey) private var density = InterfaceDensity.compact

    @AppStorage(TypographyScale.contentSizeKey) private var contentSize = TypographyScale.defaultContentSize
    @AppStorage(TypographyScale.codeSizeKey) private var codeSize = TypographyScale.defaultCodeSize

    var body: some View {
        Group {
            if let failure = appearance.readFailure {
                InlineCallout("Appearance settings unavailable", machine: failure)
            }
            if let failure = appearance.failure {
                InlineCallout("Theme couldn’t be updated", machine: failure)
            }
            if appearance.editing {
                ThemeEditor(appearance: appearance)
                    .settingsRow(SettingsMatch.theme.id, highlighted: highlightedKey)
            } else {
                if let notice = appearance.themeNotice {
                    ForEach(notice.problems.indices, id: \.self) { index in
                        let problem = notice.problems[index]
                        InlineCallout(problem.sentence, detail: problem.fix(in: notice.places),
                                      machine: problem.detail, tone: .warning) {
                            if case .unreadable(let name, _) = problem, name != appearance.selectedName,
                               appearance.selection.mode == .system {
                                let side: AppearanceMode = appearance.previewSide == .light ? .dark : .light
                                if appearance.themeName(for: side) == name {
                                    Button("Customize \(name)") { appearance.customize(side: side) }
                                }
                            }
                        }
                    }
                }
                SettingsGroup {
                    SettingRow(SettingsMatch.appearanceMode.title) {
                        SegmentedSwitch(items: AppearanceMode.allCases.map { .init($0, $0.menuTitle) },
                                        selection: appearance.selection.mode) { mode in
                            Task { await appearance.applyMode(mode, notices: notices, manager: undoManager) }
                        }
                        .accessibilityIdentifier("appearance-mode")
                    }
                    .settingsRow(SettingsMatch.appearanceMode.id, highlighted: highlightedKey)

                    SettingRow(SettingsMatch.interfaceDensity.title) {
                        SegmentedSwitch(items: InterfaceDensity.allCases.map { .init($0, $0.title) },
                                        selection: density) { density = $0 }
                    }
                    .settingsRow(SettingsMatch.interfaceDensity.id, highlighted: highlightedKey)

                    Button("Customize \(appearance.selectedName)") { appearance.customize() }
                        .accessibilityIdentifier("appearance-customize-theme")
                        .settingsRow(SettingsMatch.theme.id, highlighted: highlightedKey)
                }

                SettingsGroup("Typography") {
                    SettingsPicker(title: SettingsMatch.contentSize.title, value: "\(contentSize) pt", selection: $contentSize) {
                        ForEach(TypographyScale.contentRange, id: \.self) { Text("\($0) pt").tag($0) }
                    }
                    .settingsRow(SettingsMatch.contentSize.id, highlighted: highlightedKey)

                    SettingsPicker(title: SettingsMatch.codeSize.title, value: "\(codeSize) pt", selection: $codeSize) {
                        ForEach(TypographyScale.codeRange, id: \.self) { Text("\($0) pt").tag($0) }
                    }
                    .settingsRow(SettingsMatch.codeSize.id, highlighted: highlightedKey)
                }

                let sides: [AppearanceMode] = appearance.selection.mode == .system ? [.light, .dark] : [appearance.selection.mode]
                ForEach(sides, id: \.self) { side in
                    let entries = appearance.entries(for: side)
                    SettingsGroup {
                        SectionHeading("\(side.menuTitle) themes · \(appearance.themeName(for: side))")
                            .accessibilityIdentifier("appearance-heading-\(side.rawValue)")
                        Text("Built-in").font(Typography.meta)
                        grid(entries.builtins, side: side)
                        Text("Yours").font(Typography.meta)
                        grid(entries.yours, side: side, importTile: true)
                    }
                }
                let files = appearance.otherUnparsed
                if !files.isEmpty {
                    SettingsGroup("Theme files that couldn’t be read") {
                        ForEach(files, id: \.self) { file in
                            VStack(alignment: .leading, spacing: Spacing.xs) {
                                MetaText("Couldn’t read \(appearance.places.filePath(for: file) ?? file.name)")
                                    .textSelection(.enabled)
                                Text(verbatim: file.detail).font(Typography.mono).textSelection(.enabled)
                            }
                        }
                    }
                }
                if let config = appearance.configPath {
                    SettingsGroup {
                        SettingRow("Configuration file") {
                            Text(config).font(Typography.mono).textSelection(.enabled)
                        }
                    }
                }
            }
        }
        .settingsContent(highlighted: highlightedKey)
        .disabled(appearance.saving)
        .onDisappear { if appearance.editing { appearance.cancel() } }
    }

    private func grid(_ entries: [ThemeEntry], side: AppearanceMode, importTile: Bool = false) -> some View {
        CardGrid(minimum: 180, spacing: Spacing.md) {
            ForEach(entries) { entry in card(entry, side: side) }
            if importTile { importPlaceholder }
        }
    }

    /// A dashed tile the same shape as a theme card. The file joins the side its own colors say.
    private var importPlaceholder: some View {
        Button { importTheme() } label: {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Text("Import file…").foregroundStyle(palette.textSecondary)
                Color.clear.frame(height: 8)
            }
            .padding(Spacing.sm)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Spacing.sm)
            .contentShape(Rectangle())
            .overlay(RoundedRectangle(cornerRadius: CornerRadius.row)
                .strokeBorder(palette.borderStrong, style: StrokeStyle(lineWidth: 1, dash: [4, 3])))
        }
        .buttonStyle(.plain)
        .help("Add a Ghostty theme file to your themes")
        .accessibilityIdentifier("appearance-import-theme")
    }

    /// The theme drawn in its own roles; the chosen card is ringed in the window's focus color.
    private func card(_ entry: ThemeEntry, side: AppearanceMode) -> some View {
        let assigned = appearance.themeName(for: side) == entry.name
        return Button { Task { await appearance.selectTheme(entry.name, notices: notices, manager: undoManager) } } label: {
            ThemeCard(theme: entry.theme)
                .overlay(RoundedRectangle(cornerRadius: CornerRadius.row)
                    .strokeBorder(assigned ? palette.keyboardFocus : entry.theme.palette.border, lineWidth: assigned ? 2 : 1))
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .modifier(ThemeCardFocusRing())
        .accessibilityLabel(entry.name)
        .accessibilityAddTraits(assigned ? .isSelected : [])
        .accessibilityIdentifier("appearance-theme-\(entry.name)")
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func importTheme() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Import Theme"
        panel.begin { response in
            guard response == .OK, let url = panel.url else { return }
            appearance.importTheme(url)
        }
    }
}

/// Equal columns at least `minimum` wide, rows as tall as their tallest card, cards top-aligned.
/// Not a `LazyVGrid`: a lazy grid drew no cards after Settings was closed and reopened.
private struct CardGrid: Layout {
    let minimum: CGFloat
    let spacing: CGFloat

    private func columns(_ width: CGFloat) -> (count: Int, width: CGFloat) {
        let count = max(1, Int((width + spacing) / (minimum + spacing)))
        return (count, (width - spacing * CGFloat(count - 1)) / CGFloat(count))
    }

    /// Each row's cards and its height: the tallest card at the column width.
    private func rows(_ subviews: Subviews, _ count: Int, _ column: CGFloat) -> [(cards: Subviews.SubSequence, height: CGFloat)] {
        stride(from: 0, to: subviews.count, by: count).map { start in
            let cards = subviews[start..<min(start + count, subviews.count)]
            return (cards, cards.map { $0.sizeThatFits(ProposedViewSize(width: column, height: nil)).height }.max() ?? 0)
        }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        // An ideal-size question proposes nil or infinity; answer with one column.
        let width = proposal.width.flatMap { $0.isFinite ? $0 : nil } ?? minimum
        let (count, column) = columns(width)
        let heights = rows(subviews, count, column).map(\.height)
        return CGSize(width: width, height: heights.reduce(0, +) + spacing * CGFloat(max(0, heights.count - 1)))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (count, column) = columns(bounds.width)
        var y = bounds.minY
        for (cards, height) in rows(subviews, count, column) {
            for (index, subview) in cards.enumerated() {
                let x = bounds.minX + CGFloat(index) * (column + spacing)
                subview.place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(width: column, height: nil))
            }
            y += height + spacing
        }
    }
}

/// A preview of the theme's text, status colors, ANSI palette, selection and button.
struct ThemeCard: View {
    let theme: ThemeDefinition

    var body: some View {
        let palette = theme.palette
        VStack(alignment: .leading, spacing: Spacing.sm) {
            Text(theme.name).font(Typography.textStrong).foregroundStyle(palette.emphasisInk).lineLimit(1)
            HStack(spacing: Spacing.sm) {
                Text("Working").foregroundStyle(palette.working)
                Text("Waiting").foregroundStyle(palette.warning)
                Text("Failed").foregroundStyle(palette.failure)
            }
            .font(Typography.meta)
            HStack(spacing: Spacing.xxs) {
                ForEach(1..<7) { index in Circle().fill(theme.terminal.indexed[index].color).frame(width: 8, height: 8) }
            }
            HStack(spacing: Spacing.xs) {
                Text("Selected row").foregroundStyle(palette.text)
                    .padding(.horizontal, Spacing.xs).padding(.vertical, Spacing.xxs)
                    .background(palette.selectionFill, in: RoundedRectangle(cornerRadius: CornerRadius.row))
                Text("Run").foregroundStyle(palette.accentText)
                    .padding(.horizontal, Spacing.sm).padding(.vertical, Spacing.xxs)
                    .background(palette.accent, in: RoundedRectangle(cornerRadius: CornerRadius.control))
            }
            .font(Typography.meta).lineLimit(1).fixedSize()
        }
        .padding(Spacing.sm)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.background)
        .clipShape(RoundedRectangle(cornerRadius: CornerRadius.row))
    }
}

private struct ThemeCardFocusRing: ViewModifier {
    @Environment(\.isFocused) private var focused
    func body(content: Content) -> some View {
        content.keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
    }
}
