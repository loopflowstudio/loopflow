import Foundation
import Testing

@Suite("Design discipline")
struct DesignDisciplineTests {
    private static let swiftRoot = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()

    private static let catalog = "LoopflowTests/DesignCatalog"

    private static let inputTargets = ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowMobile", "LoopflowiOS", catalog]

    private typealias Rule = (pattern: String, reason: String, outsideDesignOnly: Bool)

    /// Every line of Swift under `directories` that matches a rule, comments aside.
    private static func violations(in directories: [String], _ rules: [Rule]) throws -> [String] {
        var violations: [String] = []
        for directory in directories {
            let root = swiftRoot.appendingPathComponent(directory)
            let files = FileManager.default.enumerator(at: root, includingPropertiesForKeys: nil)?
                .compactMap { $0 as? URL }
                .filter { $0.pathExtension == "swift" } ?? []
            for file in files {
                let relative = String(file.path.dropFirst(swiftRoot.path.count + 1))
                let inDesign = relative.hasPrefix("LoopflowDesign/") || relative.contains("/Design/")
                let lines = try String(contentsOf: file, encoding: .utf8).components(separatedBy: "\n")
                for (index, line) in lines.enumerated() {
                    let code = line.components(separatedBy: "//").first ?? line
                    for rule in rules where !(rule.outsideDesignOnly && inDesign) {
                        if code.range(of: rule.pattern, options: .regularExpression) != nil {
                            violations.append("\(relative):\(index + 1): \(rule.reason): \(line.trimmingCharacters(in: .whitespaces))")
                        }
                    }
                }
            }
        }
        return violations
    }

    @Test("The design module owns visuals independently of app and renderer modules")
    func designHasNoAppImports() throws {
        let violations = try Self.violations(in: ["LoopflowDesign"], [
            (#"\bimport\s+(?:\w+\s+)?(Loopflow|LoopflowMac|LoopflowMobile|LoopflowiOS|GhosttyKit|Sparkle)\b"#,
             "an app or renderer import in LoopflowDesign", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("No view draws a leading-edge stripe")
    func noLeadingEdgeStripes() throws {
        let violations = try Self.violations(in: ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowiOS", Self.catalog], [
            (#"alignment:\s*\.leading\)\s*\{?\s*Rectangle\(\)"#, "a bar on a leading edge", false),
            (#"\bCapsule\(\)"#, "a Capsule in chrome", false),
            (#"width:\s*Mark\.spine"#, "a vertical bar (`width: Mark.spine`)", false),
            (#"\.frame\(width:\s*Mark\.hairline\)"#, "a vertical hairline bar", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Shared and app views set every font from the ramp")
    func everyFontComesFromTheRamp() throws {
        let violations = try Self.violations(in: ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowiOS", Self.catalog], [
            (#"(Font)?\.custom\("#, "a face chosen outside Design/", true),
            (#"\.system\("#, "a system font outside the design ramp's fallback", true),
            (#"\.font\(\.(largeTitle|title|title2|title3|headline|subheadline|body|callout|footnote|caption|caption2)\b"#, "a system text style", false),
            (#"Typography\.\w+\("#, "a sized Typography call", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("LoopflowMac draws every empty or failed pane as StateView")
    func noGreyIconOverACentredTitle() throws {
        let violations = try Self.violations(in: ["LoopflowMac"], [
            (#"ContentUnavailableView"#, "a centred icon and title; use StateView", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Loopflow and LoopflowMac take every font size, padding, spacing and radius from the design system")
    func everyMeasureIsNamed() throws {
        let violations = try Self.violations(in: ["LoopflowDesign", "Loopflow", "LoopflowMac", Self.catalog], [
            (#"\b(size|fixedSize): *[0-9]"#, "a font size outside the ramp", true),
            (#"\.padding\(([^)]*, *)?-?[0-9]"#, "a padding outside Spacing", false),
            (#"spacing: *[1-9]"#, "a spacing outside Spacing", false),
            (#"[cC]ornerRadius: *[0-9]"#, "a radius outside CornerRadius", true),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Loopflow, LoopflowMac and LoopflowiOS draw buttons from LoopflowButtonStyle")
    func noStockBorderedButtons() throws {
        let violations = try Self.violations(in: ["Loopflow", "LoopflowMac", "LoopflowiOS", Self.catalog], [
            (#"\.buttonStyle\(\.(bordered|borderedProminent)\b"#, "a stock bordered button; use LoopflowButtonStyle", true),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Desktop and Mobile Work views compose strictly from shared Design controls")
    func workUsesSharedControls() throws {
        let violations = try Self.violations(in: ["LoopflowMac/Work", "LoopflowiOS", Self.catalog], [
            (#"\.buttonStyle\(\.borderless\b"#, "a raw borderless button; use LoopflowButtonStyle(.quiet)", false),
            (#"\.menuStyle\(\.borderlessButton\b"#, "a stock accent dropdown; use DropdownMenu or LoopflowButtonStyle(.quiet)", false),
            (#"\.textFieldStyle\(\.(roundedBorder|squareBorder)\b"#, "a stock text field bezel; use InputField", false),
            (#"\.pickerStyle\(\.segmented\b"#, "a stock segmented picker; use SegmentedSwitch", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    private static let groundPaint = #"\.background\s*\(.*\bpalette\.(?:desk|background|surface|surfaceMuted|surfaceElement|stage|stageUnfocused|codeWell)\b"#

    @Test("Backgrounds reveal ground tokens in either branch and inside shape fills", arguments: [
        (".background(palette.desk)", true),
        (".background(theme.palette.background)", true),
        (".background(palette.surface)", true),
        (".background(focused ? palette.stage : Color.clear)", true),
        (".background(raised ? .clear : palette.stageUnfocused)", true),
        (".background(hovered ? theme.palette.surfaceMuted : .clear, in: shape)", true),
        (".background(RoundedRectangle(cornerRadius: 2).fill(palette.surfaceElement))", true),
        (".background(palette.codeWell)", true),
        (".background(palette.selectionFill)", false),
        (".background(palette.stageEdge)", false),
        (".background(ground.color)", false),
        (".foregroundStyle(palette.stage)", false),
    ])
    func detectsGroundPaint(line: String, expected: Bool) {
        let matches = line.range(of: Self.groundPaint, options: .regularExpression) != nil
        #expect(matches == expected)
    }

    @Test("Surfaces publish the ground behind their content")
    func surfacesPublishTheirGround() throws {
        let violations = try Self.violations(in: Self.inputTargets, [
            (Self.groundPaint, "use .ground or .codeWell() to publish the background", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("InputField owns SwiftUI text input with one external Mobile selection tint caller")
    func everyTextInputIsAnInputField() throws {
        let calls = try Self.violations(in: Self.inputTargets, [
            (#"(?:\b(?:TextField|TextEditor|SecureField)|\.searchable)\s*\("#, "use InputField", false),
            (#"\.textSelectionTint\s*\("#, "InputField owns selection tint", false),
            (#"\b(?:autocorrectionDisabled|textInputAutocapitalization)\s*\("#,
             "InputField is literal by default. Use .prose() for prose.", false),
        ]).filter { !$0.hasPrefix("LoopflowDesign/Controls/Controls.swift:") }

        let composer = try #require(calls.count == 1 ? calls.first : nil, "\(calls.joined(separator: "\n"))")
        #expect(composer.hasPrefix("Loopflow/Views/Chat/ChatComposerInputIOS.swift:"))
        #expect(composer.contains(".textSelectionTint()"))
    }

    @Test("Work frame composition uses the scaffold and framed panes")
    func noRetiredFrameParts() throws {
        let violations = try Self.violations(in: ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowiOS", Self.catalog], [
            (#"\b(?:WorkFreshnessStrip|PaneStage|windowTitleBarMerged|movingOrder|workspaceShape|WorkCommandSlipView|WorkInputLineView|WorkNoticeRow|SearchBox|EmptyState|FailureLine|stateTitleUsesSerif|WorkPageLayoutPicker|WorkCheckoutBrowser|WorkCheckoutBrowserView|WorkReviewPageSheet|MRUSwitcherHUD)\b|\bpaneStage\s*\("#,
             "a retired Work frame API", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Serif is reserved for reading pages and repository titles")
    func serifStaysOnReadingPagesAndPlaceTitles() throws {
        let chrome = try Self.violations(in: ["LoopflowDesign", "Loopflow", "LoopflowMac", "LoopflowiOS"], [
            (#"\.serif\("#, "an editorial face in workspace chrome", false),
        ])
        let editorial = ["LoopflowMac/OpenSourceLicenses.swift", "LoopflowDesign/Data/PlaceTitle.swift"]
        let violations = chrome.filter { line in !editorial.contains { line.hasPrefix($0 + ":") } }
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }

    @Test("Ghostty routes terminal focus through GhosttyMetalView.requestFocus")
    func terminalHasOneAppKitFocusSite() throws {
        let calls = try Self.violations(in: ["LoopflowMac/Services/Ghostty"], [
            (#"\bmakeFirstResponder\s*\((?!\s*(?:field|nil)\s*\))"#, "terminal first-responder call", false),
        ])
        let site = try #require(calls.count == 1 ? calls.first : nil, "\(calls.joined(separator: "\n"))")
        #expect(site.hasPrefix("LoopflowMac/Services/Ghostty/GhosttyTerminalView.swift:"))
        #expect(site.contains("window.makeFirstResponder(self)"))
    }

    /// `spacing: 0` passes: it says "no gap", which is not a step on the scale.
    @Test("LoopflowiOS draws buttons, states and spacing from the shared design")
    func thePhoneUsesTheSharedButtonStateViewAndSteps() throws {
        let violations = try Self.violations(in: ["LoopflowiOS"], [
            (#"\.borderedProminent"#, "a hand-made primary button; use LoopflowButtonStyle(.accent)", false),
            (#"ContentUnavailableView"#, "a stock empty view; use StateView", false),
            (#"padding\((\.\w+, *)?\d|EdgeInsets\([^)]*\d"#, "a literal padding; use a Spacing step", false),
            (#"spacing: *[1-9]"#, "a literal spacing; use a Spacing step", false),
            (#"ornerRadius: *\d"#, "a literal radius; use a CornerRadius step", false),
        ])
        #expect(violations.isEmpty, "\(violations.joined(separator: "\n"))")
    }
}
