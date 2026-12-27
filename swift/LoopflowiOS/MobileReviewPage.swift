import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI
import WebKit

struct MobileReviewPage: View {
    let html: String
    let path: String
    let client: RemoteMobileClient
    let interaction: (comments: ReviewComments, readImage: ReviewPageBridge.ReadImage)?
    let openDeepLink: (URL) -> Void

    @State private var rules: WKContentRuleList?
    @State private var unavailable = false
    @State private var confirmation: Confirmation?

    private struct Confirmation {
        let kind: String
        let details: String
        let response: CheckedContinuation<Bool, Never>
    }

    var body: some View {
        Group {
            if let rules {
                Browser(html: html, rules: rules, path: path, interaction: interaction, openDeepLink: openDeepLink,
                        state: interaction?.comments.savedPageState(path: path), operation: runOperation)
                    .id(html)
            } else if unavailable {
                StateView("Page unavailable", sentence: "Network blocking could not be set up.")
            } else {
                ProgressView()
            }
        }
        .alert("Run \(confirmation?.kind ?? "operation")?", isPresented: Binding(
            get: { confirmation != nil }, set: { _ in }
        )) {
            Button("Cancel", role: .cancel) { answer(false) }
            Button("Run") { answer(true) }
        } message: {
            Text(verbatim: confirmation?.details ?? "")
        }
        .onDisappear { answer(false) }
        .task {
            rules = await ReviewPageRules.offline()
            unavailable = rules == nil
        }
    }

    private func answer(_ accepted: Bool) {
        let waiting = confirmation
        confirmation = nil
        waiting?.response.resume(returning: accepted)
    }

    private func runOperation(_ payload: [String: Any]) async -> [String: Any] {
        guard let operation = payload["operation"], JSONSerialization.isValidJSONObject(operation),
              let data = try? JSONSerialization.data(withJSONObject: operation, options: [.prettyPrinted, .sortedKeys]),
              let value = try? JSONDecoder().decode(JSONValue.self, from: data),
              case .string(let kind) = value["kind"] else { return ["error": "Invalid operation payload"] }
        guard confirmation == nil else { return ["cancelled": true] }
        let accepted = await withCheckedContinuation { response in
            confirmation = Confirmation(kind: kind, details: String(decoding: data, as: UTF8.self), response: response)
        }
        guard accepted else { return ["cancelled": true] }
        do {
            let raw = try await client.runPageOperation(value, requestID: payload["idempotency_key"] as? String)
            let result = try JSONSerialization.jsonObject(with: raw.bytes, options: .fragmentsAllowed)
            return ["result": result]
        } catch {
            return ["error": error.localizedDescription]
        }
    }

    private struct Browser: UIViewRepresentable {
        let html: String
        let rules: WKContentRuleList
        let path: String
        let interaction: (comments: ReviewComments, readImage: ReviewPageBridge.ReadImage)?
        let openDeepLink: (URL) -> Void
        let state: JSONValue?
        let operation: @MainActor ([String: Any]) async -> [String: Any]

        func makeCoordinator() -> Coordinator {
            let bridge = interaction.map {
                ReviewPageBridge(comments: $0.comments, path: path, html: html, readImage: $0.readImage)
            }
            return Coordinator(bridge: bridge, openDeepLink: openDeepLink, operation: operation)
        }

        func makeUIView(context: Context) -> WKWebView {
            let configuration = WKWebViewConfiguration()
            configuration.websiteDataStore = .nonPersistent()
            configuration.userContentController.add(rules)
            if context.coordinator.bridge != nil, html.contains(ReviewPageBridge.stamp) {
                configuration.userContentController.addScriptMessageHandler(context.coordinator, contentWorld: .page,
                                                                            name: ReviewPageBridge.handlerName)
            }
            let view = WKWebView(frame: .zero, configuration: configuration)
            view.navigationDelegate = context.coordinator
            context.coordinator.state = state
            view.loadHTMLString(html, baseURL: nil)
            return view
        }

        func updateUIView(_ view: WKWebView, context: Context) {
            let coordinator = context.coordinator
            if coordinator.state != state {
                coordinator.state = state
                view.callAsyncJavaScript(ReviewPageBridge.applyState,
                                         arguments: ["state": ReviewPageBridge.foundationState(state)],
                                         in: nil, in: .page, completionHandler: nil)
            }
        }
    }

    private final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandlerWithReply {
        let bridge: ReviewPageBridge?
        let openDeepLink: (URL) -> Void
        let operation: @MainActor ([String: Any]) async -> [String: Any]
        var state: JSONValue?

        init(bridge: ReviewPageBridge?, openDeepLink: @escaping (URL) -> Void,
             operation: @escaping @MainActor ([String: Any]) async -> [String: Any]) {
            self.bridge = bridge
            self.openDeepLink = openDeepLink
            self.operation = operation
        }

        func userContentController(_ userContentController: WKUserContentController,
                                   didReceive message: WKScriptMessage) async -> (Any?, String?) {
            guard let bridge, message.frameInfo.isMainFrame, let payload = message.body as? [String: Any] else {
                return (NSNull(), nil)
            }
            if payload["type"] as? String == "operation" {
                return (await operation(payload), nil)
            }
            return (await bridge.reply(to: payload), nil)
        }

        func webView(_ webView: WKWebView, decidePolicyFor action: WKNavigationAction) async -> WKNavigationActionPolicy {
            guard let url = action.request.url else { return .cancel }
            if action.navigationType == .linkActivated {
                if url.scheme?.lowercased() == "loopflow" { openDeepLink(url) }
                else if ["http", "https", "mailto"].contains(url.scheme?.lowercased() ?? "") {
                    await UIApplication.shared.open(url)
                }
                return .cancel
            }
            return url.absoluteString == "about:blank" ? .allow : .cancel
        }
    }
}
