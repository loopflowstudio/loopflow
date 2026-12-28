import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI
import WebKit

struct MobileReviewPage: View {
    let html: String
    let path: String
    var fragment: String? = nil
    let client: RemoteMobileClient
    let interaction: (comments: ReviewComments, readImage: ReviewPageBridge.ReadImage)?
    let openLink: @MainActor (TerminalHyperlink) -> Void
    var fragmentChanged: @MainActor (String?) -> Void = { _ in }

    @Environment(\.colorScheme) private var colorScheme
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
                Browser(page: self, rules: rules, state: interaction?.comments.savedPageState(path: path))
                    // iOS WebKit ignores ::selection. Match the document's prefers-color-scheme.
                    .tint((colorScheme == .dark ? LoopflowPalette.dark : .light).reviewPageSelectionTint)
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
        let page: MobileReviewPage
        let rules: WKContentRuleList
        let state: JSONValue?

        func makeCoordinator() -> Coordinator { Coordinator(page: page) }

        func makeUIView(context: Context) -> WKWebView {
            let coordinator = context.coordinator
            let configuration = WKWebViewConfiguration()
            configuration.websiteDataStore = .nonPersistent()
            configuration.userContentController.add(rules)
            coordinator.links.install(in: configuration.userContentController)
            if coordinator.bridge != nil {
                configuration.userContentController.addScriptMessageHandler(coordinator, contentWorld: .page,
                                                                            name: ReviewPageBridge.handlerName)
            }
            let view = WKWebView(frame: .zero, configuration: configuration)
            view.navigationDelegate = coordinator.links
            coordinator.state = state
            coordinator.urlObservation = view.observe(\.url) { [weak coordinator] view, _ in
                MainActor.assumeIsolated {
                    guard let coordinator else { return }
                    coordinator.links.observe(view.url, report: coordinator.page.fragmentChanged)
                }
            }
            view.loadHTMLString(page.html, baseURL: nil)
            return view
        }

        func updateUIView(_ view: WKWebView, context: Context) {
            let coordinator = context.coordinator
            coordinator.page = page
            coordinator.links.openLink = page.openLink
            coordinator.links.show(page.fragment)
            if coordinator.state != state {
                coordinator.state = state
                view.callAsyncJavaScript(ReviewPageBridge.applyState,
                                         arguments: ["state": ReviewPageBridge.foundationState(state)],
                                         in: nil, in: .page, completionHandler: nil)
            }
        }
    }

    @MainActor private final class Coordinator: NSObject, WKScriptMessageHandlerWithReply {
        let bridge: ReviewPageBridge?
        let links: ReviewPageLinks
        var urlObservation: NSKeyValueObservation?
        var page: MobileReviewPage
        var state: JSONValue?

        init(page: MobileReviewPage) {
            self.page = page
            links = ReviewPageLinks(path: page.path, baseURL: nil, fragment: page.fragment, openLink: page.openLink)
            if let interaction = page.interaction, page.html.contains(ReviewPageBridge.stamp) {
                bridge = ReviewPageBridge(comments: interaction.comments, path: page.path, html: page.html,
                                          readImage: interaction.readImage)
            } else {
                bridge = nil
            }
        }

        func userContentController(_ userContentController: WKUserContentController,
                                   didReceive message: WKScriptMessage) async -> (Any?, String?) {
            guard let bridge, message.frameInfo.isMainFrame, let payload = message.body as? [String: Any] else {
                return (NSNull(), nil)
            }
            if payload["type"] as? String == "operation" {
                return (await page.runOperation(payload), nil)
            }
            return (await bridge.reply(to: payload), nil)
        }
    }
}
