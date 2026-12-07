#if os(macOS)
import AppKit
import Loopflow
import SwiftUI
import WebKit

extension WKUserContentController {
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

/// The workspace's live web views, one per URL tab. A page keeps its history
/// across re-renders and pane moves until its tab closes.
@MainActor
final class BrowserPages {
    private var views: [String: NonStealingWKWebView] = [:]

    func view(for id: String, url: URL) -> NonStealingWKWebView {
        if let view = views[id] { return view }
        let configuration = WKWebViewConfiguration()
        configuration.userContentController.keepEmbeddedPageFocusLocal()
        let view = NonStealingWKWebView(frame: .zero, configuration: configuration)
        view.allowsBackForwardNavigationGestures = true
        view.load(URLRequest(url: url))
        views[id] = view
        return view
    }

    func release(_ id: String) { views[id] = nil }
}

/// Only the focused pane or a direct click may give WebKit the keyboard.
final class NonStealingWKWebView: WKWebView {
    var allowsProgrammaticFocus = false
    var onFocus: (() -> Void)?
    private var handlingClick = false

    override var acceptsFirstResponder: Bool {
        (allowsProgrammaticFocus || handlingClick) && super.acceptsFirstResponder
    }

    override func becomeFirstResponder() -> Bool {
        (allowsProgrammaticFocus || handlingClick) && super.becomeFirstResponder()
    }

    override func mouseDown(with event: NSEvent) {
        handlingClick = true
        defer { handlingClick = false }
        onFocus?()
        if window?.firstResponder !== self { window?.makeFirstResponder(self) }
        super.mouseDown(with: event)
    }
}

/// A web page in the browser pane. Only http and https reach it (`BrowserTab.page`).
struct BrowserPageView: View {
    let pages: BrowserPages
    let id: String
    let url: URL
    let isFocused: Bool
    let onFocus: () -> Void

    var body: some View {
        let page = pages.view(for: id, url: url)
        VStack(spacing: 0) {
            BrowserPageControls(page: page)
                .simultaneousGesture(TapGesture().onEnded { onFocus() })
            Divider()
            BrowserPageSurface(page: page, isFocused: isFocused, onFocus: onFocus)
        }
    }
}

/// Back, Forward and Reload, enabled from the page's own history.
private struct BrowserPageControls: View {
    let page: WKWebView
    @State private var canGoBack = false
    @State private var canGoForward = false
    @State private var address = ""
    @Environment(\.palette) private var palette

    var body: some View {
        HStack(spacing: Spacing.xs) {
            Button { page.goBack() } label: { Image(systemName: "chevron.left") }
                .disabled(!canGoBack).help("Back").accessibilityIdentifier("browser-back")
            Button { page.goForward() } label: { Image(systemName: "chevron.right") }
                .disabled(!canGoForward).help("Forward").accessibilityIdentifier("browser-forward")
            Button { page.reload() } label: { Image(systemName: "arrow.clockwise") }
                .help("Reload").accessibilityIdentifier("browser-reload")
            Text(address).lineLimit(1).truncationMode(.middle).foregroundStyle(palette.textSecondary)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(LoopflowButtonStyle())
        .padding(.horizontal, Spacing.xs).padding(.vertical, Spacing.xxs)
        .onReceive(page.publisher(for: \.canGoBack)) { canGoBack = $0 }
        .onReceive(page.publisher(for: \.canGoForward)) { canGoForward = $0 }
        .onReceive(page.publisher(for: \.url)) { address = $0?.absoluteString ?? "" }
    }
}

private struct BrowserPageSurface: NSViewRepresentable {
    let page: NonStealingWKWebView
    let isFocused: Bool
    let onFocus: () -> Void

    func makeNSView(context: Context) -> Container { Container() }

    /// The retained page moves into whichever container shows it.
    func updateNSView(_ container: Container, context: Context) {
        container.onFocus = onFocus
        let moved = page.superview !== container
        let enteringFocus = isFocused && (!page.allowsProgrammaticFocus || moved)
        page.allowsProgrammaticFocus = isFocused
        if moved {
            page.removeFromSuperview()
            page.frame = container.bounds
            page.autoresizingMask = [.width, .height]
            container.addSubview(page)
            page.onFocus = { [weak container] in container?.onFocus?() }
        }
        if enteringFocus { container.focusPage() }
    }

    static func dismantleNSView(_ container: Container, coordinator: ()) {
        container.page?.allowsProgrammaticFocus = false
        container.page?.onFocus = nil
    }

    final class Container: NSView {
        var onFocus: (() -> Void)?
        var page: NonStealingWKWebView? { subviews.first as? NonStealingWKWebView }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            focusPage()
        }

        func focusPage() {
            guard let page, page.allowsProgrammaticFocus, let window, window.attachedSheet == nil else { return }
            if let responder = window.firstResponder as? NSView, responder.isDescendant(of: page) { return }
            window.makeFirstResponder(page)
        }
    }
}
#endif
