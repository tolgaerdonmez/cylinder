import ApproverCore
import UIKit
import os

/// What only an app delegate hears about push. What it means is decided in `ApproverCore`.
final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didRegisterForRemoteNotificationsWithDeviceToken token: Data) {
        Task { await AppModel.shared?.session.push.setToken(token) }
    }

    func application(_ application: UIApplication, didFailToRegisterForRemoteNotificationsWithError error: any Error) {
        Logger().notice("No token for push: \(error)")
        AppModel.shared?.session.push.tokenFailed()
    }

    /// A request is over, and iOS woke the app to take its notification away. An alert needs nothing here:
    /// the extension gave it its text.
    func application(
        _ application: UIApplication, didReceiveRemoteNotification userInfo: [AnyHashable: Any]
    ) async -> UIBackgroundFetchResult {
        guard let app = AppModel.shared, PushMessage(userInfo)?.state != nil else { return .noData }
        await app.requestEnded()
        return .newData
    }
}
