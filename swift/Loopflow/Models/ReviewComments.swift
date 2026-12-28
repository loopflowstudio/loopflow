import Foundation
import Observation

/// A line range keeps its diff side and revision, even after switching comparisons.
public struct ReviewSelection: Equatable, Sendable {
    public enum Side: String, Sendable { case old = "before", new = "after" }

    public let path: String
    public let side: Side
    public let revision: String
    public let first: Int
    public let last: Int

    public init(path: String, side: Side, revision: String, first: Int, last: Int) {
        self.path = path
        self.side = side
        self.revision = revision
        self.first = first
        self.last = last
    }

    func matches(path: String, side: Side, revision: String) -> Bool {
        self.path == path && self.side == side && self.revision == revision
    }

    public func extended(to line: Int) -> Self {
        Self(path: path, side: side, revision: revision, first: min(first, line), last: max(last, line))
    }

    public var range: String { first == last ? "L\(first)" : "L\(first)-\(last)" }

    public var reference: String { "`\(path):\(range)` (\(side.rawValue), \(revision)) " }

    public func numbered(in file: ReviewFile) -> [Int: String] {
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
    /// The current range, nil for detached lines and page comments.
    fileprivate var selection: ReviewSelection?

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

    public init(selection: ReviewSelection, text: String, anchor: [String]) {
        target = .lines(selection)
        self.text = text
        self.anchor = anchor
        self.selection = selection
    }

    public init(pagePath: String, reference: String) {
        target = .page(path: pagePath, reference: reference)
        text = ""
        anchor = []
    }

    public func anchored(in lines: [Int: String]) -> ReviewSelection? {
        guard let original, let first = anchor.first, anchor.count == original.last - original.first + 1 else { return nil }
        func matches(at number: Int) -> Bool {
            anchor.enumerated().allSatisfy { lines[number + $0.offset] == $0.element }
        }
        if matches(at: original.first) { return original }

        var start: Int?
        for (number, text) in lines where text == first && matches(at: number) {
            guard start == nil else { return nil }
            start = number
        }
        guard let start else { return nil }
        return ReviewSelection(path: original.path, side: original.side, revision: original.revision,
                               first: start, last: start + anchor.count - 1)
    }

    public static func oneLine(_ text: String) -> String {
        let space = UnicodeScalar(" ")
        let cleaned = String(String.UnicodeScalarView(text.unicodeScalars.map { scalar in
            (scalar.value < 0x20 || (0x7f...0x9f).contains(scalar.value)) ? space : scalar
        }))
        return cleaned.split(whereSeparator: \.isWhitespace).joined(separator: " ")
    }

    public static func line(_ note: String, images: [ChatAttachment]) -> String {
        oneLine(ChatDraft(text: note, attachments: images).wire) + " "
    }

    public static func message(_ comments: [ReviewComment], receipts: [String] = []) -> String {
        let body = comments.enumerated().map { index, comment in
            let prefix = comments.count > 1 ? "(\(index + 1)) " : ""
            switch comment.target {
            case .lines(let original):
                let reference = comment.selection?.reference ?? original.reference + "· lines since changed "
                return prefix + reference + oneLine(comment.text)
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

public struct ReviewDelivery: Identifiable, Equatable, Sendable {
    public enum Route: Sendable { case message, terminal }
    public typealias SentNote = (note: ReviewComment, route: Route, at: Date)

    public let id: String
    public let route: Route
    public let notes: [ReviewComment]
    public fileprivate(set) var at: Date?
}

/// Each window or feed shares one queue per Work across Review, Changes, Chat, Steer and TUI.
/// Only the contents need observation, so a row can look up its queue during rendering.
@MainActor
public final class ReviewQueues {
    private var queues: [WorkId: ReviewComments] = [:]

    public init() {}

    public subscript(work: WorkId) -> ReviewComments {
        if let existing = queues[work] { return existing }
        let comments = ReviewComments()
        queues[work] = comments
        return comments
    }
}

@MainActor @Observable
public final class ReviewComments: Equatable {
    public nonisolated static func == (lhs: ReviewComments, rhs: ReviewComments) -> Bool { lhs === rhs }

    public init() {}

    public var items: [ReviewComment] = []
    private(set) var deliveries: [ReviewDelivery] = []

    public var sent: [ReviewDelivery.SentNote] {
        deliveries.flatMap { delivery -> [ReviewDelivery.SentNote] in
            guard let at = delivery.at else { return [] }
            return delivery.notes.map { ($0, delivery.route, at) }
        }
    }

    public var selection: ReviewSelection? { didSet { if oldValue != selection { draft = "" } } }
    public var draft = ""

    public func queued(onPage path: String) -> Int {
        items.count { $0.isPage(path) }
    }

    var noteRanges: [ReviewSelection] {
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

    var hasComposites: Bool { pageStates.values.contains { !$0.composites.isEmpty } }
    var composites: [PageComposite] { orderedPages.flatMap(\.composites) }

    public func select(path: String, side: ReviewSelection.Side, revision: String, line: Int, extend: Bool) {
        if extend, let current = selection, current.matches(path: path, side: side, revision: revision) {
            selection = current.extended(to: line)
        } else {
            selection = ReviewSelection(path: path, side: side, revision: revision, first: line, last: line)
        }
    }

    public func pin(in file: ReviewFile) {
        guard let selection, !draft.allSatisfy(\.isWhitespace) else { return }
        items.append(ReviewComment(selection: selection, text: draft, anchor: selection.excerpt(in: file)))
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

    public func reconcile(path: String, revision: String, file: ReviewFile?) {
        for index in items.indices {
            guard let selection = items[index].original,
                  selection.path == path, selection.revision == revision else { continue }
            items[index].selection = items[index].anchored(in: file.map { selection.numbered(in: $0) } ?? [:])
        }
    }

    static let draftChanged = RegistryQueryError("Draft changed while saving images. Check the message and send again.")

    public func savedImages(using save: SessionChatActions.AttachImage?) async throws -> [ChatAttachment] {
        try Task.checkCancellation()
        let images = composites
        guard !images.isEmpty else { return [] }
        guard let save else { throw RegistryQueryError("Marked images need a Session checkout.") }
        let original = items
        var saved: [ChatAttachment] = []
        for image in images {
            saved.append(try await save(.data(image.data, suggestedName: image.name)))
            try Task.checkCancellation()
            guard items == original else { throw Self.draftChanged }
        }
        return saved
    }

    public func insert(as id: String = UUID().uuidString, route: ReviewDelivery.Route,
                       into conversation: (String) throws -> Bool) rethrows {
        guard !items.isEmpty else { return }
        guard try conversation(ReviewComment.message(items, receipts: pageReceipts())) else { return }
        let notes = items.filter { $0.original != nil }
        items.removeAll()
        pageStates = pageStates.compactMapValues(Self.sentPageState)
        if !notes.isEmpty {
            // A successful paste is final. Messages wait for a Machine receipt.
            deliveries.append(ReviewDelivery(id: id, route: route, notes: notes, at: route == .terminal ? .now : nil))
        }
    }

    public func confirm(_ id: String, at date: Date = .now) {
        guard let index = deliveries.lastIndex(where: { $0.id == id }), deliveries[index].at == nil else { return }
        deliveries[index].at = date
    }

    public func forget(_ id: String) {
        deliveries.removeAll { $0.id == id }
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
