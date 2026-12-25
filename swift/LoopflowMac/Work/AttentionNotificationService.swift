import Foundation
import Loopflow
import OSLog
import UserNotifications

struct AttentionNotification: Equatable, Sendable {
    let work: WorkId
    let title: String
    let sentence: String
}

protocol NotificationDelivering: Sendable {
    func deliver(_ notification: AttentionNotification) async
}

@MainActor
struct AttentionNotificationService {
    nonisolated static let enabledKey = "notificationsEnabled"

    let delivery: any NotificationDelivering
    var defaults: UserDefaults = .standard

    func publish(from previous: WorkTreeProjection, to next: WorkTreeProjection, focused: WorkId?) {
        guard defaults.bool(forKey: Self.enabledKey) else { return }

        for notification in Self.changes(from: previous, to: next, focused: focused) {
            Task.detached { [delivery] in await delivery.deliver(notification) }
        }
    }

    static func changes(
        from previous: WorkTreeProjection, to next: WorkTreeProjection, focused: WorkId?
    ) -> [AttentionNotification] {
        // The first live report is a baseline after launch or reconnection.
        func wasLive(_ machine: String) -> Bool {
            previous.machines[machine]?.stateReach.isLive == true
        }
        func notice(_ work: WorkId, _ sentence: String) -> AttentionNotification {
            AttentionNotification(work: work, title: next.title(for: .work(work)), sentence: sentence)
        }
        let oldItems = Set(previous.waiting.map(\.id))
        let waiting = next.waiting.compactMap { item in
            item.work != focused && wasLive(item.machine) && !oldItems.contains(item.id)
                ? notice(item.work, item.sentence) : nil
        }

        let failed = next.states.flatMap { work, reports -> [AttentionNotification] in
            guard work != focused, let planned = next.work(work), planned.ended == nil else { return [] }
            let old = Set((previous.states[work] ?? []).flatMap(failures))
            return reports.filter { wasLive($0.machine) }.flatMap(failures)
                .filter { !old.contains($0) }.map { notice(work, $0.sentence) }
        }
        return waiting + failed
    }

    private struct Failure: Hashable {
        let machine: String
        let source: String
        let sentence: String
    }

    private static func failures(_ report: WorkTreeProjection.Report<WorkExecution>) -> [Failure] {
        guard report.cachedAt == nil, report.value.failed else { return [] }
        let execution = report.value
        let run = execution.primaryRun.flatMap { run in
            run.state == .failed ? Failure(machine: report.machine, source: run.id.rawValue, sentence: execution.sentence) : nil
        }
        let checks = execution.workspaces.compactMap { workspace -> Failure? in
            guard workspace.endedAt == nil, let incident = workspace.ciIncident else { return nil }
            let checks = incident.failingChecks.joined(separator: ", ")
            return Failure(machine: report.machine, source: incident.identity,
                           sentence: checks.isEmpty ? "CI checks failed." : "Failing checks · \(checks)")
        }
        return (run.map { [$0] } ?? []) + checks
    }
}

struct SystemAttentionNotifications: NotificationDelivering {
    private static let logger = Logger(subsystem: "studio.loopflow", category: "notifications")
    static let workKey = "work"

    static var center: UNUserNotificationCenter? {
        guard Bundle.main.bundleURL.pathExtension == "app" else { return nil }
        return .current()
    }

    static func requestAuthorization() async {
        do { _ = try await center?.requestAuthorization(options: [.alert]) }
        catch { logger.error("Could not request notification permission: \(error.localizedDescription)") }
    }

    func deliver(_ notification: AttentionNotification) async {
        guard let center = Self.center else { return }
        let settings = await center.notificationSettings()
        guard settings.authorizationStatus == .authorized else { return }

        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.body = notification.sentence
        content.userInfo = [Self.workKey: notification.work.rawValue]
        let request = UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)
        do { try await center.add(request) }
        catch { Self.logger.error("Could not deliver waiting notification: \(error.localizedDescription)") }
    }
}
