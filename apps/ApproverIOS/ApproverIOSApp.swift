import ApproverCore
import ApproverUI
import SwiftUI
import UIKit
import VisionKit

@main
struct ApproverIOSApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    /// Here and not in a view: the notification that started the app is handed over before the first
    /// view appears.
    private let app = AppModel.shared
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            if let app {
                AppView(app: app)
            } else {
                ContentUnavailableView(
                    "This build cannot keep keys", systemImage: "key.slash",
                    description: Text("It was built without its settings, so it can neither pair nor approve. Install it again with ios-install.sh."))
            }
        }
        .onChange(of: scenePhase, initial: true) { app?.sceneIs(scenePhase) }
        .backgroundTask(.appRefresh(BackgroundTasks.refresh)) { await app?.refreshInBackground() }
    }
}

private struct AppView: View {
    let app: AppModel

    private var hasScanner: Bool {
        #if DEBUG
        if DebugOptions.offersCamera { return true }
        #endif
        return DataScannerViewController.isSupported
    }

    var body: some View {
        PhoneView(
            deck: app.deck, navigation: app.navigation, deviceName: UIDevice.current.name,
            scanner: hasScanner ? { QRScanner(found: $0) } : nil
        )
        .onOpenURL { url in Task { await app.open(url) } }
        .onChange(of: app.isPaired, initial: true) { app.askForNotifications() }
    }
}
