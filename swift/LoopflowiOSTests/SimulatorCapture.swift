import LoopflowDesign
import SwiftUI
import UIKit
import WebKit
import XCTest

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
    func firstView<T: UIView>(_ type: T.Type, matching: (T) -> Bool = { _ in true }) -> T? {
        if let view = self as? T, matching(view) { return view }
        for child in subviews {
            if let match = child.firstView(type, matching: matching) { return match }
        }
        return nil
    }
}

@MainActor
extension XCTestCase {
    static func until(for limit: Duration = .seconds(5), file: StaticString = #filePath, line: UInt = #line,
                      _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + limit
        while await !condition() {
            guard ContinuousClock.now < deadline else {
                return XCTFail("Condition did not hold within \(limit)", file: file, line: line)
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    static func reviewPage(in window: UIWindow) async throws -> WKWebView {
        func loaded() -> WKWebView? {
            window.firstView(WKWebView.self) { $0.url != nil && !$0.isLoading }
        }
        try await until { loaded() != nil }
        return try XCTUnwrap(loaded())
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

    func capturePixels<Content: View>(_ view: Content, name: String,
                                      interact: (UIWindow) async throws -> Void) async throws -> UIImage {
        try await withWindow(view, width: 390) { window in
            try await interact(window)
            let image = try await render(window)
            saveScreenshot(image, name: name)
            return image
        }
    }

    private func withWindow<Content: View, Value>(_ view: Content, width: CGFloat,
                                                  run: (UIWindow) async throws -> Value) async throws -> Value {
        let controller = UIHostingController(rootView: view)
        let scene = try XCTUnwrap(UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first)
        let previous = scene.keyWindow
        let window = UIWindow(windowScene: scene)
        window.frame = CGRect(x: 0, y: 0, width: width, height: 844)
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer {
            window.isHidden = true
            previous?.makeKey()
        }
        controller.view.frame = window.bounds
        controller.view.layoutIfNeeded()
        // Let SwiftUI install its navigation and safe-area layout.
        try await Task.sleep(for: .milliseconds(250))
        return try await run(window)
    }

    func capture(_ window: UIWindow, name: String) async throws {
        guard savesScreenshots else { return }
        saveScreenshot(try await render(window), name: name)
    }

    private func render(_ window: UIWindow) async throws -> UIImage {
        var overlay: UIImageView?
        defer { overlay?.removeFromSuperview() }
        // UIKit omits WebKit's out-of-process drawing surface from drawHierarchy.
        if let browser = window.firstView(WKWebView.self) {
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
            overlay = snapshot
        }
        return UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            XCTAssertTrue(window.drawHierarchy(in: window.bounds, afterScreenUpdates: true))
        }
    }

    private func saveScreenshot(_ image: UIImage, name: String) {
        guard savesScreenshots else { return }
        let attachment = XCTAttachment(image: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
    }
}
