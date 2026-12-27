import LoopflowDesign
import Loopflow
import SwiftUI

enum SettingsPane: String, CaseIterable, Identifiable {
    case general = "General"
    case appearance = "Appearance"
    case shortcuts = "Shortcuts"
    case agents = "Agents"
    case machines = "Machines"
    case mobile = "Mobile"
    case project = "Project & Wave Config"

    var id: Self { self }

    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .appearance: "circle.lefthalf.filled"
        case .shortcuts: "keyboard"
        case .agents: "person.2"
        case .machines: "desktopcomputer"
        case .mobile: "iphone"
        case .project: "folder"
        }
    }
}

struct SettingsNavigation {
    var pane = SettingsPane.general
    var search = "" {
        didSet {
            guard search != oldValue else { return }
            selectedResult = nil
            highlightedKey = nil
        }
    }
    var selectedResult: String?
    var highlightedKey: String?
    var checkout: String?

    var isSearching: Bool { !search.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    func selection(in matches: [SettingsMatch]) -> SettingsMatch? {
        matches.first { $0.id == selectedResult } ?? matches.first
    }

    mutating func move(_ offset: Int, in matches: [SettingsMatch]) {
        guard !matches.isEmpty else { return }
        let current = matches.firstIndex { $0.id == selectedResult } ?? 0
        selectedResult = matches[min(max(current + offset, 0), matches.count - 1)].id
    }

    mutating func open(_ pane: SettingsPane, row: String? = nil, checkout: String? = nil) {
        self.checkout = checkout
        self.pane = pane
        search = ""
        highlightedKey = row
    }
}

struct SettingsWindow: View {
    @Binding var navigation: SettingsNavigation
    let appearance: AppearanceStore
    let checkout: String?
    @State var mobile = MobileSetup()
    @State var personal = ScopedSettingsModel()
    @State var project = ScopedSettingsModel()
    @State private var projects = SettingsProjects()
    @State private var notices = NoticeCenter()
    @Environment(\.palette) private var palette
    @Environment(\.undoManager) private var undoManager

    var body: some View {
        HStack(spacing: Spacing.xs) {
            sidebar
                .frame(width: 218)
            Pane(isFocused: true) {
                VStack(spacing: 0) {
                    PaneHeader(label: navigation.pane.rawValue, focused: true) { EmptyView() }
                    detail
                }
                .overlay(alignment: .bottom) { NoticeView(center: notices) }
            }
            .id("settings-detail")
        }
        .padding(Spacing.xs)
        .background(palette.desk)
        .font(Typography.text)
        .foregroundStyle(palette.text)
        .buttonStyle(LoopflowButtonStyle())
        .task(id: personal.observation) { await personal.observe() }
        .onChange(of: checkout ?? projects.checkouts.first, initial: true) { _, path in
            if project.work.checkout == nil { project.select(checkout: path) }
        }
        .onChange(of: navigation.checkout, initial: true) { _, path in
            guard let path else { return }
            project.work = SettingsWork(checkout: path)
            navigation.checkout = nil
        }
        .task(id: project.observation) {
            if project.work.checkout != nil { await project.observe() }
        }
        .task { await mobile.observe() }
        .task {
            // An unreachable server already shows on the settings reading.
            projects = (try? await SettingsProjects.load(location: project.location)) ?? projects
        }
        .frame(minWidth: 760, minHeight: 560)
    }

    private var sidebar: some View {
        let matches = navigation.matches(in: personal.catalogue)
        return VStack(spacing: Spacing.sm) {
            HStack(spacing: Spacing.xs) {
                InputField("Search settings", text: $navigation.search, leadingIcon: "magnifyingglass") {
                    if let match = navigation.selection(in: matches) { open(match) }
                }
                .onKeyPress(.downArrow) { move(1, in: matches) }
                .onKeyPress(.upArrow) { move(-1, in: matches) }
                .onExitCommand { navigation.search = "" }
                if !navigation.search.isEmpty {
                    RexIconButton("xmark", "Clear search") { navigation.search = "" }
                }
            }
            if navigation.isSearching {
                searchResults(matches)
            } else {
                ScrollView {
                    VStack(spacing: Spacing.xxs) {
                        ForEach([SettingsPane.general, .appearance, .shortcuts], content: sidebarRow)
                        SettingsRule()
                        ForEach([SettingsPane.agents, .machines, .mobile], content: sidebarRow)
                        SettingsRule()
                        sidebarRow(.project)
                    }
                }
            }
        }
        .padding(.horizontal, Spacing.sm)
        .padding(.top, Spacing.sm)
        .frame(maxHeight: .infinity, alignment: .top)
        .id("settings-sidebar")
    }

    private var detail: some View {
        Group {
            switch navigation.pane {
            case .general, .agents, .machines, .project:
                ScopedSettings(model: model(for: navigation.pane), pane: navigation.pane,
                    checkouts: Array(Set(projects.checkouts + [checkout, project.work.checkout].compactMap { $0 })).sorted(),
                    projects: projects, notices: notices, highlightedKey: scrollTarget)
            case .appearance: ThemeChooser(appearance: appearance, notices: notices, highlightedKey: scrollTarget)
            case .shortcuts: KeyboardShortcutsView(highlightedKey: scrollTarget)
            case .mobile: MobileSettings(setup: mobile, highlightedKey: scrollTarget)
            }
        }
        .id(navigation.pane)
        .task(id: scrollTarget) {
            guard let key = scrollTarget else { return }
            do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
            if navigation.highlightedKey == key { navigation.highlightedKey = nil }
        }
    }

    private var scrollTarget: String? {
        guard let key = navigation.highlightedKey else { return nil }
        if navigation.pane == .project, navigation.checkout != nil || project.reading.isLoading { return nil }
        if key == SettingsMatch.appearanceMode.id && appearance.editing { return nil }
        let scope = model(for: navigation.pane)
        if personal.catalogue.contains(where: { $0.key == key && $0.pane != .appearance }),
           scope.reading.value?.settings[key] == nil { return nil }
        return key
    }

    private func model(for pane: SettingsPane) -> ScopedSettingsModel {
        pane == .project ? project : personal
    }

    private func open(_ match: SettingsMatch) {
        if case .setting(let definition, .project) = match {
            project.work = project.work.scope(for: definition)
        }
        navigation.open(match.pane, row: match.key)
    }

    private func move(_ offset: Int, in matches: [SettingsMatch]) -> KeyPress.Result {
        guard !matches.isEmpty else { return .ignored }
        navigation.move(offset, in: matches)
        return .handled
    }

    private func searchResults(_ matches: [SettingsMatch]) -> some View {
        let selection = navigation.selection(in: matches)?.id
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: Spacing.xxs) {
                    let failures = [personal, project].compactMap { $0.reading.failure }
                    ForEach(Array(Set(failures)).sorted(), id: \.self) { error in
                        InlineCallout("Settings unavailable", machine: error) {
                            Button("Refresh settings") {
                                for scope in [personal, project] where scope.reading.failure == error { scope.refresh() }
                            }
                        }
                    }
                    ForEach(matches) { result in
                        SettingsSearchRow(result: result, scope: model(for: result.pane), mobile: mobile, notices: notices,
                                          manager: undoManager, selected: result.id == selection) {
                            open(result)
                        }
                        .id(result.id)
                    }
                    if personal.catalogue.isEmpty && personal.reading.isLoading {
                        ProgressView("Loading settings").controlSize(.small)
                    } else if matches.isEmpty {
                        StateView("No matching settings", compact: true)
                    }
                }
            }
            .onChange(of: selection) { _, id in if let id { proxy.scrollTo(id) } }
        }
    }

    private func sidebarRow(_ pane: SettingsPane) -> some View {
        RowChrome(selected: navigation.pane == pane, select: { navigation.open(pane) }) {
            RowLabel(pane.rawValue, leading: {
                Image(systemName: pane.symbol).frame(width: HitTarget.minimum)
                    .accessibilityHidden(true)
            })
            .accessibilityHint(sidebarHint(for: pane))
        }
        .id(pane)
    }

    private func sidebarHint(for pane: SettingsPane) -> String {
        if pane == .mobile && mobile.ready { return "Ready to connect" }
        if pane == .project && project.file?.hasOverrides == true { return "Settings saved in this file" }
        return ""
    }
}
