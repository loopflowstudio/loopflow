import LoopflowDesign
import SwiftUI
import WebKit

/// One compiled rule list blocks every network scheme for rendered pages.
@MainActor
public enum ReviewPageRules {
    private static var compiled: Task<WKContentRuleList?, Never>?
    private static let rules = #"""
    [{"trigger":{"url-filter":"^https?://"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^wss?://"},"action":{"type":"block"}},
     {"trigger":{"url-filter":"^ftp://"},"action":{"type":"block"}}]
    """#

    public static func offline() async -> WKContentRuleList? {
        let compiled = compiled ?? Task {
            try? await WKContentRuleListStore.default().compileContentRuleList(
                forIdentifier: "loopflow-offline-pages", encodedContentRuleList: rules)
        }
        Self.compiled = compiled
        let result = await compiled.value
        if result == nil, Self.compiled == compiled { Self.compiled = nil }
        return result
    }
}

/// Each loaded document owns its own result, including during a live rewrite.
@MainActor @Observable
public final class ReviewPageFileNotice: NSObject, WKScriptMessageHandler {
    private var isVisible = false

    public func above(_ browser: some View, retained: Bool) -> some View {
        VStack(spacing: Spacing.sm) {
            if isVisible {
                if retained {
                    InlineCallout("Files beside this page were not kept.", tone: .neutral)
                } else {
                    InlineCallout("Files beside this page did not load",
                                  detail: "Embed files directly or use data: URIs. For PNG and JPEG files under .lf/scratch/, use lf page build.",
                                  tone: .neutral)
                }
            }
            browser
        }
    }

    public func install(in controller: WKUserContentController) {
        controller.add(self, contentWorld: .defaultClient, name: "reviewMissedFile")
        controller.addUserScript(WKUserScript(source: #"""
        (() => {
            const listeners = new AbortController();
            const attributes = { link: "href", object: "data" };
            function report(element) {
                const path = element.getAttribute(attributes[element.localName] ?? "src")?.trim();
                if (!path || /^(#|\/\/|[a-z][a-z0-9+.-]*:)/i.test(path)) return false;
                listeners.abort();
                window.webkit.messageHandlers.reviewMissedFile.postMessage(true);
                return true;
            }

            // Includes images and scripts inserted after the initial load.
            window.addEventListener("error", ({ target }) => {
                if (target.matches?.("img:not([data-lf-src]), script")) report(target);
            }, { capture: true, signal: listeners.signal });

            // On about:blank these elements can fail without an error event.
            document.addEventListener("DOMContentLoaded", () => {
                for (const el of document.querySelectorAll(
                    'link[rel~="stylesheet"][href], iframe[src]:not([srcdoc]), object[data], ' +
                    'video[src], audio[src], video > source[src], audio > source[src]'
                )) {
                    if (!el.sheet && report(el)) break;
                }
            }, { once: true, signal: listeners.signal });
        })();
        """#, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient))
    }

    public func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame else { return }
        isVisible = true
    }
}

/// Preserve the authored path before WebKit normalizes ../, rewrites absolute
/// paths on about:blank, or discards file: and javascript: clicks altogether.
@MainActor
public final class ReviewPageLinks: NSObject, WKScriptMessageHandler {
#if os(macOS)
    public typealias Browser = WebPage
#else
    public typealias Browser = WKWebView
#endif

    private static let showFragment = "location.hash = fragment ? '#' + fragment : '';"

    private let path: String
    private weak var page: Browser?
    private var awaitingInitialLoad = true
    private var fragment: String?
    public var openLink: @MainActor (TerminalHyperlink) -> Void

    public init(path: String, fragment: String? = nil,
                openLink: @escaping @MainActor (TerminalHyperlink) -> Void) {
        self.path = path
        self.fragment = fragment
        self.openLink = openLink
    }

    /// A followed link can move the destination while the document is loading.
    public func show(_ fragment: String?) {
        guard self.fragment != fragment else { return }
        self.fragment = fragment
        if let page { Task { await applyFragment(in: page) } }
    }

    public func depart() {
        page = nil
        awaitingInitialLoad = true
    }

    public func arrive(in page: Browser) async {
        var applied: String?
        while applied != fragment {
            applied = fragment
            await applyFragment(in: page)
            guard !Task.isCancelled else { return }
        }
        self.page = page
    }

    private func applyFragment(in page: Browser) async {
        let arguments = ["fragment": fragment ?? ""]
#if os(macOS)
        _ = try? await page.callJavaScript(Self.showFragment, arguments: arguments, contentWorld: .page)
#else
        _ = try? await page.callAsyncJavaScript(Self.showFragment, arguments: arguments, in: nil, contentWorld: .page)
#endif
    }

    /// replaceState moves the URL without firing hashchange. Record it before
    /// reporting so the resulting address update never writes the hash back.
    public func observe(_ url: URL?, report: (String?) -> Void) {
        guard page != nil, let url, let anchor = url == .reviewDocument ? "" : url.reviewAnchor else { return }
        let next = anchor.isEmpty ? nil : anchor.removingPercentEncoding ?? anchor
        guard next != fragment else { return }
        fragment = next
        report(next)
    }

    public func install(in controller: WKUserContentController) {
        controller.add(self, contentWorld: .defaultClient, name: "reviewLink")
        controller.addUserScript(WKUserScript(source: #"""
        window.addEventListener("click", event => {
            if (event.defaultPrevented) return;
            const link = event.composedPath().find(node => node.matches?.("a[href], area[href]"));
            if (!link) return;
            const href = link.getAttribute("href").trim();
            if (href.startsWith("#")) return;
            if (/^[a-z][a-z0-9+.-]*:/i.test(href) && !/^(file|javascript):/i.test(href)) return;
            event.preventDefault();
            window.webkit.messageHandlers.reviewLink.postMessage(href);
        });
        """#, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient))
    }

    public func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let href = message.body as? String else { return }
        _ = activate(URL(string: href))
    }

    func decide(_ type: WKNavigationType, _ url: URL?, mainFrame: Bool?) -> WKNavigationActionPolicy {
        if type == .linkActivated {
            let policy = activate(url)
            return mainFrame == true ? policy : .cancel
        }
        guard type == .other, let url, let mainFrame else { return .cancel }
        guard mainFrame else {
            return ["about:blank", "about:srcdoc"].contains(url.absoluteString) ? .allow : .cancel
        }
        // A script can navigate back to the same URL before arrive(in:) runs.
        if awaitingInitialLoad, url == .reviewDocument {
            awaitingInitialLoad = false
            return .allow
        }
        return url.reviewAnchor != nil ? .allow : .cancel
    }

    private func activate(_ url: URL?) -> WKNavigationActionPolicy {
        guard let url else {
            openLink(.refused("Invalid link."))
            return .cancel
        }
        guard let link = TerminalHyperlink(pageLink: url, from: path) else { return .allow }
        openLink(link)
        return .cancel
    }
}

#if os(macOS)
extension ReviewPageLinks: WebPage.NavigationDeciding {
    public func decidePolicy(for action: WebPage.NavigationAction,
                             preferences: inout WebPage.NavigationPreferences) async -> WKNavigationActionPolicy {
        decide(action.navigationType, action.request.url, mainFrame: action.target?.isMainFrame)
    }
}
#else
extension ReviewPageLinks: WKNavigationDelegate {
    public func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        decide(action.navigationType, action.request.url, mainFrame: action.targetFrame?.isMainFrame)
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Task { await arrive(in: webView) }
    }
}
#endif
