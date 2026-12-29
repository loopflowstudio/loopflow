import LoopflowDesign
import SwiftUI
import Testing
import ViewInspector
@testable import Loopflow

@MainActor
struct HighlightedTextTests {
    @Test(arguments: ["", "plain text"])
    func unhighlightedTextHasOnlyOneLayer(_ string: String) throws {
        let text = AttributedString(string)
        let view = try HighlightedText(text).inspect()
        #expect(try view.text().attributedString() == text)
        #expect(view.findAll(ViewType.Text.self).count == 1)
    }

    @Test func onlyInkCarriesInteractiveAndVisibleFormatting() throws {
        var code = AttributedString("read.swift")
        code.inlinePresentationIntent = .code
        code.font = TypographyScale().code
        code.backgroundColor = .yellow
        var expectedWash = AttributedString("See ") + code
        expectedWash.foregroundColor = .clear

        code.link = URL(string: "https://example.com/read.swift")
        code.foregroundColor = .blue
        code.underlineStyle = .single
        code.strikethroughStyle = .single
        var text = AttributedString("See ") + code
        let ink = try HighlightedText(text).inspect().text()
        text.backgroundColor = nil
        #expect(try ink.attributedString() == text)

        let layer = try ink.background().find(ViewType.Text.self)
        #expect(!layer.allowsHitTesting())
        #expect(try layer.accessibilityHidden())
        #expect(try layer.attributedString() == expectedWash)
    }

    @Test func markdownWellsYieldOnlyTheMatchedCharactersToFind() throws {
        let palette = LoopflowPalette.dark
        let find = palette.keyboardFocus.opacity(0.45)
        let source = """
        # Read `file`

        Try `filename`

        > Open `file`

        | Key | Value |
        | --- | --- |
        | path | `file` |

        ~~~sh
        cat file
        ~~~
        """
        let match = MarkdownBlocks.Highlight(block: 1, cell: 0, range: NSRange(location: 8, length: 4))
        let view = try MarkdownBlocks(source: source, highlight: match).environment(\.palette, palette).inspect()
        for label in ["Read file", "Open file", "file"] {
            try expectHighlights(view.find(text: label), [("file", palette.inlineCodeFill)])
        }
        try expectHighlights(view.find(text: "Try filename"), [("file", palette.inlineCodeFill), ("name", find)])

        let code = MarkdownBlocks.Highlight(block: 5, cell: 0, range: NSRange(location: 4, length: 4))
        let fenced = try MarkdownBlocks(source: source, highlight: code).environment(\.palette, palette).inspect()
        try expectHighlights(fenced.find(text: "cat file"), [("file", find)])
    }

    @Test(arguments: [150, 197, 280], [false, true])
    func wrappedHighlightsMatchSingleLayer(width: Int, linked: Bool) throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let palette = LoopflowPalette.dark
        let scale = TypographyScale()
        // AppKit positions decorations differently on linked text. Compare
        // those paragraphs with decorations only in the background check.
        let old = linked ? "old" : "~~old~~"
        let token = "some_long_inline_code(with: arguments)"
        var text = try AttributedString(markdown: "**Read** *the* \(old) `\(token)` and look for the needle in the haystack.")
        let code = try #require(text.range(of: token))
        text[code].font = scale.code
        text[code].foregroundColor = palette.text
        text[code].backgroundColor = palette.inlineCodeFill
        text[try #require(text.range(of: "needle"))].backgroundColor = palette.findMatch
        let link = try #require(text.range(of: "haystack"))
        if linked {
            text[link].link = URL(string: "https://example.com")
            text[link].foregroundColor = palette.linkInk
        }

        func render(_ view: some View) throws -> [UInt8] {
            let bitmap = try OffscreenSnapshot.render(
                view.font(scale.content).lineSpacing(MarkdownBlocks.lineSpacing)
                    .foregroundStyle(palette.text).tint(palette.linkInk).textSelection(.enabled),
                size: CGSize(width: width, height: 180), theme: .dark, density: .compact)
            let data = try #require(bitmap.bitmapData)
            return Array(UnsafeBufferPointer(start: data, count: bitmap.bytesPerRow * bitmap.pixelsHigh))
        }

        // A single linked Text extends the wells into the line spacing.
        func reference(_ text: AttributedString) throws -> [UInt8] {
            var unlinked = text
            unlinked.link = nil
            return try render(Text(unlinked))
        }

        let actual = try render(HighlightedText(text))
        let expected = try reference(text)
        // Antialiasing composites against a separate layer under the glyphs.
        var delta = 0
        for index in actual.indices {
            delta = max(delta, abs(Int(actual[index]) - Int(expected[index])))
        }
        #expect(Double(delta) / 255 <= 0.05)

        if linked {
            text[link].underlineStyle = .single
            text[try #require(text.range(of: "old"))].inlinePresentationIntent = .strikethrough
        }
        text.foregroundColor = .clear
        let boxes = try render(HighlightedText(text))
        let expectedBoxes = try reference(text)
        #expect(!boxes.elementsEqual(actual))
        #expect(boxes.elementsEqual(expectedBoxes))
    }
}

@MainActor
func expectHighlights(_ ink: InspectableView<ViewType.Text>, _ expected: [(String, Color)]) throws {
    let text = try ink.attributedString()
    #expect(text.runs.allSatisfy { $0.backgroundColor == nil })
    if expected.isEmpty {
        #expect(throws: InspectionError.self) { try ink.background() }
        return
    }
    let wash = try ink.background().find(ViewType.Text.self).attributedString()
    #expect(wash.characters.elementsEqual(text.characters))
    #expect(wash.runs.allSatisfy { $0.foregroundColor == .clear })
    let highlights = wash.runs.filter { $0.backgroundColor != nil }
    #expect(highlights.map { String(wash.characters[$0.range]) } == expected.map(\.0))
    #expect(highlights.compactMap(\.backgroundColor) == expected.map(\.1))
}
