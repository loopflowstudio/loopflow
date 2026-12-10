import SwiftUI
import AppKit
import Loopflow
import UserNotifications

private func enrichProcessPathForGUILaunch() {
    let existing = ProcessInfo.processInfo.environment
    let enriched = GUIProcessEnvironment.enriched(existing)
    for key in existing.keys where enriched[key] == nil { unsetenv(key) }
    for key in ["PATH", "LF_BIN", "LF_DESKTOP"] {
        if let value = enriched[key] { setenv(key, value, 1) }
    }
}

@MainActor
final class DesktopAppDelegate: NSObject, NSApplicationDelegate, UNUserNotificationCenterDelegate {
    private let cachedLocalMachineId: String?
    let workspaces: RepositoryWorkspaces
    lazy var workStore = WorkStore(
        transport: LiveWorkTransport(),
        localMachineId: cachedLocalMachineId,
        attentionNotifications: AppTestMode.current() == nil ? .init(delivery: SystemAttentionNotifications()) : nil)
    var openWorkWindow: (() -> Void)?
    let workDeck = WorkSessionDeckStore()
    private var quitting = false
    private var workObservation: Task<Void, Never>?

    override init() {
        let local = AppTestMode.shouldBypassRegistry ? nil : WorkCache.home.load()?.machineId
        cachedLocalMachineId = local
        workspaces = RepositoryWorkspaces(localMachineId: local, runtime: .shared)
        super.init()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard !AppTestMode.shouldBypassRegistry else { return }
        if AppTestMode.current() == nil { SystemAttentionNotifications.center?.delegate = self }
        workObservation = Task { [workStore] in await workStore.observe() }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier,
              let work = response.notification.request.content.userInfo[SystemAttentionNotifications.workKey] as? String
        else { return }
        await openNotification(work: WorkId(work))
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions { [.banner, .list] }

    private func openNotification(work: WorkId) {
        workStore.show(.page(.work(work)))
        NSApp.activate()
        openWorkWindow?()
    }

    /// Quit can start inside a MainActor job (the UI-test snapshot's `.task`).
    /// AppKit's terminate-later loop then runs nested inside that job, where
    /// MainActor tasks never run, so the wait for relays polls a run-loop timer.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !quitting else { return .terminateLater }
        quitting = true
        workObservation?.cancel()
        workspaces.prepareForQuit()
        // Let leave cross SSH before AppKit tears down the PTYs. If delivery
        // fails, the remote connection's bounded absence policy owns cleanup.
        workspaces.detachViewersForQuit()
        workDeck.surfaces.detachForQuit()
        guard hasRunningRelays else { return .terminateNow }
        let deadline = Date().addingTimeInterval(2)
        let timer = Timer(timeInterval: 0.05, repeats: true) { [self] timer in
            let done = MainActor.assumeIsolated {
                Date() >= deadline || !hasRunningRelays
            }
            guard done else { return }
            timer.invalidate()
            MainActor.assumeIsolated { sender.reply(toApplicationShouldTerminate: true) }
        }
        RunLoop.main.add(timer, forMode: .common)
        return .terminateLater
    }

    private var hasRunningRelays: Bool {
        workspaces.hasRunningRelays || workDeck.surfaces.hasRunningRelays
    }
}

@main
struct LoopflowApp: App {
    @NSApplicationDelegateAdaptor(DesktopAppDelegate.self) private var delegate
    @State private var taskLinks = WorkLinkRouter.shared
    @State private var portfolioService = PortfolioService()
    private var workspaces: RepositoryWorkspaces { delegate.workspaces }
    @Environment(\.openWindow) private var openWindow
    @State private var snapshotError: String?
    @State private var showSnapshotError = false
    @State private var openingError: String?
    @State private var didOpenCaptureView = false
    @State private var didSelectLaunchRepo = false
    @State private var settings = SettingsNavigation()
    @State private var appearance: AppearanceStore
    /// `lf desktop`'s socket, held for the app's lifetime.
    @State private var desktopServer: DesktopServer?

    init() {
        NSWindow.allowsAutomaticWindowTabbing = false
        if AppTestMode.current() == nil { Perf.startRecording() }
        Perf.begin(.coldStart, "process_start_to_typing", id: "launch")
        Perf.begin(Perf.workspaceCurrent, "launch", id: "launch")
        if AppTestMode.current() == nil {
            DesktopLog.home.begin()
            LaunchJournal.home.begin()
            LaunchJournal.recordExits()
            DesktopVitals.home.start()
            AppUpdates.adoptIfUpdated()
        }
        bootstrapLoopflowApp()
        // Enrich our own process PATH before any children spawn, so tools launched
        // by Wave launchers can find git and agent CLIs that live in
        // Homebrew or ~/.local/bin.
        enrichProcessPathForGUILaunch()
        // Ghostty borrows the process environment when appearance initializes it.
        // Finish environment changes before publishing the initial theme.
        _appearance = State(initialValue: AppearanceStore.shared)
        if AppTestMode.current() == nil {
            _desktopServer = State(initialValue: DesktopServer.start())
            AppUpdater.shared.start()
            CreationRecovery.shared.start()
        }
    }

    var body: some Scene {
        let launchRepoURL = LaunchArguments.repoURL()
        let registryQuery = RegistryQueryLocal.shared

        Window("Loopflow", id: "workspace") {
            Group {
                if AppTestMode.shouldBypassRegistry {
                    RepoView(portfolioService: portfolioService,
                             sessionWorkspaces: workspaces.registry(for: "fixture"), initialRepoPath: launchRepoURL?.path,
                             query: registryQuery)
                } else {
                    WorkWindowView(store: delegate.workStore, deck: delegate.workDeck)
                        .persistedInterfaceDensity()
                        .onAppear {
                            let openWindow = openWindow
                            delegate.openWorkWindow = { openWindow(id: "workspace") }
                        }
                        .task { await selectLaunchRepo(launchRepoURL) }
                }
            }
            .task { openCaptureViewIfNeeded() }
            .modifier(appAppearance)
            .onOpenURL { handleDeepLink($0) }
            .uiTestWindowWidth()
            .uiTestSnapshot()
        }
        .windowStyle(.automatic)
        .windowToolbarStyle(.unifiedCompact(showsTitle: false))
        .defaultSize(width: 1280, height: 800)
        .commands {
            ConsoleCommands(appearance: appearance)
            CommandGroup(replacing: .appInfo) {
                Button("About Loopflow") { openWindow(id: "about-loopflow") }
            }

            CommandGroup(replacing: .newItem) {
                Button("Open Repo…") { openRepoPanel() }
                    .keyboardShortcut(DesktopKeyBinding.openRepository)
            }
            CommandGroup(replacing: .help) {
                Button("Enable Visual Timing…") { InteractionFrame.requestAccess() }
                Button("Keyboard Shortcuts") { openWindow(id: "keyboard-shortcuts") }
                Button("Snapshot for Review") {
                    snapshotCurrentWindow()
                }
            }

            if RenderFlash.available {
                CommandMenu("Debug") {
                    Toggle("Flash Re-renders", isOn: Binding(
                        get: { RenderFlash.shared.enabled }, set: { RenderFlash.shared.setEnabled($0) }))
                        .keyboardShortcut("r", modifiers: [.command, .option, .control])
                }
            }

            CommandMenu("Go") {
                WorkGoActions {
                    if !AppTestMode.shouldBypassRegistry { WorkAction.allWork.perform(delegate.workStore) }
                    openWindow(id: "workspace")
                }
                Button("Portfolio") {
                    openWindow(id: "portfolio")
                }

                Button("Telemetry") {
                    openWindow(id: "telemetry")
                }

                if !portfolioService.repos.isEmpty {
                    Menu("Move to Repo") {
                        ForEach(portfolioService.repos) { repo in
                            Button(repo.displayName) {
                                requestRepository(repo.path, nil)
                            }
                            .disabled(repo.error != nil)
                            .help(repo.error ?? repo.path)
                        }
                    }
                }

            }
        }

        WindowGroup(id: "repository-workspace", for: RepositoryWorkspace.self) { $workspace in
            if let workspace = workspace?.opened() {
                RepositoryWorkspaceView(workspace: workspace, portfolioService: portfolioService,
                    workspaces: workspaces, query: registryQuery, router: taskLinks,
                    openRepository: requestRepository,
                    openResolvedWorkLink: { try await openResolvedWorkLink($0) })
                    .environment(AppTestMode.shouldBypassRegistry ? nil : delegate.workStore)
                    .modifier(appAppearance)
                    .onOpenURL { handleDeepLink($0) }
            }
        }
        .windowToolbarStyle(.unifiedCompact(showsTitle: false))
        .defaultSize(width: 1280, height: 800)

        Window("About Loopflow", id: "about-loopflow") {
            AboutLoopflowView()
        }
        .windowResizability(.contentSize)

        Window("Open Source Licenses", id: "open-source-licenses") {
            OpenSourceLicensesView()
        }
        .defaultSize(width: 760, height: 600)

        Window("Portfolio", id: "portfolio") {
            WavesView(portfolioService: portfolioService, openTask: { path, id in
                requestRepository(path, .task(TaskLink(issue: id, repo: path)))
            })
                .modifier(appAppearance)
                .onOpenURL { handleDeepLink($0) }
        }
        .defaultSize(width: 1080, height: 760)

        Window("Open Work", id: "open-work") {
            WorkspaceOpeningFeedback(error: $openingError)
                .modifier(appAppearance)
        }
        .defaultSize(width: 480, height: 240)

        Settings {
            SettingsWindow(navigation: $settings, appearance: appearance,
                           checkout: launchRepoURL?.path ?? loadLoopflowState()?.selectedRepoPath, portfolio: portfolioService)
        }
        .defaultSize(width: 960, height: 620)
        Window("Keyboard Shortcuts", id: "keyboard-shortcuts") { KeyboardShortcutsView() }
            .defaultSize(width: 540, height: 480)

        Window("Telemetry", id: "telemetry") {
            TelemetryDashboardView()
                .modifier(appAppearance)
                .onOpenURL { handleDeepLink($0) }
        }
        .defaultSize(width: 1180, height: 860)

    }

    private var appAppearance: AppAppearance {
        AppAppearance(appearance: appearance) { settings.open(.appearance) }
    }

    @MainActor
    private func openCaptureViewIfNeeded() {
        guard !didOpenCaptureView, let target = AppTestMode.captureTarget else { return }
        didOpenCaptureView = true
        switch target {
        case .primary:
            break
        case .window(let id):
            openWindow(id: id)
        }
    }

    @MainActor
    private func selectLaunchRepo(_ url: URL?) async {
        guard let url, !didSelectLaunchRepo else { return }
        didSelectLaunchRepo = true
        let workStore = delegate.workStore
        let navigation = workStore.navigationGeneration
        do {
            let repository = try await RegistryQueryLocal.shared.workDetail(selector: "repository", directory: url.path)
            try Task.checkCancellation()
            if navigation == workStore.navigationGeneration { workStore.show(.page(.work(repository.work.id))) }
        } catch is CancellationError {
            return
        } catch {
            workStore.notices.post(Notice(error.localizedDescription))
        }
    }

    @MainActor
    private func snapshotCurrentWindow() {
        let snapshotService = SnapshotService()

        do {
            let outputURL = try snapshotService.snapshotKeyWindow()
            NSSound.beep()
            NSWorkspace.shared.activateFileViewerSelecting([outputURL])
        } catch {
            snapshotError = error.localizedDescription
            showSnapshotError = true
        }
    }

    /// Work addresses resolve only through Rust's shared owners (`lf open --link`).
    /// An ambiguous or unknown address changes nothing and reports the qualified choices.
    @MainActor
    private func handleDeepLink(_ url: URL) {
        guard url.scheme == "loopflow" else { return }
        switch url.host {
        case "open" where url.path.isEmpty && viewItems(url) != nil:
            // `lf desktop view` names a selection expression, not a Work address.
            guard let (repoPath, expression) = viewItems(url) else { return }
            requestRepository(repoPath, .view(expression: expression, address: url.absoluteString))
        case "portfolio" where url.path.isEmpty:
            openWindow(id: "portfolio")
        case "sessions" where url.path.isEmpty:
            NotificationCenter.default.post(name: .openSessions, object: nil)
        case "update" where url.path.isEmpty:
            AppUpdater.shared.checkForUpdates()
        default:
            taskLinks.receiveAddress { isLatest in
                do {
                    let resolved = try await RegistryQueryLocal.shared.workLink(url)
                    try await openResolvedWorkLink(resolved, raises: isLatest)
                } catch { reportOpeningError(error) }
            }
        }
    }

    @MainActor
    private func openResolvedWorkLink(_ resolved: WorkLink, raises: @MainActor () -> Bool = { true }) async throws {
        let exactSession = URLComponents(string: resolved.url)?.queryItems?.contains { $0.name == "session" } == true
        if !exactSession, resolved.target.path == nil, !AppTestMode.shouldBypassRegistry {
            let id = try await resolved.target.workID(using: RegistryQueryLocal.shared)
            if raises() {
                delegate.workStore.show(.page(.work(id)))
                openWindow(id: "workspace")
            }
            return
        }
        // An explicit conversation still uses the repository pane's attach receipt.
        let link = LinkedWork(resolved)
        var path = resolved.target.repositoryPath
        if case .task(let task) = link, let repo = task.repo { path = repo }
        try await openRepository(path, link: link, address: resolved.url, raises: raises)
    }

    private func viewItems(_ url: URL) -> (repo: String, expression: String)? {
        let items = URLComponents(url: url, resolvingAgainstBaseURL: false)?.queryItems ?? []
        guard let repo = items.first(where: { $0.name == "repo" })?.value,
              let expression = items.first(where: { $0.name == "view" })?.value else { return nil }
        return (repo, expression)
    }

    @MainActor
    private func reportOpeningError(_ error: Error) {
        guard !(error is CancellationError) else { return }
        openingError = error.localizedDescription
        openWindow(id: "open-work")
    }

    @MainActor
    private func requestRepository(_ path: String, _ link: LinkedWork?) {
        Task {
            do { try await openRepository(path, link: link) }
            catch { reportOpeningError(error) }
        }
    }

    @MainActor
    private func openRepository(_ path: String, link: LinkedWork? = nil, address: String? = nil,
                                raises: @MainActor () -> Bool = { true }) async throws {
        let query = RegistryQueryLocal.shared
        let workspace = try await taskLinks.openRepository(path: path, link: link, address: address, query: query,
                                                           raises: raises) { workspace in
            openWindow(id: "repository-workspace", value: workspace)
        }
        try? saveLoopflowState(LoopflowState(selectedRepoPath: workspace.path))
    }

    @MainActor
    private func openRepoPanel() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.prompt = "Open Repo"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        requestRepository(url.path, nil)
    }
}

/// Resolve every window from the app-owned theme, including native controls.
struct AppAppearance: ViewModifier {
    let appearance: AppearanceStore
    var selectAppearance: () -> Void = {}
    @Environment(\.openSettings) private var openSettings

    func body(content: Content) -> some View {
        let theme = appearance.effectiveTheme
        content
            .preferredColorScheme(theme.colorScheme)
            .environment(\.colorScheme, theme.colorScheme)
            .environment(\.palette, theme.palette)
            .environment(\.theme, theme)
            .persistedTypographyScale()
            .tint(theme.palette.accentInk)
            .foregroundStyle(theme.palette.text)
            .background(theme.palette.background)
            .safeAreaInset(edge: .top) {
                if !appearance.editing, let notice = appearance.readFailure ?? appearance.notice {
                    HStack {
                        Text(notice).font(Typography.meta)
                        // After a failed read, choosing again would send the request that just failed.
                        if appearance.readFailure == nil {
                            Button("Choose Theme…") {
                                selectAppearance()
                                openSettings()
                            }
                        }
                    }
                    .padding(Spacing.sm).foregroundStyle(theme.palette.text)
                    .background(theme.palette.surface)
                }
            }
    }
}

private extension View {
    /// Pin the window to `LOOPFLOW_UI_TEST_WIDTH` when a UI-test run renders
    /// without a snapshot path — the narrow and wide legs of the
    /// selectable-without-clipping proof. Snapshot runs skip this pin:
    /// `uiTestSnapshot()` sizes the real window at capture time, width and
    /// height together.
    @ViewBuilder
    func uiTestWindowWidth() -> some View {
        if let width = AppTestMode.viewPinnedWidth {
            frame(width: width)
                .frame(maxHeight: .infinity, alignment: .top)
        } else {
            self
        }
    }

    /// In a UI-test run, once the surface has settled, render the key window to
    /// a PNG at `LOOPFLOW_UI_TEST_SNAPSHOT_PATH` and exit. `SnapshotService`
    /// renders the view (`cacheDisplay`) rather than the screen, so this needs
    /// no Screen Recording or Automation permission — it is the run-here leg of
    /// the state-distinctness proof (`scripts/prove_wave_surface_states.sh`),
    /// complementing the permissioned XCUITest.
    @ViewBuilder
    func uiTestSnapshot() -> some View {
        if AppTestMode.current() != nil,
           let target = AppTestMode.captureTarget,
           let path = ProcessInfo.processInfo.environment["LOOPFLOW_UI_TEST_SNAPSHOT_PATH"] {
            let delay = AppTestMode.snapshotDelay
            task {
                var captureWindow: NSWindow?
                for _ in 0 ..< 50 {
                    captureWindow = NSApp.windows.first { window in
                        window.isVisible && window.contentView != nil && target.matches(window)
                    }
                    if captureWindow != nil { break }
                    try? await Task.sleep(nanoseconds: 100_000_000)
                }
                // A launch view that hands off to a repository window is
                // replaced before it settles; the replacement captures.
                if Task.isCancelled { return }

                if let window = captureWindow {
                    if let width = AppTestMode.windowWidth {
                        let height = AppTestMode.windowHeight
                            ?? window.contentView?.frame.height
                            ?? window.frame.height
                        window.setContentSize(NSSize(width: width, height: height))
                    }
                    try? await Task.sleep(nanoseconds: UInt64(delay * 1_000_000_000))
                    if Task.isCancelled { return }
                    if window.isVisible {
                        do {
                            _ = try SnapshotService().snapshotWindow(window, to: path)
                        } catch {
                            fputs("website capture failed: \(error)\n", stderr)
                        }
                    } else {
                        fputs("website capture failed: target window closed before capture\n", stderr)
                    }
                } else {
                    fputs("website capture failed: target window did not open\n", stderr)
                }
                NSApp.terminate(nil)
            }
        } else {
            self
        }
    }
}
