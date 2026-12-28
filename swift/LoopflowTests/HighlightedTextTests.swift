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
        code.link = URL(string: "https://example.com/read.swift")
        code.foregroundColor = .blue
        code.underlineStyle = .single
        code.strikethroughStyle = .single
        code.backgroundColor = .yellow
        let text = AttributedString("See ") + code
        let ink = try HighlightedText(text).inspect().text()
        var expected = text
        expected.backgroundColor = nil
        #expect(try ink.attributedString() == expected)

        let layer = try ink.background().find(ViewType.Text.self)
        #expect(!layer.allowsHitTesting())
        #expect(try layer.accessibilityHidden())
        let wash = try layer.attributedString()
        #expect(wash.characters.elementsEqual(text.characters))
        #expect(wash.runs.allSatisfy {
            $0.foregroundColor == .clear && $0.link == nil && $0.underlineStyle == nil && $0.strikethroughStyle == nil
        })
        let run = try #require(wash.runs.first { $0.backgroundColor == .yellow })
        #expect(String(wash.characters[run.range]) == "read.swift")
        #expect(run.font == code.font)
        #expect(run.inlinePresentationIntent == .code)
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
            try expectHighlights(view.find(text: label), [("file", palette.codeWell)])
        }
        try expectHighlights(view.find(text: "Try filename"), [("file", palette.codeWell), ("name", find)])

        let code = MarkdownBlocks.Highlight(block: 5, cell: 0, range: NSRange(location: 4, length: 4))
        let fenced = try MarkdownBlocks(source: source, highlight: code).environment(\.palette, palette).inspect()
        try expectHighlights(fenced.find(text: "cat file"), [("file", find)])
    }

    @Test(arguments: [150, 197, 280], [false, true])
    func wrappedHighlightsMatchSingleLayer(width: Int, linked: Bool) throws {
        LoopflowDesign.bootstrapLoopflowApp()
        let theme = try #require(OffscreenSnapshot.themes("Loopflow Dark").first)
        let scale = TypographyScale()
        // AppKit positions underline and strike strokes differently in linked
        // paragraphs. Include them in the box check below for both backends.
        var text = try AttributedString(markdown: linked ? "**Read** *the* old" : "**Read** *the* ~~old~~")
        var code = AttributedString("some_long_inline_code(with: arguments)")
        code.inlinePresentationIntent = .code
        code.font = scale.code
        code.foregroundColor = theme.palette.text
        code.backgroundColor = theme.palette.codeWell
        text += AttributedString(" ") + code
        text += AttributedString(" and look for the ")
        var match = AttributedString("needle")
        match.backgroundColor = theme.palette.keyboardFocus.opacity(0.45)
        text += match
        text += AttributedString(" in the haystack.")
        if linked {
            let range = try #require(text.range(of: "haystack"))
            text[range].link = URL(string: "https://example.com")
            text[range].foregroundColor = theme.palette.linkInk
        }

        func render(_ view: some View) throws -> [UInt8] {
            let bitmap = try OffscreenSnapshot.render(
                view.font(scale.content).lineSpacing(MarkdownBlocks.lineSpacing)
                    .foregroundStyle(theme.palette.text).tint(theme.palette.linkInk).textSelection(.enabled),
                size: CGSize(width: width, height: 180), theme: theme, density: .compact)
            let data = try #require(bitmap.bitmapData)
            return Array(UnsafeBufferPointer(start: data, count: bitmap.bytesPerRow * bitmap.pixelsHigh))
        }

        // A single linked Text extends the wells into the line spacing.
        var reference = text
        reference.link = nil
        let actual = try render(HighlightedText(text))
        let expected = try render(Text(reference))
        // Antialiasing composites against a separate layer under the glyphs.
        var delta = 0
        for index in actual.indices {
            delta = max(delta, abs(Int(actual[index]) - Int(expected[index])))
        }
        #expect(Double(delta) / 255 <= 0.05)

        if linked {
            text[try #require(text.range(of: "haystack"))].underlineStyle = .single
            text[try #require(text.range(of: "old"))].inlinePresentationIntent = .strikethrough
        }
        text.foregroundColor = .clear
        reference = text
        reference.link = nil
        let boxes = try render(HighlightedText(text))
        let expectedBoxes = try render(Text(reference))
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
