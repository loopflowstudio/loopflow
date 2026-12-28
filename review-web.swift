    @Test func twoReviewPagesShareMarksAndAnswersUntilSend() async throws {
        let root = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        let runtime = try String(contentsOf: root.appending(path: "rust/loopflow-definitions/src/builtins/page/runtime.js"),
                                 encoding: .utf8)
        let path = ".lf/scratch/plan.html"
        let image = try #require(Data(base64Encoded: reviewPNG.encoded))
        let html = """
            <title>Plan</title>
            <main><img data-lf-src="x.png" width="100" height="100"><div data-question="Next"></div></main>
            \(ReviewPageBridge.stamp)
            {"path":"\(path)","build_id":"1","images":[
              {"src":"x.png","path":".lf/scratch/x.png","sha256":"\(reviewPNG.digest)","mime":"image/png"}
            ]}</script>
            <script>\(runtime)</script>
            """
        try await withLiveFixture { first, _ in
            let second = first.store.window(for: WorkWindowID())
            let place = ViewAddress.Place.work(CompanionFixture.work)
            func mount(_ window: WorkWindow) throws -> (NSWindow, NSView) {
                let comments = try #require(window.reviewComments(for: place))
                let bridge = TaskHTMLBridge(comments: comments, readImage: { path in
                    TaskFileSnapshot(recoveries: [], issueIdentifier: "LOO-1", taskId: "work", path: path,
                                     content: nil, data: image, state: .binary, revision: nil, readOnlyReason: nil,
                                     sizeBytes: UInt64(image.count))
                }, localDirectoryOverride: { nil })
                return CompanionFixture.mount(TaskHTMLView(path: path, html: html, baseURL: nil,
                                                           bridge: bridge, openLink: { _ in }))
            }
            let (left, leftHost) = try mount(first)
            let (right, rightHost) = try mount(second)
            defer { left.contentView = nil; right.contentView = nil }
            let a = try await leftHost.waitForReviewPage(title: "Plan")
            let b = try await rightHost.waitForReviewPage(title: "Plan")
            for web in [a, b] {
                try await eventually("loaded capture", timeout: .seconds(5)) {
                    try await web.evaluateJavaScript("document.querySelector('img')?.naturalWidth > 0") as? Bool == true
                }
            }

            // Synthetic pointer events have no OS pointer to capture.
            _ = try await a.evaluateJavaScript("""
                document.querySelector('main').setPointerCapture = () => {};
                for (const type of ['pointerdown', 'pointerup']) {
                    document.querySelector('img').dispatchEvent(new PointerEvent(type, {
                        bubbles: true, isPrimary: true, pointerId: 1, clientX: 40, clientY: 40
                    }));
                }
                document.querySelector('.lf-mark-tags button').click();
                document.querySelector('.lf-float-composer .lf-btn-accent').click();
                """)
            let comments = try #require(second.reviewComments(for: place))
            try await eventually("mark in the second window", timeout: .seconds(5)) {
                try await b.evaluateJavaScript("document.querySelector('.lf-mark-number')?.textContent") as? String == "1"
            }
            let composite = try #require(comments.composites.first)
            _ = try await b.evaluateJavaScript("""
                const input = document.querySelector('[data-question] textarea');
                input.value = 'Check retry';
                input.dispatchEvent(new Event('input'));
                """)
            let answer = "document.querySelector('[data-question] textarea').value"
            try await eventually("answer in the first window", timeout: .seconds(5)) {
                try await a.evaluateJavaScript(answer) as? String == "Check retry"
            }
            #expect(comments.composites == [composite])
            comments.insert(route: .terminal) { $0.contains("#1") && $0.contains("Check retry") }
            #expect(comments.items.isEmpty && comments.composites.isEmpty)
            for web in [a, b] {
                try await eventually("cleared page", timeout: .seconds(5)) {
                    try await web.evaluateJavaScript("!document.querySelector('.lf-mark') && !\(answer)") as? Bool == true
                }
            }
        }
    }

