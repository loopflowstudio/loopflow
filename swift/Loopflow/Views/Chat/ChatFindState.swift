import Foundation
import SwiftUI

public enum ChatFindCorner: String, CaseIterable, Sendable {
    case topLeading, topTrailing, bottomLeading, bottomTrailing

    public static let defaultsKey = "chatFindCorner"

    public var title: String {
        switch self {
        case .topLeading: "Top leading"
        case .topTrailing: "Top trailing"
        case .bottomLeading: "Bottom leading"
        case .bottomTrailing: "Bottom trailing"
        }
    }

    var alignment: Alignment {
        switch self {
        case .topLeading: .topLeading
        case .topTrailing: .topTrailing
        case .bottomLeading: .bottomLeading
        case .bottomTrailing: .bottomTrailing
        }
    }

    func center(in viewport: CGSize, pill: CGSize, inset: CGFloat, rightToLeft: Bool) -> CGPoint {
        let x = min(viewport.width / 2, pill.width / 2 + inset)
        let y = min(viewport.height / 2, pill.height / 2 + inset)
        let leading = alignment.horizontal == .leading
        return CGPoint(x: leading != rightToLeft ? x : viewport.width - x,
                       y: alignment.vertical == .top ? y : viewport.height - y)
    }

    static func nearest(to center: CGPoint, in viewport: CGSize, rightToLeft: Bool) -> Self {
        let leading = (center.x < viewport.width / 2) != rightToLeft
        if center.y < viewport.height / 2 { return leading ? .topLeading : .topTrailing }
        return leading ? .bottomLeading : .bottomTrailing
    }
}

struct ChatFindState {
    enum Field: Equatable, Sendable {
        case prose(block: Int, cell: Int), input, output
    }

    struct Match: Equatable, Sendable {
        let row: ChatTimelineProjection.Row.ID
        let key: ChatItemKey
        let field: Field
        let range: NSRange
    }

    struct Results: Sendable {
        var matches: [Match] = []
        var complete: Bool
    }

    var query = "" {
        didSet {
            if oldValue != query {
                results = nil
                index = 0
            }
        }
    }
    private var results: Results?
    private var index = 0

    var current: Match? {
        guard let matches = results?.matches, matches.indices.contains(index) else { return nil }
        return matches[index]
    }
    var label: String {
        guard !query.isEmpty else { return "" }
        guard let results else { return "Searching…" }
        if !results.matches.isEmpty { return "\(index + 1) of \(results.matches.count)" }
        return results.complete ? "No matches" : "No matches in the loaded transcript"
    }

    mutating func receive(_ next: Results) {
        let previous = current
        results = next
        index = previous.flatMap { next.matches.firstIndex(of: $0) } ?? 0
    }

    mutating func step(_ direction: Int) {
        guard let count = results?.matches.count, count > 0 else { return }
        index = (index + direction % count + count) % count
    }

    func reveals(_ key: ChatItemKey) -> Bool { current?.key == key }

    func proseHighlight(for key: ChatItemKey) -> MarkdownBlocks.Highlight? {
        guard let current, current.key == key, case let .prose(block, cell) = current.field else { return nil }
        return .init(block: block, cell: cell, range: current.range)
    }

    static func scan(
        _ query: String, rows: [ChatTimelineProjection.Row], transcript: ChatTranscript?, referencePrefixes: Set<String>
    ) -> Results {
        var result = Results(complete: transcript.map(isComplete) ?? false)
        guard !query.isEmpty else { return result }
        for row in rows {
            switch row.content {
            case .seam, .handoffRule, .catchUpDigest: continue
            case .item(let item): search(item, row: row.id)
            case .work(let burst):
                for item in burst.items { search(item, row: row.id) }
            }
            if Task.isCancelled { break }
        }
        return result

        func search(_ item: ChatItem, row: ChatTimelineProjection.Row.ID) {
            switch item.content {
            case .request(_, let body), .message(let body), .thought(let body):
                for (block, content) in MarkdownBlocks.blocks(body.text, referencePrefixes: referencePrefixes).enumerated() {
                    for (cell, text) in content.cells.enumerated() {
                        append(String(text.characters), .prose(block: block, cell: cell))
                    }
                }
            case .tool(_, _, _, _, let input, let output, _, _):
                if let input { append(input.text, .input) }
                if let output { append(output.text, .output) }
            case .omittedRecord: break
            }

            func append(_ text: String, _ field: Field) {
                let source = text as NSString
                var offset = 0
                while offset < source.length, !Task.isCancelled {
                    let hit = source.range(of: query, options: .caseInsensitive,
                                           range: NSRange(location: offset, length: source.length - offset))
                    guard hit.location != NSNotFound, hit.length > 0 else { break }
                    result.matches.append(Match(row: row, key: item.key, field: field, range: hit))
                    offset = NSMaxRange(hit)
                }
            }
        }
    }

    private static func isComplete(_ transcript: ChatTranscript) -> Bool {
        guard !transcript.hasOlder else { return false }
        switch transcript.source {
        case .factsOnly, .unreadable: return false
        case .read, .noConversation: break
        }
        return !transcript.turns.lazy.flatMap(\.items).contains { item in
            switch item.content {
            case .request(_, let body), .message(let body), .thought(let body): body.hasMore
            case .tool(_, _, _, _, let input, let output, _, _): input?.hasMore == true || output?.hasMore == true
            case .omittedRecord: true
            }
        }
    }
}
