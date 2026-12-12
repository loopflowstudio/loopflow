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

    func testTheMachinesPairDrawsEachSideAndIsRememberedForTheNextLaunch() throws {
        let answer = RawJSON(Data(#"{"path":"/m/.lf/config.yaml","key":"theme","value":"light:Fig Leaf,dark:Fig","lifecycle":"stable"}"#.utf8))
        let theme = MachineTheme()
        theme.show(machineID: machineID)
        XCTAssertEqual(theme.theme(dark: true).name, "Loopflow Dark")
        theme.remember(try answer.decode(ConfigurationFileValue.self).text, machineID: machineID)
        XCTAssertEqual(theme.theme(dark: true).name, "Fig")
        XCTAssertEqual(theme.theme(dark: false).name, "Fig Leaf")

        let relaunched = MachineTheme()
        relaunched.show(machineID: machineID)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Fig Leaf")
        relaunched.show(machineID: nil)
        XCTAssertEqual(relaunched.theme(dark: false).name, "Loopflow Light")
    }

    func testOneNameIsThatThemeInEitherAppearanceAndUnknownNamesDrawLoopflow() {
        let theme = MachineTheme()
        theme.show(machineID: machineID)
        theme.remember("Fig", machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false).name, "Fig")
        theme.remember("light:My Own,dark:Fig", machineID: machineID)
        XCTAssertEqual(theme.theme(dark: false).name, "Loopflow Light")
        XCTAssertEqual(theme.theme(dark: true).name, "Fig")
        theme.remember(nil, machineID: machineID)
        XCTAssertEqual(theme.theme(dark: true).name, "Loopflow Dark")
    }
}
