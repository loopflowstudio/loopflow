import Loopflow
import LoopflowDesign
import SwiftUI
import UIKit
import WebKit
import XCTest
@testable import LoopflowiOS

extension View {
    func scene(_ theme: ThemeDefinition, phase: ScenePhase = .active) -> some View {
        environment(\.scenePhase, phase).environment(\.theme, theme)
            .environment(\.palette, theme.palette).environment(\.colorScheme, theme.colorScheme)
    }
}

enum TypingTraits { case raw, literal, prose }

@MainActor
func assertTyping(_ input: UIKeyInput, _ expected: TypingTraits,
                  file: StaticString = #filePath, line: UInt = #line) {
    XCTAssertEqual(input.autocorrectionType, expected == .literal ? .no : .default, file: file, line: line)
    XCTAssertEqual(input.autocapitalizationType, expected == .literal ? UITextAutocapitalizationType.none : .sentences,
                   file: file, line: line)
    XCTAssertEqual(input.smartQuotesType, expected == .raw ? .default : .no, file: file, line: line)
    XCTAssertEqual(input.smartDashesType, expected == .raw ? .default : .no, file: file, line: line)
    XCTAssertEqual(input.smartInsertDeleteType, expected == .raw ? .default : .no, file: file, line: line)
}

extension UIView {
    fileprivate func forEachView(_ visit: (UIView) -> Void) {
        visit(self)
        for child in subviews { child.forEachView(visit) }
    }

    func firstView<T: UIView>(_ type: T.Type, matching: (T) -> Bool = { _ in true }) -> T? {
        if let view = self as? T, matching(view) { return view }
        for child in subviews {
            if let match = child.firstView(type, matching: matching) { return match }
        }
        return nil
    }
}

private struct UntilTimeout: Error {}
private let defaultWait: Duration = .seconds(10)

@MainActor
extension XCTestCase {
    static func until(for limit: Duration = defaultWait, file: StaticString = #filePath, line: UInt = #line,
                      _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + limit
        while await !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Condition did not hold within \(limit)", file: file, line: line)
                throw UntilTimeout()
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    @discardableResult
    static func mounted<T: UIView>(_ type: T.Type, in root: UIView, for limit: Duration = defaultWait,
                                   file: StaticString = #filePath, line: UInt = #line,
                                   matching: (T) -> Bool = { _ in true }) async throws -> T {
        var found: T?
        try await Self.until(for: limit, file: file, line: line) {
            found = root.firstView(type, matching: matching)
            return found != nil
        }
        return try XCTUnwrap(found, file: file, line: line)
    }

    func reviewPage(in window: UIWindow) async throws -> WKWebView {
        let at = Date.now
        let start = ContinuousClock.now
        var mounted, url, loaded: Int?
        defer {
            let time = at.formatted(Date.ISO8601FormatStyle(timeZone: .current).time(includingFractionalSeconds: true))
            func ms(_ value: Int?) -> String { value.map(String.init) ?? "-" }
            print("review-page-timing at=\(time) test=\"\(name)\" mounted_ms=\(ms(mounted)) url_ms=\(ms(url)) loaded_ms=\(ms(loaded))")
        }
        // One cold iOS 26.5 Simulator load took 14.5 s. The view mounted at
        // 369 ms and WebKit reported the Networking process launch at 11 s.
        return try await Self.mounted(WKWebView.self, in: window, for: .seconds(30)) { page in
            let elapsed = Int(start.elapsedMs)
            if mounted == nil { mounted = elapsed }
            guard page.url != nil else { return false }
            if url == nil { url = elapsed }
            guard !page.isLoading else { return false }
            loaded = elapsed
            return true
        }
    }

    private var savesScreenshots: Bool {
        ProcessInfo.processInfo.environment["LOOPFLOW_TEST_SCREENSHOTS"] == "1"
    }

    func capture<Content: View>(_ view: Content, name: String, width: CGFloat = 390,
                                interact: ((UIWindow) async throws -> Void)? = nil) async throws {
        guard interact != nil || savesScreenshots else { return }
        try await withWindow(view, width: width) { window in
            try await interact?(window)
            try await capture(window, name: name)
        }
    }

    func checkColor(_ image: UIImage, fill: ThemeRGB, theme: ThemeDefinition) throws {
        let width = Int(image.size.width), height = Int(image.size.height)
        let space = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: space,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.draw(try XCTUnwrap(image.cgImage), in: CGRect(origin: .zero, size: image.size))
        let bytes = try XCTUnwrap(context.data).assumingMemoryBound(to: UInt8.self)
        let rgb = fill.channels.map { Int(($0 * 255).rounded()) }
        // A word-sized patch excludes stray antialiased glyph pixels.
        var count = 0
        for i in stride(from: 0, to: width * height * 4, by: 4) {
            if abs(Int(bytes[i]) - rgb[0]) <= 1 && abs(Int(bytes[i + 1]) - rgb[1]) <= 1
                && abs(Int(bytes[i + 2]) - rgb[2]) <= 1 {
                count += 1
                if count > 300 { return }
            }
        }
        XCTFail("Expected a patch of \(fill.css) for \(theme.name)")
    }

    func capturePixels<Content: View>(_ view: Content, name: String, width: CGFloat = 390,
                                      interact: (UIWindow) async throws -> Void) async throws -> UIImage {
        try await withWindow(view, width: width) { window in
            try await interact(window)
            return try await capturePixels(window, name: name)
        }
    }

    func withWindow<Content: View, Value>(_ view: Content, width: CGFloat,
                                          run: (UIWindow) async throws -> Value) async throws -> Value {
        let controller = UIHostingController(rootView: view)
        // The test window doesn't draw the software keyboard. Keep its safe area
        // out of the host and out of nested navigation controllers.
        controller.safeAreaRegions = .container
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let previous = scene.keyWindow
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: width, height: 844)
        window.rootViewController = controller
        // Inputs can mount after navigation. Suppress the keyboard when they take focus.
        let center = NotificationCenter.default
        let editing = [UITextField.textDidBeginEditingNotification, UITextView.textDidBeginEditingNotification]
        let observers = editing.map { name in
            center.addObserver(forName: name, object: nil, queue: .main) { note in
                guard let view = note.object as? UIView else { return }
                MainActor.assumeIsolated {
                    guard view.window === window, view.inputView == nil else { return }
                    if let field = view as? UITextField { field.inputView = UIView() }
                    if let text = view as? UITextView { text.inputView = UIView() }
                    view.reloadInputViews()
                }
            }
        }
        window.makeKeyAndVisible()
        defer {
            observers.forEach { center.removeObserver($0) }
            window.isHidden = true
            previous?.makeKey()
        }
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        return try await run(window)
    }

    func capture(_ window: UIWindow, name: String) async throws {
        guard savesScreenshots else { return }
        _ = try await capturePixels(window, name: name)
    }

    private func capturePixels(_ window: UIWindow, name: String) async throws -> UIImage {
        let overlay = try await overlayWebPage(in: window)
        defer { overlay?.removeFromSuperview() }
        window.forEachView { view in
            (view as? UIStandardTextCursorView)?.isBlinking = false
            if let terminal = view as? GhosttySurfaceView {
                // Disable cursor blinking and select a steady block.
                terminal.feed(Data("\u{1b}[?12l\u{1b}[2 q".utf8))
                terminal.prepareFrame()
            }
        }
        let image = try await settledFrame(window, name: name)
        if savesScreenshots {
            let attachment = XCTAttachment(image: image)
            attachment.name = name
            attachment.lifetime = .keepAlways
            add(attachment)
        }
        return image
    }

    // UIKit omits WebKit's out-of-process drawing surface from drawHierarchy.
    private func overlayWebPage(in window: UIWindow) async throws -> UIImageView? {
        guard let browser = window.firstView(WKWebView.self) else { return nil }
        // A finished load can precede the first composited frame.
        _ = try await browser.callAsyncJavaScript("""
            await document.fonts.ready
            await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))
            """, arguments: [:], in: nil, contentWorld: .page)
        let config = WKSnapshotConfiguration()
        config.afterScreenUpdates = true
        let page = try await browser.takeSnapshot(configuration: config)
        let pixels = try XCTUnwrap(page.cgImage)
        var gray = [UInt8](repeating: 0, count: 128 * 128)
        try gray.withUnsafeMutableBytes { bytes in
            let context = try XCTUnwrap(CGContext(data: bytes.baseAddress, width: 128, height: 128,
                bitsPerComponent: 8, bytesPerRow: 128, space: CGColorSpaceCreateDeviceGray(), bitmapInfo: 0))
            context.draw(pixels, in: CGRect(x: 0, y: 0, width: 128, height: 128))
        }
        XCTAssertNotEqual(gray.min(), gray.max(), "The review page is blank")
        // Keep the page behind SwiftUI overlays such as the link confirmation.
        let snapshot = UIImageView(image: page)
        snapshot.frame = browser.bounds
        browser.addSubview(snapshot)
        return snapshot
    }

    private func settledFrame(_ window: UIWindow, name: String) async throws -> UIImage {
        let renderer = UIGraphicsImageRenderer(bounds: window.bounds)
        func draw(afterScreenUpdates: Bool) -> (image: UIImage, drawn: Bool) {
            var drawn = false
            let image = renderer.image { _ in
                drawn = window.drawHierarchy(in: window.bounds, afterScreenUpdates: afterScreenUpdates)
            }
            return (image, drawn)
        }

        var unchangedSince = ContinuousClock.now
        let deadline = unchangedSince + .seconds(4)
        var previous: CFData?
        // Forcing every draw keeps the iOS 26.5 Agents toolbar shadow changing past 4 s.
        while true {
            let sample = draw(afterScreenUpdates: false)
            let now = ContinuousClock.now
            if now > deadline {
                XCTFail("\(name) is still changing after 4 s. Freeze the animation or wait for it in interact.")
                break
            }
            if sample.drawn {
                let pixels = try XCTUnwrap(sample.image.cgImage?.dataProvider?.data)
                if pixels != previous {
                    previous = pixels
                    unchangedSince = now
                } else if now - unchangedSince >= .milliseconds(600) {
                    break
                }
            } else {
                previous = nil
                unchangedSince = now
            }
            try await Task.sleep(for: .milliseconds(16))
        }
        let final = draw(afterScreenUpdates: true)
        XCTAssertTrue(final.drawn)
        return final.image
    }
}
