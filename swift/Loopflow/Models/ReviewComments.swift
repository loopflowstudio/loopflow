import Foundation
import Observation

/// A line range keeps the source it was picked from, even after switching comparisons.
public struct ReviewSelection: Equatable, Sendable {
    public enum Side: String, Sendable { case old = "before", new = "after" }
    public enum Source: Equatable, Sendable {
        case file(draft: Bool)
        case diff(side: Side, revision: String)

        public var label: String {
            switch self {
            case .file(let draft): draft ? "unsaved draft" : "working file"
            case .diff(let side, let revision): "\(side.rawValue), \(revision)"
            }
        }

        public var isFile: Bool { if case .file = self { true } else { false } }
        public var revision: String? { if case .diff(_, let revision) = self { revision } else { nil } }
    }
    public let path: String
    public let source: Source
    public let first: Int
    public let last: Int

    public init(path: String, source: Source, first: Int, last: Int) {
        self.path = path
        self.source = source
        self.first = first
        self.last = last
    }

    public func extended(to line: Int) -> Self {
        Self(path: path, source: source, first: min(first, line), last: max(last, line))
    }

    public var range: String { first == last ? "L\(first)" : "L\(first)-\(last)" }

    public var reference: String { "`\(path):\(range)` (\(source.label)) " }

    public func numbered(in file: ReviewFile) -> [Int: String] {
        guard case .diff(let side, _) = source else { return [:] }
        var lines: [Int: String] = [:]
        for line in file.lines {
            if let number = side == .old ? line.old : line.new { lines[number] = line.text }
        }
        return lines
    }

    public func excerpt(in file: ReviewFile) -> [String] {
        let lines = numbered(in: file)
        return (first...last).compactMap { lines[$0] }
    }

    public static func side(_ side: Side, of file: ReviewFile) -> String {
        file.lines.filter { side == .new ? $0.kind != .removed : $0.kind == .removed }.map(\.text).joined(separator: "\n")
    }
}

public struct ReviewComment: Equatable, Sendable, Identifiable {
    public enum Anchor: Equatable, Sendable {
        case lines(ReviewSelection)
        case page(path: String, reference: String)
    }

    public let id = UUID()
    public let target: Anchor
    public let text: String
    /// Original line text for `.lines` comments, used to re-anchor across edits; empty for `.page`.
    public let anchor: [String]
    private var start: Int?

    public var detached: Bool {
        guard case .lines = target else { return false }
        return start == nil
    }

    public var path: String {
        switch target {
        case .lines(let selection): selection.path
        case .page(let path, _): path
        }
    }

    public func isPage(_ path: String) -> Bool {
        if case .page(let itemPath, _) = target { itemPath == path } else { false }
    }

    /// The original line selection for a `.lines` comment; nil for `.page`.
    public var original: ReviewSelection? {
        guard case .lines(let selection) = target else { return nil }
        return selection
    }

    /// The current (possibly re-anchored) line selection for a `.lines` comment; nil for `.page`.
    public var selection: ReviewSelection? {
        guard case .lines(let original) = target else { return nil }
        guard let start else { return original }
        return ReviewSelection(path: original.path, source: original.source,
                               first: start, last: start + original.last - original.first)
    }

    public init(selection: ReviewSelection, text: String, anchor: [String]) {
        target = .lines(selection)
        self.text = text
        self.anchor = anchor
        start = selection.first
    }

    public init(pagePath: String, reference: String) {
        target = .page(path: pagePath, reference: reference)
        text = ""
        anchor = []
        start = nil
    }

    public func anchored(in lines: [Int: String]) -> Self {
        guard case .lines(let original) = target else { return self }
        var next = self
        next.start = nil
        guard let first = anchor.first, anchor.count == original.last - original.first + 1 else { return next }
        func matches(at number: Int) -> Bool {
            anchor.enumerated().allSatisfy { lines[number + $0.offset] == $0.element }
        }
        if matches(at: original.first) {
            next.start = original.first
            return next
        }
        for (number, text) in lines where text == first && matches(at: number) {
            guard next.start == nil else { next.start = nil; return next }
            next.start = number
        }
        return next
    }

    public static func oneLine(_ text: String) -> String {
        let space = UnicodeScalar(" ")
        let cleaned = String(String.UnicodeScalarView(text.unicodeScalars.map { scalar in
            (scalar.value < 0x20 || scalar.value == 0x7f) ? space : scalar
        }))
        return cleaned.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    public static func message(_ comments: [ReviewComment], receipts: [String] = []) -> String {
        let body = comments.enumerated().map { index, comment in
            let prefix = comments.count > 1 ? "(\(index + 1)) " : ""
            switch comment.target {
            case .lines:
                let changed = comment.detached ? "· lines since changed " : ""
                let words = oneLine(comment.text)
                let reference = comment.selection?.reference ?? ""
                return prefix + reference + changed + words
            case .page(_, let reference):
                return prefix + oneLine(reference)
            }
        }.joined(separator: " ")
        let suffix = receipts.isEmpty ? "" : " [already ran: \(receipts.map(oneLine).joined(separator: "; "))]"
        return body + suffix + " "
    }
}

struct PageComposite {
    let name: String
    let data: Data
}

@MainActor @Observable
public final class ReviewComments {
    public init() {}

    public var items: [ReviewComment] = []
    public var selection: ReviewSelection? { didSet { if oldValue != selection { draft = "" } } }
    public var draft = ""

    public var noteRanges: [ReviewSelection] {
        var ranges = items.compactMap(\.original)
        if let selection { ranges.append(selection) }
        return ranges
    }

    // Only one build of a path can contribute to the pending reply.
    private struct PageState {
        let buildID: String
        let state: JSONValue
        let composites: [PageComposite]
    }
    private var pageStates: [String: PageState] = [:]

    private var orderedPages: [PageState] {
        pageStates.sorted { $0.key < $1.key }.map(\.value)
    }

    var composites: [PageComposite] { orderedPages.flatMap(\.composites) }

    public func select(path: String, source: ReviewSelection.Source, line: Int, extend: Bool) {
        if extend, let current = selection, current.path == path, current.source == source {
            selection = current.extended(to: line)
        } else {
            selection = ReviewSelection(path: path, source: source, first: line, last: line)
        }
    }

    public func add(anchor: [String]) {
        guard let selection, !draft.allSatisfy(\.isWhitespace) else { return }
        items.append(ReviewComment(selection: selection, text: draft, anchor: anchor))
        self.selection = nil
    }

    public func savedPageState(path: String, buildID: String? = nil) -> JSONValue? {
        guard let page = pageStates[path], buildID == nil || page.buildID == buildID else { return nil }
        return page.state
    }

    public func pageReady(path: String, buildID: String) -> JSONValue? {
        guard let page = pageStates[path] else { return nil }
        if page.buildID == buildID { return page.state }
        pageStates[path] = nil
        items.removeAll { $0.isPage(path) }
        return nil
    }

    /// Omitted composites keep the current build's images. An empty list clears them.
    func syncPage(path: String, buildID: String, state: JSONValue, items references: [String],
                  composites: [PageComposite]? = nil) {
        let previous = pageStates[path]
        let images = composites ?? (previous?.buildID == buildID ? previous?.composites : nil) ?? []
        pageStates[path] = PageState(buildID: buildID, state: state, composites: references.isEmpty ? [] : images)
        let index = items.firstIndex { $0.isPage(path) } ?? items.endIndex
        items.removeAll { $0.isPage(path) }
        items.insert(contentsOf: references.map { ReviewComment(pagePath: path, reference: $0) }, at: index)
    }

    public func reconcile(path: String, text: String) {
        let indices = items.indices.filter {
            guard let original = items[$0].original else { return false }
            return original.path == path && original.source.isFile
        }
        guard !indices.isEmpty else { return }
        let lines = text.utf8.split(separator: 10, omittingEmptySubsequences: false).enumerated().map {
            ($0.offset + 1, String(decoding: $0.element.dropLast($0.element.last == 13 ? 1 : 0), as: UTF8.self))
        }
        let numbered = Dictionary(uniqueKeysWithValues: lines)
        for index in indices { items[index] = items[index].anchored(in: numbered) }
    }

    public func reconcile(path: String, revision: String, file: ReviewFile?) {
        for index in items.indices {
            guard let selection = items[index].original,
                  selection.path == path, selection.source.revision == revision else { continue }
            items[index] = items[index].anchored(in: file.map { selection.numbered(in: $0) } ?? [:])
        }
    }

    public func insert(into conversation: (String) -> Bool) {
        guard !items.isEmpty else { return }
        guard conversation(ReviewComment.message(items, receipts: pageReceipts())) else { return }
        items.removeAll()
        pageStates = pageStates.compactMapValues(Self.sentPageState)
    }

    /// Keep numbering across rounds, and show already reported operations on remount.
    private static func sentPageState(_ page: PageState) -> PageState? {
        var kept = [String: JSONValue]()
        if case .integer(let next) = page.state["nextMark"], next > 1 {
            kept["nextMark"] = .integer(next)
        }
        if case .array(let receipts) = page.state["receipts"], !receipts.isEmpty {
            kept["receipts"] = .array(receipts.map { entry in
                guard case .object(var receipt) = entry else { return entry }
                receipt["reported"] = .bool(true)
                return .object(receipt)
            })
        }
        return kept.isEmpty ? nil : PageState(buildID: page.buildID, state: .object(kept), composites: [])
    }

    private func pageReceipts() -> [String] {
        var ran: [String] = []
        for page in orderedPages {
            guard case .array(let receipts) = page.state["receipts"] else { continue }
            for entry in receipts {
                guard case .object(let receipt) = entry,
                      case .string(let kind) = receipt["kind"],
                      receipt["reported"] != .bool(true) else { continue }
                if case .string(let summary) = receipt["summary"], !summary.isEmpty {
                    ran.append("\(kind) → \(summary)")
                } else {
                    ran.append(kind)
                }
            }
        }
        return ran
    }
}
