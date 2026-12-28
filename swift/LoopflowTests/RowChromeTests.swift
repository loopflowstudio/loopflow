#if os(macOS)
import AppKit
import LoopflowDesign
import SwiftUI
import Testing

@MainActor
struct RowChromeTests {
    @Test(arguments: InterfaceDensity.allCases)
    func emptyMetadataKeepsSingleLineHeight(_ density: InterfaceDensity) {
        let row = RowChrome(select: {}) {
            RowLabel("Search", subtitle: "", trailing: { Keycap("⌘K") })
        }
        let host = NSHostingView(rootView: row.environment(\.interfaceDensity, density).frame(width: 240))
        #expect(host.fittingSize.height == density.rowHeight)
    }

    @Test func clicksReachOnlyTheirTarget() throws {
        var actions: [String] = []
        let row = WorkRow("Release notes", depth: 0, expanded: false, selected: true,
                          select: { actions.append("select") }, disclose: { actions.append("disclose") }) {
            StatusDot(.hollow)
        } facts: {
            EmptyView()
        } actions: { _ in
            Toggle("Mobile access", isOn: Binding(get: { false }, set: { _ in actions.append("toggle") }))
                .toggleStyle(LoopflowToggleStyle())
                .labelsHidden()
            RexIconButton("bell", "Muted") { actions.append("muted") }.disabled(true)
            RexIconButton("checkmark", "Complete") { actions.append("complete") }
        }
        let (window, host) = CompanionFixture.mount(row, width: 240, height: 32)
        defer {
            window.orderOut(nil)
            window.contentView = nil
        }
        // NSHostingView needs an ordered window even without WindowServer.
        window.orderBack(nil)
        window.layoutIfNeeded()

        func checkClick(_ x: CGFloat, _ expected: [String], right: Bool = false) throws {
            actions.removeAll()
            let point = host.convert(NSPoint(x: x, y: host.bounds.midY), to: nil)
            let events: [NSEvent.EventType] = right ? [.rightMouseDown, .rightMouseUp] : [.leftMouseDown, .leftMouseUp]
            for type in events {
                let event = try #require(NSEvent.mouseEvent(
                    with: type, location: point, modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 1, clickCount: 1, pressure: 1
                ))
                window.sendEvent(event)
            }
            #expect(actions == expected, "x = \(x)")
        }

        // Gutters, status dot, gaps and primary label across the 240 pt row.
        for x: CGFloat in [2, 28, 34, 100, 150, 210, 238] { try checkClick(x, ["select"]) }
        for x: CGFloat in [185, 196, 207] { try checkClick(x, []) } // Disabled bell spans 184–208.
        try checkClick(12, ["disclose"])
        try checkClick(166, ["toggle"])
        try checkClick(224, ["complete"])
        try checkClick(2, [], right: true)
    }

    @Test(arguments: [220, 500] as [CGFloat])
    func agentRowAnnouncesOnce(_ width: CGFloat) async throws {
        var selections = 0
        let row = AgentRow("Release notes", mark: .filled(.warning), sentence: "Waiting for review.",
                           harness: "Claude", machine: "Studio Mac") { selections += 1 }
        let (window, host) = CompanionFixture.mount(row, width: width, height: 32)
        defer { window.contentView = nil }

        let button = try await host.waitForAX("Release notes")
        let details = "Waiting for review. · Claude · Studio Mac"
        #expect(host.accessibilityChildren()?.count == 1)
        #expect(button.value(forKey: "accessibilityRole") as? String == "AXButton")
        #expect(button.value(forKey: "accessibilityValue") as? String == details)
        #expect(button.value(forKey: "accessibilityHelp") as? String == "Release notes · \(details)")
        #expect((button.value(forKey: "accessibilityChildren") as? [Any] ?? []).isEmpty)
        try await host.pressAX("Release notes")
        #expect(selections == 1)
    }

    @Test func primaryButtonAndActionsKeepIndependentNamesAndPresses() async throws {
        var selected = false
        var completed = false
        let rows = VStack {
            RowChrome(select: { selected = true }) {
                RowLabel("Keep run history", subtitle: "Merged yesterday")
            } actions: { _ in
                RexIconButton("checkmark", "Complete") { completed = true }
            }
            RowChrome(selected: true, select: {}) {
                RowLabel("Mobile", subtitle: "This Mac")
                    .accessibilityHint("Ready to connect")
            } actions: { _ in
                Toggle("Mobile access", isOn: .constant(true))
                    .toggleStyle(LoopflowToggleStyle())
                    .labelsHidden()
            }
        }
        let (window, host) = CompanionFixture.mount(rows)
        defer { window.contentView = nil }

        let landing = try await host.waitForAX("Keep run history")
        #expect(landing.value(forKey: "accessibilityValue") as? String == "Merged yesterday")
        try await host.pressAX("Complete")
        #expect(completed)
        #expect(!selected)
        try await host.pressAX("Keep run history")
        #expect(selected)

        let mobile = try await host.waitForAX("Mobile")
        #expect(mobile.value(forKey: "accessibilityHelp") as? String == "Ready to connect")
        let toggle = try await host.waitForAX("Mobile access")
        #expect(toggle.value(forKey: "accessibilityRole") as? String == "AXCheckBox")
    }
}
#endif
