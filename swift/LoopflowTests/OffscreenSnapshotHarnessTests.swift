#if os(macOS)
import LoopflowDesign
import LoopflowMobile
import AppKit
import CoreImage
import GhosttyKit
import IOSurface
import WebKit
import SwiftUI
import Testing
@testable import Loopflow
@testable import LoopflowMac

extension NSView {
    func waitForReviewPage(title: String? = nil) async throws -> WKWebView {
        func webView(in view: NSView) -> WKWebView? {
            if let web = view as? WKWebView { return web }
            return view.subviews.lazy.compactMap { webView(in: $0) }.first
        }
        try await eventually("embedded review page", timeout: .seconds(5)) {
            self.window?.layoutIfNeeded()
            guard let web = webView(in: self), web.url != nil, !web.bounds.isEmpty,
                  title == nil || web.title == title else { return false }
            // Offscreen WebKit can omit navigation completion. Check that
            // the supplied document is parsed and has replaced the empty page.
            let ready = try? await web.evaluateJavaScript("""
                document.readyState !== 'loading' &&
                    (document.head?.hasChildNodes() || document.body?.hasChildNodes() || false)
                """)
            return ready as? Bool == true
        }
        return try #require(webView(in: self))
    }

    func axElement(_ label: String) -> NSObject? {
        func find(in root: NSObject) -> NSObject? {
            for name in ["accessibilityLabel", "accessibilityValue"] where root.responds(to: NSSelectorFromString(name)) {
                if root.value(forKey: name) as? String == label { return root }
            }
            guard root.responds(to: NSSelectorFromString("accessibilityChildren")),
                  let children = root.value(forKey: "accessibilityChildren") as? [NSObject] else { return nil }
            return children.lazy.compactMap { find(in: $0) }.first
        }
        return find(in: self)
    }

    @discardableResult
    func waitForAX(_ label: String) async throws -> NSObject {
        var found: NSObject?
        try await eventually("window shows \(label)", timeout: .seconds(5)) {
            self.window?.layoutIfNeeded()
            self.displayIfNeeded()
            found = self.axElement(label)
            return found != nil
        }
        return try #require(found)
    }

    func expectMachineError(_ message: String) async throws {
        let element = try await waitForAX(message)
        let text = try #require(element as? NSAccessibilityProtocol)
        let range = NSRange(location: 0, length: message.utf16.count)
        let rendered = try #require(text.accessibilityAttributedString(for: range))
        let font = rendered.attribute(.accessibilityFont, at: 0, effectiveRange: nil) as? [NSAccessibility.FontAttributeKey: Any]
        #expect(font?[.fontName] as? String == Typography.monoFace)
    }

    func pressAX(_ label: String) async throws {
        let button = try await waitForAX(label)
        let press = NSSelectorFromString("accessibilityPerformPress")
        try #require(button.responds(to: press))
        button.perform(press)
    }
}

// AppKit layout, WebKit painting and the shared Ghostty theme belong to one capture at a time.
@MainActor
@Suite("Offscreen UI snapshots", .serialized)
struct OffscreenSnapshotHarnessTests {
    fileprivate enum Scene: String, Sendable {
        case work = "LoopflowMac.WorkWindowView"
        case indexAll = "LoopflowMac.WorkWindowView · All repositories"
        case repoScope = "LoopflowMac.WorkWindowView · Repository scope"
        case workScope = "LoopflowMac.WorkWindowView · Work scope"
        case nestedScope = "LoopflowMac.WorkWindowView · Nested Work scope"
        case agents = "LoopflowMac.WorkWindowView · Agents"
        case agentsExpanded = "LoopflowMac.WorkWindowView · Expanded Agents"
        case collapsedScope = "LoopflowMac.WorkWindowView · Collapsed scoped sidebar"
        case repositories = "LoopflowMac.RepositoriesWindowView"
        case checkoutLocal = "LoopflowMac.RepositoriesWindowView · Missing on this Mac"
        case checkoutPeer = "LoopflowMac.RepositoriesWindowView · Locate on peer"
        case checkoutReconnect = "LoopflowMac.RepositoriesWindowView · Reconnect on peer"
        case checkoutCandidates = "LoopflowMac.RepositoriesWindowView · Multiple matches on peer"
        case refusedContinue = "LoopflowMac.RepositoryWaiting · Refused Continue"
        case refusedRetry = "LoopflowMac.RepositoryWaiting · Refused Run again"
        case refusedAnswer = "LoopflowMac.WorkCheckpointDock · No match"
        case cachedAnswer = "LoopflowMac.WorkCheckpointDock · Cached match"
        case checkoutShared = "LoopflowMac.RepositoriesWindowView · Remove shared checkout"
        case checkoutLast = "LoopflowMac.RepositoriesWindowView · Remove last checkout"
        case repositoriesEmpty = "LoopflowMac.RepositoriesWindowView · Empty"
        case portfolio = "LoopflowMac.WorkWindowView · All repositories table"
        case allRecords = "LoopflowMac.WorkWindowView · All records"
        case unread = "LoopflowMac.WorkWindowView · Nothing set aside"
        case children = "LoopflowMac.WorkWindowView · Brief children"
        case workArea = "LoopflowMac.WorkWindowView · Area"
        case chat = "Loopflow.SessionChatView"
        case restoredDraft = "Loopflow.SessionChatView · Restored draft"
        case sentDraft = "Loopflow.SessionChatView · Draft sent on another device"
        case picker = "Loopflow.HarnessModelPicker"
        case workListRows = "LoopflowMobile.WorkListRow + LoopflowDesign.StateView"
        case checkpoint = "Loopflow.SessionChatView · Checkpoint"
        case pageCard = "Loopflow.SessionChatView · Review page"
        case pinnedDiff = "Loopflow.SessionChatView · Pinned range note"
        case provenance = "Loopflow.SessionChatView · Turn provenance"
        case settings = "LoopflowMac.SettingsWindow"
        case themeEditor = "LoopflowMac.SettingsWindow · Theme editor"
        case themeEditorErrors = "LoopflowMac.SettingsWindow · Theme editor errors"
        case themeFailures = "LoopflowMac.SettingsWindow · Theme failures"
        case themeProblems = "LoopflowMac.SettingsWindow · Theme problems"
        case themeBanner = "LoopflowMac.WorkWindowView · Theme problems"
        case fileAccess = "LoopflowMac.SettingsWindow · Machines"
        case files = "LoopflowMac.WorkWindowView · Files"
        case endWorkComplete = "LoopflowMac.EndWorkSheet · Complete"
        case endWorkCompleteFinish = "LoopflowMac.EndWorkSheet · Finish"
        case endWorkCompleteBatch = "LoopflowMac.EndWorkSheet · Complete batch"
        case endWorkAbandon = "LoopflowMac.EndWorkSheet · Abandon"
        case endWorkAbandonChildren = "LoopflowMac.EndWorkSheet · Abandon with children"
        case endWorkAbandonBatch = "LoopflowMac.EndWorkSheet · Abandon batch"
        case sidebarTriage = "LoopflowMac.WorkWindowView · Sidebar triage"
        case workBriefRetirementBlocked = "LoopflowMac.WorkWindowView · Retained checkout"
        case healthPopoverCleanup = "LoopflowMac.MachineHealthContent · Checkout needs cleanup"
        case workNoticeAbandonRetained = "LoopflowMac.WorkWindowView · Abandoned with cleanup pending"
        case queuedTable = "LoopflowMac.WorkWindowView · Queued completion rows"
        case queuedWaiting = "LoopflowMac.WorkWindowView · Completes on merge"
        case queuedFailed = "LoopflowMac.WorkWindowView · Completion failed"
        case queuedChildren = "LoopflowMac.WorkWindowView · Queued children"
        case workNoticeLeafWaiting = "LoopflowMac.WorkWindowView · Leaf waiting for merge"
        case workNoticeParentPr = "LoopflowMac.WorkWindowView · Parent PR not merged"
        case workNoticeRefusal = "LoopflowMac.WorkWindowView · Refused completion"
        case memorySave = "LoopflowMac.WorkMemoryView · Unconfirmed save"
        case fileSource = "LoopflowMac.WorkSourceView"
        case fresh = "LoopflowMac.WorkWindowView · Fresh repository"
        case live = "LoopflowMac.WorkWindowView · Live workspace"
        case kickoff = "LoopflowMac.WorkWindowView · Kickoff"
        case clean = "LoopflowMac.WorkWindowView · Empty Changes"
        case changes = "LoopflowMac.WorkWindowView · Checkpoint and Changes"
        case land = "LoopflowMac.WorkWindowView · Ready to land"
        case overview = "LoopflowMac.WorkWindowView · Repository Overview"
        case unboundSession = "LoopflowMac.WorkWindowView · Unbound Session"
        case unboundTurn = "LoopflowMac.WorkWindowView · Unbound Session turn"
        case unboundPatch = "LoopflowMac.WorkWindowView · Unbound Session patch"
        case turnChanges = "LoopflowMac.WorkWindowView · Turn changes without a checkout"
        case turnWholeFile = "LoopflowMac.WorkWindowView · Whole turn file without a checkout"
        case unboundChanges = "LoopflowMac.WorkWindowView · Unbound Session changes"
        case unboundSessionFile = "LoopflowMac.WorkWindowView · Unbound Session File"
        case unboundSessionBrief = "LoopflowMac.WorkWindowView · Unbound Session Brief"
        case boundSessionPage = "LoopflowMac.WorkWindowView · Bound Session in Unbound Workspace"
        case crossBoundSessionPage = "LoopflowMac.WorkWindowView · Cross-bound Session page"
        case review = "LoopflowMac.WorkWindowView · Review"
        case reviewRevert = "LoopflowMac.WorkWindowView · Review revert"
        case reviewEmpty = "LoopflowMac.WorkWindowView · Empty Review"
        case reviewHeld = "LoopflowMac.WorkDetailView · Held Review page"
        case reviewMissedFiles = "LoopflowMac.WorkDetailView · Review page with missing files"
        case reviewRetainedPage = "LoopflowMac.WorkDetailView · Landed Review page"
        case reviewRetainedMissedFiles = "LoopflowMac.WorkDetailView · Landed Review page with missing files"
        case reviewUnread = "LoopflowMac.WorkDetailView · Unread Review page"
        case reviewReadFailure = "LoopflowMac.WorkDetailView · Failed page refresh"
        case reviewUnavailable = "LoopflowMac.WorkWindowView · Review with an unavailable Machine"
        case workflow = "LoopflowMac.WorkWindowView · Workflow"
        case queuedTUI = "LoopflowMac.WorkWindowView · Queued notes in TUI"
        case queuedCheckpointTUI = "LoopflowMac.WorkWindowView · Queued notes and checkpoint in TUI"
        case routing = "LoopflowMac.WorkRoutingMatrixView · Resolved Skill routes"
        case routingEdit = "LoopflowMac.WorkRoutingEditSheet · Shared pin with model ladder"
        case routingFailure = "LoopflowMac.WorkRoutingMatrixView · Routing and spend unavailable"
        case paneFailures = "LoopflowMac.WorkWorkflowView + WorkShellDockView · Unavailable"
        case sessionTerminalFailure = "LoopflowMac.WorkPage · Terminal unavailable"
        case sessionFailure = "LoopflowMac.WorkPage · Session feed and viewer failures"
        case shellCloseFailure = "LoopflowMac.WorkShellDockView · Unconfirmed closure"
        case staleTUI = "LoopflowMac.WorkWindowView · Reconnecting Session"
        case disconnectedTUI = "LoopflowMac.WorkWindowView · Disconnected Session"
        case takeOverTUI = "LoopflowMac.WorkWindowView · Session running in another terminal"
        case takeOverSheet = "LoopflowMac.TakeOverConfirmationSheet"
        case disconnectedEndTUI = "LoopflowMac.WorkWindowView · Session terminal ended while disconnected"
        case staleShell = "LoopflowMac.WorkWindowView · Reconnecting Shell"
        case replacedTUI = "LoopflowMac.WorkWindowView · Replaced Session terminal"
        case endedTUI = "LoopflowMac.WorkWindowView · Ended Session"
        case endedShell = "LoopflowMac.WorkWindowView · Ended Shell"
        case staleChanges = "LoopflowMac.WorkWindowView · Cached Changes"
        case shell = "LoopflowMac.WorkWindowView · Shell"
        case disambiguated = "LoopflowMac.WorkWindowView · Repositories sharing a name"
        case palette = "LoopflowMac.WorkWindowView · Command Palette"
        case paletteAbandon = "LoopflowMac.WorkWindowView · Abandon Work command"
        case shortcuts = "LoopflowMac.KeyboardShortcutsView"
    }

    private struct Surface: Sendable {
        let group: String
        let name: String
        let scene: Scene
        let viewports: [(name: String, width: Int, height: Int)]

        var id: String { "\(group)-\(name)" }

        static let phoneViewport = [(name: "compact", width: 390, height: 844)]
        static let mobileChat = Surface(group: "mobile", name: "chat", scene: .chat, viewports: phoneViewport)
        static let work = Surface(group: "desktop", name: "work", scene: .work,
                                   viewports: WorkWindowViewport.allCases.map(\.dimensions))
        static let workArea = Surface(group: "desktop", name: "work-area", scene: .workArea,
                                       viewports: [WorkWindowViewport.wide.dimensions])
        static let settings = Surface(group: "desktop", name: "settings", scene: .settings,
                                      viewports: [("window", 960, 620)])
        static func desktop(_ scene: Scene, _ name: String, _ viewport: WorkWindowViewport = .wide) -> Surface {
            Surface(group: "desktop", name: name, scene: scene, viewports: [viewport.dimensions])
        }

        var stage: WorkflowStage? {
            switch scene {
            case .fresh: .fresh
            case .work, .endWorkComplete, .endWorkCompleteFinish, .endWorkCompleteBatch,
                 .endWorkAbandon, .endWorkAbandonChildren, .endWorkAbandonBatch,
                 .workBriefRetirementBlocked, .healthPopoverCleanup, .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr,
                 .themeBanner, .indexAll, .repoScope, .workScope, .nestedScope, .sidebarTriage, .collapsedScope, .workArea,
                 .live, .files, .palette, .paletteAbandon, .shell, .staleShell, .endedShell, .staleTUI, .disconnectedTUI,
                 .disconnectedEndTUI, .replacedTUI, .endedTUI, .takeOverTUI: .live
            case .kickoff, .clean, .workNoticeLeafWaiting: .kickoff
            case .changes, .workflow, .review, .reviewRevert, .staleChanges, .queuedCheckpointTUI: .review
            case .reviewEmpty, .queuedTUI: .live
            case .land: .land
            default: nil
            }
        }

        var checkout: (local: PortfolioFixture.Checkout, peer: PortfolioFixture.Checkout?, foundAt: [String],
                       press: String?, visible: String)? {
            switch scene {
            case .checkoutLocal: (.checkoutMissing, .current, [], "Fix or remove", "Show 1 more")
            case .checkoutPeer: (.current, .checkoutMissing, [], "Locate…", "Move")
            case .checkoutReconnect: (.current, .checkoutMissing, ["/work/studio"], nil, "Reconnect")
            case .checkoutCandidates: (.current, .checkoutMissing, ["/work/app-copy", "/work/studio"], nil, "Reconnect /work/studio")
            case .checkoutShared: (.current, .current, [], "Remove from this Mac", "This card stays in Repositories. Files and Work history stay.")
            case .checkoutLast: (.current, nil, [], "Remove from this Mac", "This card will be set aside. Files and Work history stay.")
            default: nil
            }
        }

        static let refusals = [
            (Scene.refusedContinue, "continue"), (.refusedRetry, "retry"),
            (.refusedAnswer, "answer"), (.cachedAnswer, "cached"),
        ].map { scene, action in
            Surface(group: "desktop", name: "refused-" + action, scene: scene, viewports: [("narrow", 440, 560)])
        }

        static let repositories = [
            Surface(group: "desktop", name: "repositories", scene: .repositories,
                    viewports: [WorkWindowViewport.wide.dimensions, ("narrow", 820, 720)]),
            desktop(.repositoriesEmpty, "repositories-empty"),
            desktop(.checkoutLocal, "repositories-missing"),
            desktop(.checkoutPeer, "repositories-locate"),
            desktop(.checkoutReconnect, "repositories-reconnect"),
            desktop(.checkoutCandidates, "repositories-candidates"),
            desktop(.checkoutShared, "repositories-shared"),
            desktop(.checkoutLast, "repositories-last"),
        ]
        static let portfolio: [Surface] = [
            (Scene.portfolio, "portfolio"), (.allRecords, "portfolio-all-records"),
            (.unread, "portfolio-unread"), (.children, "brief-children"),
        ].map { scene, name in
            Surface(group: "desktop", name: name, scene: scene, viewports: WorkWindowViewport.allCases.map(\.dimensions))
        }
        static let reviewPages = [
            (Scene.reviewHeld, "held"), (.reviewUnread, "unread"), (.reviewReadFailure, "read-failure"),
            (.reviewMissedFiles, "missed-files"), (.reviewRetainedPage, "retained-page"),
            (.reviewRetainedMissedFiles, "retained-missed-files"),
        ].map { scene, state in
            Surface(group: "desktop", name: "work-review-" + state, scene: scene,
                    viewports: [("narrow", 520, 720), ("wide", 1000, 720)])
        }
        static let turnSnapshots = [
            desktop(.unboundTurn, "work-unbound-turn"),
            desktop(.unboundPatch, "work-unbound-patch"),
            desktop(.turnChanges, "work-turn-changes"),
            desktop(.turnWholeFile, "work-turn-whole-file"),
            desktop(.unboundChanges, "work-unbound-changes"),
        ]
        static let companion: [Surface] = [
            desktop(.indexAll, "index-all"),
            desktop(.repoScope, "scope-repository", .narrow),
            desktop(.workScope, "scope-work"),
            desktop(.nestedScope, "scope-nested"),
            desktop(.agents, "work-agents"),
            desktop(.agentsExpanded, "work-agents-expanded"),
            desktop(.collapsedScope, "scope-collapsed", .narrow),
            desktop(.fresh, WorkflowStage.fresh.rawValue),
            desktop(.live, WorkflowStage.live.rawValue),
            desktop(.kickoff, WorkflowStage.kickoff.rawValue),
            desktop(.clean, "stage-3-empty-changes"),
            desktop(.changes, WorkflowStage.review.rawValue),
            desktop(.land, WorkflowStage.land.rawValue),
            desktop(.files, "work-files"),
            Surface(group: "desktop", name: "memory-save", scene: .memorySave, viewports: [("sheet", 620, 560)]),
            Surface(group: "desktop", name: "file-source", scene: .fileSource, viewports: [("narrow", 560, 520)]),
            desktop(.workflow, "work-workflow", .narrow),
            desktop(.overview, "work-overview"),
            desktop(.unboundSession, "work-unbound-session"),
            desktop(.unboundSessionFile, "work-unbound-session-file"),
            desktop(.unboundSessionBrief, "work-unbound-session-brief"),
            desktop(.boundSessionPage, "work-bound-session-unbound-workspace"),
            desktop(.crossBoundSessionPage, "work-cross-bound-session-page"),
            Surface(group: "desktop", name: "work-review", scene: .review,
                    viewports: WorkWindowViewport.allCases.map(\.dimensions)),
            Surface(group: "desktop", name: "work-review-revert", scene: .reviewRevert,
                    viewports: WorkWindowViewport.allCases.map(\.dimensions)),
            desktop(.reviewEmpty, "work-review-empty", .narrow),
            desktop(.reviewUnavailable, "work-review-unavailable", .narrow),
            desktop(.palette, "work-palette"),
            desktop(.paletteAbandon, "work-palette-abandon"),
            desktop(.disambiguated, "work-palette-disambiguated"),
            desktop(.shell, "work-shell"),
            desktop(.queuedTUI, "tui-queued-notes"),
            desktop(.queuedCheckpointTUI, "tui-queued-notes-checkpoint"),
            desktop(.staleTUI, "stale-tui"),
            desktop(.disconnectedTUI, "disconnected-tui"),
            desktop(.takeOverTUI, "take-over-tui", .narrow),
            Surface(group: "desktop", name: "disconnected-end-tui", scene: .disconnectedEndTUI,
                    viewports: WorkWindowViewport.allCases.map(\.dimensions)),
            desktop(.replacedTUI, "replaced-tui"),
            desktop(.endedTUI, "ended-tui"),
            desktop(.staleShell, "stale-shell"),
            desktop(.endedShell, "ended-shell"),
            desktop(.staleChanges, "stale-changes")
        ] + reviewPages + turnSnapshots
        static let cards: [Surface] = [
            (Scene.checkpoint, "checkpoint"), (.pageCard, "page-card"),
            (.pinnedDiff, "pinned-diff"), (.provenance, "provenance"),
        ].flatMap { scene, name in
            [Surface(group: "desktop", name: name, scene: scene, viewports: [("narrow", 520, 720)]),
             Surface(group: "mobile", name: name, scene: scene, viewports: phoneViewport)]
        }
        static let detailed = [
            mobileChat, work, settings,
            Surface(group: "desktop", name: "settings-theme-editor", scene: .themeEditor, viewports: settings.viewports),
            Surface(group: "desktop", name: "settings-theme-editor-errors", scene: .themeEditorErrors, viewports: settings.viewports),
            Surface(group: "desktop", name: "settings-theme-failures", scene: .themeFailures, viewports: settings.viewports),
            desktop(.themeBanner, "theme-banner", .narrow),
            Surface(group: "desktop", name: "theme-problems", scene: .themeProblems, viewports: [("window", 960, 1840)]),
            Surface(group: "desktop", name: "chat-restored-draft", scene: .restoredDraft, viewports: [("narrow", 520, 720)]),
            Surface(group: "desktop", name: "chat-sent-draft", scene: .sentDraft, viewports: [("narrow", 520, 720)])
        ] + portfolio + repositories + refusals + cards + companion
        static let all = detailed + [
            desktop(.queuedTable, "queued-table", .narrow),
            desktop(.queuedWaiting, "queued-waiting"),
            desktop(.queuedFailed, "queued-failed"),
            desktop(.queuedChildren, "queued-children"),
            workArea,
            Surface(group: "desktop", name: "take-over-confirmation", scene: .takeOverSheet, viewports: [("sheet", 480, 160)]),
            Surface(group: "desktop", name: "end-work-complete", scene: .endWorkComplete, viewports: [("sheet", 480, 200)]),
            Surface(group: "desktop", name: "end-work-complete-finish", scene: .endWorkCompleteFinish, viewports: [("sheet", 480, 200)]),
            Surface(group: "desktop", name: "end-work-complete-batch", scene: .endWorkCompleteBatch, viewports: [("sheet", 480, 320)]),
            Surface(group: "desktop", name: "end-work-abandon", scene: .endWorkAbandon, viewports: [("sheet", 480, 180)]),
            Surface(group: "desktop", name: "end-work-abandon-children", scene: .endWorkAbandonChildren, viewports: [("sheet", 480, 240)]),
            Surface(group: "desktop", name: "end-work-abandon-batch", scene: .endWorkAbandonBatch, viewports: [("sheet", 480, 360)]),
            Surface(group: "desktop", name: "sidebar-triage", scene: .sidebarTriage, viewports: [("window", 840, 560)]),
            Surface(group: "desktop", name: "work-brief-retirement-blocked", scene: .workBriefRetirementBlocked, viewports: [("narrow", 840, 560)]),
            Surface(group: "desktop", name: "health-popover-cleanup", scene: .healthPopoverCleanup, viewports: [("popover", 340, 104)]),
            Surface(group: "desktop", name: "work-notice-abandon-retained", scene: .workNoticeAbandonRetained, viewports: [("narrow", 840, 560)]),
            Surface(group: "desktop", name: "work-notice-leaf-waiting", scene: .workNoticeLeafWaiting, viewports: [("narrow", 840, 560)]),
            Surface(group: "desktop", name: "work-notice-parent-pr", scene: .workNoticeParentPr, viewports: [("narrow", 840, 560)]),
            Surface(group: "desktop", name: "work-notice-refusal", scene: .workNoticeRefusal, viewports: [("narrow", 840, 560)]),
            Surface(group: "desktop", name: "routing", scene: .routing, viewports: [("pane", 840, 440)]),
            Surface(group: "desktop", name: "routing-edit", scene: .routingEdit, viewports: [("sheet", 480, 420)]),
            Surface(group: "desktop", name: "routing-failure", scene: .routingFailure, viewports: [("pane", 440, 380)]),
            Surface(group: "desktop", name: "pane-failures", scene: .paneFailures, viewports: [("pane", 440, 560)]),
            Surface(group: "desktop", name: "session-terminal-failure", scene: .sessionTerminalFailure, viewports: [("pane", 640, 620)]),
            Surface(group: "desktop", name: "session-failure", scene: .sessionFailure, viewports: [("pane", 640, 620)]),
            Surface(group: "desktop", name: "shell-close-failure", scene: .shellCloseFailure, viewports: [("pane", 640, 260)]),
            Surface(group: "desktop", name: "file-access", scene: .fileAccess,
                    viewports: [("per-folder", 760, 560), ("granted", 760, 560), ("binary", 760, 560)]),
            Surface(group: "desktop", name: "chat", scene: .chat,
                    viewports: [("narrow", 520, 720), ("wide", 960, 720), ("terminal-prompt", 520, 720)]),
            Surface(group: "desktop", name: "shortcuts", scene: .shortcuts, viewports: [("window", 520, 720)]),
            Surface(group: "desktop", name: "switcher", scene: .picker,
                    viewports: [("popover", 360, 520), ("filter", 360, 520)]),
            Surface(group: "mobile", name: "switcher", scene: .picker, viewports: phoneViewport),
            Surface(group: "mobile", name: "work-list-rows", scene: .workListRows, viewports: phoneViewport)
        ]
    }

    // The serialized suite appends each surface to one manifest in the command's fresh staging directory.
    @Test(.enabled(if: OffscreenSnapshot.outputDirectory != nil), .timeLimit(.minutes(1)), arguments: Surface.all)
    private func captureRequestedSnapshots(surface: Surface) async throws {
        let environment = ProcessInfo.processInfo.environment
        let output = try #require(OffscreenSnapshot.outputDirectory)
        let themes = try OffscreenSnapshot.themes(environment["LOOPFLOW_SNAPSHOT_THEMES"])
        let name = environment["LOOPFLOW_SNAPSHOT_DENSITY"] ?? InterfaceDensity.compact.rawValue
        let density = try #require(InterfaceDensity(rawValue: name), "Choose compact or comfortable, got '\(name)'.")
        let directory = URL(fileURLWithPath: output, isDirectory: true)
        let manifest = directory.appendingPathComponent("manifest.json")
        let previous = FileManager.default.fileExists(atPath: manifest.path)
            ? try JSONDecoder().decode([OffscreenSnapshot].self, from: Data(contentsOf: manifest))
            : []
        try await capture(surface, in: directory, themes: themes, density: density, previous: previous)
    }

    private static let runningAgent = "Implement is running. · Codex · gpt-6.2-sol · Studio Mac"

    @Test func agentsDrawerOpensWaitingWorkWithoutChangingScope() async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        try await WorkWindowSnapshotFixture.use(includePage: false) { fixture in
            try await fixture.seedAgents()
            let window = try #require(fixture.page)
            await fixture.seedTranscripts(in: window)
            let waiting = try #require(window.store.projection.waiting.first)
            let parent = window.canvas
            _ = try await renderMounted(WorkWindowView(window: window), press: "Agents",
                visible: Self.runningAgent, size: WorkWindowViewport.wide.size,
                theme: .dark, density: .compact, alsoVisible: "No verification commands recorded", capture: { host in
                #expect(window.state.agentsExpanded)
                try await host.pressAX("Waiting for review.")
                try await eventually("Agents opens the waiting Work") { window.canvas == .work(waiting.work) }
                let nested = try #require(window.store.projection.agents(under: waiting.work).first)
                try await host.pressAX(Self.runningAgent)
                try await eventually("Open the working child from its parent's Agents drawer") {
                    window.canvas == .work(nested.value.workId)
                }
                #expect(window.scope == nil)
                window.step(.back)
                #expect(window.canvas == .work(waiting.work))
                window.step(.back)
                #expect(window.canvas == parent && window.state.agentsExpanded)
                return try OffscreenSnapshot.bitmap(of: host)
            })
        }
    }

    // Exercise the PNG contract on both layouts without rendering the full catalog in CI.
    @Test(.timeLimit(.minutes(1)), arguments: [Surface.settings, Surface.mobileChat])
    private func writesTwoTimesPNGInEachTheme(surface: Surface) async throws {
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: directory) }

        let themes = try OffscreenSnapshot.themes()
        try await capture(surface, in: directory, themes: themes, density: .compact)
        let manifest = try Data(contentsOf: directory.appendingPathComponent("manifest.json"))
        let snapshots = try JSONDecoder().decode([OffscreenSnapshot].self, from: manifest)
        #expect(snapshots.allSatisfy { $0.density == InterfaceDensity.compact.rawValue })
        let expected = surface.viewports.flatMap { viewport in themes.map { (viewport, $0.name) } }
        #expect(snapshots.map(\.theme) == expected.map(\.1))
        // Review's pane header uses the app palette. The embedded page has its own color scheme.
        let backgroundY = Surface.reviewPages.contains { $0.scene == surface.scene } ? 20 : 1000
        var backgrounds: [String: Set<NSColor>] = [:]
        for (snapshot, (viewport, _)) in zip(snapshots, expected) {
            let png = try Data(contentsOf: directory.appendingPathComponent(snapshot.file))
            #expect(png.starts(with: [137, 80, 78, 71, 13, 10, 26, 10]))
            let bitmap = try #require(NSBitmapImageRep(data: png))
            #expect(bitmap.pixelsWide == viewport.width * 2 && bitmap.pixelsHigh == viewport.height * 2)
            #expect(snapshot.width == bitmap.pixelsWide && snapshot.height == bitmap.pixelsHigh)
            backgrounds[viewport.name, default: []].insert(try #require(bitmap.colorAt(x: 20, y: backgroundY)))
            let colors = Set(stride(from: 0, to: bitmap.pixelsHigh, by: 11).flatMap { y in
                stride(from: 0, to: bitmap.pixelsWide, by: 11).compactMap { bitmap.colorAt(x: $0, y: y) }
            })
            #expect(colors.count > 16)
        }
        #expect(surface.viewports.allSatisfy { backgrounds[$0.name]?.count == themes.count })
    }

    private func capture(_ surface: Surface, in directory: URL, themes: [ThemeDefinition], density: InterfaceDensity,
                         previous: [OffscreenSnapshot] = []) async throws {
        LoopflowDesign.bootstrapLoopflowApp()
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        var snapshots = previous
        let reviewPage = Surface.reviewPages.contains { $0.scene == surface.scene }
        let showsTurn = Surface.turnSnapshots.contains { $0.scene == surface.scene }
        let includePage = reviewPage || showsTurn || surface.stage != nil
            || [.overview, .unboundSession, .unboundSessionFile, .unboundSessionBrief, .boundSessionPage,
                .crossBoundSessionPage, .reviewUnavailable,
                .sessionFailure, .sessionTerminalFailure, .shellCloseFailure].contains(surface.scene)
        let turn = showsTurn ? try Fixtures.reconnectTurn() : nil
        try await WorkWindowSnapshotFixture.use(includePage: includePage, stage: surface.stage,
                                                turnDiffs: turn.map { [$0.interval] } ?? []) { fixture in
            if let checkout = surface.checkout {
                try await fixture.seedCheckouts(local: checkout.local, peer: checkout.peer, foundAt: checkout.foundAt)
            }
            var endWorkSheet: EndWorkSheet?
            switch surface.scene {
            case .repositories, .repositoriesEmpty:
                try await fixture.seedRepositories(empty: surface.scene == .repositoriesEmpty)
            case .portfolio, .allRecords, .unread, .children, .disambiguated,
                 .queuedTable, .queuedWaiting, .queuedFailed, .queuedChildren:
                try await fixture.seedPortfolio(surface.scene)
            case .agents, .agentsExpanded:
                try await fixture.seedAgents()
                fixture.page?.state.agentsExpanded = surface.scene == .agentsExpanded
            case .indexAll:
                try await fixture.seedSidebarUsage()
                fixture.page?.navigate(to: .init(place: .portfolio))
            case .changes, .queuedTUI, .queuedCheckpointTUI:
                try await fixture.seedNotes(surface.scene)
            case .endWorkComplete, .endWorkCompleteFinish, .endWorkCompleteBatch,
                 .endWorkAbandon, .endWorkAbandonChildren, .endWorkAbandonBatch,
                 .workNoticeRefusal, .workNoticeParentPr, .workNoticeLeafWaiting:
                let window = try #require(fixture.page)
                let tree = window.store.projection
                let task = try #require(tree.workID(for: window.canvas))
                let transport = try #require(window.store.transport as? WorkFixtureTransport)
                if surface.scene == .workNoticeLeafWaiting {
                    window.setScope(tree.scopeParent(of: task))
                    window.selectSidebarWork(task, ordered: window.sidebarEntries.map(\.id), extending: false, toggling: true)
                }
                if surface.scene == .workNoticeParentPr || surface.scene == .workNoticeLeafWaiting {
                    await transport.setPR(.open, for: [task])
                } else if surface.scene == .endWorkCompleteFinish {
                    await transport.setPR(.merged, for: tree.children(of: task).map(\.id))
                }
                switch surface.scene {
                case .endWorkAbandon, .endWorkAbandonBatch:
                    let leaf = try #require(tree.catalog.first { $0.work.title == "Retain queued drafts" }?.id)
                    await window.triage(.abandon, works: surface.scene == .endWorkAbandon ? [leaf] : [task, leaf])
                case .endWorkAbandonChildren:
                    await window.triage(.abandon, works: [task])
                case .endWorkCompleteBatch:
                    let connections = try #require(tree.scopeParent(of: task))
                    let history = try #require(tree.catalog.first { $0.work.shortName == "run-history" }?.id)
                    await window.triage(.complete, works: [connections, history])
                default:
                    await window.triage(.complete, works: [task])
                }
                if surface.scene == .workNoticeParentPr {
                    try #require(window.asking == nil)
                    try #require(
                        window.notices.current?.text == "Resume after sleep couldn't be completed: PR #1979 has not merged; merge it or abandon the Task"
                    )
                } else if surface.scene == .workNoticeLeafWaiting {
                    try #require(window.notices.current?.text == "Resume after sleep will complete when PR #1979 merges")
                    try #require(window.sidebarSelection == [task])
                } else if surface.scene == .workNoticeRefusal {
                    await transport.handleTriageWrites { _, _ in
                        throw RegistryQueryError("LOO-14 is still running; stop with `lf work interrupt LOO-14` or use --children rehome:\n  LOO-14 is running: retry the handshake")
                    }
                    await window.answer(try #require(window.asking), with: .abandon)
                } else {
                    endWorkSheet = EndWorkSheet(window: window, question: try #require(window.asking))
                }
            case .workNoticeAbandonRetained, .workBriefRetirementBlocked, .healthPopoverCleanup:
                let window = try #require(fixture.page)
                let transport = try #require(window.store.transport as? WorkFixtureTransport)
                let task = try #require(window.store.projection.catalog.first { $0.work.title == "Retain queued drafts" }?.work)
                let machine = await transport.localMachine()
                let checkout = try await transport.reportRetirement(for: task.id, on: machine, needsPerson: true)
                let sentence = try #require(checkout.retirement?.sentence)
                try await awaitWorkChange { window.store.projection.health.machineCount == 1 }
                await transport.setRetainedAbandon(for: [task.id], sentence: "\(task.displayName) is canceled. \(sentence)")
                await window.triage(.abandon, works: [task.id])
                await window.answer(try #require(window.asking), with: nil)
                try await awaitWorkChange { window.store.projection.work(task.id) == nil }
                let show = try #require(window.notices.event?.action)
                if surface.scene == .workBriefRetirementBlocked {
                    show.perform()
                    window.notices.dismiss()
                }
            case .shellCloseFailure:
                let window = try #require(fixture.page)
                let transport = try #require(window.store.transport as? WorkFixtureTransport)
                let checkout = try #require(window.store.projection.checkouts(for: window.canvas).first)
                window.openShell(in: checkout)
                let dock = try #require(window.shellDock)
                await transport.failShellClose(ServerError(code: "outcome_unknown", failure: .sentence("Inspect the shell before retrying.", machine: "transport: connection lost"), data: .null))
                await dock.close(dock.selected)
            case .overview:
                let window = try #require(fixture.page)
                let repository = try #require(window.store.projection.catalog.first { $0.work.isRepository })
                window.navigate(to: .init(place: .work(repository.id), target: .brief))
            case .unboundSession, .unboundSessionFile, .unboundSessionBrief, .boundSessionPage, .crossBoundSessionPage,
                 .unboundTurn, .unboundPatch, .turnChanges, .turnWholeFile, .unboundChanges:
                let window = try #require(fixture.page)
                let transport = try #require(window.store.transport as? WorkFixtureTransport)
                let session = try #require(window.store.projection.unboundSessions.first)
                let checkout = try #require(window.store.projection.unboundWorkspaces.first { $0.machine == session.machine })
                if surface.scene == .unboundSessionBrief || surface.scene == .crossBoundSessionPage {
                    let owner = try #require(window.companionWork)
                    try await transport.reportWorkspace(checkout.value, on: session.machine, for: owner)
                }
                let place = ViewAddress.Place.session(machineId: session.machine, id: session.value.id)
                if ![.unboundPatch, .turnChanges, .turnWholeFile].contains(surface.scene) {
                    try await transport.setSessionWorkspace(checkout.value.id, for: session.value.id, on: session.machine)
                    try await awaitWorkChange { window.store.projection.session(place)?.value.workspaceId == checkout.value.id }
                }
                if surface.scene == .boundSessionPage || surface.scene == .crossBoundSessionPage {
                    let task = surface.scene == .boundSessionPage ? window.companionWork
                        : window.store.projection.catalog.first { $0.work.shortName == "fixture-4" }?.id
                    let sessionWork = try #require(task)
                    try await transport.bindSession(session.value.id, on: session.machine, to: sessionWork)
                    try await awaitWorkChange { window.store.projection.workID(for: place) == sessionWork }
                }
                let target: ViewAddress.Target = switch surface.scene {
                case .unboundSessionBrief, .unboundTurn, .unboundPatch, .turnChanges, .turnWholeFile, .unboundChanges: .brief
                case .unboundSessionFile: .file(machineId: session.machine, workspace: checkout.value.id,
                                                path: CompanionFixture.path, line: 3, revision: nil)
                default: .files
                }
                window.navigate(to: .init(place: place, target: target))
            case .review, .reviewRevert, .reviewEmpty, .reviewUnavailable:
                try await fixture.seedReview(surface.scene)
            case .repoScope, .workScope, .nestedScope, .sidebarTriage, .collapsedScope:
                let workWindow = try #require(fixture.page)
                let task = try #require(workWindow.store.projection.workID(for: workWindow.canvas))
                let parent = try #require(workWindow.store.projection.scopeParent(of: task))
                switch surface.scene {
                case .repoScope:
                    let repository = try #require(workWindow.store.projection.scopeParent(of: parent))
                    workWindow.setScope(repository)
                case .nestedScope:
                    workWindow.setScope(task)
                default:
                    workWindow.setScope(parent)
                    workWindow.revealChildren(of: task)
                }
                if surface.scene == .sidebarTriage {
                    let ids = workWindow.sidebarEntries.map(\.id)
                    for id in ids.prefix(2) {
                        workWindow.selectSidebarWork(id, ordered: ids, extending: false, toggling: true)
                    }
                }
                workWindow.state.sidebarCollapsed = surface.scene == .collapsedScope
            case .workArea:
                let workWindow = try #require(fixture.page)
                workWindow.navigate(to: .init(place: .portfolio))
                let area = try #require(workWindow.sidebarEntries.first { $0.work.shortName == "connections" })
                workWindow.navigate(to: .init(place: .work(area.id)))
                workWindow.deck.transcripts.reviewQueues[area.id].syncPage(path: "review.html", buildID: "1", state: .null,
                                                              items: ["Keep the connection open"])
            default: break
            }
            let refusal = try fixture.refusedAction(surface.scene)
            let retainedHTML: String? = switch surface.scene {
            case .reviewRetainedPage:
                try RetainedPageFixture.compiled(assetsIn: URL(fileURLWithPath: #filePath)
                    .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
                    .appendingPathComponent("rust/loopflow-definitions/src/builtins/page"))
            case .reviewRetainedMissedFiles: RetainedPageFixture.handwritten
            default: nil
            }
            let peer = reviewPage ? try await PeerReview(fixture, retainedHTML: retainedHTML) : nil
            if surface.scene == .reviewUnread { try await peer?.disconnect() }
            for viewport in surface.viewports {
                let size = NSSize(width: viewport.width, height: viewport.height)
                func save(_ bitmap: NSBitmapImageRep, _ theme: ThemeDefinition) throws {
                    let file = "\(surface.id)-\(viewport.name)-\(OffscreenSnapshot.slug(theme.name)).png"
                    snapshots.append(try OffscreenSnapshot.write(bitmap, file: file, surface: surface.id,
                        group: surface.group, view: surface.scene.rawValue, theme: theme, density: density, in: directory))
                }
                if [.routing, .routingEdit, .routingFailure].contains(surface.scene) {
                    try await routingSnapshots(surface.scene, size: size, themes: themes, density: density, save: save)
                    continue
                }
                if surface.scene == .paneFailures {
                    try await withLiveFixture { window, transport in
                        let panes = try await failedWorkflowAndShell(window, transport)
                        for theme in themes {
                            try await save(renderMounted(panes, press: nil, visible: "rpc: stream reset",
                                size: size, theme: theme, density: density, alsoVisible: "chdir /src/fixture: ENOENT"), theme)
                        }
                    }
                    continue
                }
                if surface.scene == .sessionFailure {
                    try await sessionFailureSnapshots(fixture, size: size, themes: themes, density: density, save: save)
                    continue
                }
                for theme in themes {
                    let bitmap: NSBitmapImageRep
                    if let sheet = endWorkSheet {
                        let childless = surface.scene == .endWorkAbandon
                        let settle = surface.scene == .endWorkCompleteFinish ? "Finish Children" : "Abandon Children"
                        bitmap = try await renderMounted(sheet, press: nil,
                            visible: childless ? "Abandon Work" : sheet.question.preview.moveTitle,
                            size: size, theme: theme, density: density, alsoVisible: childless ? "Cancel" : settle)
                    } else if surface.scene == .takeOverSheet {
                        let cost = try #require(try takeOverReading().takeOverCost)
                        let sheet = TakeOverConfirmationSheet(cost: cost, confirm: {})
                        bitmap = try await renderMounted(sheet, press: nil, visible: "Take over", size: size,
                                                         theme: theme, density: density, alsoVisible: "Cancel")
                    } else if surface.scene == .sessionTerminalFailure {
                        let window = try #require(fixture.page)
                        let transport = try #require(window.store.transport as? WorkFixtureTransport)
                        let message = "relay: dial tcp: refused"
                        let page = try await failedSessionTerminal(window, transport, message: message)
                        bitmap = try await renderMounted(page, press: nil, visible: message, size: size,
                                                         theme: theme, density: density, alsoVisible: "Reattach")
                    } else if let peer {
                        bitmap = try await reviewSnapshot(surface.scene, peer: peer, size: size, theme: theme, density: density)
                    } else if let refusal {
                        bitmap = try await renderMounted(refusal.view.padding(Spacing.md), press: nil,
                                                         visible: refusal.visible, size: size, theme: theme,
                                                         density: density, alsoVisible: "Dismiss")
                    } else if surface.scene == .memorySave {
                        bitmap = try await memorySave(size: size, theme: theme, density: density)
                    } else if surface.scene == .fileSource {
                        let files = WorkspaceAddress(workspace: CompanionFixture.workspace, machine: CompanionFixture.machine)
                        let view = WorkSourceView(line: nil) { maxBytes in
                            try await CompanionFixture.query().workspaceFile(files, path: CompanionFixture.path, maxBytes: maxBytes)
                        }
                        bitmap = try await renderMounted(view.padding(Spacing.md), press: nil, visible: "import Foundation",
                                                         size: size, theme: theme, density: density)
                    } else if let checkout = surface.checkout {
                        let view = RepositoriesWindowView(store: try #require(fixture.repositories),
                                                          settings: .constant(.init()))
                        bitmap = try await renderMounted(view, press: checkout.press, visible: checkout.visible,
                                                         size: size, theme: theme, density: density)
                    } else if let card = try await Fixtures.card(for: surface.scene) {
                        bitmap = try await renderMounted(card.view, press: card.press, visible: card.visible,
                                                         size: size, theme: theme, density: density, alsoVisible: card.alsoVisible)
                    } else if [.settings, .themeEditor, .themeEditorErrors, .themeFailures, .themeProblems, .themeBanner].contains(surface.scene) {
                        bitmap = try await appearanceSnapshot(surface.scene, fixture: fixture, size: size, theme: theme, density: density)
                    } else if surface.scene == .indexAll {
                        let view = WorkWindowView(window: try #require(fixture.page))
                        bitmap = try renderPortfolio(view, row: "loopflow", size: size, theme: theme, density: density)
                    } else if surface.scene == .queuedTable {
                        let view = WorkWindowView(window: try #require(fixture.page))
                        bitmap = try renderPortfolio(view, row: "Waiting · Completion failed", size: size, theme: theme, density: density)
                    } else if [.queuedWaiting, .queuedFailed, .queuedChildren].contains(surface.scene) {
                        let window = try #require(fixture.page)
                        let work = try #require(window.store.projection.workID(for: window.canvas))
                        let children = surface.scene == .queuedChildren
                        let visible = children ? "Children" : try #require(window.store.projection.status(for: work)?.completion?.sentence)
                        bitmap = try await renderMounted(WorkWindowView(window: window), press: nil,
                            visible: visible, size: size, theme: theme, density: density,
                            alsoVisible: children ? nil : "No verification commands recorded")
                    } else if [.portfolio, .allRecords, .unread].contains(surface.scene) {
                        let workWindow = try #require(fixture.page)
                        let view = WorkWindowView(window: workWindow)
                        bitmap = try renderPortfolio(view, row: surface.scene == .portfolio ? "record-run" : "archive 1",
                                                     size: size, theme: theme, density: density)
                    } else if surface.scene == .disambiguated {
                        let workWindow = try #require(fixture.page)
                        WorkAction.search.perform(workWindow)
                        workWindow.switcher.text = "api"
                        bitmap = try await renderMounted(WorkWindowView(window: workWindow),
                            press: nil, visible: "api, north/api", size: size, theme: theme, density: density,
                            alsoVisible: "api, south/api")
                        workWindow.switcher.cancel()
                    } else if let turn {
                        let window = try #require(fixture.page)
                        if surface.scene == .turnWholeFile { window.companion(for: window.canvas).diff.whole = false }
                        await fixture.seedTranscripts(in: window, transcript: turn.transcript)
                        let summary = ChatTurnDiffCard.summary(turn.interval)
                        bitmap = try await renderMounted(WorkWindowView(window: window), press: nil,
                            visible: summary, size: size, theme: theme, density: density, capture: { host in
                                if surface.scene != .unboundTurn {
                                    // The same chat can still be expanded from the previous theme.
                                    if host.axElement(CompanionFixture.path) == nil { try await host.pressAX(summary) }
                                    try await host.waitForAX(CompanionFixture.path)
                                    try await host.waitForAX("Open in Changes")
                                }
                                if [.turnChanges, .turnWholeFile, .unboundChanges].contains(surface.scene) {
                                    try await host.pressAX("Open in Changes")
                                    try await host.waitForAX("before → after")
                                    try await host.waitForAX("+2 −1")
                                    if surface.scene == .unboundChanges {
                                        try await host.waitForAX("Workspace changes")
                                    } else {
                                        #expect(host.axElement("Workspace changes") == nil)
                                        #expect(host.axElement("No Workspace yet") == nil)
                                    }
                                    try await eventually("Companion has loaded the pinned patch") {
                                        host.window?.layoutIfNeeded()
                                        return host.axElement("Whole file")?.value(forKey: "accessibilityEnabled") as? Bool == true
                                    }
                                    if surface.scene == .turnWholeFile {
                                        try await host.pressAX("Whole file")
                                        try await host.waitForAX("Back to diff")
                                        try await host.waitForAX(CompanionFixture.outsideHunk)
                                    } else {
                                        try await host.waitForAX(CompanionFixture.signature)
                                    }
                                }
                                return try OffscreenSnapshot.bitmap(of: host)
                            })
                    } else if [.unboundSessionBrief, .boundSessionPage, .crossBoundSessionPage].contains(surface.scene) {
                        let window = try #require(fixture.page)
                        await fixture.seedTranscripts(in: window, transcript: CompanionFixture.pageTranscript)
                        if surface.scene == .boundSessionPage {
                            bitmap = try await renderMounted(WorkWindowView(window: window), press: "Open full page",
                                visible: "Two viewers", size: size, theme: theme, density: density, capture: capturePage)
                        } else if surface.scene == .crossBoundSessionPage {
                            // All themes share the same queue. A second press would deselect the option.
                            bitmap = try await renderMounted(WorkWindowView(window: window),
                                press: theme.name == themes.first?.name ? "Two viewers" : nil,
                                visible: "Open", size: size, theme: theme, density: density, alsoVisible: "Two viewers")
                        } else {
                            bitmap = try await renderMounted(WorkWindowView(window: window), press: nil,
                                visible: "Two viewers", size: size, theme: theme, density: density, alsoVisible: "Workspace")
                        }
                    } else if [.overview, .unboundSession, .unboundSessionFile].contains(surface.scene) {
                        let window = try #require(fixture.page)
                        await fixture.seedTranscripts(in: window)
                        let companion = switch surface.scene {
                        case .overview: "Review"
                        case .unboundSessionFile: "import Foundation"
                        default: "README.md"
                        }
                        bitmap = try await renderMounted(WorkWindowView(window: window),
                            press: nil, visible: surface.scene == .overview ? "Overview" : "Brief", size: size,
                            theme: theme, density: density, alsoVisible: companion)
                    } else if [.agents, .agentsExpanded, .children].contains(surface.scene) {
                        let workWindow = try #require(fixture.page)
                        await fixture.seedTranscripts(in: workWindow)
                        let visible = switch surface.scene {
                        case .agents: "Agents"
                        case .agentsExpanded: Self.runningAgent
                        default: "All children"
                        }
                        bitmap = try await renderMounted(WorkWindowView(window: workWindow),
                            press: nil, visible: visible, size: size, theme: theme, density: density,
                            alsoVisible: "No verification commands recorded")
                    } else if [.review, .reviewRevert, .reviewEmpty, .reviewUnavailable].contains(surface.scene) {
                        let workWindow = try #require(fixture.page)
                        await fixture.seedTranscripts(in: workWindow)
                        workWindow.state.zoomed = viewport.name == "wide"
                        let page = surface.scene == .review && workWindow.state.zoomed
                        let reverting = surface.scene == .reviewRevert
                        let showsList = surface.scene != .reviewEmpty && (!reverting || workWindow.state.zoomed)
                        let visible: String = switch surface.scene {
                        case .reviewEmpty: "Nothing to review yet"
                        case .reviewUnavailable: "Some pages and PR details may be missing."
                        case .reviewRevert: "Open revert PR"
                        default: "Review pages"
                        }
                        bitmap = try await renderMounted(WorkWindowView(window: workWindow),
                            press: reverting ? "Revert…" : nil, visible: visible, size: size, theme: theme,
                            density: density, alsoVisible: showsList ? "Landed" : nil,
                            capture: page ? capturePage : reverting ? captureRevert : nil)
                    } else if [.queuedTUI, .queuedCheckpointTUI, .staleTUI, .disconnectedTUI, .takeOverTUI,
                               .disconnectedEndTUI, .replacedTUI, .endedTUI, .staleShell, .endedShell,
                               .staleChanges].contains(surface.scene) {
                        bitmap = try await connectionSnapshot(surface.scene, fixture: fixture, size: size, theme: theme, density: density)
                    } else if surface.scene == .healthPopoverCleanup {
                        let window = try #require(fixture.page)
                        bitmap = try OffscreenSnapshot.render(MachineHealthContent(window: window, close: {}),
                                                              size: size, theme: theme, density: density)
                    } else if let stage = surface.stage, surface.scene != .workArea {
                        let workWindow = try #require(fixture.page)
                        await fixture.seedTranscripts(in: workWindow)
                        let visible: String
                        var openPalette: (() -> Void)?
                        let previousTheme = GhosttyManager.shared.theme
                        defer {
                            if surface.scene == .shell { try? GhosttyManager.shared.applyTheme(previousTheme) }
                        }
                        switch surface.scene {
                        case .work, .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr, .workNoticeLeafWaiting,
                             .repoScope, .workScope, .nestedScope, .sidebarTriage, .collapsedScope,
                             .fresh, .live, .kickoff, .land:
                            workWindow.showCompanion(.brief)
                            visible = stage.brief
                        case .workBriefRetirementBlocked:
                            visible = try #require(workWindow.store.projection.workspace(workWindow.canvas)?.value.retirement?.sentence)
                        case .clean: workWindow.showCompanion(.changes); visible = "No changes"
                        case .palette, .paletteAbandon:
                            workWindow.showCompanion(.brief)
                            let abandon = surface.scene == .paletteAbandon
                            openPalette = {
                                WorkAction.search.perform(workWindow)
                                if abandon { workWindow.switcher.text = "abandon" }
                            }
                            visible = abandon ? "Abandon Work…, \(workWindow.store.projection.title(for: workWindow.canvas))" : "Toggle Shell"
                        case .shell:
                            try GhosttyManager.shared.applyTheme(theme)
                            workWindow.showCompanion(.brief)
                            workWindow.companion(for: workWindow.canvas).checkout = workWindow.store.projection.checkouts(for: workWindow.canvas).first
                            if workWindow.shellDock?.isDocked != true { WorkAction.shell.perform(workWindow) }
                            visible = "Workspace shell"
                        case .files: workWindow.showCompanion(.files); visible = "Sources"
                        case .changes: workWindow.showCompanion(.changes); visible = "    return try await connection.handshake()"
                        case .workflow: workWindow.showCompanion(.workflow); visible = "Earlier workflows"
                        default: throw RegistryQueryError("Unknown Companion scene")
                        }
                        let alsoVisible: String? = switch surface.scene {
                        case .changes, .land: stage.question
                        case .sidebarTriage: "Abandon…"
                        case .workNoticeAbandonRetained, .workNoticeRefusal, .workNoticeParentPr, .workNoticeLeafWaiting:
                            try #require(workWindow.notices.event?.text)
                        default: nil
                        }
                        bitmap = try await renderMounted(WorkWindowView(window: workWindow),
                            press: nil, visible: visible, size: size, theme: theme, density: density,
                            openPalette: openPalette, alsoVisible: alsoVisible)
                        if openPalette != nil { workWindow.switcher.cancel() }
                        if surface.scene == .shell { workWindow.toggleShell() }
                    } else {
                        bitmap = try OffscreenSnapshot.render(
                            Fixtures().view(for: surface.scene, viewport: viewport.name, fixture: fixture),
                            size: size, theme: theme, density: density)
                    }
                    try save(bitmap, theme)
                }
            }
        }
        try OffscreenSnapshot.writeManifest(snapshots, in: directory)
    }

    fileprivate struct CardFixture {
        let view: SessionChatView
        let press: String?
        let visible: String
        let alsoVisible: String?
    }

    private func appearanceSnapshot(_ scene: Scene, fixture: WorkWindowSnapshotFixture, size: NSSize,
                                    theme: ThemeDefinition, density: InterfaceDensity) async throws -> NSBitmapImageRep {
        let paths = ThemePaths.temporary(root: fixture.directory.appendingPathComponent(theme.name))
        var declaration = try loadFixture("theme_declaration.json")
        var choice = theme.name
        if scene == .themeBanner || scene == .themeProblems {
            try paths.write("broken", theme: "Latte")
            try paths.write("broken", theme: "Scratch")
            try paths.write(ThemeFile.text(theme), theme: theme.isDark ? "Loopflow Dark" : "Loopflow Light")
            declaration["path"] = "/Users/me/Library/Application Support/Loopflow/Personal Configuration/.lf/config.yaml"
            choice = "light:Latte,dark:Onxy"
        }
        declaration["value"] = choice
        declaration["entries"] = [["path": ["theme"], "value": choice]]
        let location = ServerLocation(startsServer: false) { _ in
            #"{"socket":"/fixture","ready":false,"error":"Connection refused"}"#
        }
        let appearance = AppearanceStore(paths: paths, systemDark: theme.isDark, location: location)
        let data = try JSONSerialization.data(withJSONObject: declaration)
        appearance.apply(try JSONDecoder().decode(ThemeDeclaration.self, from: data))
        if scene == .themeBanner {
            let window = try #require(fixture.page)
            await fixture.seedTranscripts(in: window)
            let view = WorkWindowView(window: window).modifier(AppAppearance(appearance: appearance))
            return try await renderMounted(view, press: nil, visible: "2 theme problems", size: size,
                                           theme: theme, density: density, alsoVisible: "Choose Theme…")
        }
        let settings = SettingsWindow(navigation: .constant(SettingsNavigation(pane: .appearance)),
                                      appearance: appearance, checkout: nil)
        if scene == .themeFailures {
            await appearance.reload()
            await appearance.selectTheme("Nope", notices: NoticeCenter(), manager: nil)
            let guidance = "Loopflow's server isn't running. Open Loopflow, or run lf install server."
            return try await renderMounted(settings, press: nil, visible: guidance, size: size,
                                           theme: theme, density: density, alsoVisible: "No theme named “Nope”.", capture: { host in
                try await host.expectMachineError("Connection refused")
                return try OffscreenSnapshot.bitmap(of: host)
            })
        }
        if scene == .themeEditorErrors {
            appearance.editTheme { palette, terminal in
                terminal.cursorText = terminal.cursor
                palette.diffRemoved = palette.text
            }
            let errors = appearance.draftErrors
            try #require(errors.first?.hasPrefix("Terminal cursor text on cursor ") == true)
            try #require(errors.contains { $0.hasPrefix("App ") })
            return try await renderMounted(settings, press: nil, visible: "Theme cannot be applied", size: size,
                                           theme: theme, density: density, capture: { host in
                try await host.expectMachineError(errors.joined(separator: "\n"))
                return try OffscreenSnapshot.bitmap(of: host)
            })
        }
        if scene == .themeEditor {
            appearance.customize()
            // Accessibility exposes the picker labels before the disclosure finishes opening.
            let editor = settings.transaction {
                $0.disablesAnimations = true
                $0.animation = nil
            }
            return try await renderMounted(editor, press: "Status", visible: "Warning", size: size,
                                           theme: theme, density: density, alsoVisible: "Success")
        }
        return try OffscreenSnapshot.render(settings, size: size, theme: theme, density: density)
    }

    private func renderPortfolio(_ view: WorkWindowView, row: String, size: NSSize, theme: ThemeDefinition,
                                 density: InterfaceDensity) throws -> NSBitmapImageRep {
        // A detached hosting view can capture the header before AppKit lays out the table cells.
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless,
                              backing: .buffered, defer: false)
        let host = OffscreenSnapshot.host(view, size: size, theme: theme, density: density)
        window.contentView = host
        defer { window.contentView = nil }
        window.layoutIfNeeded()
        let bitmap = try OffscreenSnapshot.bitmap(of: host)
        func containsRow(_ view: NSView) -> Bool {
            if let label = view as? NSTextField, label.stringValue == row, !label.visibleRect.isEmpty { return true }
            return view.subviews.contains { containsRow($0) }
        }
        try #require(containsRow(host), "Missing Work row \(row)")
        return bitmap
    }

    private func reviewSnapshot(_ scene: Scene, peer: PeerReview, size: NSSize,
                                theme: ThemeDefinition, density: InterfaceDensity) async throws -> NSBitmapImageRep {
        let wide = size.width >= 720
        if wide, scene == .reviewHeld {
            peer.window.navigate(to: .init(place: peer.window.canvas, target: .review))
        }
        let view = WorkDetailView(window: peer.window, selection: peer.window.canvas, zoomed: wide)
        if scene == .reviewUnread {
            return try await renderMounted(view, press: nil, visible: PageAway.machine(peer.name).empty,
                                           size: size, theme: theme, density: density)
        }
        let bitmap = try await renderMounted(view, press: nil, visible: "Review", size: size,
                                             theme: theme, density: density, capture: { host in
            let web = try await host.waitForReviewPage(title: "Reconnect review")
            if scene == .reviewRetainedPage {
                #expect(try await web.evaluateJavaScript(RetainedPageFixture.readsAsRecord) as? Bool == true)
                return try await capturePage(host)
            }
            if scene == .reviewMissedFiles || scene == .reviewRetainedMissedFiles {
                _ = try await web.evaluateJavaScript(RetainedPageFixture.loadSibling)
                try await host.waitForAX(scene == .reviewRetainedMissedFiles
                    ? "Files beside this page were not kept." : "Files beside this page did not load")
                return try await capturePage(host)
            }
            try await peer.disconnect()
            try await host.waitForAX(peer.notice)
            let banner = "Review unavailable on \(peer.name)"
            if wide { try await host.waitForAX(banner) }
            if scene == .reviewReadFailure {
                try await peer.reconnect(fileFails: true)
                try await host.waitForAX("Offline")
                try await eventually("Review list refreshed") {
                    host.window?.layoutIfNeeded()
                    return host.axElement(banner) == nil
                }
            }
            return try await capturePage(host)
        })
        if scene == .reviewHeld || scene == .reviewReadFailure { try await peer.reconnect() }
        return bitmap
    }

    private func routingSnapshots(_ scene: Scene, size: NSSize, themes: [ThemeDefinition], density: InterfaceDensity,
                                  save: (NSBitmapImageRep, ThemeDefinition) throws -> Void) async throws {
        try await withFixture { window, transport in
            let matrix: WorkRoutingMatrixView
            if scene == .routingFailure {
                matrix = try await failedRouting(window, transport)
            } else {
                let tree = window.store.projection
                let task = try #require(tree.catalog(matching: "record-run").last?.id)
                if scene == .routingEdit {
                    let routes = try await transport.routing(for: task)
                    let route = try #require(routes["concept-review"])
                    let sheet = WorkRoutingEditSheet(window: window, scope: task, skill: "concept-review", route: route) {}
                    for theme in themes {
                        try await save(renderMounted(sheet, press: nil, visible: "Read-only",
                            size: size, theme: theme, density: density,
                            alsoVisible: "A preference here waits behind that pin."), theme)
                    }
                    return
                }
                // The parent has both the shared pin and a spend report.
                let parent = try #require(tree.ancestors(of: task).first)
                matrix = WorkRoutingMatrixView(window: window, work: parent.id)
            }
            let view = matrix.padding(Spacing.lg).transaction { transaction in
                transaction.disablesAnimations = true
                transaction.animation = nil
            }
            let failed = scene == .routingFailure
            for theme in themes {
                try await save(renderMounted(view, press: "Settings & Routing",
                    visible: failed ? "Routing unavailable" : "claude:opus, claude:sonnet, claude:haiku",
                    size: size, theme: theme,
                    density: density, alsoVisible: failed ? "Spend unavailable" : "Top 10 Work items by spend"), theme)
            }
        }
    }

    // Keep the same failed feed and viewer launch mounted while switching themes.
    private func sessionFailureSnapshots(_ fixture: WorkWindowSnapshotFixture, size: NSSize,
                                         themes: [ThemeDefinition], density: InterfaceDensity,
                                         save: (NSBitmapImageRep, ThemeDefinition) throws -> Void) async throws {
        let window = try #require(fixture.page)
        let transport = try #require(window.store.transport as? WorkFixtureTransport)
        let studio = try #require(window.store.machines.first { $0.value.name == "Studio Mac" }?.key)
        let id = "session_work_fixture"
        let selection = ViewAddress.Place.session(machineId: studio, id: id)
        window.navigate(to: .init(place: selection))
        await transport.failViewerLaunch(ServerError(code: "unavailable", failure: .sentence("Ghostty is not installed."), data: .null))
        let page = WorkPage(window: window, selection: selection)
        let (panel, host) = CompanionFixture.mount(
            OffscreenSnapshot.themed(page, size: size, theme: try #require(themes.first), density: density),
            width: size.width, height: size.height)
        defer { panel.contentView = nil }
        try await eventually("session feed opens") {
            panel.layoutIfNeeded()
            return await transport.hasSessionFeed(id, on: studio)
        }
        await transport.finishSessionFeed(id, on: studio, throwing: RegistryQueryError(
            "The Machine closed this Session’s feed.", machine: "transport: stream reset"))
        try await host.waitForAX("Session “Fixture Work 4” unavailable")
        try await host.waitForAX("Retry")
        try await OpenViewerMenu().select(in: host)
        for theme in themes {
            host.appearance = NSAppearance(named: theme.isDark ? .darkAqua : .aqua)
            host.rootView = OffscreenSnapshot.themed(page, size: size, theme: theme, density: density)
            try await host.waitForAX("Ghostty is not installed.")
            try save(OffscreenSnapshot.bitmap(of: host), theme)
        }
    }

    @MainActor private final class OpenViewerMenu: NSObject {
        func select(in host: NSView) async throws {
            let button = try await host.waitForAX("Pane options")
            let show = NSSelectorFromString("accessibilityPerformShowMenu")
            try #require(button.responds(to: show))
            NotificationCenter.default.addObserver(self, selector: #selector(opened),
                                                   name: NSMenu.didBeginTrackingNotification, object: nil)
            defer { NotificationCenter.default.removeObserver(self) }
            button.perform(show)
            try await host.waitForAX("Could not open viewer")
        }

        @objc func opened(_ notification: Notification) {
            guard let menu = notification.object as? NSMenu,
                  let viewers = menu.item(withTitle: "Open in…")?.submenu else { return }
            // Dispatch the real menu action, then leave AppKit nothing to position on a headless screen.
            menu.cancelTrackingWithoutAnimation()
            defer { menu.removeAllItems() }
            viewers.update()
            let index = viewers.indexOfItem(withTitle: "Open in Ghostty")
            if index >= 0 { viewers.performActionForItem(at: index) }
        }
    }

    private func connectionSnapshot(_ scene: Scene, fixture: WorkWindowSnapshotFixture,
                                    size: NSSize, theme: ThemeDefinition, density: InterfaceDensity) async throws -> NSBitmapImageRep {
        let workWindow = try #require(fixture.page)
        await fixture.seedTranscripts(in: workWindow)
        let deck = workWindow.deck
        let transport = try #require(workWindow.store.transport as? WorkFixtureTransport)
        let checkout = try #require(workWindow.store.projection.checkouts(for: workWindow.canvas).first)
        let window = WorkWindowView(window: workWindow)
        let queued = scene == .queuedTUI || scene == .queuedCheckpointTUI
        let line = "    return try await connection.handshake()"
        // Brief repeats the checkpoint question. Only the TUI footer should match it here.
        workWindow.showCompanion(queued || scene == .staleChanges ? .changes : .brief)
        if scene == .staleChanges {
            let state = try #require(workWindow.store.machines[checkout.machine]?.state)
            let bitmap = try await renderMounted(window, press: nil, visible: line,
                                                 size: size, theme: theme, density: density, capture: { host in
                await transport.disconnect(checkout.machine)
                try await host.waitForAX("Changes unavailable")
                try #require(host.axElement(line) != nil)
                return try OffscreenSnapshot.bitmap(of: host)
            })
            await transport.publishState(.live(value: state), to: checkout.machine)
            try await awaitWorkChange { workWindow.store.isLive(checkout.machine) }
            return bitmap
        }

        let manager = GhosttyManager.shared
        _ = NSApplication.shared
        manager.initialize()
        let previous = manager.theme
        try manager.applyTheme(theme)
        defer { try? manager.applyTheme(previous) }
        let exit: (close: ServerConnectionReading.Close?, message: String, action: String?)? = switch scene {
        case .disconnectedTUI: (nil, "Terminal disconnected.", "Reattach")
        case .disconnectedEndTUI: (nil, "Session terminal ended while disconnected; reattach to continue.", "Reattach")
        case .replacedTUI: (.replaced, "Session terminal replaced; reattach by Session.", "Reattach")
        case .endedTUI: (.finished, "Session ended.", nil)
        case .endedShell: (.retired, "Shell ended", "New shell")
        default: nil
        }
        let isTUI = scene != .staleShell && scene != .endedShell
        let output = isTUI ? """
            Checked the reconnect path in Sources/Transport.swift.

            The saved draft stays in the composer until the handshake
            succeeds. A dropped connection leaves the draft intact.

            Running the reconnect tests…
            """ : """
            $ swift test --filter ReconnectTests
            Build complete! (1.28s)
            ✔ Handshake resumes after sleep
            ✔ Failed writes keep the draft
            ✔ 2 tests passed
            """
        let refusal = scene == .takeOverTUI ? try takeOverReading() : nil
        let script: String
        if let refusal {
            let reading = try JSONEncoder().encode(refusal)
            script = statusRelayScript("/bin/cat", reading: String(decoding: reading, as: UTF8.self))
        } else {
            script = fixture.relayScript(output, exits: exit != nil)
        }
        let id: TerminalIdentity
        if isTUI {
            await transport.setSessionScript(script)
            let address = try #require(deck.existingPanes(for: workWindow.canvas)?.focused)
            deck.setMode(.tui, for: address, model: nil)
            workWindow.noteFocus(.terminal(address), on: workWindow.canvas)
            id = .session(address.id, machineId: address.machine)
        } else {
            await transport.setShellScript(script)
            workWindow.companion(for: workWindow.canvas).checkout = checkout
            if workWindow.shellDock?.isDocked != true { WorkAction.shell.perform(workWindow) }
            let dock = try #require(workWindow.shellDock)
            id = dock.terminal(dock.selected)
        }
        let view = deck.surfaces.view(for: id)
        defer { deck.surfaces.release(id) }
        let visible = queued ? line : (isTUI ? "TUI" : "Workspace shell")
        return try await renderMounted(window, press: nil, visible: visible,
                                       size: size, theme: theme, density: density, capture: { host in
            if let refusal {
                // The opener is still waiting, so there's no terminal output to composite.
                try await waitForTerminal(view) {
                    host.layoutSubtreeIfNeeded()
                    return view.connectionLabel.stringValue == refusal.message
                }
                host.layoutSubtreeIfNeeded()
                try #require(!view.connectionBar.isHidden && !view.retryConnection.isHidden)
                try #require(view.retryConnection.title == "Take over…")
                return try OffscreenSnapshot.bitmap(of: host)
            }
            let lastLine = try #require(output.components(separatedBy: "\n").last)
            let relay = try await fixture.connectRelay(to: view, showing: lastLine, timeout: .seconds(5)) {
                host.layoutSubtreeIfNeeded()
            }
            defer { withExtendedLifetime(relay) {} }
            if queued {
                try await host.waitForAX("2 notes ready for your next message")
                let insert = try await host.waitForAX("Insert")
                try #require(insert.value(forKey: "accessibilityEnabled") as? Bool == true)
                let checkpoint = host.axElement(WorkflowStage.review.question)
                try #require((checkpoint != nil) == (scene == .queuedCheckpointTUI))
                try #require(view.connectionBar.isHidden)
                return try composited(await terminalImage(view), over: view, in: host)
            }
            if let exit {
                if scene != .disconnectedTUI {
                    try relay.publish(generation: 2, state: .ended,
                                      message: scene == .endedTUI ? nil : exit.message, close: exit.close)
                }
                try fixture.exitRelay()
                try await waitForTerminal(view) { view.childExited && view.connectionLabel.stringValue == exit.message }
                let action = view.retryConnection.isHidden ? nil : view.retryConnection.title
                try #require(action == exit.action)
            } else {
                try relay.publish(generation: 2, state: .reconnecting, nativeReady: false)
                try await waitForTerminal(view) { view.connectionReading.state == .reconnecting }
            }
            host.layoutSubtreeIfNeeded()
            try #require(!view.connectionBar.isHidden && view.connectionBar.frame.height > 0)
            let image = try await terminalImage(view)
            return try composited(image, over: view, in: host, below: view.connectionBar.frame.height)
        })
    }

    // An occluded window gets no display callbacks. The first IOSurface can
    // still be a solid background after the parser has received the last line.
    private static let renderer = CIContext()

    private func terminalImage(_ view: GhosttyMetalView) async throws -> NSImage {
        let surface = try #require(view.surface)
        ghostty_surface_set_occlusion(surface, true)
        ghostty_surface_refresh(surface)
        var rendered: CGImage?
        try await waitForTerminal(view, timeout: .seconds(5)) {
            ghostty_surface_draw(surface)
            guard let frame = view.layer?.contents as? IOSurface else { return false }
            let pixels = CIImage(ioSurface: IOSurfaceRef(frame))
            guard let image = Self.renderer.createCGImage(pixels, from: pixels.extent) else { return false }
            let bitmap = NSBitmapImageRep(cgImage: image)
            // A partially drawn frame can contain two background shades.
            // Look for text contrast past the cursor column.
            for y in stride(from: 40, to: bitmap.pixelsHigh, by: 3) {
                guard let background = bitmap.colorAt(x: 0, y: y)?.usingColorSpace(.sRGB) else { continue }
                for x in stride(from: 50, to: min(bitmap.pixelsWide, 300), by: 5) {
                    guard let pixel = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB),
                          abs(pixel.brightnessComponent - background.brightnessComponent) > 0.2 else { continue }
                    rendered = image
                    return true
                }
            }
            return false
        }
        return NSImage(cgImage: try #require(rendered), size: view.bounds.size)
    }

    private func memorySave(size: NSSize, theme: ThemeDefinition, density: InterfaceDensity) async throws -> NSBitmapImageRep {
        let guidance = "The request may have gone through. Inspect the affected work before retrying."
        let diagnostic = "database is locked"
        let note = "Check the deployment log before restarting the service."
        let query = RegistryQuery(change: { _, _ in
            throw ServerError(code: "outcome_unknown", failure: .sentence(guidance, machine: diagnostic), data: .null)
        }, subscribeRead: { _ in
            let feed = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            @Sendable func publish(_ entries: String) {
                feed.continuation.yield(.reading(ReadOutput("""
                    {"answers":null,"unavailable":null,"read_at":null,
                     "body":{"selected":"task_probe","entries":[\(entries)],"hub":null,"plan_error":null}}
                    """)))
            }
            publish("")
            return ServerWatch(updates: feed.stream, checkpoint: { _ in
                publish("""
                    {"id":"note","owner":"task_probe","owner_name":"Release checklist","body":"\(note)",
                     "source":"manual","created_at":1,"updated_at":1,"retired_at":null}
                    """)
            }, cancel: { feed.continuation.finish() })
        })
        let view = WorkMemoryView(repository: WorkId("repo_demo"), work: WorkId("task_probe"),
                                  name: "Release checklist", query: query)
            .transaction { $0.disablesAnimations = true }
        return try await renderMounted(view, press: nil, visible: "Add note",
                                       size: size, theme: theme, density: density, capture: { host in
            try await host.submitMemoryNote(note)
            try await host.waitForAX("Note may not have been saved. \(guidance)")
            try await host.waitForAX(diagnostic)
            try await host.waitForAX("Local · Release checklist")
            #expect(host.memoryEditor?.string == note)
            return try OffscreenSnapshot.bitmap(of: host)
        })
    }

    private func renderMounted(_ view: some View, press: String?, visible label: String, size: NSSize, theme: ThemeDefinition,
                               density: InterfaceDensity, openPalette: (() -> Void)? = nil,
                               alsoVisible: String? = nil,
                               capture: (@MainActor (NSView) async throws -> NSBitmapImageRep)? = nil) async throws -> NSBitmapImageRep {
        NSApplication.shared.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        // An unseen window runs SwiftUI's view tasks and exposes the actual disclosure buttons.
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless,
                              backing: .buffered, defer: false)
        let host = OffscreenSnapshot.host(view, size: size, theme: theme, density: density)
        window.contentView = host
        defer { window.contentView = nil }

        if let openPalette {
            try await host.waitForAX("No verification commands recorded")
            openPalette()
        }
        if let press { try await host.pressAX(press) }
        try await host.waitForAX(label)
        if let alsoVisible { try await host.waitForAX(alsoVisible) }
        if let capture { return try await capture(host) }
        return try OffscreenSnapshot.bitmap(of: host)
    }

    private func captureRevert(_ host: NSView) async throws -> NSBitmapImageRep {
        try await host.waitForAX("Offline")
        try await host.waitForAX("Proof-of-work receipts · 1 command")
        return try OffscreenSnapshot.bitmap(of: host)
    }

    private func capturePage(_ host: NSView) async throws -> NSBitmapImageRep {
        let web = try await host.waitForReviewPage(title: "Reconnect review")
        let image = try await web.takeSnapshot(configuration: nil)
        return try composited(image, over: web, in: host)
    }

    // cacheDisplay misses WebKit's remote layer and Ghostty's Metal output.
    private func composited(_ image: NSImage, over view: NSView, in host: NSView, below inset: CGFloat = 0) throws -> NSBitmapImageRep {
        let bitmap = try OffscreenSnapshot.bitmap(of: host)
        var rect = view.convert(view.bounds, to: host)
        if host.isFlipped { rect.origin.y = host.bounds.height - rect.maxY }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: bitmap)
        NSRect(x: rect.minX, y: rect.minY, width: rect.width, height: rect.height - inset).clip()
        image.draw(in: rect)
        return bitmap
    }

    @MainActor
    fileprivate struct Fixtures {
        private static let liveTail = [
            "Test Case 'WorkListRowStatusTests.testWaiting' started.",
            "Checking the waiting reason on the Task row…",
        ]

        @ViewBuilder
        func view(for scene: Scene, viewport: String, fixture: WorkWindowSnapshotFixture) throws -> some View {
            switch scene {
            case .repositories, .repositoriesEmpty:
                RepositoriesWindowView(store: try #require(fixture.repositories),
                                       settings: .constant(.init()))
            case .shellCloseFailure:
                let window = try #require(fixture.page)
                let dock = try #require(window.shellDock)
                WorkShellDockView(window: window, dock: dock, id: dock.selected, focused: true,
                                  visible: true, destinationSwitcher: nil)
            case .workArea:
                WorkWindowView(window: try #require(fixture.page))
            case .chat: try chat(terminalPrompt: viewport == "terminal-prompt")
            case .picker: try picker(withFilter: viewport == "filter")
            case .fileAccess:
                try machines(viewport)
            case .shortcuts: KeyboardShortcutsView()
            case .workListRows: mobileWorkListRows()
            default: EmptyView()
            }
        }

        private func machines(_ viewport: String) throws -> SettingsWindow {
            let readings = try JSONDecoder().decode([FileAccess].self, from: loadFixtureData("contract_file_access.json"))
            let model = ScopedSettingsModel()
            let access = try #require(readings.first { reading in
                switch (viewport, reading.subject, reading.fullDisk) {
                case ("per-folder", .app, .notGranted), ("granted", .app, .granted), ("binary", .binary, _): true
                default: false
                }
            })
            model.fileAccess = .success(access)
            return SettingsWindow(navigation: .constant(SettingsNavigation(pane: .machines)),
                                  appearance: AppearanceStore(paths: .temporary(), systemDark: false),
                                  checkout: nil, personal: model)
        }

        static func reconnectTurn() throws -> (transcript: ChatTranscript, interval: SessionTurnDiff) {
            let chat = WorkflowStage.fresh.transcript
            let turn = try #require(chat.turns.last)
            let interval = try turnDiff(for: #require(turn.key))
            return (ChatTranscript(source: .read, session: chat.session, turns: [turn]), interval)
        }

        private static func turnDiff(for request: ChatItemKey) throws -> SessionTurnDiff {
            let key = try JSONSerialization.jsonObject(with: JSONEncoder().encode(request))
            let intervalData = try JSONSerialization.data(withJSONObject: [
                "before_oid": "before", "after_oid": "after", "recorded_at": 1796507000,
                "files": 1, "added": 2, "removed": 1, "missed_reason": NSNull(), "turn": key,
            ])
            return try JSONDecoder().decode(SessionTurnDiff.self, from: intervalData)
        }

        static func card(for scene: Scene) async throws -> CardFixture? {
            let comments = ReviewComments()
            let model = SessionChatModel(review: comments)
            let conversation = ChatConversation(harness: "pi", agentSessionID: "snapshot-card")
            func item(_ number: Int, _ content: ChatItem.Content) -> ChatItem {
                ChatItem(key: .init(sourceGen: "snapshot", recordLocator: String(number), partOrdinal: 0),
                         content: content)
            }
            let request = item(0, .request(from: .person, body: ChatText("Review the waiting status on the Task row.")))
            func make(_ items: [ChatItem], checkpoint: Checkpoint? = nil, provenance: TranscriptTurnProvenance? = nil,
                      page: WorkspaceFileSnapshot? = nil, interval: SessionTurnDiff? = nil, patch: SessionTurnPatch? = nil,
                      press: String? = nil, visible: String, alsoVisible: String? = nil) -> CardFixture {
                let turn = ChatTurn(key: request.key, conversation: conversation, state: .ended,
                                    items: items, provenance: provenance)
                let session = TranscriptSession(interactive: true, title: "Roadmap review", skill: nil,
                                                endedAt: nil, agent: .piOpus, modelSwitch: nil)
                model.apply(.available(ChatTranscript(source: .read, session: session, turns: [turn])))
                let actions = SessionChatActions(
                    steer: { _, _, _ in throw CancellationError() },
                    loadEarlier: {}, loadMore: { _ in }, retry: {}, openPullRequest: { _ in }, openLink: { _ in },
                    pages: page.map { file in
                        ChatPages(comments: comments, read: { path, maxBytes in
                            #expect(path == file.path && maxBytes == 262_144)
                            return file
                        }, open: { _ in })
                    },
                    readTurnDiffs: interval.map { interval in { [interval] } },
                    readPatch: patch.map { patch in { _, _ in patch } }
                )
                let dock = checkpoint.map { checkpoint in
                    AnyView(CheckpointCard(question: checkpoint.question, detail: "", answer: .init(
                        options: checkpoint.options.map(\.label), select: { _ in }, steer: model.focusComposer
                    )))
                }
                return CardFixture(view: SessionChatView(model: model, actions: actions, composerHeader: dock),
                                   press: press, visible: visible, alsoVisible: alsoVisible)
            }

            let decoder = JSONDecoder()
            switch scene {
            case .restoredDraft, .sentDraft:
                let quote = "The waiting reason is hidden."
                let message = item(1, .message(body: ChatText(quote)))
                let text = "Show the reason beside the Task title."
                let draft = ChatDraft(text: text, attachments: [
                    .quote(text: quote, source: message.key),
                    .shell(command: "git status --short", output: " M WorkListRow.swift", exitCode: 0, truncated: false)
                ])
                let id = "snapshot-draft"
                model.restoreDraft(draft, id: id, confirmed: true)
                if scene == .restoredDraft {
                    #expect(model.composerDraft == draft)
                    return make([request, message], visible: "Jump to quote: \(quote)",
                                alsoVisible: "git status --short · Exit 0")
                }
                let sent = item(2, .request(from: .person, body: ChatText(text)))
                let card = make([request, message, sent], visible: "This draft was already sent.",
                                alsoVisible: "Jump to quote: \(quote)")
                let machine = ContinuityMachine()
                try machine.send(id)
                let controller = SessionContinuityController(model: model, query: machine.query(), session: machine.session,
                    task: machine.route, seat: ContinuitySeat(id: "desktop", device: "Mac"))
                controller.start()
                defer { controller.stop() }
                try await eventually { controller.isAvailable }
                try await controller.flushDraft()
                #expect(model.composerDraft == ChatDraft(attachments: draft.attachments))
                return card

            case .checkpoint:
                let state = try decoder.decode(MachineState.self, from: loadFixtureData("contract_machine_state.json"))
                let existing = try #require(state.works.first?.checkpoints.first)
                var fields = try #require(JSONSerialization.jsonObject(with: JSONEncoder().encode(existing)) as? [String: Any])
                fields["addressee"] = ["kind": "person"]
                fields["answer"] = NSNull()
                fields["question"] = "Continue to ship review?"
                fields["options"] = [["value": "continue", "label": "Continue"]]
                let checkpoint = try decoder.decode(Checkpoint.self, from: JSONSerialization.data(withJSONObject: fields))
                model.draft = "Keep the waiting reason beside the title."
                let message = item(1, .message(body: ChatText("The status is visible beside the Task title.")))
                return make([request, message], checkpoint: checkpoint, visible: "Steer instead")

            case .pageCard:
                let path = ".lf/scratch/explore.html"
                let html = ReviewPageBridge.stamp + """
                    {"path":"\(path)","build_id":"snapshot","controls":[{
                        "kind":"choice","id":"status","label":"Where should the reason appear?",
                        "reference":"\(path) Status: ","options":[
                            {"value":"row","label":"Beside the Task title","reply":"Beside the Task title"},
                            {"value":"pane","label":"In the Task detail","reply":"In the Task detail"}
                        ]
                    }]}
                    </script>
                    """
                let file = WorkspaceFileSnapshot(path: path, content: html, data: nil, state: .text,
                                                 revision: "snapshot", readOnlyReason: nil, sizeBytes: UInt64(html.utf8.count))
                let page = try #require(ReviewPage.read(file))
                comments.syncPage(path: path, buildID: page.buildId, state: .object([:]),
                                  items: ["#1 [Iterate] Task row — keep the reason beside the title"],
                                  composites: [PageComposite(name: "work-list-row-marked.png", data: Data(count: 184_000))])
                comments.select(["row"], for: try #require(page.controls.first), on: page)
                let command = item(1, .tool(name: "exec", effect: .runs, status: .completed,
                    subject: .init(kind: .command, text: "lf page show \(path)"),
                    input: nil, output: nil, duration: nil))
                return make([request, command], page: file, visible: "Open full page")

            case .pinnedDiff:
                let path = "WorkListRow.swift"
                let rawPatch = """
                    diff --git a/\(path) b/\(path)
                    --- a/\(path)
                    +++ b/\(path)
                    @@ -24,2 +24,3 @@
                    -let subtitle = task.status
                    +let subtitle = task.waitingReason
                    +let color = palette.textSecondary
                     Text(subtitle)
                    """
                let patch = SessionTurnPatch(patch: rawPatch, binary: false, truncated: false)
                let interval = try turnDiff(for: request.key)
                let file = try #require(ReviewDiff.parse(rawPatch).files.first)
                comments.select(path: path, side: .old, revision: "before", line: 24, extend: false)
                comments.draft = "Show the waiting reason here."
                comments.pin(in: file)
                comments.insert(as: "review", route: .message) { _ in true }
                comments.confirm("review", at: Date(timeIntervalSince1970: 1796507000))
                comments.select(path: path, side: .new, revision: "after", line: 24, extend: false)
                comments.select(path: path, side: .new, revision: "after", line: 25, extend: true)
                comments.draft = "Keep the existing color when the Task is waiting."
                comments.pin(in: file)
                return make([request], interval: interval, patch: patch,
                            press: ChatTurnDiffCard.summary(interval), visible: "Remove note")

            case .provenance:
                let provenance = TranscriptTurnProvenance.retried(step: "review", reason: "The previous check exited 1.")
                let continued = item(1, .message(body: ChatText("The waiting reason now appears next to the title.")))
                return make([request, continued], provenance: provenance, press: provenance.chatLabel,
                            visible: "review · The previous check exited 1.")

            default:
                return nil
            }
        }

        private func chat(terminalPrompt: Bool) throws -> some View {
            let model = SessionChatModel()
            model.apply(.available(Self.chatTranscript(running: true)))
            model.liveTail = Self.liveTail
            let status = ProgramStatusRecords(seen: true, records: [
                ProgramStatusReport(state: .blocked, id: nil, kind: .permission, progress: nil,
                                    app: nil, title: nil, msg: "Allow the tests to run?")
            ])
            let catalog = try fixtureHarnessCatalog()
            return SessionChatView(model: model, actions: SessionChatActions(
                steer: { _, _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot send") },
                loadEarlier: {}, loadMore: { _ in }, retry: {}, openTerminal: {}, openPullRequest: { _ in }, openLink: { _ in },
                modelSwitcher: (machine: "snapshot-machine", load: { _ in catalog },
                                switchAgent: { _, _ in throw SessionChatModel.SteerRejected("Snapshots cannot switch") })
            ), waitingInTerminal: terminalPrompt ? status.blockedPrompt : nil)
        }

        private func picker(withFilter: Bool) throws -> some View {
            let catalog = try fixtureHarnessCatalog(withFilter: withFilter)
            let session = TranscriptSession(interactive: true, title: "", skill: nil, endedAt: nil,
                                            agent: .piOpus, modelSwitch: .liveModelSwitch)
            return HarnessModelPicker(session: session, busy: false, catalog: .available(catalog), loading: false,
                                      selection: HarnessModelSelection(), close: {}, retry: {}, pick: { _, _ in })
                .padding(Spacing.md)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }

        static func chatTranscript(running: Bool) -> ChatTranscript {
            let conversation = ChatConversation(harness: "agy", agentSessionID: "snapshot-chat")
            func turn(_ offset: Int, state: ChatTurn.State = .ended, _ contents: [ChatItem.Content]) -> ChatTurn {
                let items = contents.enumerated().map { index, content in
                    ChatItem(key: ChatItemKey(sourceGen: "snapshot", recordLocator: String(offset + index), partOrdinal: 0),
                             content: content)
                }
                return ChatTurn(key: items.first?.key, conversation: conversation, state: state, items: items)
            }
            func command(_ text: String, status: ChatItem.ToolStatus = .completed, output: String? = nil) -> ChatItem.Content {
                .tool(name: "run_command", effect: .runs, status: status, subject: .init(kind: .command, text: text),
                      input: nil, output: output.map { ChatText($0) }, duration: nil)
            }
            func read(_ path: String) -> ChatItem.Content {
                .tool(name: "view_file", effect: .reads, status: .completed, subject: .init(kind: .file, text: path),
                      input: nil, output: nil, duration: nil)
            }
            return ChatTranscript(source: .read,
                session: TranscriptSession(interactive: true, title: "Roadmap review", skill: nil, endedAt: nil,
                    agent: .piOpus, modelSwitch: .liveModelSwitch),
                turns: [
                    turn(0, [
                        .request(from: .person, body: ChatText("Where does the roadmap get its Task status?")),
                        .thought(body: ChatText("Trace the status from the roadmap to the sidebar.")),
                        command("git status --short"),
                        .tool(name: "manage_task", effect: .other, status: .completed,
                              input: nil, output: nil, duration: nil),
                        read("swift/Loopflow/Models/Contract/WorkContract.swift"),
                        read("swift/LoopflowMac/Views/WorkNavigator.swift"),
                        .tool(name: "replace_file_content", effect: .edits, status: .completed,
                              subject: .init(kind: .file, text: "docs/surfaces.md"),
                              input: nil, output: nil, duration: nil),
                        .message(body: ChatText("""
                        ### Sidebar rows

                        The [Desktop guide](https://loopflow.studio/docs/surfaces) describes how the sidebar shows a Task’s lifecycle and why it needs attention.

                        ```swift
                        let rows = model.sidebarRows
                        ```
                        """))
                    ]),
                    turn(10, state: running ? .running : .ended, [
                        .request(from: .person, body: ChatText("Check what happens when the Task is waiting.")),
                        .message(body: ChatText("The row shows the waiting reason beside the Task title.")),
                        command("swift test --filter SidebarStatus", status: .failed,
                                output: "No tests matched SidebarStatus."),
                        command("swift test --filter WorkListRowStatusTests", status: running ? .running : .completed)
                    ])
                ])
        }

        private func mobileWorkListRows() -> some View {
            VStack(alignment: .leading, spacing: Spacing.lg) {
                WorkListRow(id: "running", title: "Show why a Task is waiting", identifier: "LOO-1",
                            status: .execution(word: "Working", mark: .hollow, sentence: nil), auto: true)
                WorkListRow(id: "ready", title: "Keep the row's reason on a narrow phone, even when it is long",
                            identifier: "LOO-2", status: .execution(word: "Waiting", mark: .filled(.warning), sentence: nil))
                WorkListRow(id: "unavailable", title: "Open a Task another Machine owns", identifier: "LOO-3",
                            status: .unavailable("Its Machine is unreachable"))
                WorkListRow(id: "failed", title: "Verify the release build", identifier: "LOO-4",
                            status: .execution(word: "Failed", mark: .filled(.failure), sentence: "Gate failed."))
                WorkListRow(id: "idle", title: "Update the setup guide", identifier: "LOO-5", status: nil)
                Divider()
                StateView("No sessions yet", sentence: "Start a conversation to work through this Task.")
            }
            .padding(Spacing.lg)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        }
    }
}

enum WorkWindowViewport: String, CaseIterable {
    case narrow, wide

    var dimensions: (name: String, width: Int, height: Int) {
        switch self {
        case .narrow: (rawValue, 900, 720)
        case .wide: (rawValue, 1440, 900)
        }
    }

    var size: CGSize {
        CGSize(width: dimensions.width, height: dimensions.height)
    }
}

@MainActor
final class WorkWindowSnapshotFixture {
    let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var readers: [Task<Void, Never>] = []
    private(set) var page: WorkWindow?
    private(set) var repositories: RepositoriesStore?
    private let stage: WorkflowStage?
    private let query: RegistryQuery

    private init(stage: WorkflowStage?, turnDiffs: [SessionTurnDiff]) {
        self.stage = stage
        query = CompanionFixture.query(stage: stage, turnDiffs: turnDiffs, subscribeRead: { _ in
            // A mounted snapshot keeps its seeded transcript while the fixture feed stays open.
            let (lines, continuation) = AsyncThrowingStream<ServerSubscriptionUpdate, any Error>.makeStream()
            return ServerWatch(updates: lines, checkpoint: { _ in }, cancel: { continuation.finish() })
        })
    }

    fileprivate func refusedAction(_ scene: OffscreenSnapshotHarnessTests.Scene) throws -> (view: AnyView, visible: String)? {
        let paths: [String]
        switch scene {
        case .refusedContinue, .cachedAnswer: paths = ["/src/studio"]
        case .refusedRetry: paths = ["/src/app-copy", "/src/studio"]
        case .refusedAnswer: paths = []
        default: return nil
        }
        let sample = try PortfolioFixture(largeCatalog: false, stoppedRun: scene == .refusedRetry ? .failed : .interrupted,
                                          studioCheckout: .checkoutMissing, foundAt: paths)
        var snapshot = sample.snapshot
        // A working peer would outrank the interrupted Run in Waiting.
        snapshot.machines.removeValue(forKey: "travel")
        if scene == .cachedAnswer { snapshot.machines["desk"]?.stateReach = .cached }
        let work = WorkStore(transport: try WorkFixtureTransport(), directory: directory, snapshot: snapshot, localMachineId: "desk")
        let repository = try #require(sample.list.works.first { $0.shortName == "studio" }).id
        let error = missingCheckout(on: "desk", repository: repository)
        let store = RepositoriesStore(work: work)
        if scene == .refusedContinue || scene == .refusedRetry {
            let stopped = try #require(work.projection.attention(in: repository, expanded: nil).stopped.first)
            try #require(work.refusals.take(error, for: stopped.value.workId))
            return (AnyView(RepositoryWaiting(store: store, repository: repository)), "Reconnect /src/studio")
        }
        let stop = try #require(snapshot.machines["desk"]?.state?.works.flatMap { $0.waitingStops(on: "desk") }.first)
        work.openRepositoriesWindow = {}
        try #require(work.refusals.take(error, for: stop.work))
        let dock = WorkCheckpointDock(store: work, notices: store.notices, stop: stop, focusRequest: nil, steer: {})
        return (AnyView(dock), paths.isEmpty ? "Open Repositories" : "Reconnect /src/studio")
    }

    fileprivate func seedCheckouts(local: PortfolioFixture.Checkout, peer: PortfolioFixture.Checkout?,
                                   foundAt: [String]) async throws {
        let transport = try WorkFixtureTransport()
        let desk = await transport.localMachine()
        let snapshot = try PortfolioFixture.checkouts(local: local, peer: peer, desk: desk, foundAt: foundAt)
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: desk)
        let store = RepositoriesStore(work: work)
        repositories = store
        let studio = try #require(snapshot.work?.works.first { $0.shortName == "studio" })
        let usage = try Self.repositoryUsage([studio.id.rawValue])
        var fields = try loadFixture("repositories.json")
        fields["repos"] = [["path": "/src/app", "explicitly_added": true, "error": NSNull()] as [String: Any]]
        let selection = try JSONDecoder().decode(Repositories.self, from: JSONSerialization.data(withJSONObject: fields))
        await transport.reportUsage(usage, repositories: selection)
        await store.refresh()
        let seat = try #require(store.stage(usage).seats.first)
        try #require(seat.id == studio.id)
        store.settings = RepositorySettings(seat, transport: transport)
        await store.settings?.load()
    }

    func seedAgents() async throws {
        let transport = try WorkFixtureTransport(lowDisk: false, providerLimited: false, workCount: 6, nestedTail: true)
        let local = await transport.localMachine()
        let snapshot = await transport.snapshot()
        let parent = try #require(snapshot.work?.works.first { $0.shortName == "delivery" })
        let session = try #require(snapshot.machines[local]?.state?.unboundSessions.first)
        try await transport.bindSession(session.id, on: local, to: parent.id)
        try seedWorkCache(await transport.snapshot(), in: directory)
        page = try await open(transport, places: [.portfolio, .work(parent.id)], failure: nil)
        try await seedSidebarUsage()
    }

    func seedSidebarUsage() async throws {
        let window = try #require(page)
        let transport = try #require(window.store.transport as? WorkFixtureTransport)
        let ids = window.sidebarEntries.filter(\.work.isRepository).map(\.id.rawValue)
        await transport.reportUsage(try Self.repositoryUsage(ids))
        await window.store.refreshRepositoryUsage()
    }

    fileprivate func seedRepositories(empty: Bool) async throws {
        let transport = try WorkFixtureTransport(workCount: 4)
        let local = await transport.localMachine()
        let sample = try PortfolioFixture(largeCatalog: false, deskId: local, stoppedRun: .failed, studioCheckout: .current)
        let root = try #require(sample.list.works.first { $0.shortName == "studio" })
        let snapshot: DesktopSnapshotCache.Snapshot = empty
            ? .init(work: WorkList(works: [], routes: [:], revisions: sample.list.revisions), machines: [:])
            : sample.snapshot
        let work = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: local)
        let store = RepositoriesStore(work: work)
        repositories = store

        var folder = try loadFixture("repositories.json")
        folder["mode"] = "folder"
        folder["repos"] = empty ? [] : ["/src/app", "/src/api", "/src/docs"].map {
            ["path": $0, "explicitly_added": false, "error": NSNull()] as [String: Any]
        }
        let selection = try JSONDecoder().decode(Repositories.self, from: JSONSerialization.data(withJSONObject: folder))
        let ids = empty ? [] : [root.id.rawValue, "repo_101", "repo_one", "repo_102"]
        let usage = try Self.repositoryUsage(ids)
        await transport.reportUsage(usage, repositories: selection)
        await store.refresh()
        let stage = store.stage(usage)
        if empty {
            try #require(stage.seats.isEmpty)
            return
        }
        let seat = try #require(stage.seats.first)
        try #require(seat.id == root.id && seat.checkout == "/src/app")
        _ = try await transport.setSetting(local, for: "machine.tasks", in: seat.id)
        store.settings = RepositorySettings(seat, transport: transport)
        await store.settings?.load()
        let (waiting, _) = work.projection.attention(in: seat.id, expanded: nil)
        let replies = waiting.compactMap { item -> WaitingStop.ID? in
            if case .stop(let stop) = item { return stop.id }
            return nil
        }
        store.expandedReply = try #require(replies.first)
    }

    // Roll up the same 30 days of hourly turns at each scale.
    private static func repositoryUsage(_ ids: [String]) throws -> RepositoryUsageSeries {
        typealias Fields = [String: Any]
        var payload = try loadFixture("contract_repository_usage.json")
        let end = try #require(payload["as_of"] as? Int)
        let pattern = [3, 5, 9, 14, 8, 2, 0, 0, 0, 1, 4, 2, 0, 6, 9, 12, 7, 4, 2, 8, 6, 3, 1, 2]
        let gaps = try #require(payload["unattributed"] as? Fields)
        let empty = try #require((gaps["hours_24"] as? Fields)?["totals"] as? Fields)
        func totals(_ turns: Int) -> Fields {
            if turns == 0 { return empty }
            return ["turns": turns, "metered_turns": turns, "priced_turns": 0, "cost_usd": NSNull(),
                    "cached_input_tokens": turns * 920_000, "uncached_input_tokens": turns * 48_000,
                    "output_tokens": turns * 16_000]
        }
        func row(_ seed: Int, _ id: String) throws -> Fields {
            let hourly = (0..<720).map { hour in
                let day = hour / 24
                let weight = (day * 7 + seed * 13) % 17
                return pattern[(hour + seed * 5) % 24] * weight / (seed * 6 + 2)
            }
            func scale(_ count: Int, _ hours: Int) -> Fields {
                let visible = hourly.suffix(count * hours)
                let buckets = stride(from: visible.startIndex, to: visible.endIndex, by: hours).map { start in
                    var bucket = totals(visible[start..<(start + hours)].reduce(0, +))
                    bucket["start"] = end - (hourly.count - start) * 3600
                    return bucket
                }
                return ["bucket_seconds": hours * 3600, "buckets": buckets, "totals": totals(visible.reduce(0, +))]
            }
            let last = try #require(hourly.lastIndex { $0 > 0 })
            let series = ["hours_24": scale(24, 1), "days_7": scale(28, 6), "days_30": scale(30, 24)]
            return ["repository_id": id, "series": series, "last_activity_at": end - (hourly.count - last) * 3600]
        }
        payload["as_of"] = end - 1
        payload["repositories"] = try ids.enumerated().map { try row($0.offset, $0.element) }
        if ids.isEmpty { payload["machines"] = [] }
        return try JSONDecoder().decode(RepositoryUsageSeries.self, from: JSONSerialization.data(withJSONObject: payload))
    }

    fileprivate func seedPortfolio(_ scene: OffscreenSnapshotHarnessTests.Scene) async throws {
        let transport = try WorkFixtureTransport(workCount: 4)
        let local = await transport.localMachine()
        let queued = [.queuedTable, .queuedWaiting, .queuedFailed, .queuedChildren].contains(scene)
        let sample = try PortfolioFixture(attended: scene == .portfolio, conductor: scene == .children,
                                          largeCatalog: false, deskId: local, queued: queued)
        var snapshot = sample.snapshot
        if scene == .unread {
            snapshot.setAside = .unknown(sentence: "No reading from Away (unreachable: Offline)")
        }
        let workWindow = WorkStore(transport: transport, directory: directory, snapshot: snapshot, localMachineId: local)
            .fixtureWindow(query: query)
        if queued {
            await transport.seedDetails(for: sample.list)
            let parent = WorkId("release")
            workWindow.setScope(parent)
            if scene != .queuedTable {
                let id = scene == .queuedChildren ? parent : WorkId(scene == .queuedFailed ? "cli" : "docs")
                workWindow.navigate(to: .init(place: .work(id), target: .brief))
            }
            try #require(workWindow.notices.current == nil)
        }
        if scene == .allRecords { workWindow.state.portfolioRecords = .allRecords }
        if scene == .children {
            let area = try #require(sample.list.works.first { $0.shortName == "delivery" })
            workWindow.navigate(to: .init(place: .work(area.id), target: .brief))
        }
        page = workWindow
    }

    fileprivate func seedReview(_ scene: OffscreenSnapshotHarnessTests.Scene) async throws {
        typealias Fields = WorkflowStage.Fields
        let workWindow = try #require(page)
        let store = workWindow.store
        let transport = try #require(store.transport as? WorkFixtureTransport)
        let sample = try WorkFixtureTransport.reviewWindow { fields in
            fields["landed_next"] = NSNull()
            if scene == .reviewUnavailable { return }
            var row = try #require((fields["landed"] as? [Fields])?.first)
            row["title"] = "Retain queued drafts"
            row["body"] = NSNull()
            row["brief"] = "Keep unsent drafts across reconnects."
            var page = try #require((fields["pages"] as? [Fields])?.first)
            page["title"] = "Reconnect review"
            page["work_title"] = "Resume after sleep"
            page["workspace_branch"] = "resume-after-sleep"
            var link = try #require((fields["follow_ups"] as? [Fields])?.first)
            link["title"] = page["work_title"]
            fields["pages"] = [page]
            fields["landed"] = [WorkFixtureTransport.openMerge(from: row), row]
            fields["follow_ups"] = [link]
        }
        let row = try #require(sample.landed.first { !$0.open })
        let wave = try #require(row.parentId)
        let local = try #require(store.localMachineId)
        let empty = try WorkFixtureTransport.reviewWindow { fields in
            fields = ["pages": [], "landed": [], "follow_ups": [], "landed_next": NSNull()]
        }
        await transport.onReview { _, _, machine in
            if scene == .reviewUnavailable && machine != local { throw RegistryQueryError("Offline") }
            return scene == .reviewEmpty ? empty : sample
        }
        if scene == .review {
            let page = try #require(sample.pages.first)
            workWindow.deck.transcripts.reviewQueues[page.workId].syncPage(
                path: page.path, buildID: "1", state: .object([:]), items: ["Check retry", "Keep the draft"])
        }
        if scene == .reviewRevert {
            let task = try #require(sample.pages.first?.workId)
            let proof = try await transport.workProof(task, on: local)
            await transport.setWorkProof(proof, for: row.workId)
        }
        let target: ViewAddress.Target = scene == .reviewRevert ? .landed(work: row.workId) : .review
        workWindow.navigate(to: .init(place: .work(wave), target: target))
    }

    private func seed(lowDisk: Bool,
                      workListFailure: String?) async throws {
        if let stage {
            let transport = try WorkFixtureTransport(stage: stage)
            let snapshot = await transport.snapshot()
            try seedWorkCache(snapshot, in: directory)
            let lineage = try #require(snapshot.work?.works.prefix(4))
            let workWindow = try await open(transport, places: [.portfolio] + lineage.dropFirst().map { .work($0.id) }, failure: nil)
            try #require(workWindow.store.projection.health.machineCount == 0)
            page = workWindow
            _ = workWindow.deck.panes(for: workWindow.canvas, sessions: workWindow.store.projection.chatSessions(for: workWindow.canvas))
            return
        }
        let transport = try WorkFixtureTransport(lowDisk: lowDisk, workListFailure: workListFailure, providerLimited: false)
        let seed = await transport.snapshot()
        let delivery = try #require(seed.work?.works.first { $0.title == "Delivery" })
        let task = try #require(seed.work?.works.first { $0.parentId == delivery.id })
        let working = try #require(seed.machines.values.lazy.flatMap { $0.state?.works ?? [] }
            .first { $0.status == .working })
        for work in [delivery.id, task.id, working.workId] {
            let machine = try #require(seed.work?.routes[work])
            _ = try await transport.attendWork(work, attended: true, on: machine, requestID: UUID().uuidString)
        }
        try seedWorkCache(await transport.snapshot(), in: directory)
        let workWindow = try await open(transport, places: [.portfolio, .work(delivery.id), .work(task.id)], failure: workListFailure)
        page = workWindow
        _ = workWindow.deck.panes(for: workWindow.canvas, sessions: workWindow.store.projection.chatSessions(for: workWindow.canvas))
        await seedTranscripts(in: workWindow)
    }

    fileprivate func seedNotes(_ scene: OffscreenSnapshotHarnessTests.Scene) async throws {
        let window = try #require(page)
        let projection = window.store.projection
        let work = try #require(projection.workID(for: window.canvas))
        let deck = window.deck
        let comments = deck.transcripts.reviewQueues[work]
        let files = try #require(projection.checkouts(for: window.canvas).first)
        let snapshot = try await deck.query.workspaceDiff(files, path: CompanionFixture.path)
        let patch = CompanionPatch(patch: snapshot.patch, binary: snapshot.binary, truncated: snapshot.truncated,
                                   before: snapshot.baseCommit, afterRevision: snapshot.headCommit, path: CompanionFixture.path)
        let file = try #require(patch.file)
        comments.selection = ReviewSelection(path: file.path, side: .new, revision: patch.after, first: 4, last: 5)
        comments.draft = "Keep the handshake on reconnect."
        comments.pin(in: file)
        if scene != .changes {
            comments.syncPage(path: "review.html", buildID: "1", state: .null, items: ["Keep the draft"])
            return
        }
        await seedTranscripts(in: window)
        let session = try #require(projection.chatSessions(for: window.canvas).first)
        let presentation = deck.presentation(for: session, reading: nil, in: projection)
        let chat = try #require(presentation?.transcript?.model)
        await chat.submit { _, _, _ in .init(steerID: "steer_reconnect", sentence: "Saved") }
        try #require(comments.sent.count == 1)
    }

    private var relayPath: URL { directory.appendingPathComponent("socket") }

    func relayScript(_ output: String, exits: Bool = true) -> String {
        let path = shellEscape(relayPath.path)
        let wait = exits ? "while [ -e \(path) ]; do sleep 0.02; done" : "exec /bin/cat"
        return """
            printf '%s' "$LF_SERVER_STATUS" > \(path)
            printf '\\n\\n%s\\n' \(shellEscape(output))
            \(wait)
            """
    }

    func connectRelay(to view: GhosttyMetalView, showing line: String, timeout: Duration = .seconds(20),
                      layout: () -> Void) async throws -> ServerConnectionTests.Relay {
        try await waitForTerminal(view, timeout: timeout) {
            layout()
            return terminalViewport(view).contains(line)
        }
        let relay = try ServerConnectionTests.Relay(path: String(contentsOf: relayPath, encoding: .utf8))
        try relay.publish(generation: 1, state: .connected)
        try await waitForTerminal(view) { view.connectionAcceptsInput }
        return relay
    }

    func exitRelay() throws {
        try FileManager.default.removeItem(at: relayPath)
    }

    // Unmounting the last host marks cached transcripts stale. Each capture
    // starts with the same fresh reading, independent of theme or scene order.
    func seedTranscripts(in workWindow: WorkWindow, transcript: ChatTranscript? = nil) async {
        // The detached view samples Session panes before their SwiftUI tasks run.
        let deck = workWindow.deck
        let projection = workWindow.store.projection
        let transcript = transcript ?? stage?.transcript ?? OffscreenSnapshotHarnessTests.Fixtures.chatTranscript(running: false)
        for address in projection.retainedSessions {
            let key = deck.transcriptKey(for: address, in: projection)
            await deck.transcripts.open(key, query: deck.query).model.apply(.available(transcript))
        }
    }

    private func open(_ transport: WorkFixtureTransport, places: [ViewAddress.Place], failure: String?) async throws -> WorkWindow {
        let workWindow = WorkStore(transport: transport, directory: directory)
            .fixtureWindow(query: query)
        for place in places { workWindow.navigate(to: .init(place: place)) }
        readers.append(Task { await workWindow.store.observe() })
        try await awaitWorkChange {
            workWindow.store.localMachineId != nil && workWindow.store.machines.count == (self.stage == nil ? 2 : 1)
                && workWindow.store.machines.keys.allSatisfy(workWindow.store.isLive) && workWindow.store.workListError?.line == failure
        }
        for position in workWindow.store.projection.reportedRunPositions {
            await workWindow.store.readRun(at: position)
        }
        return workWindow
    }

    static func use(includePage: Bool = true,
                    lowDisk: Bool = false, workListFailure: String? = nil,
                    stage: WorkflowStage? = nil, turnDiffs: [SessionTurnDiff] = [],
                    _ body: (WorkWindowSnapshotFixture) async throws -> Void) async throws {
        let fixture = Self(stage: stage, turnDiffs: turnDiffs)
        do {
            if includePage { try await fixture.seed(lowDisk: lowDisk, workListFailure: workListFailure) }
            try await body(fixture)
        } catch {
            await fixture.close()
            throw error
        }
        await fixture.close()
    }

    private func close() async {
        for reader in readers { reader.cancel() }
        for reader in readers { await reader.value }
        await page?.store.preferences.flush()
        try? FileManager.default.removeItem(at: directory)
    }
}
#endif
