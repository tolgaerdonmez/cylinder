import AppKit
import ApproverCore
import ApproverUI
import SwiftUI

/// The menu bar app. Its item and panel are in `MenuBarItem`, what it holds is in `MacApp`; here are the small
/// window for when there is no menu bar, the settings, and what the system tells the app.
@main
struct ApproverMacApp: App {
    @NSApplicationDelegateAdaptor private var delegate: AppDelegate
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some Scene {
        // The panel lives outside the scenes, so it gets their actions from here.
        let app = delegate.app
        let _ = app.openWindow = {
            #if DEBUG
            if let quiet = delegate.panel as? QuietPanel { return quiet.openWindow() }
            #endif
            openWindow(id: "main")
            NSApp.activate()
        }
        let _ = app.openSettings = {
            #if DEBUG
            if let quiet = delegate.panel as? QuietPanel { return quiet.openSettings() }
            #endif
            openSettings()
            NSApp.activate()
        }

        Window("Cylinder Approver", id: "main") {
            WindowContent(app: app)
        }
        .windowResizability(.contentSize)
        // Not at launch, not after a restart, and not for a link by itself.
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
        .handlesExternalEvents(matching: [])

        Settings {
            MacSettings(app: app)
        }
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let app = MacApp()
    fileprivate(set) var panel: (any Panel)?

    func applicationDidFinishLaunching(_ notification: Notification) {
        #if DEBUG
        DebugOptions.apply()
        let panel: any Panel = DebugOptions.isInBackground ? QuietPanel(app) : MenuBarItem(app)
        #else
        let panel = MenuBarItem(app)
        #endif
        self.panel = panel
        app.notifications?.opened = { [weak self] link in self?.opened(link) }
        Task {
            await app.session.start()
            // The menu bar item is always there, so the app is never in the background.
            app.session.setForeground(true)
            #if DEBUG
            if await DebugOptions.pair(app.session) { return show(.pending) }
            #endif
            // Nothing else would say that there is something to do. The menu bar places a new item a
            // moment after the start.
            for _ in 0..<30 where !panel.isOnScreen { try? await Task.sleep(for: .milliseconds(100)) }
            if case .unpaired = app.session.phase { show(.pairing) }
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        for url in urls { opened(url) }
    }

    /// The denials that could still be taken back go out before the app ends.
    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let sending = app.inbox.closes() else { return .terminateNow }
        Task {
            // Not for ever: the hub may not answer.
            let limit = Task {
                do {
                    try await Task.sleep(for: .seconds(4))
                    sender.reply(toApplicationShouldTerminate: true)
                } catch {
                    // The hub answered first, so the limit is not needed.
                }
            }
            await sending.value
            guard !limit.isCancelled else { return }
            limit.cancel()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    /// A link, or a click on a notification: `nil` is one that leads nowhere in particular.
    private func opened(_ link: URL?) {
        Task {
            guard let link else { return show(.pending) }
            if let route = await app.session.open(link) { show(route) }
        }
    }

    private func show(_ route: LaunchRoute) {
        guard let panel else { return }
        // Whoever opened the link does not get to replace what the owner is answering right now.
        guard !app.isAnswering else { return }
        // First on the screen, or opening it would go back to what was left there.
        if panel.isOnScreen {
            panel.open()
        } else {
            // No menu bar to hang the panel on: a full screen, or no room next to the notch.
            app.openWindow()
        }
        switch route {
        case .request(let id): app.inbox.open(id)
        case .pending: app.inbox.openList()
        case .pairing: break
        case .alreadyPaired: app.inbox.showsAlreadyPaired = true
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows: Bool) -> Bool {
        show(.pending)
        return false
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }
}

/// The panel in a small window of its own. Never both at once: it is one place.
private struct WindowContent: View {
    let app: MacApp
    @Environment(\.dismissWindow) private var dismiss

    var body: some View {
        PanelContent(app: app) { dismiss(id: "main") }
            .onAppear {
                app.closePanel()
                app.isWindowOpen = true
            }
            .onDisappear { app.isWindowOpen = false }
            .onChange(of: app.isPanelOpen) { if app.isPanelOpen { dismiss(id: "main") } }
    }
}
