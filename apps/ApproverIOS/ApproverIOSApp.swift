import ApproverCore
import ApproverUI
import SwiftUI
import UIKit
import VisionKit

@main
struct ApproverIOSApp: App {
    /// Made here and not in a view: iOS also starts the app in the background, and the
    /// notification that started it is handed over before the first view appears.
    @State private var app = AppModel.make()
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
            session: app.session, navigation: app.navigation, deviceName: UIDevice.current.name,
            scanner: hasScanner ? { QRScanner(found: $0) } : nil
        )
        .onOpenURL { url in Task { await app.open(url) } }
        .onChange(of: app.isPaired, initial: true) { app.askForNotifications() }
    }
}
