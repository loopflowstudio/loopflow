import Foundation

/// Exercise the same page scripts and styles in both WebKit hosts.
enum RetainedPageFixture {
    static let handwritten = """
        <title>Reconnect review</title>
        <meta name="viewport" content="width=device-width, initial-scale=1">
        <style>html {color-scheme:light dark} body {margin:20px;font:16px/1.5 system-ui}</style>
        <h2>Reconnect review</h2>
        <p>The draft stays in the composer until the laptop reconnects.</p>
        """

    static let loadSibling = """
        document.querySelector("p").insertAdjacentHTML("afterend",
            '<img src="composer.png" alt="Composer while offline">');
        """

    static func compiled() throws -> String {
        #if os(iOS)
        let directory = Bundle(for: SessionChatTests.self).bundleURL.appendingPathComponent("page")
        #else
        let directory = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("rust/loopflow-definitions/src/builtins/page")
        #endif
        func asset(_ name: String) throws -> String {
            try String(contentsOf: directory.appendingPathComponent(name), encoding: .utf8)
        }
        return """
            <!doctype html><title>Reconnect review</title>
            <meta name="viewport" content="width=device-width, initial-scale=1">
            <style>\(try asset("theme.css"))\n\(try asset("base.css"))</style>
            <main class="lf-page">
            <h1>Retained QA</h1>
            <p>Confirmed one reply after reconnecting.</p>
            <img data-lf-src="composer.png" alt="Offline draft">
            <div data-choice="result" data-label="Keep this behavior?"><button>Keep</button><button>Revise</button></div>
            <button data-lf="{}">File follow-up</button>
            </main>
            <script type="application/json" id="lf-page">{"retained":{"unkept":{"composer.png":"Its file was gone when this page was kept."}}}</script>
            <script>\(try asset("runtime.js"))</script>
            """
    }

    static let readsAsRecord = """
        document.querySelector('[data-choice] button:disabled') !== null &&
        document.querySelector('[data-lf]:disabled') !== null &&
        document.querySelector('.lf-image-error')?.textContent === 'Offline draft: Its file was gone when this page was kept.' &&
        getComputedStyle(document.querySelector('main')).paddingBottom === '44px' &&
        !document.querySelector('.lf-dock, .lf-review-tools, .lf-float-pill') && !window.webkit?.messageHandlers?.loopflow
        """
}
