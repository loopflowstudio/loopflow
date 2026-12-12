import LoopflowDesign
import Foundation
import OSLog
import SwiftUI

/// Renders source Markdown through Foundation's parser: each run's
/// presentation intent supplies its block (heading, list item, quote, code,
/// table row, rule); inline emphasis, code and links stay attributes. Authored
/// line breaks inside a paragraph are kept. Unparseable source shows verbatim.
public struct MarkdownBlocks: View, Equatable {
    public enum Style: Sendable {
        case body, secondary
    }

    public struct Block: Equatable, Sendable {
        public enum Kind: Equatable, Sendable {
            case heading(Int), paragraph, quote, code, rule, row(header: Bool)
        }
        public let kind: Kind
        public var language: String? = nil
        /// List marker on the first block of an item.
        public let marker: String?
        /// List nesting depth.
        public let depth: Int
        /// One entry for text blocks; one per cell for table rows.
        public var cells: [AttributedString]
        public var text: AttributedString { cells.first ?? AttributedString() }
    }

    public struct Highlight: Equatable, Sendable {
        public let block: Int
        public let cell: Int
        public let range: NSRange

        public init(block: Int, cell: Int, range: NSRange) {
            self.block = block
            self.cell = cell
            self.range = range
        }
    }

    public let source: String
    let highlight: Highlight?
    let referencePrefixes: Set<String>?
    let style: Style
    @Environment(\.palette) private var palette

    /// An empty prefix set enables file and PR references, but not tracker IDs.
    public init(
        source: String, highlight: Highlight? = nil, referencePrefixes: Set<String>? = nil, style: Style = .body
    ) {
        self.source = source
        self.highlight = highlight
        self.referencePrefixes = referencePrefixes
        self.style = style
    }

    /// Each block's scroll id, for an outline to jump to.
    public static func anchor(_ block: Int) -> String { "markdown-block-\(block)" }

    /// Reading copy at about 1.55 line height over the `text` step (13 pt).
    static let lineSpacing: CGFloat = 4.5

    private static func indent(_ block: Block) -> CGFloat {
        Spacing.lg * CGFloat(max(block.depth - 1, 0))
    }

    public var body: some View {
        let blocks = Self.blocks(source, referencePrefixes: referencePrefixes)
        VStack(alignment: .leading, spacing: Spacing.sm) {
            ForEach(Array(blocks.enumerated()), id: \.offset) { index, block in
                Row(block: block.highlighted(highlight, index: index, color: palette.keyboardFocus.opacity(0.45)),
                    style: style)
                    .id(Self.anchor(index))
            }
        }
        .textSelection(.enabled)
        .tint(palette.linkInk)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// One block as it reads: its list marker, then its text in the block's style.
    public struct Row: View {
        let block: Block
        let style: Style
        @Environment(\.palette) private var palette
        @Environment(\.typographyScale) private var scale

        public init(block: Block, style: Style = .body) {
            self.block = block
            self.style = style
        }

        public var body: some View {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.xs) {
                if let marker = block.marker {
                    Text(marker).foregroundStyle(palette.textSecondary)
                } else if block.depth > 0 {
                    Text("•").hidden()
                }
                content
            }
            .font(style == .secondary ? Typography.meta : scale.content)
            .foregroundStyle(style == .secondary ? palette.textSecondary : palette.text)
            .lineSpacing(block.kind == .code ? 0 : MarkdownBlocks.lineSpacing)
            .padding(.leading, MarkdownBlocks.indent(block))
        }

        private func heading(_ level: Int) -> Font {
            if style == .secondary { return Typography.meta }
            #if os(macOS)
            return level <= 2 ? scale.heading : scale.paneTitle
            #else
            return level <= 2 ? Typography.lede : Typography.textStrong
            #endif
        }

        @ViewBuilder
        private var content: some View {
            switch block.kind {
            case .heading(let level):
                Text(styled(block.text))
                    .font(heading(level))
                    .padding(.top, Spacing.xs)
            case .paragraph:
                Text(styled(block.text))
            case .quote:
                Text(styled(block.text))
                    .foregroundStyle(palette.textSecondary)
                    .padding(.leading, Spacing.sm)
                    .overlay(alignment: .leading) { Rectangle().fill(palette.border).frame(width: Spacing.xxs) }
            case .code:
                MarkdownCodeWell(text: block.text, style: style)
            case .rule:
                Divider()
            case .row(let header):
                HStack(alignment: .top, spacing: Spacing.sm) {
                    ForEach(Array(block.cells.enumerated()), id: \.offset) { _, cell in
                        Text(styled(cell)).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .fontWeight(header ? .semibold : .regular)
            }
        }

        private func styled(_ text: AttributedString) -> AttributedString {
            var result = text
            for run in text.runs {
                if run.inlinePresentationIntent?.contains(.code) == true {
                    if run.backgroundColor == nil { result[run.range].backgroundColor = palette.codeWell }
                    result[run.range].foregroundColor = palette.text
                    #if os(macOS)
                    result[run.range].font = scale.code
                    #endif
                }
                if run.link != nil {
                    result[run.range].foregroundColor = palette.linkInk
                    result[run.range].underlineStyle = .single
                }
            }
            return result
        }
    }

    public nonisolated static func blocks(_ source: String, referencePrefixes: Set<String>? = nil) -> [Block] {
        let signposter = PerfClock.signposter
        return signposter.withIntervalSignpost("markdown_parse", id: signposter.makeSignpostID(), "bytes=\(source.utf8.count)") {
            var blocks = parse(source)
            for index in blocks.indices {
                if blocks[index].kind == .code {
                    while blocks[index].cells[0].characters.last == "\n" {
                        blocks[index].cells[0].characters.removeLast()
                    }
                } else if let referencePrefixes {
                    blocks[index].cells = blocks[index].cells.map { MarkdownReference.linking($0, trackerPrefixes: referencePrefixes) }
                }
            }
            return blocks
        }
    }

    private nonisolated static func parse(_ source: String) -> [Block] {
        guard let parsed = try? AttributedString(markdown: source) else {
            return [Block(kind: .paragraph, marker: nil, depth: 0, cells: [AttributedString(source)])]
        }
        var blocks: [Block] = []
        var blockID: Int?
        var cellID: Int?
        var markedItems: Set<Int> = []
        for run in parsed.runs {
            var text = AttributedString(parsed[run.range])
            text.presentationIntent = nil
            if run.inlinePresentationIntent?.contains(.softBreak) == true {
                text = AttributedString("\n")
            }
            let components = run.presentationIntent?.components ?? []
            guard let leaf = components.first else { continue }
            let isCell: Bool
            if case .tableCell = leaf.kind { isCell = true } else { isCell = false }
            let identity = isCell && components.count > 1 ? components[1].identity : leaf.identity
            if identity == blockID, var block = blocks.popLast() {
                if isCell, leaf.identity != cellID { block.cells.append(text) } else { block.cells[block.cells.count - 1] += text }
                blocks.append(block)
            } else {
                var marker: String?
                if let at = components.firstIndex(where: { if case .listItem = $0.kind { true } else { false } }),
                   case .listItem(let ordinal) = components[at].kind,
                   markedItems.insert(components[at].identity).inserted {
                    let ordered = components.indices.contains(at + 1) && components[at + 1].kind == .orderedList
                    marker = ordered ? "\(ordinal)." : "•"
                }
                let depth = components.filter { if case .listItem = $0.kind { true } else { false } }.count
                var block = Block(kind: kind(leaf.kind, in: components), marker: marker, depth: depth, cells: [text])
                if case .codeBlock(let language) = leaf.kind { block.language = language }
                blocks.append(block)
            }
            blockID = identity
            cellID = isCell ? leaf.identity : nil
        }
        return blocks
    }

    /// Same source, same blocks: `.equatable()` callers skip the parse when a
    /// parent re-renders for unrelated state.
    public nonisolated static func == (lhs: MarkdownBlocks, rhs: MarkdownBlocks) -> Bool {
        lhs.source == rhs.source && lhs.highlight == rhs.highlight
            && lhs.referencePrefixes == rhs.referencePrefixes && lhs.style == rhs.style
    }

    private nonisolated static func kind(_ leaf: PresentationIntent.Kind, in components: [PresentationIntent.IntentType]) -> Block.Kind {
        switch leaf {
        case .header(let level): return .heading(level)
        case .codeBlock: return .code
        case .thematicBreak: return .rule
        case .tableCell: return .row(header: components.contains { $0.kind == .tableHeaderRow })
        default: return components.contains { $0.kind == .blockQuote } ? .quote : .paragraph
        }
    }
}

private struct MarkdownCodeWell: View {
    let text: AttributedString
    let style: MarkdownBlocks.Style
    @Environment(\.palette) private var palette
    @Environment(\.copyText) private var copyText
    @State private var hovered = false
    @FocusState private var focused: Bool

    private var codeText: some View {
        #if os(macOS)
        Text(text).codeFont()
        #else
        Text(text).font(style == .secondary ? Typography.meta.monospaced() : Typography.mono)
        #endif
    }

    var body: some View {
        codeText
            .padding(.vertical, Spacing.sm)
            .padding(.trailing, copyText == nil ? Spacing.sm : HitTarget.control)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background {
                RoundedRectangle(cornerRadius: CornerRadius.row)
                    .fill(palette.codeWell)
                    .padding(.leading, -Spacing.xs)
            }
            .overlay(alignment: .topTrailing) {
                if let copyText {
                    Button { copyText(String(text.characters)) } label: {
                        Label("Copy code", systemImage: "doc.on.doc")
                            .labelStyle(.iconOnly)
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .frame(width: HitTarget.control, height: HitTarget.control)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .focused($focused)
                    .keyboardFocusRing(focused, cornerRadius: CornerRadius.control)
                    .help("Copy code")
                    #if os(macOS)
                    .opacity(hovered || focused ? 1 : 0)
                    #else
                    .opacity(1)
                    #endif
                }
            }
            .contentShape(Rectangle())
            .onHover { hovered = $0 }
    }
}

extension MarkdownBlocks.Block {
    public func highlighted(_ highlight: MarkdownBlocks.Highlight?, index: Int, color: Color) -> Self {
        guard let highlight, highlight.block == index, cells.indices.contains(highlight.cell),
              let range = Range(highlight.range, in: cells[highlight.cell]) else { return self }
        var result = self
        result.cells[highlight.cell][range].backgroundColor = color
        return result
    }
}
