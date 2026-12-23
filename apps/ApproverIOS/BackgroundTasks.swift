import ApproverCore
import BackgroundTasks
import Foundation
import os

enum BackgroundTasks {
    /// Also in the Info.plist, `BGTaskSchedulerPermittedIdentifiers`.
    static let refresh = (Bundle.main.bundleIdentifier ?? "") + ".refresh"

    /// Replaces the request made before. When it runs, and whether, is up to iOS.
    static func askForRefresh() {
        let request = BGAppRefreshTaskRequest(identifier: refresh)
        request.earliestBeginDate = .now + TimeInterval(BackgroundRefresh.earliest.components.seconds)
        do { try BGTaskScheduler.shared.submit(request) } catch {
            // Switched off for this app in the iPhone's settings, or a simulator.
            Logger().notice("No background refresh: \(error)")
        }
    }
}
