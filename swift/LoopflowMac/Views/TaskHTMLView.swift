#if os(macOS)
import AppKit
import Loopflow
import SwiftUI
import WebKit

/// Connects an interactive review page (`TaskFileReadingView`) to Swift's
/// `ReviewComments` store and `ServerClient` without exposing any bridge to
/// read-only Diff views (`ReviewRenderedView`).
@MainActor
struct TaskHTMLBridge {
    let comments: ReviewComments
    let path: String
    var localDirectoryOverride: @MainActor () async throws -> String? = { nil }
    var sendOperation: @MainActor (JSONValue, String?) async throws -> RawJSON = { operation, requestID in
        try await ServerClient.rawOperation(operation, requestID: requestID)
    }

    var savedState: JSONValue? { comments.savedPageState(path: path) }

    func makeMessageHandler() -> any WKScriptMessageHandlerWithReply {
        LoopflowScriptMessageHandler(bridge: self)
    }

    func handle(
        _ body: Any,
        confirm: @MainActor (JSONValue) async -> Bool = { _ in false }
    ) async -> (Any?, String?) {
        guard let payload = body as? [String: Any],
              let type = payload["type"] as? String else {
            return (nil, "Invalid bridge message")
        }
        switch type {
        case "ready", "sync":
            return (ReviewPageBridge(comments: comments, path: path).reply(to: payload), nil)

        case "operation":
            guard let rawOperation = payload["operation"],
                  case .object(var fields)? = try? Self.jsonValue(from: rawOperation) else {
                return (["error": "Invalid operation payload"], nil)
            }
            do {
                if fields["directory"] != nil, let directory = try await localDirectoryOverride() {
                    fields["directory"] = .string(directory)
                }
                let operation = JSONValue.object(fields)
                guard await confirm(operation) else { return (["cancelled": true], nil) }
                let raw = try await sendOperation(operation, payload["idempotency_key"] as? String)
                let result = try JSONSerialization.jsonObject(with: raw.bytes, options: .fragmentsAllowed)
                return (["result": result], nil)
            } catch {
                return (["error": error.localizedDescription], nil)
            }

        default:
            return (nil, "Unknown bridge message type: \(type)")
        }
    }

    private static func jsonValue(from object: Any) throws -> JSONValue {
        guard JSONSerialization.isValidJSONObject(object) else {
            throw RegistryQueryError("Expected a JSON object or array")
        }
        let data = try JSONSerialization.data(withJSONObject: object)
        return try JSONDecoder().decode(JSONValue.self, from: data)
    }

    fileprivate static func confirmOperation(_ operation: JSONValue, in window: NSWindow?) async -> Bool {
        guard let window, window.attachedSheet == nil,
              case .string(let kind) = operation["kind"] else { return false }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        guard let data = try? encoder.encode(operation) else { return false }

        let details = NSTextView.scrollableTextView()
        details.frame = NSRect(x: 0, y: 0, width: 440, height: 160)
        if let text = details.documentView as? NSTextView {
            text.string = String(decoding: data, as: UTF8.self)
            text.isEditable = false
            text.font = .monospacedSystemFont(ofSize: NSFont.smallSystemFontSize, weight: .regular)
        }
        let alert = NSAlert()
        alert.messageText = "Run \(kind)?"
        alert.informativeText = "Review the Machine operation requested by this page."
        alert.accessoryView = details
        alert.addButton(withTitle: "Cancel")
        alert.addButton(withTitle: "Run")
        return await withCheckedContinuation { continuation in
            alert.beginSheetModal(for: window) { response in
                continuation.resume(returning: response == .alertSecondButtonReturn)
            }
        }
    }
}

extension TaskHTMLBridge {
    init(store: TaskFilesStore, path: String) {
        self.init(comments: store.comments, path: path, localDirectoryOverride: { [weak store] in
            guard let store, store.machine != nil else { return nil }
            return store.localRepository ?? store.measurementRepository
        }, sendOperation: { [weak store] operation, id in
            guard let store else { throw RegistryQueryError("The review page closed.") }
            return try await store.sendPageOperation(operation, id)
        })
    }
}

private final class LoopflowScriptMessageHandler: NSObject, WKScriptMessageHandlerWithReply {
    let bridge: TaskHTMLBridge

    init(bridge: TaskHTMLBridge) {
        self.bridge = bridge
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) async -> (Any?, String?) {
        guard message.frameInfo.isMainFrame else { return (NSNull(), nil) }
        return await bridge.handle(message.body) { operation in
            await TaskHTMLBridge.confirmOperation(operation, in: message.webView?.window)
        }
    }
}

/// Pages run their scripts but never reach the network; links open in the browser.
/// A rewrite reloads in place at the same scroll position.
struct TaskHTMLView: View {
    let html: String
    let baseURL: URL?
    var find: FileFind?
    var bridge: TaskHTMLBridge? = nil
    var pageIndex = 0
    var pageCount = 1
    var ready: () -> Void = {}
    var onOpenDeepLink: (@MainActor (URL) -> Void)?

    @State private var page: WebPage?
    @State private var rulesUnavailable = false
    @State private var position = ScrollPosition()
    @State private var offset = CGPoint.zero
    /// Offsets during a load are the page settling, not the person scrolling.
    @State private var loading = false
    @State private var loadToken = 0
    @State private var loaded = 0
    @State private var searched = false

    var body: some View {
        Group {
            if let page {
                WebView(page)
                    .webViewScrollPosition($position)
                    .webViewOnScrollGeometryChange(for: CGPoint.self, of: \.contentOffset) { _, new in
                        if !loading { offset = new }
                    }
            } else if rulesUnavailable {
                Text("Page unavailable: network blocking could not be set up.")
                    .task(id: find?.query) { find?.receive(page: pageIndex, count: 0, expected: pageCount) }
            } else {
                Color.clear
            }
        }
        .task(id: html) { await show() }
        .onChange(of: bridge?.savedState) { _, state in
            guard let page, bridge != nil else { return }
            Task {
                _ = try? await page.callJavaScript(
                    ReviewPageBridge.applyState,
                    arguments: ["state": ReviewPageBridge.foundationState(state)], contentWorld: .page)
            }
        }
        .task(id: FileFind.Scan(query: find?.query, revision: loaded)) {
            guard let page, loaded > 0 else { return }
            let needle = find?.query ?? ""
            guard !needle.isEmpty || searched else { return }
            searched = !needle.isEmpty
            let count = try? await page.callJavaScript(Self.searchScript, arguments: ["needle": needle],
                                                       contentWorld: .defaultClient) as? Int
            guard let find, !needle.isEmpty, !Task.isCancelled, find.query == needle else { return }
            find.receive(page: pageIndex, count: count ?? 0, expected: pageCount)
            await revealMatch()
        }
        .task(id: find?.current) { await revealMatch() }
    }

    private func revealMatch() async {
        guard let page, let find, !find.query.isEmpty else { return }
        let index: Int
        if case .html(let side, let occurrence) = find.current?.cell, side == pageIndex { index = occurrence }
        else { index = -1 }
        _ = try? await page.callJavaScript(Self.revealScript, arguments: ["index": index, "needle": find.query],
                                           contentWorld: .defaultClient)
    }

    static let searchScript = #"""
    CSS.highlights.delete("lf-find");
    const ranges = [];
    globalThis.fileFind = {needle, ranges};
    if (!needle || !document.body) return 0;
    if (!globalThis.fileFindStyle) {
        const style = new CSSStyleSheet();
        style.replaceSync("::highlight(lf-find) { background: Highlight; color: HighlightText }");
        document.adoptedStyleSheets = [...document.adoptedStyleSheets, style];
        globalThis.fileFindStyle = style;
    }
    const pattern = new RegExp(RegExp.escape(needle), "giu");
    // Inline markup can divide one word or phrase among several text nodes.
    let block, nodes = [], text = "";
    function flush() {
        let i = 0;
        for (const hit of text.matchAll(pattern)) {
            const start = hit.index, end = start + hit[0].length;
            while (nodes[i].end <= start) i++;
            const range = new Range();
            range.setStart(nodes[i].node, start - nodes[i].start);
            while (nodes[i].end < end) i++;
            range.setEnd(nodes[i].node, end - nodes[i].start);
            ranges.push(range);
        }
        nodes = [];
        text = "";
    }
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
        const node = walker.currentNode;
        if (node.nodeName === "BR") { flush(); continue; }
        if (node.nodeType !== Node.TEXT_NODE || !node.length) continue;
        let parent = node.parentElement;
        if (!parent?.checkVisibility({visibilityProperty: true, opacityProperty: true})) continue;
        while (parent.parentElement && ["inline", "contents"].includes(getComputedStyle(parent).display)) parent = parent.parentElement;
        if (parent !== block) { flush(); block = parent; }
        nodes.push({node, start: text.length, end: text.length + node.length});
        text += node.data;
    }
    flush();
    return ranges.length;
    """#

    static let revealScript = #"""
    const result = globalThis.fileFind;
    if (!result || result.needle !== needle) return;
    CSS.highlights.delete("lf-find");
    const range = result.ranges[index];
    if (!range) return;
    CSS.highlights.set("lf-find", new Highlight(range));
    range.startContainer.parentElement.scrollIntoView({block: "nearest"});
    const rect = range.getBoundingClientRect();
    if (rect.top < 0 || rect.bottom > innerHeight) scrollBy(0, rect.top - innerHeight / 2);
    """#

    private func show() async {
        loadToken += 1
        let token = loadToken
        if page != nil {
            do { try await Task.sleep(for: .milliseconds(800)) } catch { return }
        }
        if page == nil {
            guard let rules = await ReviewPageRules.offline() else {
                rulesUnavailable = true
                return
            }
            guard !Task.isCancelled else { return }
            let configuration = WebPage.Configuration()
            configuration.userContentController.add(rules)
            configuration.userContentController.keepEmbeddedPageFocusLocal()
            if let bridge {
                configuration.userContentController.addScriptMessageHandler(
                    bridge.makeMessageHandler(), contentWorld: .page, name: ReviewPageBridge.handlerName)
            }
            page = WebPage(configuration: configuration, navigationDecider: TaskHTMLLinks(openDeepLink: onOpenDeepLink))
        }
        guard let page else { return }
        let restore = offset
        loading = true
        defer { if loadToken == token { loading = false } }
        guard await Self.load(page, html: html, baseURL: baseURL), !Task.isCancelled else { return }
        position.scrollTo(point: restore)
        loaded += 1
        ready()
    }

    /// Whether the page finished loading; a superseded or failed load reports false.
    @discardableResult
    private static func load(_ page: WebPage, html: String, baseURL: URL?) async -> Bool {
        do {
            for try await _ in page.load(html: html, baseURL: baseURL ?? URL(string: "about:blank")!) {}
            return true
        } catch { return false }
    }
}

/// Links leave the page for the browser; everything else loads in place.
private struct TaskHTMLLinks: WebPage.NavigationDeciding {
    let openDeepLink: (@MainActor (URL) -> Void)?

    func decidePolicy(for action: WebPage.NavigationAction,
                      preferences: inout WebPage.NavigationPreferences) async -> WKNavigationActionPolicy {
        guard action.navigationType == .linkActivated, let url = action.request.url,
              ["http", "https", "mailto", "loopflow"].contains(url.scheme?.lowercased() ?? "") else { return .allow }
        if url.scheme?.lowercased() == "loopflow", let openDeepLink {
            openDeepLink(url)
        } else {
            NSWorkspace.shared.open(url)
        }
        return .cancel
    }
}

#endif
