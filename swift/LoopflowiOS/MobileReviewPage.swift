import LoopflowDesign
import Loopflow
import LoopflowMobile
import SwiftUI
import WebKit

struct MobileReviewPage: View {
    let html: String
    let path: String
    let comments: ReviewComments
    let client: RemoteMobileClient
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
                Browser(html: html, rules: rules, path: path, comments: comments, openDeepLink: openDeepLink,
                        state: comments.savedPageState(path: path), operation: runOperation)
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
        let comments: ReviewComments
        let openDeepLink: (URL) -> Void
        let state: JSONValue?
        let operation: @MainActor ([String: Any]) async -> [String: Any]

        func makeCoordinator() -> Coordinator {
            Coordinator(bridge: ReviewPageBridge(comments: comments, path: path), openDeepLink: openDeepLink, operation: operation)
        }

        func makeUIView(context: Context) -> WKWebView {
            let configuration = WKWebViewConfiguration()
            configuration.websiteDataStore = .nonPersistent()
            configuration.userContentController.add(rules)
            if html.contains(ReviewPageBridge.stamp) {
                configuration.userContentController.addScriptMessageHandler(context.coordinator, contentWorld: .page,
                                                                            name: ReviewPageBridge.handlerName)
            }
            let view = WKWebView(frame: .zero, configuration: configuration)
            view.navigationDelegate = context.coordinator
            return view
        }

        func updateUIView(_ view: WKWebView, context: Context) {
            let coordinator = context.coordinator
            if coordinator.html != html {
                coordinator.html = html
                coordinator.state = state
                view.loadHTMLString(html, baseURL: nil)
            } else if coordinator.state != state {
                coordinator.state = state
                view.callAsyncJavaScript(ReviewPageBridge.applyState,
                                         arguments: ["state": ReviewPageBridge.foundationState(state)],
                                         in: nil, in: .page, completionHandler: nil)
            }
        }
    }

    private final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandlerWithReply {
        let bridge: ReviewPageBridge
        let openDeepLink: (URL) -> Void
        let operation: @MainActor ([String: Any]) async -> [String: Any]
        var html: String?
        var state: JSONValue?

        init(bridge: ReviewPageBridge, openDeepLink: @escaping (URL) -> Void,
             operation: @escaping @MainActor ([String: Any]) async -> [String: Any]) {
            self.bridge = bridge
            self.openDeepLink = openDeepLink
            self.operation = operation
        }

        func userContentController(_ userContentController: WKUserContentController,
                                   didReceive message: WKScriptMessage) async -> (Any?, String?) {
            guard message.frameInfo.isMainFrame, let payload = message.body as? [String: Any] else {
                return (NSNull(), nil)
            }
            if payload["type"] as? String == "operation" {
                return (await operation(payload), nil)
            }
            return (bridge.reply(to: payload), nil)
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

/// Discovery and the page read must refer to the same checkout.
struct MobilePagesView: View {
    let client: RemoteMobileClient
    let row: MobileTaskRow?
    let refresh: () -> Void
    @Binding var requested: String?
    let comments: ReviewComments
    let openDeepLink: (URL) -> Void

    @State private var paths = Loaded<[String]>.loading
    @State private var attempt = 0

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            if let placement = row?.workspace {
                let pointers = row?.placements.first { $0.machine == placement.machine }?.execution.checkpoints
                    .filter { $0.answer == nil }.compactMap(\.pagePath) ?? []
                let discovered = if case .value(let items) = paths { items } else { [String]() }
                let compiled = TaskFileInventory.compiledPages([requested].compactMap { $0 } + pointers + discovered)
                VStack(alignment: .leading, spacing: Spacing.sm) {
                    if let requested, !compiled.contains(requested) {
                        StateView("This link does not name a compiled page") {
                            Button("Browse pages") { self.requested = nil }
                        }
                    } else if let path = compiled.first {
                        Menu((path as NSString).lastPathComponent) {
                            ForEach(compiled, id: \.self) { item in
                                Button(item) { requested = item }
                            }
                            Button("Refresh") { attempt += 1 }
                        }
                        .frame(minHeight: HitTarget.touch)
                        .padding(.horizontal, Spacing.md)
                        if case .failed(let message) = paths { InlineCallout("Page list unavailable", detail: message) }
                        MobilePageReader(client: client, machine: placement.machine, workspace: placement.workspace.id,
                                         path: path, comments: comments, openDeepLink: openDeepLink)
                            .id(path)
                    } else if case .failed(let message) = paths {
                        unavailable(message)
                    } else if case .loading = paths {
                        StateView("Finding pages…")
                    } else {
                        StateView("No compiled pages") { Button("Refresh") { attempt += 1 } }
                    }
                }
                .id(attempt)
                .task(id: attempt) {
                    do {
                        let inventory = try await client.query.workspaceFind(placement.workspace.id,
                            machine: placement.machine, limit: 1)
                        try Task.checkCancellation()
                        paths = .value([inventory.latestScratchPage].compactMap { $0 } + inventory.scratch)
                    } catch {
                        if !Task.isCancelled { paths = .failed(machineConnectionMessage(error)) }
                    }
                }
            } else if let message = row?.unread {
                StateView("Pages unavailable", sentence: message) { Button("Retry", action: refresh) }
            } else {
                StateView("No Workspace yet")
            }
        }
        .buttonStyle(LoopflowButtonStyle())
    }

    private func unavailable(_ message: String) -> some View {
        StateView("Pages unavailable", sentence: message) { Button("Retry") { attempt += 1 } }
    }
}

private struct MobilePageReader: View {
    let client: RemoteMobileClient
    let machine: String
    let workspace: WorkspaceId
    let path: String
    let comments: ReviewComments
    let openDeepLink: (URL) -> Void
    @State private var page = Loaded<String>.loading
    @State private var attempt = 0

    var body: some View {
        Group {
            switch page {
            case .loading: StateView("Opening page…")
            case .failed(let message):
                StateView("Page unavailable", sentence: message) { Button("Retry") { attempt += 1 } }
            case .value(let html):
                MobileReviewPage(html: html, path: path, comments: comments, client: client, openDeepLink: openDeepLink)
            }
        }
        .task(id: attempt) {
            do {
                let file = try await client.query.workspaceFile(workspace, machine: machine, path: path)
                try Task.checkCancellation()
                guard file.state == .text, let html = file.content, !html.isEmpty else {
                    page = .failed(file.state == .text ? "Empty page" : file.state.title)
                    return
                }
                page = .value(html)
            } catch {
                if !Task.isCancelled { page = .failed(machineConnectionMessage(error)) }
            }
        }
    }
}
