#if DEBUG
import AppKit
import ApproverUI
import SwiftUI

/// The app for tests on a Mac somebody works at (`-background YES`): no menu bar item, no popover, and
/// the panel and the settings in windows that go behind all others and never take the
/// keyboard. The session, the views and the rules are those of the app. Not in a release build.
@MainActor
final class QuietPanel: NSObject, Panel {
    private let app: MacApp
    private let panel: QuietWindow
    private let settings: QuietWindow

    init(_ app: MacApp) {
        self.app = app
        panel = QuietWindow("Panel", .borderless)
        settings = QuietWindow("Settings", [.titled, .closable])
        super.init()
        app.inbox.room = (NSScreen.main?.visibleFrame.height).map { $0 - 40 } ?? 600
        let content = PanelContent(app: app, close: { [weak self] in self?.close() })
            .fixedSize()
            .onGeometryChange(for: CGSize.self) { $0.size } action: { [panel] size in
                // Later: a window that changes its size while it lays out its content starts over.
                Task { panel.setContentSize(size) }
            }
        panel.show(content, NSSize(width: 440, height: 500))
        // Beside the panel: a click is refused where another window of the app lies on top.
        settings.setFrameOrigin(QuietWindow.origin(NSPoint(x: 600, y: 60)))
        settings.show(MacSettings(app: app), NSSize(width: 520, height: 720))
    }

    let isOnScreen = true

    func open() {
        panel.orderBack(nil)
        app.isPanelOpen = true
    }

    func close() {
        app.isPanelOpen = false
        panel.orderOut(nil)
    }

    func openWindow() { open() }
    func openSettings() { settings.orderBack(nil) }
}

private final class QuietWindow: NSWindow {
    /// `-offscreen YES`: outside of every screen, so that not even the desktop shows it.
    static func origin(_ point: NSPoint) -> NSPoint {
        UserDefaults.standard.bool(forKey: "offscreen") ? NSPoint(x: point.x - 20_000, y: point.y) : point
    }
    override func constrainFrameRect(_ frame: NSRect, to screen: NSScreen?) -> NSRect { frame }

    init(_ title: String, _ style: NSWindow.StyleMask) {
        super.init(
            contentRect: NSRect(origin: Self.origin(NSPoint(x: 60, y: 60)), size: NSSize(width: 400, height: 400)), styleMask: style,
            backing: .buffered, defer: true)
        self.title = title
        isReleasedWhenClosed = false
        collectionBehavior = [.ignoresCycle, .transient]
        animationBehavior = .none
    }

    func show(_ view: some View, _ size: NSSize) {
        let host = NSHostingController(rootView: view.environment(\.controlActiveState, .key))
        host.sizingOptions = []
        host.sceneBridgingOptions = .all
        contentViewController = host
        setContentSize(size)
    }

    // Whoever orders it to the front, a sheet for example, it goes behind the windows of the others.
    override func orderFront(_ sender: Any?) { orderBack(sender) }
    override func orderFrontRegardless() { orderBack(nil) }
    override func makeKeyAndOrderFront(_ sender: Any?) { orderBack(sender) }

    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
    // Its controls look as in the window one works in.
    @objc func hasKeyAppearance() -> Bool { true }
    @objc func _hasKeyAppearance() -> Bool { true }
    @objc func _hasActiveAppearance() -> Bool { true }
}
#endif
