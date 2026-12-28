#if os(macOS)
import AppKit
import Loopflow
import SwiftUI
import WebKit

/// Only live, compiled pages receive the comments and operations bridge.
@MainActor
struct TaskHTMLBridge {
    let comments: ReviewComments
    let readImage: ReviewPageBridge.ReadImage
    let localDirectoryOverride: @MainActor () async throws -> String?
}

@MainActor
private final class LoopflowScriptMessageHandler: NSObject, WKScriptMessageHandlerWithReply {
    let page: ReviewPageBridge
    let localDirectoryOverride: @MainActor () async throws -> String?

    init(bridge: TaskHTMLBridge, path: String, html: String) {
        page = ReviewPageBridge(comments: bridge.comments, path: path, html: html, readImage: bridge.readImage)
        localDirectoryOverride = bridge.localDirectoryOverride
    }

    func userContentController(
        _ userContentController: WKUserContentController,
        didReceive message: WKScriptMessage
    ) async -> (Any?, String?) {
        guard message.frameInfo.isMainFrame else { return (NSNull(), nil) }
        guard let payload = message.body as? [String: Any],
              let type = payload["type"] as? String else {
            return (nil, "Invalid bridge message")
        }
        switch type {
        case "ready", "sync", "image":
            return (await page.reply(to: payload), nil)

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
                guard await Self.confirmOperation(operation, in: message.webView?.window) else {
                    return (["cancelled": true], nil)
                }
                let raw = try await ServerClient.rawOperation(operation, requestID: payload["idempotency_key"] as? String)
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

    private static func confirmOperation(_ operation: JSONValue, in window: NSWindow?) async -> Bool {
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

/// Pages run their scripts offline. Only in-page anchors stay in WebKit.
/// A rewrite reloads in place at the same scroll position.
struct TaskHTMLView: View {
    let path: String
    let html: String
    let baseURL: URL?
    var fragment: String? = nil
    var bridge: TaskHTMLBridge? = nil
    var fragmentChanged: @MainActor (String?) -> Void = { _ in }
    let openLink: @MainActor (TerminalHyperlink) -> Void

    @State private var displayedHTML: String?
    @State private var page: WebPage?
    @State private var links: ReviewPageLinks?
    @State private var rulesUnavailable = false

    var body: some View {
        Group {
            if let page {
                WebView(page)
            } else if rulesUnavailable {
                Text("Page unavailable: network blocking could not be set up.")
            } else {
                Color.clear
            }
        }
        // A rewrite must not cancel the visible page's arrival while it
        // can still receive clicks during the debounce.
        .task(id: html) {
            if displayedHTML != nil {
                do { try await Task.sleep(for: .milliseconds(800)) } catch { return }
            }
            displayedHTML = html
        }
        .task(id: displayedHTML) {
            if let displayedHTML { await show(displayedHTML) }
        }
        .onChange(of: fragment) {
            guard let links, links.show(fragment), let page else { return }
            Task { await links.applyFragment(in: page) }
        }
        .onChange(of: page?.url) {
            links?.observe(page?.url, report: fragmentChanged)
        }
        .onChange(of: bridge?.comments.savedPageState(path: path)) { _, state in
            guard let page, bridge != nil else { return }
            Task {
                _ = try? await page.callJavaScript(
                    ReviewPageBridge.applyState,
                    arguments: ["state": ReviewPageBridge.foundationState(state)], contentWorld: .page)
            }
        }
    }

    private func show(_ html: String) async {
        let links = links ?? ReviewPageLinks(path: path, baseURL: baseURL, fragment: fragment, openLink: openLink)
        self.links = links
        links.openLink = openLink
        // A rewritten document gets its own handler and image manifest.
        guard let rules = await ReviewPageRules.offline() else {
            rulesUnavailable = true
            return
        }
        guard !Task.isCancelled else { return }
        let configuration = WebPage.Configuration()
        configuration.userContentController.add(rules)
        configuration.userContentController.keepEmbeddedPageFocusLocal()
        links.install(in: configuration.userContentController)
        if let bridge {
            configuration.userContentController.addScriptMessageHandler(
                LoopflowScriptMessageHandler(bridge: bridge, path: path, html: html),
                contentWorld: .page, name: ReviewPageBridge.handlerName)
        }
        // Read once at rewrite time. An offscreen page can scroll without
        // publishing any scroll geometry changes to SwiftUI.
        let offset = try? await page?.callJavaScript("return [scrollX, scrollY]", contentWorld: .defaultClient) as? [Double]
        guard !Task.isCancelled else { return }
        let page = WebPage(configuration: configuration, navigationDecider: links)
        links.depart(baseURL: baseURL)
        self.page = page
        do {
            // Offscreen WebKit can omit the final navigation event. Wait for
            // the document's scripts after commit, independent of painting.
            for try await event in page.load(html: html, baseURL: links.document) {
                if event == .committed { break }
            }
            try Task.checkCancellation()
            _ = try await page.callJavaScript("""
                if (document.readyState === "loading") {
                    await new Promise(resolve => document.addEventListener("DOMContentLoaded", () => resolve(), {once: true}));
                }
                """, contentWorld: .defaultClient)
            try Task.checkCancellation()
            await links.arrive(in: page)
            if let offset, !Task.isCancelled {
                _ = try await page.callJavaScript("scrollTo(...offset)", arguments: ["offset": offset],
                                                  contentWorld: .defaultClient)
            }
        } catch { return }
    }
}

private extension WKUserContentController {
    /// Embedded documents may move focus within their own fields once they
    /// have the keyboard. Loading one must not move AppKit's first responder.
    func keepEmbeddedPageFocusLocal() {
        addUserScript(WKUserScript(source: #"""
        (() => {
            window.focus = () => {};
            const focus = HTMLElement.prototype.focus;
            HTMLElement.prototype.focus = function (...args) {
                if (document.hasFocus()) focus.apply(this, args);
            };
            const withheld = new WeakSet();
            function hold(el) {
                if (!el.hasAttribute("autofocus") || el.inert) return;
                el.inert = true;
                withheld.add(el);
            }
            function release() {
                for (const el of document.querySelectorAll("[inert]"))
                    if (withheld.delete(el)) el.inert = false;
            }
            // Removing the attribute does not cancel WebKit's queued autofocus.
            new MutationObserver(records => {
                if (document.hasFocus()) return;
                for (const record of records) {
                    if (record.type === "attributes") hold(record.target);
                    else for (const node of record.addedNodes) {
                        if (!(node instanceof Element)) continue;
                        hold(node);
                        node.querySelectorAll("[autofocus]").forEach(hold);
                    }
                }
            }).observe(document, {subtree: true, childList: true, attributes: true, attributeFilter: ["autofocus"]});
            window.addEventListener("focus", release);
            window.addEventListener("pointerdown", release, {capture: true});
        })();
        """#, injectionTime: .atDocumentStart, forMainFrameOnly: false))
    }
}

#endif
