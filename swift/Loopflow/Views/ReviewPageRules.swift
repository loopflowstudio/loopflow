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

/// Preserve the authored path before WebKit normalizes ../, rewrites absolute
/// paths on about:blank, or discards file: and javascript: clicks altogether.
@MainActor
public final class ReviewPageLinks: NSObject, WKScriptMessageHandler {
    private static let showFragment = "location.hash = fragment ? '#' + fragment : '';"

    private let path: String
    private var arrived = false
    public private(set) var document: URL
    private var fragment: String?
    public var openLink: @MainActor (TerminalHyperlink) -> Void

    public init(path: String, baseURL: URL?, fragment: String? = nil,
                openLink: @escaping @MainActor (TerminalHyperlink) -> Void) {
        self.path = path
        document = baseURL ?? URL(string: "about:blank")!
        self.fragment = fragment
        self.openLink = openLink
    }

    /// A followed link can move the destination while the document is loading.
    public func show(_ fragment: String?) -> Bool {
        guard self.fragment != fragment else { return false }
        self.fragment = fragment
        return arrived
    }

    public func depart(baseURL: URL?) {
        arrived = false
        document = baseURL ?? URL(string: "about:blank")!
    }

    private func arrive(apply: () async -> Void) async {
        var applied: String?
        while applied != fragment {
            applied = fragment
            await apply()
            guard !Task.isCancelled else { return }
        }
        arrived = true
    }

    /// replaceState moves the URL without firing hashchange. Record it before
    /// reporting so the resulting address update never writes the hash back.
    public func observe(_ url: URL?, report: (String?) -> Void) {
        guard arrived, let url else { return }
        let next: String?
        if url == document {
            next = nil
        } else {
            guard let anchor = url.reviewAnchor(in: document) else { return }
            next = anchor.isEmpty ? nil : anchor.removingPercentEncoding ?? anchor
        }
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
            if (href.includes("#") && typeof link.href === "string" &&
                link.href.split("#")[0] === location.href.split("#")[0]) return;
            event.preventDefault();
            window.webkit.messageHandlers.reviewLink.postMessage(href);
        });
        """#, injectionTime: .atDocumentStart, forMainFrameOnly: true, in: .defaultClient))
    }

    public func userContentController(_ controller: WKUserContentController, didReceive message: WKScriptMessage) {
        guard message.frameInfo.isMainFrame, let href = message.body as? String else { return }
        _ = activate(URL(string: href))
    }

    private func activate(_ url: URL?) -> WKNavigationActionPolicy {
        guard let url else {
            openLink(.refused("Invalid link."))
            return .cancel
        }
        guard let link = TerminalHyperlink(pageLink: url, from: path, in: document) else { return .allow }
        openLink(link)
        return .cancel
    }
}

#if os(macOS)
extension ReviewPageLinks: WebPage.NavigationDeciding {
    public func arrive(in page: WebPage) async {
        await arrive { await applyFragment(in: page) }
    }

    public func applyFragment(in page: WebPage) async {
        _ = try? await page.callJavaScript(Self.showFragment, arguments: ["fragment": fragment ?? ""], contentWorld: .page)
    }

    public func decidePolicy(for action: WebPage.NavigationAction,
                             preferences: inout WebPage.NavigationPreferences) async -> WKNavigationActionPolicy {
        action.navigationType == .linkActivated ? activate(action.request.url) : .allow
    }
}
#else
extension ReviewPageLinks: WKNavigationDelegate {
    public func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
        if action.navigationType == .linkActivated { return activate(action.request.url) }
        guard let url = action.request.url else { return .cancel }
        if url == document { return .allow }
        return TerminalHyperlink(pageLink: url, from: path, in: document) == nil ? .allow : .cancel
    }

    public func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        Task { await arrive { await applyFragment(in: webView) } }
    }

    public func applyFragment(in webView: WKWebView) async {
        _ = try? await webView.callAsyncJavaScript(Self.showFragment, arguments: ["fragment": fragment ?? ""],
                                                   in: nil, contentWorld: .page)
    }
}
#endif
