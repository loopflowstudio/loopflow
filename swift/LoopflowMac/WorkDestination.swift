import AppKit
import Foundation
import Loopflow
import SwiftUI

/// Work destinations and scoped actions; navigation preserves the retained workspace.
enum WorkDestination: Hashable {
    case sortWorkingTasks
    case repository
    case openRepository(String)
    case wave(String)
    case task(String)
    case graph(String)
    case rename(String)
    case bind(String)
    case graphLog(String)
}

/// A Task destination already resolved to this Machine's repository locator.
/// Public addresses are parsed and resolved only by Rust (`lf open --link`);
/// this value travels between the app's router and repository windows.
struct TaskLink: Equatable, Sendable {
    let issue: String
    let repo: String?
    let session: String?
    let machine: String?
    let repository: String?
    let file: String?
    let line: Int?
    /// Opening its conversation, rather than the Task's details.
    let conversation: Bool
    /// The public address Rust resolved, when this link arrived as one.
    private let workAddress: String?

    init(issue: String, repo: String?, session: String? = nil, machine: String? = nil,
         repository: String? = nil, conversation: Bool = false, address: String? = nil,
         file: String? = nil, line: Int? = nil) {
        self.issue = issue
        self.repo = repo
        self.session = session
        self.machine = machine
        self.repository = repository
        self.conversation = conversation
        self.file = file
        self.line = line
        workAddress = address
    }

    /// The Work address for opening receipts.
    var address: String {
        workAddress ?? Self.address(repository: repo.map { URL(fileURLWithPath: $0).lastPathComponent } ?? "repository", task: issue)
    }

    /// An external Work link always opens its conversation.
    init?(_ link: WorkLink) {
        guard link.target.kind == .task, let issue = link.target.task else { return nil }
        self.init(issue: issue, repo: link.target.repositoryPath, session: link.target.session,
                  machine: link.target.executionMachine,
                  repository: link.target.executionMachine == nil ? nil : link.target.repositoryId,
                  conversation: link.target.path == nil, address: link.url,
                  file: link.target.path, line: link.target.line.map(Int.init))
    }

    func with(repo: String) -> TaskLink {
        TaskLink(issue: issue, repo: repo, session: session, machine: machine,
                 repository: repository, conversation: conversation, address: workAddress, file: file, line: line)
    }

    private static func address(repository: String, task: String) -> String {
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-._~"))
        func encode(_ value: String) -> String {
            value.addingPercentEncoding(withAllowedCharacters: allowed) ?? value
        }
        return "loopflow://\(encode(repository))/task/\(encode(task))"
    }
}

/// A Work destination delivered to its repository window, optionally selecting
/// an exact conversation instead of its primary.
enum LinkedWork: Equatable, Sendable {
    case task(TaskLink)
    case session(id: String, address: String)
    /// `address` is the public Work address when the Wave arrived as one.
    case wave(id: String, address: String?)
    /// A selection expression from a Desktop view link, shown in the repository window.
    case view(expression: String, address: String)

    /// An external Work link resolved by Rust; an unqualified repository root delivers nothing.
    init?(_ link: WorkLink) {
        if link.target.kind != .task, let session = link.target.session {
            self = .session(id: session, address: link.url)
            return
        }
        switch link.target.kind {
        case .task: guard let task = TaskLink(link) else { return nil }; self = .task(task)
        case .wave: guard let wave = link.target.wave else { return nil }; self = .wave(id: wave, address: link.url)
        case .repository: return nil
        }
    }

    var address: String? {
        switch self {
        case .task(let link): link.address
        case .session(_, let address): address
        case .wave(_, let address): address
        case .view(_, let address): address
        }
    }

    func with(repo: String) -> LinkedWork {
        switch self {
        case .task(let link): .task(link.with(repo: repo))
        case .wave, .view, .session: self
        }
    }
}

struct WorkLinkReceiver: NSViewRepresentable {
    let router: WorkLinkRouter
    let repository: String
    let openingRequests: Set<UUID>
    let inspect: (String, UUID) -> DesktopWindowInspection
    let perform: (DesktopActionRequest, NSWindow) throws -> DesktopActionOutcome
    let readText: (DesktopTextRequest) throws -> DesktopTextReading
    var closed: () -> Void = {}
    let receive: (LinkedWork) async -> Void

    func makeNSView(context: Context) -> Receiver {
        Receiver(router: router, repository: repository, openingRequests: openingRequests, inspect: inspect, perform: perform, readText: readText, closed: closed, receive: receive)
    }
    func updateNSView(_ view: Receiver, context: Context) {
        view.receive = receive
        view.inspect = inspect
        view.perform = perform
        view.readText = readText
        view.closed = closed
    }
    static func dismantleNSView(_ view: Receiver, coordinator: ()) {
        view.disconnect()
    }

    final class Receiver: NSView {
        let id = UUID()
        let router: WorkLinkRouter
        let repository: String
        let openingRequests: Set<UUID>
        var inspect: (String, UUID) -> DesktopWindowInspection
        var perform: (DesktopActionRequest, NSWindow) throws -> DesktopActionOutcome
        var readText: (DesktopTextRequest) throws -> DesktopTextReading
        var receive: (LinkedWork) async -> Void
        var closed: () -> Void
        private var closeObserver: NSObjectProtocol?

        func disconnect() {
            router.remove(id, repository: repository)
            if let closeObserver { NotificationCenter.default.removeObserver(closeObserver) }
            closeObserver = nil
        }


        init(router: WorkLinkRouter, repository: String, openingRequests: Set<UUID>, inspect: @escaping (String, UUID) -> DesktopWindowInspection,
             perform: @escaping (DesktopActionRequest, NSWindow) throws -> DesktopActionOutcome,
             readText: @escaping (DesktopTextRequest) throws -> DesktopTextReading,
             closed: @escaping () -> Void,
             receive: @escaping (LinkedWork) async -> Void) {
            self.router = router
            self.repository = repository
            self.openingRequests = openingRequests
            self.receive = receive
            self.closed = closed
            self.inspect = inspect
            self.perform = perform
            self.readText = readText
            super.init(frame: .zero)
        }
        required init?(coder: NSCoder) { fatalError("init(coder:) is unsupported") }
        override func viewDidMoveToWindow() {
            disconnect()
            if let window {
                closeObserver = NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification,
                    object: window, queue: .main) { [weak self] _ in
                        MainActor.assumeIsolated { self?.closed() }
                    }

                router.register(id, repository: repository, openingRequests: openingRequests, focus: { [weak window] in
                    window?.makeKeyAndOrderFront(nil)
                }, inspect: inspect, perform: { [weak self] request in
                    guard let self, let window = self.window else { throw DesktopTargetError("The repository window is unavailable.") }
                    return try self.perform(request, window)
                }, readText: { [weak self] request in
                    guard let self else { throw DesktopTargetError("The repository window is unavailable.") }
                    return try self.readText(request)
                }) { [weak self] link in
                    await self?.receive(link)
                }
            }
        }
    }
}
