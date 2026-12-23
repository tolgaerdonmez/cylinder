import ApproverCore
import Observation
@preconcurrency import UserNotifications

/// Posts what `ApproverCore` decided. A notification has no action: a click opens the request, and
/// nothing is answered from outside the app.
@MainActor
@Observable
final class MacNotifications: NSObject, NotificationDelivery {
    enum Permission { case unknown, notAsked, allowed, refused }

    private(set) var permission = Permission.unknown
    /// Called with the link of a clicked notification.
    @ObservationIgnored var opened: (URL?) -> Void = { _ in }

    private nonisolated static let linkKey = "link"

    override init() {
        super.init()
        // Before the app has finished launching, so that a click that starts it arrives.
        UNUserNotificationCenter.current().delegate = self
    }

    /// Shows the system's question when it was never answered.
    func ask() async {
        await refresh()
        guard permission == .notAsked else { return }
        _ = try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
        await refresh()
    }

    func refresh() async {
        permission =
            switch await UNUserNotificationCenter.current().notificationSettings().authorizationStatus {
            case .notDetermined: .notAsked
            case .denied: .refused
            default: .allowed
            }
    }

    func deliver(_ changes: NotificationChanges) async {
        let center = UNUserNotificationCenter.current()
        center.removeDeliveredNotifications(withIdentifiers: changes.remove)
        for notification in changes.post {
            let content = UNMutableNotificationContent()
            content.title = notification.title
            content.body = notification.body
            content.sound = .default
            if let link = notification.link { content.userInfo = [Self.linkKey: link.absoluteString] }
            // Without permission this fails, and the menu bar item still counts.
            try? await center.add(UNNotificationRequest(identifier: notification.id, content: content, trigger: nil))
        }
    }
}

extension MacNotifications: UNUserNotificationCenterDelegate {
    /// The app is active while its panel is open. Another request is worth a banner also then.
    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification
    ) async -> UNNotificationPresentationOptions { [.banner, .list, .sound] }

    nonisolated func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse
    ) async {
        guard response.actionIdentifier == UNNotificationDefaultActionIdentifier else { return }
        let link = response.notification.request.content.userInfo[MacNotifications.linkKey] as? String
        await MainActor.run { opened(link.flatMap(URL.init(string:))) }
    }
}
