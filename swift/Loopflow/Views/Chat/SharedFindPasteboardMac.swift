#if os(macOS)
import AppKit

@MainActor
public struct SharedFindPasteboard {
    public static let shared = Self(NSPasteboard(name: .find))
    private let pasteboard: NSPasteboard

    init(_ pasteboard: NSPasteboard) { self.pasteboard = pasteboard }

    /// Only an explicit open reads another app's query. Refocusing an existing
    /// field preserves its contents, including a locally cleared query.
    public func prefill(since change: inout Int?) -> String? {
        let current = pasteboard.changeCount
        guard change != current else { return nil }
        change = current
        return pasteboard.string(forType: .string).flatMap { $0.isEmpty ? nil : $0 }
    }

    @discardableResult
    public func publish(_ query: String) -> Int {
        if !query.isEmpty {
            pasteboard.clearContents()
            pasteboard.setString(query, forType: .string)
        }
        return pasteboard.changeCount
    }
}

extension SessionChatModel {
    public var selectionForFind: String? { citation?.text }
    public func openFind(using pasteboard: SharedFindPasteboard) {
        if find == nil { findPasteboardChange = nil }
        openFind(prefill: pasteboard.prefill(since: &findPasteboardChange))
    }

    public func refreshFind(using pasteboard: SharedFindPasteboard) {
        guard find != nil, let query = pasteboard.prefill(since: &findPasteboardChange) else { return }
        queryFind(query)
    }

    func editFind(_ query: String, using pasteboard: SharedFindPasteboard) {
        queryFind(query)
        findPasteboardChange = pasteboard.publish(query)
    }
}
#endif
