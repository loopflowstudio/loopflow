#if os(macOS)
import AppKit
import SwiftUI
import LoopflowDesign
import Testing
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct SteerLiveQATests {
    @Test func captureLiveReplyLoss() async throws {
        let env = ProcessInfo.processInfo.environment
        let root = try #require(env["QA_ROOT"])
        setenv("LF_HOME", root + "/caller/lf", 1)
        setenv("LF_BIN", root + "/bin/lf", 1)
        LoopflowDesign.bootstrapLoopflowApp()
        NSApplication.shared.accessibilitySetValue(true, forAttribute: NSAccessibility.Attribute(rawValue: "AXEnhancedUserInterface"))
        let dir = URL(fileURLWithPath: try #require(env["QA_CAPTURE"]))
        let location = ServerLocation(startsServer: false) { _ in try String(contentsOfFile: root + "/status", encoding: .utf8) }
        let store = WorkStore(transport: LiveWorkTransport(location: location), directory: URL(fileURLWithPath: root + "/desktop"))
        let observation = Task { await store.observe() }
        defer { observation.cancel() }
        let work = WorkId(try #require(env["QA_TASK"]))
        try await awaitWorkChange { store.projection.work(work) != nil }
        let composer = store.composer(for: .work(work))
        let view = WorkSessionComposerView(store: store, selection: .work(work))
        let size = NSSize(width: 620, height: 114)
        let window = NSWindow(contentRect: NSRect(origin: .zero, size: size), styleMask: .borderless, backing: .buffered, defer: false)
        let host = OffscreenSnapshot.host(view, size: size, theme: try OffscreenSnapshot.themes()[0], density: .compact)
        window.contentView = host
        defer { window.contentView = nil }
        try await host.waitForAX("Queue")
        try await host.pressAX("Queue")
        try await store.stageDrop(.text("Check the second case"), onto: work)
        let send = Task { await composer.submit(to: store, delivery: .afterTurn) }
        try await awaitWorkChange { composer.busy }
        try await store.stageDrop(.text("Next, check the third case"), onto: work)
        await send.value
        guard case let .unconfirmed(text) = composer.receipt else {
            print("Unexpected",String(describing: composer.receipt),String(describing: store.notices.current?.text))
            Issue.record("Didn't see loss")
            return
        }
        print("Unconfirmed", text, "draft", composer.draft)
        #expect(text == "Check the second case")
        #expect(composer.draft == "Next, check the third case")
        var shots = [OffscreenSnapshot]()
        for theme in try OffscreenSnapshot.themes() {
            let bitmap = try OffscreenSnapshot.render(view, size: size, theme: theme, density: .compact)
            shots.append(try OffscreenSnapshot.write(bitmap, file: OffscreenSnapshot.slug(theme.name) + ".png", surface: "composer", group: "desktop", view: "WorkSessionComposerView", theme: theme, density: .compact, in: dir))
        }
        try OffscreenSnapshot.writeManifest(shots, in: dir)
    }
}
#endif
