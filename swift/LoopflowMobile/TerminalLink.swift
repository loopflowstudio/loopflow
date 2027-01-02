import Foundation
import Loopflow
import Observation

struct TerminalGeometry: Equatable {
    let columns: Int
    let rows: Int
}

struct SessionNotRunning: LocalizedError {
    var errorDescription: String? { "The Session is saved, but its terminal is not running." }
}

/// What a phone terminal shows in a Work: one of its Sessions, or the phone's
/// own shell in the Work's checkout. Either runs wherever the Work runs.
public enum TerminalTarget: Hashable {
    case session(String)
    case shell
}

/// The phone's hold on one terminal of a Work, a Session or its shell.
///
/// Every device viewing the terminal may type; the one touched last sizes
/// it. Opening fits it to the phone. When another device takes the size,
/// this one stops drawing and waits for **Continue here**. Nothing typed is
/// ever sent twice.
///
/// The shell starts on first open. Once it has ended, or the Work moved to a
/// Machine that never started it, it waits for **New shell**.
@MainActor
@Observable
public final class TerminalLink {
    public enum State: Equatable {
        case opening, live, elsewhere, ended, notRunning, notStarted
        case takeOverRequired(TakeOver)
        case disconnected(FailureText), unavailable(String)
    }

    /// A dialog belongs to one refusal, even when the next attempt gets the same answer.
    @Observable
    public final class TakeOver: Equatable {
        public let summary: String
        public let cost: String
        public var isConfirming = false

        fileprivate init(summary: String, cost: String) {
            self.summary = summary
            self.cost = cost
        }

        public static func == (lhs: TakeOver, rhs: TakeOver) -> Bool { lhs === rhs }
    }

    public struct TimingObserver {
        public enum Event { case opening(work: WorkId), echo }

        let begin: @MainActor (Event) -> Interaction
        let end: @MainActor (Interaction, @escaping @MainActor () -> Void) -> Void

        public init(begin: @escaping @MainActor (Event) -> Interaction,
                    end: @escaping @MainActor (Interaction, @escaping @MainActor () -> Void) -> Void) {
            self.begin = begin
            self.end = end
        }
    }

    private let work: WorkId
    public let target: TerminalTarget
    public let replies: TerminalReplies
    public var address: TerminalAddress? { attachment?.address }
    public private(set) var state: State = .opening
    public private(set) var startupStep: String?
    /// Draws terminal bytes; `true` clears the screen first.
    @ObservationIgnored public var render: ((Data, Bool) -> Void)?
    @ObservationIgnored public var prepareFrame: (() -> Void)?
    @ObservationIgnored private let client: RemoteMobileClient
    @ObservationIgnored private let timing: TimingObserver?
    private var attachment: RemoteAttachment?
    @ObservationIgnored private var events: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    private enum Lifespan {
        case waitingForGrid, fitted(TerminalGeometry), closed
    }

    @ObservationIgnored private var lifespan = Lifespan.waitingForGrid
    @ObservationIgnored private var sentSize: TerminalGeometry?
    private var size: TerminalGeometry? {
        if case .fitted(let size) = lifespan { return size }
        return nil
    }
    /// Keep trying the first shell on open until a start or attach is confirmed.
    @ObservationIgnored private var startsShell = true
    /// From asking for the Session to its first screen, and from input to the next output.
    @ObservationIgnored private var opening: Interaction?
    @ObservationIgnored private var echo: Interaction?
    @ObservationIgnored private var hasSnapshot = false
    @ObservationIgnored private var openingObserved = false

    public init(client: RemoteMobileClient, work: MobileWork, target: TerminalTarget, timing: TimingObserver? = nil) {
        self.client = client
        self.work = work.id
        self.target = target
        replies = client.terminalReplies(for: work.id)
        self.timing = timing
    }

    /// The terminal view reports the grid that fits the phone. The first report opens the Session.
    public func fit(columns: Int, rows: Int) {
        guard columns > 0, rows > 0 else { return }
        let size = TerminalGeometry(columns: columns, rows: rows)
        switch lifespan {
        case .closed: return
        case .waitingForGrid:
            lifespan = .fitted(size)
            Task { await open() }
        case .fitted:
            lifespan = .fitted(size)
            if state == .live, sentSize != size {
                do {
                    try attachment?.resize(columns: columns, rows: rows)
                    sentSize = size
                } catch { fail(FailureText(error)) }
            }
        }
    }

    public func open() async {
        guard let size else { return }
        disconnect()
        state = .opening
        hasSnapshot = false
        openingObserved = false
        if case .session = target {
            self.opening = timing?.begin(.opening(work: work))
        }
        let opening = generation
        do {
            let link = try await client.terminalAttachment(target, work: work) { opening == generation }
            guard opening == generation else { link.close(); return }
            attachment = link
            try await link.attach(size: size)
            guard opening == generation else { return }
            sentSize = size
            startsShell = false
            events = Task { [weak self] in
                for await event in link.events {
                    guard let self, self.generation == opening else { return }
                    self.receive(event)
                }
                guard let self, self.generation == opening else { return }
                self.fail(.sentence("Connection closed."))
            }
        } catch is SessionNotRunning {
            guard opening == generation else { return }
            switch target {
            case .session: state = .notRunning
            case .shell where startsShell:
                await begin()
            case .shell: state = .ended
            }
        } catch let error as SessionUnavailable {
            guard opening == generation else { return }
            state = .unavailable(error.message)
        } catch is WorkNotStarted {
            guard opening == generation else { return }
            state = .notStarted
        } catch let refusal as ServerError {
            guard opening == generation else { return }
            handle(refusal)
        } catch {
            guard opening == generation else { return }
            fail(machineConnectionMessage(error))
        }
    }

    /// Continue a recorded conversation whose terminal stopped, or start a
    /// new shell, then open it.
    public func start() async {
        guard state == .ended || state == .notRunning else { return }
        await begin()
    }

    public func takeOver(_ offer: TakeOver) async {
        guard state == .takeOverRequired(offer) else { return }
        await begin(takeOver: true)
    }

    private func handle(_ refusal: ServerError) {
        if case .session(let session) = target, let offer = refusal.takeOverRefusal(for: session) {
            state = .takeOverRequired(TakeOver(summary: offer.summary, cost: offer.cost))
        } else {
            fail(refusal.failure)
        }
    }

    private func begin(takeOver: Bool = false) async {
        guard let size else { return }
        disconnect()
        state = .opening
        let opening = generation
        do {
            try await client.start(target, work: work, size: size, takeOver: takeOver) { [weak self] step in
                Task { @MainActor [weak self] in
                    guard let self, self.generation == opening, self.state == .opening else { return }
                    self.startupStep = step
                }
            }
            guard opening == generation else { return }
            startsShell = false
            await open()
        } catch is WorkNotStarted {
            guard opening == generation else { return }
            state = .notStarted
        } catch let refusal as ServerError where !refusal.mayHaveHappened {
            guard opening == generation else { return }
            handle(refusal)
        } catch {
            guard opening == generation else { return }
            switch target {
            case .session:
                let guidance = "Starting was not confirmed. Reconnect to check before trying again."
                let failure = FailureText(error)
                let sentence = failure.sentence.map { "\(guidance) \($0)" } ?? guidance
                fail(.sentence(sentence, machine: failure.machine))
            case .shell:
                // A repeated shell ID starts nothing, so trying again is safe.
                fail(machineConnectionMessage(error))
            }
        }
    }

    public func continueHere() {
        guard state == .elsewhere, let size else { return }
        state = .opening
        do {
            try attachment?.takeSize(size)
            sentSize = size
        } catch { fail(FailureText(error)) }
    }

    public func send(_ bytes: Data) {
        guard state == .live, !bytes.isEmpty else { return }
        if echo == nil { echo = timing?.begin(.echo) }
        do { try attachment?.send(bytes) }
        catch { fail(.sentence("That may not have been delivered. Reconnect and check before sending it again.")) }
    }

    public func reply(_ text: String, bracketed: Bool) -> Bool {
        guard state == .live, let attachment else { return false }
        do {
            guard try attachment.reply(text, bracketed: bracketed) else { return false }
            if echo == nil { echo = timing?.begin(.echo) }
            return true
        } catch {
            fail(.sentence("Couldn’t queue the reply. Reconnect before sending it again."))
            return false
        }
    }

    /// The last view let go. A queued grid update or retry must not reopen this link.
    public func close() {
        lifespan = .closed
        disconnect()
    }

    private func disconnect() {
        startupStep = nil
        generation += 1
        events?.cancel()
        events = nil
        attachment?.close()
        attachment = nil
        sentSize = nil
        opening?.finish(.cancelled)
        echo?.finish(.cancelled)
        opening = nil
        echo = nil
    }

    private func receive(_ event: TerminalEvent) {
        switch event {
        case .snapshot(let data):
            render?(data, true)
            hasSnapshot = true
        case .output(let data):
            // Another device's grid would garble this one; its next snapshot replaces the screen.
            if state != .elsewhere { render?(data, false) }
            if let echo { timing?.end(echo, {}) }
            echo = nil
        case .sizing(let sizing):
            state = sizing ? .live : .elsewhere
            if state == .live, let size, sentSize != size { fit(columns: size.columns, rows: size.rows) }
        case .ended:
            // Keep the grid: Start it again needs it.
            disconnect()
            state = .ended
        case .disconnected(let reason): fail(.sentence(reason))
        case .geometry, .programStatus: break
        }
        finishOpeningIfUsable()
    }

    private func finishOpeningIfUsable() {
        guard hasSnapshot, state == .live, let opening, !openingObserved else { return }
        openingObserved = true
        timing?.end(opening) { [weak self] in self?.prepareFrame?() }
        Task {
            await opening.waitForObservation()
            if self.opening === opening { self.opening = nil }
        }
    }

    private func fail(_ message: FailureText) {
        opening?.finish(.failed)
        echo?.finish(.failed)
        disconnect()
        state = .disconnected(message)
    }
}
