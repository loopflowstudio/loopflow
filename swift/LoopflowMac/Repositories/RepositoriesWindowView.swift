import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI

struct RepositoriesWindowView: View {
    @State var store: RepositoriesStore
    @Binding var settings: SettingsNavigation
    @Environment(\.appearsActive) private var active
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @State private var showLoading = false
    @State private var cursor: WorkId?
    @FocusState private var navigating: Bool
    @State private var animateSwap = false
    @State private var refresh = 0
    @State private var interval = UUID()

    private let minimumSize = CGSize(width: 720, height: 560)
    private var work: WorkStore { store.work }

    var body: some View {
        WindowScaffold(sidebarVisible: false, header: header) {
            EmptyView()
        } canvas: {
            VStack(spacing: Spacing.gutter) {
                errors
                content
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .overlay(alignment: .bottom) { NoticeView(center: store.notices) }
        .ignoresSafeArea(.container, edges: .top)
        .measuredWindowMetrics()
        .font(Typography.text)
        .frame(minWidth: minimumSize.width, minHeight: minimumSize.height)
        .onAppear { Perf.begin(.repositoriesReady, "open", id: "repositories", owner: interval) }
        .onDisappear { Perf.finish(.repositoriesReady, id: "repositories", owner: interval, outcome: .cancelled) }
        .task(id: refresh) { await store.refresh() }
        .onChange(of: active) { _, focused in
            if focused && !work.repositoryUsage.isLoading { refresh += 1 }
        }
    }

    private var header: some View {
        WindowHeader(title: "Repositories") {
            HStack(spacing: Spacing.sm) {
                RexIconButton("arrow.clockwise", "Refresh Repositories (⌘R)") { refresh += 1 }
                    .keyboardShortcut("r", modifiers: .command)
                curation
            }
        }
    }

    private var curation: some View { curationControls(primaryFirst: false) }

    private func curationControls(primaryFirst: Bool) -> some View {
        HStack(spacing: Spacing.sm) {
            if primaryFirst {
                addRepoButton
                scanButton
            } else {
                scanButton
                addRepoButton
            }
        }
        .disabled(store.changing)
    }

    private var addRepoButton: some View {
        Button("Add repo") { pick(add: true) }
            .buttonStyle(LoopflowButtonStyle())
    }

    @ViewBuilder private var scanButton: some View {
        if let repositories = store.repositories.current, repositories.mode == .folder {
            Button("Scan \(folderLabel(repositories.root))") {
                if NSEvent.modifierFlags.contains(.option) {
                    pick(add: false)
                } else {
                    Task { await store.change(.folder(path: nil)) }
                }
            }
            .help("Scan \(repositories.root). Option-click to choose another folder.")
            .buttonStyle(LoopflowButtonStyle(.quiet))
        }
    }

    private func folderLabel(_ path: String) -> String {
        let abbreviated = (path as NSString).abbreviatingWithTildeInPath
        return abbreviated.count <= 28 ? abbreviated : "…/" + (path as NSString).lastPathComponent.suffix(26)
    }

    private func pick(add: Bool) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = add
        panel.prompt = add ? "Add repo" : "Scan"
        if let root = store.repositories.value?.root { panel.directoryURL = URL(filePath: root, directoryHint: .isDirectory) }
        guard panel.runModal() == .OK, let folder = panel.urls.first else { return }
        let change: RepositoryChange = add ? .add(paths: panel.urls.map(\.path)) : .folder(path: folder.path)
        Task { await store.change(change) }
    }

    @ViewBuilder private var errors: some View {
        if let failure = work.workListError ?? work.fleetError {
            InlineCallout("Couldn’t update Work", detail: failure.sentence, machine: failure.machine, tone: .failure) {
                Button("Retry") { work.retryFleet() }
            }
        }
        if let failure = work.repositoryUsage.failure {
            InlineCallout("Couldn’t refresh usage", detail: failure.sentence, machine: failure.machine, tone: .failure) {
                Button("Retry") { refresh += 1 }
            }
        }
        if let failure = store.repositories.failure {
            InlineCallout("Couldn’t read repository membership", detail: failure.sentence, machine: failure.machine, tone: .failure) {
                Button("Retry") { refresh += 1 }
            }
        }
        if let failure = store.curationError {
            InlineCallout("Couldn’t change repository membership", machine: failure, tone: .failure) {
                Button("Dismiss") { store.curationError = nil }
            }
        }
    }

    @ViewBuilder private var content: some View {
        if let usage = work.repositoryUsage.value, work.publishedWorkTree {
            let stage = store.stage(usage)
            Group {
                if let seat = stage.seats.first {
                    studio(seat, stage, usage)
                } else {
                    ScrollView {
                        StateView("No repositories yet",
                                  sentence: "Add a checkout or scan a folder to see token usage and waiting Work.") {
                            curationControls(primaryFirst: true)
                        }
                        footer(stage, usage).padding(Spacing.lg)
                    }
                }
            }
            .onChange(of: stage.seats.map(\.id), initial: true) { _, ids in store.settle(ids) }
        } else if work.repositoryUsage.failure == nil && work.workListError == nil {
            ZStack {
                if showLoading { StateView("Loading repositories", compact: true) }
            }
            .task {
                try? await Task.sleep(for: .milliseconds(180))
                if !Task.isCancelled { showLoading = true }
            }
        }
    }

    private func studio(_ seat: RepositorySeat, _ stage: RepositoryStage, _ usage: RepositoryUsageSeries) -> some View {
        let cards = Array(stage.seats.dropFirst())
        return ScrollViewReader { reader in
            StudioLayout(cards) {
                ZStack(alignment: .topLeading) {
                    detail(seat, stage)
                        .id(seat.id)
                        .transition(.opacity)
                }
                .animation(animateSwap && !reduceMotion ? .easeOut(duration: 0.12) : nil, value: seat.id)
            } card: { item in
                RepositoryCard(title: item.title, status: item.status, total: item.monthTotal,
                               bars: item.usage?.series.days30.bars ?? [],
                               highlighted: navigating && cursor == item.id) {
                    animateSwap = NSApp.currentEvent?.type == .leftMouseUp
                    cursor = nil
                    store.swap(item.id)
                }
                .id(item.id)
            } footer: {
                footer(stage, usage)
            }
            .background {
                Color.clear
                    .focusable(!cards.isEmpty)
                    .focusEffectDisabled()
                    .focused($navigating)
                    .onAppear { navigating = !cards.isEmpty }
                    .onKeyPress(phases: [.down, .repeat]) { key in
                        guard navigating, !cards.isEmpty else { return .ignored }
                        let index = cards.firstIndex { $0.id == cursor }
                        switch key.key {
                        case .upArrow: cursor = cards[max(0, (index ?? cards.count) - 1)].id
                        case .downArrow: cursor = cards[min(cards.count - 1, (index ?? -1) + 1)].id
                        case .return:
                            guard let index else { return .ignored }
                            animateSwap = false
                            cursor = seat.id
                            store.swap(cards[index].id)
                        default: return .ignored
                        }
                        if let cursor { reader.scrollTo(cursor) }
                        return .handled
                    }
            }
        }
    }

    private func detail(_ seat: RepositorySeat, _ stage: RepositoryStage) -> some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            HStack(spacing: Spacing.md) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    PlaceTitle(seat.title)
                    if !seat.status.isEmpty { MetaLine(seat.status).monospacedDigit() }
                }
                Spacer(minLength: 0)
                Button("Open Work window") {
                    work.route(.init(place: .work(seat.id)))
                }
                .buttonStyle(LoopflowButtonStyle(.accent))
            }
            RepositoryGraph(series: seat.usage?.series, window: $store.window)
                .onAppear { Perf.end(.repositoriesReady, id: "repositories", owner: interval) }
            StudioColumns {
                RepositoryWaiting(store: store, repository: seat.id)
            } trailing: {
                RepositorySetup(store: store, seat: seat, stage: stage, refresh: refresh, navigation: $settings)
            }
        }
    }

    private func footer(_ stage: RepositoryStage, _ usage: RepositoryUsageSeries) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if stage.setAside > 0 {
                Button("\(stage.setAside.formatted()) set aside") {
                    work.showAllRecords()
                }
                .padding(.leading, -Spacing.sm)
            }
            ForEach(stage.missingSetAside, id: \.machine) { group in
                MissingCheckouts(store: store, group: group)
            }
            if let repositories = store.repositories.current {
                if let error = repositories.error {
                    InlineCallout("Couldn’t scan \(repositories.root)", machine: error, tone: .failure)
                }
                ForEach(stage.checkoutErrors, id: \.path) { repo in
                    InlineCallout(repo.path, machine: repo.error, tone: .failure)
                }
                if !stage.untracked.isEmpty {
                    let count = stage.untracked.count
                    let names = stage.untracked.map { ($0 as NSString).lastPathComponent }.joined(separator: ", ")
                    MetaText("\(count) \(count == 1 ? "checkout" : "checkouts") in \(folderLabel(repositories.root)) \(count == 1 ? "is" : "are") not tracked: \(names).")
                    Button("Add them") { Task { await store.change(.add(paths: stage.untracked)) } }
                        .padding(.leading, -Spacing.sm)
                        .disabled(store.changing)
                }
                if repositories.mode == .manual {
                    MetaText("Showing a manual list.")
                    Button("Show every repository again") { Task { await store.change(.folder(path: nil)) } }
                        .padding(.leading, -Spacing.sm)
                        .disabled(store.changing)
                }
            }
            if let detail = work.projection.unreportedDetail { MetaText(detail) }
            let notes = stage.notes(usage, machineName: work.machineName)
            ForEach(notes.indices, id: \.self) { MetaText(notes[$0]).textSelection(.enabled) }
        }
        .monospacedDigit()
        .buttonStyle(LoopflowButtonStyle(.quiet))
    }
}
