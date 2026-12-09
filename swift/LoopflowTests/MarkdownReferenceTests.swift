import Foundation
import SwiftUI
import Testing
@testable import Loopflow

@MainActor
struct MarkdownReferenceTests {
    @Test func findsWholeReferencesAcrossInlineFormatting() throws {
        let source = "🧪 See **src**/\u{0060}read.swift\u{0060}:118, README.md, LOO-1251, UTF-8, and #2101."
        let block = try #require(MarkdownBlocks.blocks(source, referencePrefixes: ["LOO"]).first)
        let links = block.text.runs.compactMap { $0.link.flatMap(MarkdownReference.init(url:)) }
        #expect(links.reduce(into: [MarkdownReference]()) {
            if $0.last != $1 { $0.append($1) }
        } == [.file(path: "src/read.swift", line: 118), .file(path: "README.md", line: nil), .task("LOO-1251"), .pullRequest(2101)])
        #expect(String(block.text.characters) == "🧪 See src/read.swift:118, README.md, LOO-1251, UTF-8, and #2101.")
    }

    @Test func keepsAuthoredLinksAndLeavesCodeAndUnknownTrackersAlone() throws {
        let source = """
            [src/guide.md](https://example.com/guide#125) LOO-1 #2
            https://example.com/file.swift#3 code@example.com [untrusted](loopflow-ref://pr?number=42)

            ~~~sh
            echo src/guide.md LOO-1 #2
            ~~~
            """
        let authored = try #require(URL(string: "https://example.com/guide#125"))
        let blocks = MarkdownBlocks.blocks(source, referencePrefixes: [])
        let links = blocks.flatMap { $0.text.runs.compactMap(\.link) }
        #expect(links.contains(authored))
        #expect(links.compactMap(MarkdownReference.init(url:)) == [.pullRequest(2)])
        #expect(blocks.last?.kind == .code)
        #expect(blocks.last?.language == "sh")
        #expect(String(try #require(blocks.last).text.characters) == "echo src/guide.md LOO-1 #2")
    }

    @Test func linksBareAndAuthoredWorkAddressesThroughTheSameURL() throws {
        let address = "loopflow://loopflow/task/LOO-42?path=a%20b.swift&line=42"
        let url = try #require(URL(string: address))
        let blocks = MarkdownBlocks.blocks("See \(address). Or [open line 42](\(address)).", referencePrefixes: ["LOO"])
        let links = blocks.flatMap { $0.text.runs.compactMap(\.link) }
        #expect(links == [url, url])
    }

    @Test func referencesAreOptInForExistingReaders() throws {
        let source = "README.md LOO-1251 #2101"
        let block = try #require(MarkdownBlocks.blocks(source).first)
        #expect(block.text.runs.allSatisfy { $0.link == nil })
        #expect(MarkdownBlocks(source: source) != MarkdownBlocks(source: source, referencePrefixes: []))
    }

    @Test func privateLinksRoundTripAndRejectAmbiguousCoordinates() throws {
        for value in [MarkdownReference.file(path: "a b/ñ+test.swift", line: 42), .file(path: ".lf/plan.md", line: nil),
                      .task("LOO-1251"), .pullRequest(2101)] {
            let url = try #require(value.url)
            #expect(MarkdownReference(url: url) == value)
        }
        for address in ["https://pr?number=4", "loopflow-ref://pr?number=0",
                        "loopflow-ref://file?path=a.swift&line=0", "loopflow-ref://file?path=a.swift&path=b.swift"] {
            let url = try #require(URL(string: address))
            #expect(MarkdownReference(url: url) == nil)
        }
    }

    @Test func highlightTargetsOneCellWithoutReplacingItsFormatting() throws {
        let blocks = MarkdownBlocks.blocks("| key | value |\n|---|---|\n| 🧪 test | 🧪 **test** |")
        let row = try #require(blocks.last)
        let match = MarkdownBlocks.Highlight(block: 1, cell: 1, range: NSRange(location: 3, length: 4))
        let highlighted = row.highlighted(match, index: 1, color: .blue)
        #expect(highlighted.cells[0] == row.cells[0])
        let run = try #require(highlighted.cells[1].runs.first { $0.backgroundColor == .blue })
        #expect(String(highlighted.cells[1][run.range].characters) == "test")
        #expect(run.inlinePresentationIntent?.contains(.stronglyEmphasized) == true)
        #expect(row.highlighted(match, index: 0, color: .blue) == row)
        #expect(MarkdownBlocks(source: "test", highlight: match) != MarkdownBlocks(source: "test"))
    }
}
