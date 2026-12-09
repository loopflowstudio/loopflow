import Foundation
import Loopflow
import Observation

/// The last Ready report from each registered Machine. The paired server
/// supplies fleet membership and the Ready predicate.
@MainActor @Observable
public final class MobileReadyFeed {
    public private(set) var reports: [String: MachineReport] = [:]
    public private(set) var loaded = false
    public private(set) var failure: String?
    public private(set) var titles: [WorkId: String] = [:]

    @ObservationIgnored private var active: UUID?
    @ObservationIgnored private var mark: UInt64 = 0
    @ObservationIgnored private var pendingMark: UInt64?
    @ObservationIgnored private var watch: ServerWatch<SubscriptionFrame<[MachineReading<MachineState>]>>?

    public init() {}

    public func follow(_ client: RemoteMobileClient) async {
        let id = UUID()
        active = id
        failure = nil
        mark = 0
        pendingMark = nil
        markCached()
        let watch = client.observeReady { [weak self] in
            guard let self, self.active == id else { return }
            self.markCached()
            guard self.mark > 0 else { self.mark = 1; return }
            self.mark += 1
            self.pendingMark = self.mark
            self.watch?.checkpoint(self.mark)
        }
        self.watch = watch
        let workTitles = Task { await followTitles(client, id: id) }
        defer {
            watch.cancel()
            workTitles.cancel()
            if active == id {
                active = nil
                self.watch = nil
                markCached()
            }
        }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let pendingMark, UInt64(clamping: frame.answers ?? 0) < pendingMark { continue }
                pendingMark = nil
                if let reason = frame.unavailable {
                    failure = reason
                    markCached()
                } else if let rows = frame.body {
                    apply(rows)
                }
            }
            if !Task.isCancelled, active == id { failure = "Ready updates ended." }
        } catch {
            if !Task.isCancelled, active == id { failure = machineConnectionMessage(error) }
        }
    }

    private func followTitles(_ client: RemoteMobileClient, id: UUID) async {
        let watch = client.observeWorkTree()
        defer { watch.cancel() }
        do {
            for try await frame in watch.updates {
                guard !Task.isCancelled, active == id else { return }
                if let tree = frame.body {
                    titles = Dictionary(tree.works.map { ($0.id, $0.title) }, uniquingKeysWith: { first, _ in first })
                }
            }
        } catch {
            // Fleet reports still identify Work when planning is unavailable.
        }
    }

    func apply(_ rows: [MachineReading<MachineState>]) {
        reports = MachineReport.merge(rows, holding: reports)
        loaded = true
        failure = nil
    }

    public func markCached() {
        for id in reports.keys where reports[id]?.stateReach.isLive == true {
            reports[id]?.stateReach = .cached(at: nil)
        }
    }

    public func canReply(to checkpoint: Checkpoint, work: WorkId, machine: String) -> Bool {
        guard let report = reports[machine], report.stateReach.isLive,
              let execution = report.state?.works.first(where: { $0.workId == work && $0.status == .ready }) else {
            return false
        }
        return execution.checkpoints.contains {
            $0.runStepId == checkpoint.runStepId && $0.generation == checkpoint.generation
                && $0.addressee == .person && $0.answer == nil
        }
    }

    public func checkpoint(for work: WorkId) -> Checkpoint? {
        let ordered = reports.keys.sorted()
        for live in [true, false] {
            for machine in ordered {
                guard let report = reports[machine], report.stateReach.isLive == live,
                      let execution = report.state?.works.first(where: { $0.workId == work && $0.status == .ready }),
                      let checkpoint = execution.checkpoints.first(where: { $0.addressee == .person && $0.answer == nil })
                else { continue }
                return checkpoint
            }
        }
        return nil
    }
}

/// The reply stays with the opened checkpoint, even when an update removes
/// its Work from Ready or the same step starts waiting at a new generation.
@MainActor @Observable
public final class MobileCheckpointReply {
    public let checkpoint: Checkpoint
    public let work: WorkId
    private let sender = ReplySend()

    public init(checkpoint: Checkpoint, work: WorkId) {
        self.checkpoint = checkpoint
        self.work = work
    }

    public var receipt: ReplySend.Receipt? { sender.receipt }

    public func submit(_ text: String, client: RemoteMobileClient, notices: NoticeCenter) async {
        await submit(text, notices: notices, reply: client.reply)
    }

    func submit(_ text: String, notices: NoticeCenter,
                reply: (CheckpointReplyRequest, WorkId, String) async throws -> CheckpointReplyResult) async {
        guard receipt == nil, checkpoint.options.contains(where: { $0.value == text }) else { return }
        _ = await sender.send(text, notices: notices) { requestID in
            let request = CheckpointReplyRequest(runStepId: checkpoint.runStepId, generation: checkpoint.generation, value: text)
            return .checkpoint(try await reply(request, work, requestID))
        }
    }
}
