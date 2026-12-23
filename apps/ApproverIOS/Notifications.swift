import ApproverCore
import UserNotifications

/// Posts and removes what the core decides, and opens what is tapped. A notification has one action,
/// "Open", which does what a tap does: nothing can be approved or denied from it.
@MainActor
final class Notifications: NSObject, NotificationDelivery {
    /// Opens the link of a tapped notification.
    var opened: (URL) async -> Void = { _ in }
    /// The deck is on screen, where a new request joins the others, so a banner would say nothing new.
    var showsDeck: () -> Bool = { false }

    /// The one a push names too (contract 5.3).
    private nonisolated static let category = "cylinder.request"
    private nonisolated static let open = "open"
    private nonisolated static let link = "link"
    private var center: UNUserNotificationCenter { .current() }

    override init() {
        super.init()
        center.delegate = self
        center.setNotificationCategories([
            UNNotificationCategory(
                identifier: Self.category,
                actions: [UNNotificationAction(identifier: Self.open, title: "Open", options: .foreground)],
                intentIdentifiers: [])
        ])
    }

    func isAllowed() async -> Bool? {
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined: nil
        case .denied: false
        default: true
        }
    }

    func ask() async { _ = try? await center.requestAuthorization(options: [.alert, .sound, .badge]) }

    /// Nothing can wait for a device that is not paired.
    func clear() async {
        center.removeAllDeliveredNotifications()
        try? await center.setBadgeCount(0)
    }

    func deliver(_ changes: NotificationChanges) async {
        if !changes.remove.isEmpty { center.removeDeliveredNotifications(withIdentifiers: changes.remove) }
        let shown = changes.post.isEmpty ? [] : await delivered()
        for notification in changes.post {
            let content = UNMutableNotificationContent()
            content.title = notification.title
            content.body = notification.body
            // A push told him already and could not say more: this only gives it its text.
            if shown.contains(notification.id) {
                content.interruptionLevel = .passive
            } else {
                content.sound = .default
            }
            content.categoryIdentifier = Self.category
            if let link = notification.link { content.userInfo = [Self.link: link.absoluteString] }
            // Without permission this fails, and the requests are in the app.
            try? await center.add(UNNotificationRequest(identifier: notification.id, content: content, trigger: nil))
        }
        try? await center.setBadgeCount(changes.badge)
    }

    private func delivered() async -> Set<String> {
        await withCheckedContinuation { answer in
            center.getDeliveredNotifications { answer.resume(returning: Set($0.map(\.request.identifier))) }
        }
    }
}

extension Notifications: UNUserNotificationCenterDelegate {
    // The variants with a completion handler: the system calls the async ones off the main thread
    // and then expects its own bookkeeping to be on it.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping @Sendable (UNNotificationPresentationOptions) -> Void
    ) {
        let isQuiet = notification.request.content.interruptionLevel == .passive
        Task { @MainActor in completionHandler(isQuiet || showsDeck() ? [.list] : [.list, .banner, .sound]) }
    }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping @Sendable () -> Void
    ) {
        let isOpening = [UNNotificationDefaultActionIdentifier, Self.open].contains(response.actionIdentifier)
        let info = response.notification.request.content.userInfo
        // Our own ones carry a link, a push the id of its request.
        let link = (info[Self.link] as? String).flatMap(URL.init(string:)) ?? PushMessage(info)?.link
        Task { @MainActor in
            if isOpening, let link { await opened(link) }
            completionHandler()
        }
    }
}
