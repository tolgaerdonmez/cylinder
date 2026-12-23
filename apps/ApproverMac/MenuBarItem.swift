import AppKit
import ApproverCore
import ApproverUI
import SwiftUI

/// Where the panel is shown.
@MainActor
protocol Panel: AnyObject {
    /// Whether there is a place to show it now.
    var isOnScreen: Bool { get }
    func open()
}

/// The item in the menu bar and the panel under it.
///
/// Not `MenuBarExtra`: that closes its window when another one takes the keyboard, as the Touch ID
/// prompt may, and does not tell whether it is open. Here the app decides when the panel closes, and
/// `MacApp.isPanelOpen` is true exactly while it is on screen.
@MainActor
final class MenuBarItem: NSObject, Panel {
    private let app: MacApp
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let panel = HangingPanel()
    private var monitors: [Any] = []
    /// Who had the keyboard before the panel.
    private var previous: NSRunningApplication?

    init(_ app: MacApp) {
        self.app = app
        super.init()
        panel.hold(PanelContent(app: app, close: { [weak self] in self?.close() }))
        panel.wantsClose = { [weak self] in self?.close() }
        app.closePanel = { [weak self] in self?.close() }

        if let button = item.button {
            button.target = self
            button.action = #selector(toggle)
            let label = LabelHost(rootView: ItemLabel(app: app, button: button) { [item] in item.length = $0 })
            label.translatesAutoresizingMaskIntoConstraints = false
            button.addSubview(label)
            NSLayoutConstraint.activate([
                label.centerXAnchor.constraint(equalTo: button.centerXAnchor),
                label.centerYAnchor.constraint(equalTo: button.centerYAnchor),
            ])
        }
        // A panel nobody can see is closed, also when he only locked the screen.
        let workspace = NSWorkspace.shared.notificationCenter
        for name in [NSWorkspace.screensDidSleepNotification, NSWorkspace.sessionDidResignActiveNotification] {
            workspace.addObserver(self, selector: #selector(close), name: name, object: nil)
        }
        NotificationCenter.default.addObserver(
            self, selector: #selector(screensChanged), name: NSApplication.didChangeScreenParametersNotification, object: nil)
    }

    /// Whether the menu bar shows the item now.
    var isOnScreen: Bool { item.button?.window?.occlusionState.contains(.visible) ?? false }

    /// Where the item is, and what the screen with it has room for.
    private var place: (item: NSRect, screen: NSRect)? {
        guard let button = item.button, let window = button.window, let screen = window.screen ?? NSScreen.main else { return nil }
        return (window.convertToScreen(button.convert(button.bounds, to: nil)), screen.visibleFrame)
    }

    @objc private func toggle() {
        // A question that is up is answered first.
        if !panel.isShown { open() } else if panel.attachedSheet == nil { close() }
    }

    func open() {
        guard let place else { return }
        let isNew = !panel.isShown
        if isNew {
            // Opened again while it was still fading out, this app is in front, and who was before is still known.
            if let front = NSWorkspace.shared.frontmostApplication, front != .current { previous = front }
            app.inbox.room = place.screen.height - 40
            // Else it takes the look of the menu bar, which goes by the wallpaper.
            panel.appearance = NSApp.effectiveAppearance
            app.inbox.willOpen()
            panel.show(under: place.item, on: place.screen)
        }
        // For the keyboard: the note field, Esc, VoiceOver.
        NSApp.activate()
        (panel.attachedSheet ?? panel).makeKey()
        guard isNew else { return }
        app.isPanelOpen = true
        watchClicks()
        // The click that opens it takes the highlight away when it ends.
        Task { item.button?.highlight(panel.isShown) }
    }

    @objc func close() {
        guard panel.isShown else { return }
        app.isPanelOpen = false
        item.button?.highlight(false)
        for monitor in monitors { NSEvent.removeMonitor(monitor) }
        monitors = []
        panel.hide { [weak self] in self?.isGone() }
    }

    /// The keyboard goes back to who had it, unless a window of this app has come instead.
    private func isGone() {
        defer { previous = nil }
        guard NSApp.isActive, !NSApp.windows.contains(where: { $0.isVisible && $0.canBecomeMain }), let previous else {
            return
        }
        NSApp.yieldActivation(to: previous)
        previous.activate()
    }

    @objc private func screensChanged() {
        guard panel.isShown, let place else { return }
        app.inbox.room = place.screen.height - 40
        panel.move(under: place.item, on: place.screen)
    }

    /// A click outside closes the panel, as with every menu. Not while a prompt or a question is up.
    private func watchClicks() {
        let clicks: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        let elsewhere = NSEvent.addGlobalMonitorForEvents(matching: clicks) { [weak self] _ in self?.clickedOutside() }
        let here = NSEvent.addLocalMonitorForEvents(matching: clicks) { [weak self] event in
            if let self, let window = event.window, window.canBecomeMain, !self.panel.owns(window) {
                self.clickedOutside()
            }
            return event
        }
        // Esc leads out of where he is, and from the list out of the panel. In a sheet it closes that.
        let escape = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.keyCode == 53, event.window == self.panel, self.panel.attachedSheet == nil else { return event }
            if !self.app.inbox.escape(), !self.app.isAnswering { self.close() }
            return nil
        }
        monitors = [elsewhere, here, escape].compactMap { $0 }
    }

    private func clickedOutside() {
        if !app.isAnswering, panel.attachedSheet == nil { close() }
    }
}

/// Clicks go to the button below.
private final class LabelHost: NSHostingView<ItemLabel> {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

private struct ItemLabel: View {
    let app: MacApp
    let button: NSStatusBarButton
    let setWidth: (CGFloat) -> Void

    var body: some View {
        MenuBarLabel(
            app.session.menuBar, symbol: Image("MenuBarSymbol"), strongSymbol: Image("MenuBarSymbolStrong")
        )
            .font(.system(size: NSFont.menuBarFont(ofSize: 0).pointSize, weight: .medium))
            .fixedSize()
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { setWidth($0 + 14) }
            // The button hides what is in it from VoiceOver.
            .onChange(of: app.session.menuBar, initial: true) { button.setAccessibilityLabel(MenuBarLabel.spoken(app.session.menuBar)) }
    }
}

struct PanelContent: View {
    let app: MacApp
    let close: () -> Void

    var body: some View {
        PanelView(
            inbox: app.inbox,
            openSettings: {
                close()
                app.openSettings()
            }, quit: { NSApp.terminate(nil) }, close: close
        )
        // Opaque: on the system's popover material, what is behind the panel decides whether a request can
        // be read (design.md, "Liquid Glass").
        .background { PanelView.ground.ignoresSafeArea() }
    }
}
