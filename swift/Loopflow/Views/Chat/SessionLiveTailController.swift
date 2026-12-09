import Combine
import Foundation

extension UserDefaults {
    public static let chatLiveTailKey = "chatLiveTail"

    var showsChatLiveTail: Bool {
        object(forKey: Self.chatLiveTailKey) as? Bool ?? true
    }
}

/// Joins the passive screen watch to the canonical page mounted in Chat.
@MainActor
public final class SessionLiveTailController {
    private weak var model: SessionChatModel?
    private let query: RegistryQuery
    private let session: String
    private let task: String?
    private let machine: String?
    private var preferenceChanges: AnyCancellable?
    private var visible = false
    private var anchor: String?
    private var latest: SessionLiveTail?
    private var reader: Task<Void, Never>?
    private var watchID: UUID?
    private var checkpointSequence = 0
    private var pendingCheckpoint: Int?
    private var retryDelay = Duration.milliseconds(250)

    public init(model: SessionChatModel, query: RegistryQuery, session: String, task: String?, machine: String? = nil) {
        self.model = model
        self.query = query
        self.session = session
        self.task = task
        self.machine = machine
        model.liveTailEnabled = UserDefaults.standard.showsChatLiveTail
        model.liveTailController = self
        preferenceChanges = NotificationCenter.default.publisher(for: UserDefaults.didChangeNotification)
            .sink { [weak model] _ in
                Task { @MainActor in
                    let enabled = UserDefaults.standard.showsChatLiveTail
                    if model?.liveTailEnabled != enabled { model?.liveTailEnabled = enabled }
                }
            }
    }

    deinit { reader?.cancel() }

    public func setVisible(_ visible: Bool) {
        self.visible = visible
        refresh()
    }

    public func setTranscriptAnchor(_ anchor: String?) {
        guard self.anchor != anchor else { return }
        self.anchor = anchor
        model?.liveTail = nil
        showLatest()
    }

    func refresh() {
        guard visible, let model, model.liveTailEnabled, model.session?.interactive == true,
              model.session?.isEnded == false, model.reading.current != nil else {
            reader?.cancel()
            reader = nil
            watchID = nil
            retryDelay = .milliseconds(250)
            clear()
            return
        }
        guard reader == nil, let stream = try? query.subscribeSessionLiveTail(session: session, task: task, machine: machine) else { return }
        let id = UUID()
        watchID = id
        checkpointSequence = 0
        pendingCheckpoint = nil
        stream.onReconnect { [weak self, checkpoint = stream.checkpoint] in
            await self?.reconnect(id: id, checkpoint: checkpoint)
        }
        reader = Task { [weak self] in
            var retry = true
            do {
                for try await bytes in stream.lines {
                    guard let self, watchID == id, !Task.isCancelled else { break }
                    let frame = try JSONDecoder().decode(SubscriptionFrame<SessionLiveTail>.self, from: bytes)
                    if let pendingCheckpoint, (frame.answers ?? 0) < pendingCheckpoint { continue }
                    pendingCheckpoint = nil
                    if frame.unavailable == nil { retryDelay = .milliseconds(250) }
                    receive(frame.unavailable == nil ? frame.body : nil)
                }
            } catch {
                retry = ServerLink.lostLink(error) || error is ServerWatchUnavailable
                    || (error as? ServerError)?.code == .unavailable
            }
            await stream.cancel()
            guard let delay = self?.end(id: id, retry: retry) else { return }
            do { try await Task.sleep(for: delay) } catch { return }
            self?.reopen(id: id)
        }
    }

    private func end(id: UUID, retry: Bool) -> Duration? {
        guard watchID == id else { return nil }
        clear()
        if retry {
            let delay = retryDelay
            retryDelay = min(delay * 2, .seconds(8))
            return delay
        }
        reader = nil
        watchID = nil
        return nil
    }

    private func reopen(id: UUID) {
        guard watchID == id else { return }
        reader = nil
        watchID = nil
        refresh()
    }

    private func reconnect(id: UUID, checkpoint: @Sendable (Int) -> Void) {
        guard id == watchID else { return }
        clear()
        checkpointSequence += 1
        pendingCheckpoint = checkpointSequence
        checkpoint(checkpointSequence)
    }

    private func receive(_ frame: SessionLiveTail?) {
        guard let frame, frame.sessionId == session, frame.lines != nil, frame.transcriptAnchor != nil else {
            clear()
            return
        }
        latest = frame
        showLatest()
    }

    private func showLatest() {
        guard let latest, let anchor, latest.transcriptAnchor == anchor,
              let lines = latest.lines else { return }
        let preview = lines.isEmpty ? nil : lines
        if model?.liveTail != preview { model?.liveTail = preview }
    }

    private func clear() {
        latest = nil
        if model?.liveTail != nil { model?.liveTail = nil }
    }
}
