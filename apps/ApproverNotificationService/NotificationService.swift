import ApproverCore
import Foundation
import Synchronization
import UserNotifications

/// Gives a push its text. The push itself says only "a request is waiting"; this fetches the request
/// from the hub, checks it, and only then says which kind waits and where. Whatever fails leaves the
/// text of the push as it is. Built only with `APPROVER_PUSH = YES`.
final class NotificationService: UNNotificationServiceExtension {
    private let answer = Mutex<Answer?>(nil)

    override func didReceive(
        _ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void
    ) {
        let answer = Answer(request.content, contentHandler)
        self.answer.withLock { $0 = answer }
        guard let message = PushMessage(request.content.userInfo),
            let configuration = AppIdentity(info: Bundle.main.infoDictionary)?.readingConfiguration()
        else { return answer.give(nil) }
        Task { answer.give(await PushText.rewrite(message, configuration)) }
    }

    /// iOS gives an extension about 30 seconds.
    override func serviceExtensionTimeWillExpire() { answer.withLock { $0 }?.give(nil) }
}

/// Answers once, whoever is first: the hub or the end of the time.
///
/// Unchecked, because the content and the handler are not `Sendable`: `isGiven` lets one caller
/// through, and nothing else touches them.
private final class Answer: @unchecked Sendable {
    private let content: UNNotificationContent
    private let handler: (UNNotificationContent) -> Void
    private let isGiven = Mutex(false)

    init(_ content: UNNotificationContent, _ handler: @escaping (UNNotificationContent) -> Void) {
        self.content = content
        self.handler = handler
    }

    func give(_ text: OwnerNotification?) {
        let isFirst = isGiven.withLock { isGiven in
            defer { isGiven = true }
            return !isGiven
        }
        guard isFirst else { return }
        guard let text, let changed = content.mutableCopy() as? UNMutableNotificationContent else {
            return handler(content)
        }
        changed.title = text.title
        changed.body = text.body
        handler(changed)
    }
}
