import SwiftUI
import UIKit
import WebKit
import XCTest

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

    @discardableResult
    func capture<Content: View>(_ view: Content, name: String, width: CGFloat = 390,
                                interact: ((UIWindow) async throws -> Void)? = nil) async throws -> UIImage {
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
        try await interact?(window)
        return try await capture(window, name: name)
    }

    @discardableResult
    func capture(_ window: UIWindow, name: String) async throws -> UIImage {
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
        let image = UIGraphicsImageRenderer(bounds: window.bounds).image { _ in
            XCTAssertTrue(window.drawHierarchy(in: window.bounds, afterScreenUpdates: true))
        }
        let attachment = XCTAttachment(image: image)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        return image
    }
}
