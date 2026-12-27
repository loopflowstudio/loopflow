import CoreText
import Foundation
import Loopflow
import SwiftUI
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
        let theme = MachineTheme()
        theme.show(machineID: machineID)
        theme.remember(raw, machineID: machineID)
        let light = theme.theme(dark: false)
        XCTAssertEqual(light.palette.definition.background.hex, 0xEFF1F5)
        XCTAssertEqual(light.palette.definition.workingTone.inkRGB.hex, 0x123456)
        XCTAssertEqual(light.terminal.indexed[4].hex, 0x1E66F5)
        XCTAssertEqual(theme.theme(dark: true).terminal.background.hex, 0x171924)

        let old = RawJSON(Data(#"{"path":"/m/.lf/config.yaml","key":"theme","value":"Fig","lifecycle":"next_read"}"#.utf8))
        theme.remember(old, machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false), light)
        let relaunched = MachineTheme()
        relaunched.show(machineID: machineID)
        XCTAssertEqual(relaunched.theme(dark: false), light)
        XCTAssertEqual(relaunched.theme(dark: true).name, "Night")
        relaunched.show(machineID: nil)
        XCTAssertEqual(relaunched.theme(dark: false), .light)
    }

    func testForgetDropsCacheAndIgnoresOutstandingAnswers() throws {
        let theme = MachineTheme()
        let raw = try answer("Fig")
        theme.show(machineID: machineID)
        theme.remember(raw, machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false).name, "Fig")
        theme.forget(machineID: machineID)
        theme.remember(raw, machineID: machineID)
        XCTAssertNil(UserDefaults.standard.object(forKey: "theme-\(machineID)"))
        XCTAssertEqual(theme.theme(dark: true), .dark)
    }

    func testOldStringCacheAndUnreadableOrUnknownSidesDrawLoopflow() throws {
        UserDefaults.standard.set("Fig", forKey: "theme-\(machineID)")
        let theme = MachineTheme()
        theme.show(machineID: machineID)
        XCTAssertEqual(theme.theme(dark: true), .dark)
        let broken = try answer("light:Broken,dark:Fig", files: [
            ["name": "Broken", "source": "personal", "text": "background=ffffff\nforeground=000000\nloopflow-text=ffffff"]
        ])
        theme.remember(broken, machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false), .light)
        XCTAssertEqual(theme.theme(dark: true).name, "Fig")
        theme.remember(try answer("light:Fig Leaf,dark:Unknown"), machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false).name, "Fig Leaf")
        XCTAssertEqual(theme.theme(dark: true), .dark)
        theme.remember(try answer(nil), machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false), .light)
    }
}
