import ApproverCore
import Foundation
import Synchronization
import UserNotifications

/// Gives a push its text. The push itself says only "a request is waiting"; this fetches the request
/// from the hub, checks it, and only then says which kind waits and where. Whatever fails leaves the
/// text of the push as it is. Built only with `APPROVER_PUSH = YES`. What it does is in `PushAnswer`,
/// where the package's tests reach it.
final class NotificationService: UNNotificationServiceExtension {
    private let answer = Mutex<PushAnswer?>(nil)

    override func didReceive(
        _ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void
    ) {
        let answer = PushAnswer(request.content, contentHandler)
        self.answer.withLock { $0 = answer }
        Task { await answer.work(AppIdentity(info: Bundle.main.infoDictionary)?.readingConfiguration()) }
    }

    /// iOS gives an extension about 30 seconds.
    override func serviceExtensionTimeWillExpire() { answer.withLock { $0 }?.timeIsUp() }
}
