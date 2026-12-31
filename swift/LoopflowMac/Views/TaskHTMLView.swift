#if os(macOS)
import AppKit
import Loopflow
import LoopflowDesign
import SwiftUI
import WebKit

/// Only live, compiled pages receive the comments and operations bridge.
@MainActor
struct TaskHTMLBridge {
    let comments: ReviewComments
    let readImage: ReviewPageBridge.ReadImage
}

@MainActor
private final class LoopflowScriptMessageHandler: NSObject, WKScriptMessageHandlerWithReply {
    let document: ReviewPageBridge

    init(bridge: TaskHTMLBridge, path: String, html: String) {
        document = ReviewPageBridge(comments: bridge.comments, path: path, html: html, readImage: bridge.readImage)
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
            return (await document.reply(to: payload), nil)

        case "operation":
            guard let rawOperation = payload["operation"] as? [String: Any],
                  let data = try? JSONSerialization.data(withJSONObject: rawOperation),
                  let operation = try? JSONDecoder().decode(JSONValue.self, from: data) else {
                return (["error": "Invalid operation payload"], nil)
            }
            do {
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
    var fragment: String? = nil
    var bridge: TaskHTMLBridge? = nil
    var fragmentChanged: @MainActor (String?) -> Void = { _ in }
    let openLink: @MainActor (TerminalHyperlink) -> Void

    private struct Document {
        let page: WebPage
        let bridge: ReviewPageBridge?
        let missedFiles: ReviewPageMissedFiles
    }

    @State private var displayedHTML: String?
    @State private var document: Document?
    @State private var links: ReviewPageLinks?
    @State private var rulesUnavailable = false

    var body: some View {
        Group {
            if let document {
                VStack(spacing: Spacing.sm) {
                    if document.missedFiles.found {
                        InlineCallout(ReviewPageMissedFiles.sentence, detail: ReviewPageMissedFiles.detail, tone: .neutral)
                    }
                    WebView(document.page)
                }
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
        .onChange(of: fragment) { links?.show(fragment) }
        .onChange(of: document?.page.url) {
            links?.observe(document?.page.url, report: fragmentChanged)
        }
        .onChange(of: bridge?.comments.savedPageState(path: path)) {
            guard let document else { return }
            Task {
                guard let arguments = document.bridge?.takePendingState() else { return }
                _ = try? await document.page.callJavaScript(ReviewPageBridge.applyState, arguments: arguments, contentWorld: .page)
            }
        }
    }

    private func show(_ html: String) async {
        let links = links ?? ReviewPageLinks(path: path, fragment: fragment, openLink: openLink)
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
        let missedFiles = ReviewPageMissedFiles()
        missedFiles.install(in: configuration.userContentController)
        let handler = bridge.map { LoopflowScriptMessageHandler(bridge: $0, path: path, html: html) }
        if let handler {
            configuration.userContentController.addScriptMessageHandler(
                handler, contentWorld: .page, name: ReviewPageBridge.handlerName)
        }
        // Read once at rewrite time. An offscreen page can scroll without
        // publishing any scroll geometry changes to SwiftUI.
        let offset = try? await document?.page.callJavaScript("return [scrollX, scrollY]", contentWorld: .defaultClient) as? [Double]
        guard !Task.isCancelled else { return }
        let page = WebPage(configuration: configuration, navigationDecider: links)
        links.depart()
        document = Document(page: page, bridge: handler?.document, missedFiles: missedFiles)
        do {
            // Offscreen WebKit can omit the final navigation event. Wait for
            // the document's scripts after commit, independent of painting.
            for try await event in page.load(html: html) {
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
