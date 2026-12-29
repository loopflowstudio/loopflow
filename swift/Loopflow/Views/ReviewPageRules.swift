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
#if os(macOS)
    public typealias Browser = WebPage
#else
    public typealias Browser = WKWebView
#endif

    private static let showFragment = "location.hash = fragment ? '#' + fragment : '';"

    private let path: String
    private weak var page: Browser?
    public private(set) var document: URL
    private var awaitingInitialLoad = true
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
    public func show(_ fragment: String?) {
        guard self.fragment != fragment else { return }
        self.fragment = fragment
        if let page { Task { await applyFragment(in: page) } }
    }

    public func depart(baseURL: URL?) {
        page = nil
        awaitingInitialLoad = true
        document = baseURL ?? URL(string: "about:blank")!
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
        guard page != nil, let url, let anchor = url == document ? "" : url.reviewAnchor(in: document) else { return }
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

    func decide(_ type: WKNavigationType, _ url: URL?, mainFrame: Bool?) -> WKNavigationActionPolicy {
        if type == .linkActivated {
            let policy = activate(url)
            // An anchor targeting a subframe could load the main file from disk.
            return mainFrame == true ? policy : .cancel
        }
        guard type == .other, let url, let mainFrame else { return .cancel }
        guard mainFrame else {
            return ["about:blank", "about:srcdoc"].contains(url.absoluteString) ? .allow : .cancel
        }
        // A script can navigate back to the same URL before arrive(in:) runs.
        if awaitingInitialLoad, url == document {
            awaitingInitialLoad = false
            return .allow
        }
        return url.reviewAnchor(in: document) != nil ? .allow : .cancel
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
