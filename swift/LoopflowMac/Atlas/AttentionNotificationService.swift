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

    func publish(from previous: AtlasTreeProjection, to next: AtlasTreeProjection, focused: WorkId?) {
        guard defaults.bool(forKey: Self.enabledKey) else { return }

        for notification in Self.changes(from: previous, to: next, focused: focused) {
            Task.detached { [delivery] in await delivery.deliver(notification) }
        }
    }

    static func changes(
        from previous: AtlasTreeProjection, to next: AtlasTreeProjection, focused: WorkId?
    ) -> [AttentionNotification] {
        next.attention.flatMap { work, reports -> [AttentionNotification] in
            guard work != focused else { return [] }
            // A Machine coming online establishes a baseline. Its current state can
            // contain checkpoints that predate launch or the last connection loss.
            let live = reports.filter { previous.machines[$0.machine]?.stateReach.isLive == true }
            let old = Set((previous.attention[work] ?? []).map(Entry.init))
            return Set(live.map(Entry.init)).subtracting(old).map {
                AttentionNotification(work: work, title: next.title(for: .work(work)), sentence: $0.attention.sentence)
            }
        }
    }

    private struct Entry: Hashable {
        let machine: String
        let attention: AtlasAttention

        init(_ report: AtlasTreeProjection.Report<AtlasAttention>) {
            machine = report.machine
            attention = report.value
        }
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
        catch { Self.logger.error("Could not deliver Needs me notification: \(error.localizedDescription)") }
    }
}
