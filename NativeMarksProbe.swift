#if os(macOS)
import Foundation
import Testing
import WebKit
@testable import Loopflow
@testable import LoopflowMac

@MainActor
struct NativeMarksProbe {
    @Test func markedPage() async throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let path = ".lf/scratch/marks-demo.html"
        let html = try String(contentsOf: root.appendingPathComponent(path), encoding: .utf8)
        let comments = ReviewComments()
        let bridge = TaskHTMLBridge(comments: comments, path: path, readImage: { relative in
            let bytes = try Data(contentsOf: root.appendingPathComponent(relative))
            return TaskFileSnapshot(recoveries: [], issueIdentifier: "demo", taskId: "demo", path: relative,
                                    content: nil, data: bytes, state: .binary, revision: nil, readOnlyReason: nil, sizeBytes: UInt64(bytes.count))
        })
        let config = WKWebViewConfiguration()
        config.userContentController.add(try #require(await ReviewPageRules.offline()))
        config.userContentController.addScriptMessageHandler(bridge.makeMessageHandler(html: html), contentWorld: .page, name: ReviewPageBridge.handlerName)
        let web = WKWebView(frame: CGRect(x: 0, y: 0, width: 620, height: 780), configuration: config)
        web.loadHTMLString(html, baseURL: nil)
        try await eventually("load") { !web.isLoading }
        _ = try await web.callAsyncJavaScript("""
          document.querySelector("main").setPointerCapture = () => {};
          for (const img of document.images) {
            while (!img.src && img.isConnected) await new Promise(r=>setTimeout(r,10));
            if (!img.src) throw new Error("missing capture");
            await img.decode();
            const b=img.getBoundingClientRect();
            for (const type of ["pointerdown","pointerup"]) {
              img.dispatchEvent(new PointerEvent(type,{bubbles:true, isPrimary:true, clientX:b.left+100, clientY:b.top+120}));
            }
            const editor=document.querySelector(".lf-float-composer");
            [...editor.querySelectorAll("button")].find(b=>b.textContent==="Like").click();
            editor.querySelector(".lf-btn-accent").click();
          }
          return true;
          """, arguments: [:], in: nil, in: .page)
        try await eventually("Review notes arrive in Chat",timeout:.seconds(3)) { comments.composites.count == 2 }
        let model = SessionChatModel()
        model.apply(.available(ChatTranscript(source: .read)))
        var body = ""
        await model.submit(including: comments, attachImage: { image in try await image.save(in: root.path) }) { message, _, _ in
            body = message
            return .init(steerID: "demo", sentence: "Saved")
        }
        print(body)
        #expect(body.contains("#1 [Like]") && body.contains("#2 [Like]"))
        #expect(body.components(separatedBy: "\n\n").count == 3)
        #expect(comments.composites.isEmpty)
    }
}
#endif
