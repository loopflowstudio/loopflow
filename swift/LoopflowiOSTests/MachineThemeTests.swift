import CoreText
import Foundation
import Loopflow
import LoopflowMobile
import SwiftUI
import ViewInspector
import UIKit
import XCTest
@testable import LoopflowDesign
@testable import LoopflowiOS

@MainActor
final class MachineThemeTests: XCTestCase {
    private let machineID = "machine-theme-\(UUID().uuidString)"

    override func tearDown() {
        UserDefaults.standard.removeObject(forKey: "theme-\(machineID)")
    }

    func testDesignFrameworkOwnsThePhoneThemesAndFonts() throws {
        let bundle = Bundle.loopflowDesignResources
        XCTAssertEqual(bundle.bundleURL.lastPathComponent, "LoopflowDesign.framework")
        let fonts = bundle.urls(forResourcesWithExtension: "ttf", subdirectory: "Fonts") ?? []
        let catalogue = try XCTUnwrap(bundle.url(forResource: "Catalogue", withExtension: nil, subdirectory: "Themes"))
        XCTAssertEqual(fonts.count, 9)
        XCTAssertEqual(try ThemeFile.directory(catalogue).count, 24)
        XCTAssertEqual(ThemeDefinition.builtins.count, 24)
        XCTAssertEqual(ThemeDefinition.builtins.filter(\.isDark).count, 12)

        LoopflowDesign.bootstrapLoopflowApp()
        let atkinson = CTFontCreateWithName(Typography.sansFace as CFString, Typography.iPhoneTextSize, nil)
        XCTAssertEqual(CTFontCopyPostScriptName(atkinson) as String, Typography.sansFace)
        let fontURL = try XCTUnwrap(CTFontCopyAttribute(atkinson, kCTFontURLAttribute) as? URL)
        XCTAssertTrue(fonts.map(\.standardizedFileURL).contains(fontURL.standardizedFileURL))
    }

    func testCountTypographyUsesEqualDigitWidths() {
        func width(_ digits: String, tabular: Bool) -> CGFloat {
            let font = tabular ? Typography.meta.monospacedDigit() : Typography.meta
            let label = Text(verbatim: digits).font(font).fixedSize().dynamicTypeSize(.large)
            return UIHostingController(rootView: label).sizeThatFits(in: CGSize(width: 320, height: 100)).width
        }
        XCTAssertLessThan(width("11111111", tabular: false), width("88888888", tabular: false))
        XCTAssertEqual(width("11111111", tabular: true), width("88888888", tabular: true), accuracy: 0.5)
    }

    private func answer(_ value: String?, files: [[String: String]] = []) throws -> RawJSON {
        let declaration: [String: Any] = [
            "path": "/m/.lf/config.yaml", "key": "theme", "value": value as Any,
            "lifecycle": "next_read", "themes": files
        ]
        return RawJSON(try JSONSerialization.data(withJSONObject: declaration))
    }

    func testPersonalAndGhosttyColorsSurviveOfflineLaunchAndFailedRefresh() throws {
        let raw = try answer("light:Catppuccin Latte,dark:Night", files: [
            ["name": "Catppuccin Latte", "source": "personal",
             "text": "background=eff1f5\nforeground=4c4f69\npalette=4=1e66f5\nloopflow-working-ink=123456"],
            ["name": "Night", "source": "ghostty", "text": "background=171924\nforeground=cad2ef"]
        ])
        let connection = MachineConnection()
        let client = try HeldServer(machineID: machineID).client()
        connection.connect(client)
        connection.rememberTheme(raw, from: client)
        let light = connection.theme(dark: false)
        XCTAssertEqual(light.palette.definition.background.hex, 0xEFF1F5)
        XCTAssertEqual(light.palette.definition.workingTone.inkRGB.hex, 0x123456)
        XCTAssertEqual(light.terminal.indexed[4].hex, 0x1E66F5)
        XCTAssertEqual(connection.theme(dark: true).terminal.background.hex, 0x171924)

        let old = RawJSON(Data(#"{"path":"/m/.lf/config.yaml","key":"theme","value":"Fig","lifecycle":"next_read"}"#.utf8))
        connection.rememberTheme(old, from: client)
        XCTAssertEqual(connection.theme(dark: false), light)
        let relaunched = MachineConnection()
        relaunched.connect(try HeldServer(machineID: machineID).client())
        XCTAssertEqual(relaunched.theme(dark: false), light)
        XCTAssertEqual(relaunched.theme(dark: true).name, "Night")
    }

    func testReplacedConnectionCannotOverwriteTheSameMachinesCache() throws {
        let connection = MachineConnection()
        let server = try HeldServer(machineID: machineID)
        let old = server.client()
        connection.connect(old)
        connection.connect(server.client())
        connection.rememberTheme(try answer("Fig"), from: old)
        XCTAssertNil(UserDefaults.standard.object(forKey: "theme-\(machineID)"))
        XCTAssertEqual(connection.theme(dark: true), .dark)
    }

    func testOldStringCacheAndUnreadableOrUnknownSidesDrawLoopflow() throws {
        UserDefaults.standard.set("Fig", forKey: "theme-\(machineID)")
        let connection = MachineConnection()
        let client = try HeldServer(machineID: machineID).client()
        connection.connect(client)
        XCTAssertEqual(connection.theme(dark: true), .dark)
        let files = [
            ["name": "Broken", "source": "personal", "text": "background=ffffff\nforeground=000000\nloopflow-text=ffffff"]
        ]
        connection.rememberTheme(try answer("Broken", files: files), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertEqual(connection.theme(dark: true), .light)
        connection.rememberTheme(try answer("light:Broken,dark:Fig", files: files), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertEqual(connection.theme(dark: true).name, "Fig")
        connection.rememberTheme(try answer("light:Fig Leaf,dark:Unknown"), from: client)
        XCTAssertEqual(connection.theme(dark: false).name, "Fig Leaf")
        XCTAssertEqual(connection.theme(dark: true), .dark)
        connection.rememberTheme(try answer(nil), from: client)
        XCTAssertEqual(connection.theme(dark: false), .light)
        XCTAssertNil(connection.themeNotice)
    }

    func testOfflineNoticeSurvivesFailedChecksAndClearsOnSameNameRepair() async throws {
        let server = try HeldServer(machineID: machineID)
        let connection = MachineConnection()
        let client = server.client()
        connection.connect(client)
        let broken = try answer("light:Fig Leaf,dark:Night", files: [
            ["name": "Night", "source": "personal", "text": "broken"]
        ])
        connection.rememberTheme(broken, from: client)
        let notice = try XCTUnwrap(connection.themeNotice)
        XCTAssertEqual(connection.theme(dark: true), .dark)

        let relaunched = MachineConnection()
        relaunched.connect(server.client(control: { throw URLError(.notConnectedToInternet) }))
        XCTAssertEqual(relaunched.themeNotice, notice)
        let offline = await relaunched.refreshTheme()
        XCTAssertNotNil(offline)
        XCTAssertEqual(relaunched.themeNotice, notice)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Fig Leaf")

        relaunched.connect(server.client())
        defer { relaunched.feed?.invalidate() }
        let old = RawJSON(Data(#"{"path":"/m/.lf/config.yaml","key":"theme","value":"Fig","lifecycle":"next_read"}"#.utf8))
        await server.showTheme(old)
        let legacy = await relaunched.refreshTheme()
        XCTAssertEqual(legacy, "Update lf on your Machine to check theme files.")
        XCTAssertEqual(relaunched.themeNotice, notice)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Fig Leaf")
        XCTAssertEqual(UserDefaults.standard.data(forKey: "theme-\(machineID)"), broken.bytes)

        await server.showTheme(try answer("light:Fig Leaf,dark:Night", files: [
            ["name": "Night", "source": "personal", "text": "background=171924\nforeground=cad2ef"]
        ]))
        let repair = await relaunched.refreshTheme()
        XCTAssertNil(repair)
        XCTAssertNil(relaunched.themeNotice)
        XCTAssertEqual(relaunched.theme(dark: true).name, "Night")
        connection.connect(try HeldServer(machineID: machineID).client())
        XCTAssertNil(connection.themeNotice)
        XCTAssertEqual(connection.theme(dark: true).name, "Night")
    }

    func testMachineMenuAndNoticeFollowThePairing() throws {
        let root = MachineConnectionView()
        let client = try HeldServer(machineID: machineID).client()
        root.connection.connect(client)
        root.connection.rememberTheme(try answer("Onxy"), from: client)
        let deck = try root.inspect().find(MobileDeckView.self).actualView()
        deck.deck.homePage = .work
        try deck.inspect().find(button: "Theme problem").tap()
        root.connection.connect(try HeldServer(machineID: UUID().uuidString).client())
        XCTAssertNil(root.connection.themeNotice)
        let other = try root.inspect().find(MobileDeckView.self).actualView()
        other.deck.homePage = .work
        XCTAssertThrowsError(try other.inspect().find(button: "Theme problem"))

        root.connection.connect(try HeldServer(machineID: machineID).client())
        XCTAssertNotNil(root.connection.themeNotice)
        let previous = try MachineKeychain.load()
        defer { if let previous { try? MachineKeychain.save(previous) } }
        try root.connection.forget(XCTUnwrap(root.connection.feed))
        XCTAssertNil(root.connection.themeNotice)
        XCTAssertNil(UserDefaults.standard.data(forKey: "theme-\(machineID)"))
    }

    func testThemeProblemAcrossAppearances() async throws {
        XCTAssertNotNil(UIImage(systemName: "desktopcomputer.trianglebadge.exclamationmark"))
        let raw = try answer("light:Broken,dark:Onxy", files: [
            ["name": "Broken", "source": "personal", "text": "background=ffffff\nforeground=000000\nloopflow-accent-text=ffffff\nloopflow-accent=ffffff"],
            ["name": "Loopflow Dark", "source": "personal", "text": "broken"]
        ])
        let notice = try XCTUnwrap(raw.decode(MachineThemeAnswer.self).read().notice)
        XCTAssertEqual(notice.problems.count, 3)
        let terracotta = try XCTUnwrap(ThemeDefinition.builtins.first { $0.name == "Terracotta" })
        let feed = try TaskFeed(client: HeldServer(machineID: machineID).client())
        defer { try? feed.forget() }
        await feed.start()
        let clock = ContinuousClock()
        let deadline = clock.now + .seconds(3)
        while !feed.loaded && clock.now < deadline { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(feed.loaded)
        for theme in [ThemeDefinition.dark, .light, terracotta] {
            let sheet = MachineThemeNoticeView(notice: notice, check: { nil })
            try await capture(sheet.environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme), name: "theme-problem-sheet-\(theme.name)")
            let work = NavigationStack {
                TaskListView(feed: feed, onForget: {}, onChangeAddress: {}, themeNotice: notice, onShowTheme: {},
                             open: { _ in }, scope: nil, active: nil, agentsExpanded: .constant(false), stepIn: { _ in })
            }
            try await capture(work.environment(\.theme, theme).environment(\.palette, theme.palette)
                .environment(\.colorScheme, theme.colorScheme), name: "theme-problem-worklist-\(theme.name)")
        }
    }
}
