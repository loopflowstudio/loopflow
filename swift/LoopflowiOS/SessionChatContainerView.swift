import Loopflow
import LoopflowMobile
import Observation
import SwiftUI

/// Chat uses the paired Machine's control connection. The raw terminal is
/// created by the workspace only after the phone confirms a grid takeover.
struct SessionChatContainerView: View {
    enum Conversation {
        case paired(SessionTranscriptStream)
        case elsewhere(String)
    }

    let client: RemoteMobileClient
    let task: MobileTask
    let notices: NoticeCenter
    let conversation: Conversation
    let checkout: String?
    let directory: String?
    let pullRequest: URL?
    let requestTerminal: () -> Void

    @Environment(\.palette) private var palette
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @State private var fileReference = SessionFileReference()

    var body: some View {
        VStack(spacing: 0) {
            Button("Use terminal here", action: requestTerminal)
                .buttonStyle(LoopflowButtonStyle())
                .frame(maxWidth: .infinity, alignment: .trailing)
                .padding(.horizontal, Spacing.md)
            Divider()
            switch conversation {
            case .elsewhere(let machine):
                StateView("This Task runs on \(machine)", sentence: "Its conversation is read on that Machine.")
            case .paired(let stream):
                chat(stream)
            }
        }
        .navigationDestination(isPresented: Binding(
            get: { fileReference.path != nil }, set: { if !$0 { fileReference.dismiss() } }
        )) {
            if let path = fileReference.path {
                SessionFileReferenceView(client: client, task: task, reference: fileReference, path: path)
            }
        }
    }

    private func chat(_ stream: SessionTranscriptStream) -> some View {
        VStack(spacing: 0) {
            if stream.sessionMissing {
                StateView("Session not on this Machine", sentence: "The paired Machine couldn’t find this conversation.") {
                    Button("Retry", action: stream.retry).buttonStyle(LoopflowButtonStyle())
                }
            } else {
                if let warning = stream.draftWarning { message(warning, ink: palette.warning) }
                if let notice = stream.notice { message(notice, ink: palette.textSecondary) }
                if !stream.restoredUnconfirmed.isEmpty { unconfirmed(stream) }
                SessionChatView(model: stream.model, actions: actions(stream), referencePrefixes: [])
            }
        }
        .task(id: scenePhase == .active) {
            if scenePhase == .active, !Task.isCancelled { stream.resume() }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background { stream.suspend() }
        }
        .onChange(of: stream.model.draft) { _, _ in stream.persistDraft() }
        .onChange(of: stream.model.submissions.map(\.id)) { _, _ in stream.persistDraft() }
        .onDisappear { stream.suspend() }
    }

    private func actions(_ stream: SessionTranscriptStream) -> SessionChatActions {
        SessionChatActions(steer: { body, requestID in
            guard let directory else {
                throw SessionChatModel.SteerRejected("The Task’s checkout isn’t known yet. Nothing was sent.")
            }
            return try await stream.steer(body: body, requestID: requestID, directory: directory)
        }, loadEarlier: {
            Task { await stream.loadEarlier() }
        }, loadMore: { key in
            Task { await stream.loadMore(key) }
        }, retry: stream.retry, openTerminal: requestTerminal, openReference: openReference)
    }

    private func message(_ text: String, ink: Color) -> some View {
        Text(verbatim: text)
            .font(Typography.meta)
            .foregroundStyle(ink)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, Spacing.md)
            .padding(.vertical, Spacing.xs)
            .background(palette.surfaceMuted)
    }

    private func unconfirmed(_ stream: SessionTranscriptStream) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text("Delivery unconfirmed")
                .font(Typography.textStrong)
                .foregroundStyle(palette.warning)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: Spacing.sm) {
                    ForEach(stream.restoredUnconfirmed) { pending in
                        Text(verbatim: pending.body)
                            .font(Typography.meta)
                            .foregroundStyle(palette.textSecondary)
                            .lineLimit(2)
                        HStack(spacing: Spacing.sm) {
                            Button("Resend") { Task { await stream.resendRestored(pending.id) } }
                                .disabled(!stream.canResendRestored)
                            Button("Dismiss") { stream.dismissRestored(pending.id) }
                                .disabled(stream.isSending)
                        }
                        .buttonStyle(LoopflowButtonStyle())
                    }
                }
            }
            .frame(maxHeight: Spacing.xxxl * 2)
        }
        .padding(.horizontal, Spacing.md)
        .padding(.vertical, Spacing.xs)
        .background(palette.surfaceMuted)
    }

    private func openReference(_ reference: MarkdownReference) {
        switch reference {
        case .file(let path, _):
            guard let relative = Self.relativePath(path, checkout: checkout) else {
                notices.post(Notice("This file reference is outside the Task’s checkout.", key: "session-reference"))
                return
            }
            fileReference.open(relative)
        case .pullRequest(let number):
            guard let url = Self.pullRequestURL(number, from: pullRequest) else {
                notices.post(Notice("GitHub repository unknown for PR #\(number).", key: "session-reference"))
                return
            }
            openURL(url)
        case .task:
            break // Task links are not generated by the phone transcript.
        }
    }

    static func relativePath(_ path: String, checkout: String?) -> String? {
        let relative: Substring
        if path.hasPrefix("/") {
            guard let checkout, !checkout.isEmpty else { return nil }
            let prefix = checkout.hasSuffix("/") ? checkout : checkout + "/"
            guard path.hasPrefix(prefix) else { return nil }
            relative = path.dropFirst(prefix.count)
        } else {
            guard !path.hasPrefix("~/") else { return nil }
            relative = path[...]
        }
        let components = relative.split(separator: "/").filter { $0 != "." }
        guard !components.isEmpty, !components.contains("..") else { return nil }
        return components.joined(separator: "/")
    }

    static func pullRequestURL(_ number: UInt64, from knownPR: URL?) -> URL? {
        guard let knownPR, knownPR.host?.lowercased() == "github.com" else { return nil }
        let parts = knownPR.pathComponents
        guard parts.count == 5, parts[3] == "pull", UInt64(parts[4]) != nil else { return nil }
        return URL(string: "https://github.com")?.appending(component: parts[1])
            .appending(component: parts[2]).appending(path: "pull/\(number)")
    }
}

/// One pending or open file reference. A new link starts a fresh lookup.
@Observable @MainActor
final class SessionFileReference {
    private(set) var path: String?
    private(set) var changed = Loaded<Bool>.loading

    func open(_ path: String) {
        self.path = path
        changed = .loading
    }

    func dismiss() { path = nil }

    func load(_ path: String, client: RemoteMobileClient, task: MobileTask) async {
        let result: Loaded<Bool>
        do {
            let changes = try await client.query.taskChanges(issue: task.id)
            result = .value(changes.files.contains { $0.path == path })
        } catch {
            result = .failed(machineConnectionMessage(error))
        }
        if self.path == path, !Task.isCancelled { changed = result }
    }
}

/// Resolve against the Task's current changed files only when a link is tapped.
struct SessionFileReferenceView: View {
    let client: RemoteMobileClient
    let task: MobileTask
    let reference: SessionFileReference
    let path: String

    var body: some View {
        Group {
            switch reference.changed {
            case .loading: ProgressView()
            case .failed(let reason):
                StateView("Couldn’t open the file reference", sentence: reason) {
                    Button("Try again") { Task { await load() } }.buttonStyle(LoopflowButtonStyle(.accent))
                }
            case .value(true): TaskDiffView(client: client, task: task, path: path)
            case .value(false): TaskFileView(client: client, task: task, path: path)
            }
        }
        .task(id: path) { await load() }
    }

    func load() async {
        await reference.load(path, client: client, task: task)
    }
}
