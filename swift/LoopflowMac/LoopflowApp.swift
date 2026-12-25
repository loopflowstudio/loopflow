import LoopflowDesign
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
    lazy var workStore = WorkStore(
        transport: LiveWorkTransport(),
        attentionNotifications: AppTestMode.current() == nil ? .init(delivery: SystemAttentionNotifications()) : nil)
    var openWorkWindow: (() -> Void)?
    let workDeck = WorkSessionDeckStore()
    private var quitting = false
    private var workObservation: Task<Void, Never>?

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
        workStore.navigate(to: .init(place: .work(work)))
        showWorkWindow()
    }

    func showWorkWindow() {
        if let window = workStore.window, window.isMiniaturized { window.deminiaturize(nil) }
        openWorkWindow?()
        NSApp.activate()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        // A hidden app also reports invisible windows. Let AppKit restore their order.
        guard openWorkWindow != nil, !sender.isHidden else { return true }
        if let window = workStore.window, window.isVisible, !window.isMiniaturized { return true }
        showWorkWindow()
        return false
    }

    /// Quit can start inside a MainActor job (the UI-test snapshot's `.task`).
    /// AppKit's terminate-later loop then runs nested inside that job, where
    /// MainActor tasks never run, so the wait for relays polls a run-loop timer.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !quitting else { return .terminateLater }
        quitting = true
        workObservation?.cancel()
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

    private var hasRunningRelays: Bool { workDeck.surfaces.hasRunningRelays }
}

@main
struct LoopflowApp: App {
    @NSApplicationDelegateAdaptor(DesktopAppDelegate.self) private var delegate
    @Environment(\.openWindow) private var openWindow
    @State private var snapshotError: String?
    @State private var showSnapshotError = false
    @State private var openingError: String?
    @State private var linkRequest = 0
    @State private var didOpenCaptureView = false
    @State private var didSelectLaunchRepo = false
    @State private var settings = SettingsNavigation()
    @State private var appearance: AppearanceStore

    init() {
        NSWindow.allowsAutomaticWindowTabbing = false
        if AppTestMode.current() == nil { Perf.startRecording() }
        Perf.begin(.coldStart, "process_start_to_typing", id: "launch")
        if AppTestMode.current() == nil {
            DesktopLog.home.begin()
            LaunchJournal.home.begin()
            LaunchJournal.recordExits()
            DesktopVitals.home.start()
            AppUpdates.adoptIfUpdated()
        }
        LoopflowDesign.bootstrapLoopflowApp()
        // Enrich our own process PATH before any children spawn, so tools launched
        // by Wave launchers can find git and agent CLIs that live in
        // Homebrew or ~/.local/bin.
        enrichProcessPathForGUILaunch()
        // Ghostty borrows the process environment when appearance initializes it.
        // Finish environment changes before publishing the initial theme.
        _appearance = State(initialValue: AppearanceStore.shared)
        if AppTestMode.current() == nil {
            AppUpdater.shared.start()
        }
    }

    var body: some Scene {
        let launchRepoURL = LaunchArguments.repoURL()
        Window("Loopflow", id: "workspace") {
            WorkWindowView(store: delegate.workStore, deck: delegate.workDeck)
                .persistedInterfaceDensity()
                .onAppear {
                    let openWindow = openWindow
                    delegate.openWorkWindow = { openWindow(id: "workspace") }
                    delegate.workStore.openRepositoriesWindow = { openWindow(id: "repositories") }
                }
                .task { await selectLaunchRepo(launchRepoURL) }
            .task { openCaptureViewIfNeeded() }
            .modifier(appAppearance)
            .onOpenURL { handleDeepLink($0) }
            .uiTestWindowWidth()
            .uiTestSnapshot()
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1280, height: 800)
        .commands {
            ConsoleCommands(appearance: appearance)
            CommandGroup(replacing: .appInfo) {
                Button("About Loopflow") { openWindow(id: "about-loopflow") }
            }

            CommandGroup(replacing: .help) {
                Button("Enable Visual Timing…") { InteractionFrame.requestAccess() }
                Button("Keyboard Shortcuts") { openWindow(id: "keyboard-shortcuts") }
                Button("Snapshot for Review") {
                    snapshotCurrentWindow()
                }
            }

            CommandMenu("Go") {
                WorkGoActions {
                    if !AppTestMode.shouldBypassRegistry { WorkAction.portfolio.perform(delegate.workStore) }
                    delegate.showWorkWindow()
                }
                Button("Repositories") { openWindow(id: "repositories") }
                Button("Telemetry") {
                    openWindow(id: "telemetry")
                }
            }
        }

        Window("About Loopflow", id: "about-loopflow") {
            AboutLoopflowView()
        }
        .windowResizability(.contentSize)

        Window("Open Source Licenses", id: "open-source-licenses") {
            OpenSourceLicensesView()
        }
        .defaultSize(width: 760, height: 600)

        Window("Open Work", id: "open-work") {
            WorkspaceOpeningFeedback(error: $openingError)
                .modifier(appAppearance)
        }
        .defaultSize(width: 480, height: 240)

        Settings {
            SettingsWindow(navigation: $settings, appearance: appearance,
                           checkout: launchRepoURL?.path)
                .environment(\.palette, appearance.effectiveTheme.palette)
                .environment(\.theme, appearance.effectiveTheme)
                .preferredColorScheme(appearance.effectiveTheme.colorScheme)
                .persistedInterfaceDensity()
        }
        .defaultSize(width: 960, height: 620)
        Window("Keyboard Shortcuts", id: "keyboard-shortcuts") { KeyboardShortcutsView().modifier(appAppearance) }
            .defaultSize(width: 540, height: 480)

        Window("Repositories", id: "repositories") {
            RepositoriesWindowView(store: RepositoriesStore(work: delegate.workStore),
                                   showWorkWindow: delegate.showWorkWindow, settings: $settings)
                .persistedInterfaceDensity()
                .modifier(appAppearance)
                .onOpenURL { handleDeepLink($0) }
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1180, height: 820)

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
            if navigation == workStore.navigationGeneration { workStore.navigate(to: .init(place: .work(repository.work.id))) }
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
        case "update" where url.path.isEmpty:
            AppUpdater.shared.checkForUpdates()
        default:
            let request = linkRequest + 1
            linkRequest = request
            Task {
                do {
                    let address = try await delegate.workStore.resolveLink(url, using: RegistryQueryLocal.shared)
                    // A later link wins over a slower earlier one.
                    guard request == linkRequest else { return }
                    delegate.workStore.navigate(to: address)
                    delegate.showWorkWindow()
                } catch {
                    guard request == linkRequest else { return }
                    reportOpeningError(error)
                }
            }
        }
    }

    @MainActor
    private func reportOpeningError(_ error: Error) {
        guard !(error is CancellationError) else { return }
        openingError = error.localizedDescription
        openWindow(id: "open-work")
    }

}

/// The View and window items every Loopflow window shares.
private struct ConsoleCommands: Commands {
    let appearance: AppearanceStore
    @Environment(\.undoManager) private var undoManager
    @AppStorage(UserDefaults.interfaceDensityKey) private var density = InterfaceDensity.compact

    var body: some Commands {
        CommandMenu("View") {
            Picker("Appearance", selection: Binding(get: { appearance.selection.mode }, set: { mode in
                Task { await appearance.applyMode(mode, manager: undoManager) }
            })) {
                ForEach(AppearanceMode.allCases, id: \.self) { Text($0.menuTitle).tag($0) }
            }
            .disabled(appearance.saving || appearance.editing)
            Picker("Interface Density", selection: $density) {
                ForEach(InterfaceDensity.allCases, id: \.self) { Text($0.title).tag($0) }
            }
            ChatActivityPicker()
        }
    }
}

private struct WorkspaceOpeningFeedback: View {
    @Binding var error: String?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        VStack(alignment: .leading) {
            if let error {
                InlineCallout("Work did not open.", machine: error) {
                    Button("OK") { self.error = nil; dismiss() }
                }
            } else {
                Text("No pending Work requests")
                Button("Close") { dismiss() }.buttonStyle(LoopflowButtonStyle())
            }
        }
        .padding()
        // The window's smallest size is this view's: without a width the
        // message wraps to a letter a line and the window opens taller than the screen.
        .frame(minWidth: 440, maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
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
    /// no Screen Recording or Automation permission, unlike the XCUITest.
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
