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
final class MenuBarItem: NSObject, NSPopoverDelegate, Panel {
    private let app: MacApp
    private let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
    private let popover = NSPopover()
    private var monitors: [Any] = []
    /// Who had the keyboard before the panel.
    private var previous: NSRunningApplication?

    init(_ app: MacApp) {
        self.app = app
        super.init()
        popover.behavior = .applicationDefined
        popover.delegate = self
        // The background reaches into the arrow.
        popover.hasFullSizeContent = true
        let content = NSHostingController(rootView: PanelContent(app: app, close: { [weak self] in self?.close() }))
        content.sizingOptions = .preferredContentSize
        popover.contentViewController = content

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
    }

    /// Whether the menu bar shows the item now.
    var isOnScreen: Bool { item.button?.window?.occlusionState.contains(.visible) ?? false }

    @objc private func toggle() {
        guard !popover.isShown else { return close() }
        // Back to the request he had left, but not to one that is over.
        if let id = app.navigation.panelRequest, !app.session.pending.requests.contains(where: { $0.id == id }) {
            app.navigation.panelRequest = nil
        }
        open()
    }

    func open() {
        guard let button = item.button, let window = button.window else { return }
        if !popover.isShown {
            let front = NSWorkspace.shared.frontmostApplication
            previous = front == .current ? nil : front
            app.panelHeight = (window.screen ?? NSScreen.main).map { $0.visibleFrame.height * 0.7 } ?? 600
            // Else it takes the look of the menu bar, which goes by the wallpaper.
            popover.appearance = NSApp.effectiveAppearance
            popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        }
        // For the keyboard: the note field, Esc, VoiceOver.
        NSApp.activate()
        popover.contentViewController?.view.window?.makeKey()
    }

    @objc func close() { popover.performClose(nil) }

    // MARK: Open and closed

    func popoverDidShow(_ notification: Notification) {
        app.isPanelOpen = true
        item.button?.highlight(true)
        watchClicks()
    }

    func popoverWillClose(_ notification: Notification) {
        app.isPanelOpen = false
        item.button?.highlight(false)
        for monitor in monitors { NSEvent.removeMonitor(monitor) }
        monitors = []
    }

    func popoverDidClose(_ notification: Notification) {
        defer { previous = nil }
        guard NSApp.isActive, !NSApp.windows.contains(where: { $0.isVisible && $0.canBecomeMain }), let previous else {
            return
        }
        NSApp.yieldActivation(to: previous)
        previous.activate()
    }

    /// A click outside closes the panel, as with every menu. Not while a prompt is up.
    private func watchClicks() {
        let clicks: NSEvent.EventTypeMask = [.leftMouseDown, .rightMouseDown, .otherMouseDown]
        let elsewhere = NSEvent.addGlobalMonitorForEvents(matching: clicks) { [weak self] _ in self?.clickedOutside() }
        let here = NSEvent.addLocalMonitorForEvents(matching: clicks) { [weak self] event in
            if let self, let window = event.window, window.canBecomeMain, !self.belongsToPanel(window) {
                self.clickedOutside()
            }
            return event
        }
        // Esc closes the list. On a request it goes back to the list, and in a sheet it closes that.
        let escape = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { [weak self] event in
            guard let self, event.keyCode == 53, let panel = self.popover.contentViewController?.view.window,
                event.window == panel, panel.attachedSheet == nil, !self.showsRequest, !self.app.isAnswering
            else { return event }
            self.close()
            return nil
        }
        monitors = [elsewhere, here, escape].compactMap { $0 }
    }

    private var showsRequest: Bool {
        if case .paired = app.session.phase { app.navigation.panelRequest != nil } else { false }
    }

    private func clickedOutside() {
        if !app.isAnswering { close() }
    }

    /// The panel itself, or a sheet or menu of it.
    private func belongsToPanel(_ window: NSWindow) -> Bool {
        let panel = popover.contentViewController?.view.window
        var next: NSWindow? = window
        while let window = next {
            if window == panel { return true }
            next = window.sheetParent ?? window.parent
        }
        return false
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
            .onChange(of: app.session.menuBar, initial: true) { button.setAccessibilityLabel(spoken) }
    }
}

extension ItemLabel {
    private var spoken: String {
        let state = app.session.menuBar
        if state.pending == 0 { return "Cylinder Approver, nothing waits" }
        let requests = state.pending == 1 ? "1 request waiting" : "\(state.pending) requests waiting"
        return "Cylinder Approver, \(requests)" + (state.hasDangerous ? ", with a strong one" : "")
    }
}

struct PanelContent: View {
    let app: MacApp
    let close: () -> Void

    var body: some View {
        PanelView(
            session: app.session, navigation: app.navigation, isOpen: app.isPanelOpen, maxHeight: app.panelHeight,
            openWindow: { _ in
                close()
                app.openWindow()
            },
            openSettings: {
                close()
                app.openSettings()
            }, quit: { NSApp.terminate(nil) }
        )
        // Opaque: on the system's popover material, what is behind the panel decides whether a request can
        // be read (design.md, "Liquid Glass").
        .background { Color(nsColor: .windowBackgroundColor).ignoresSafeArea() }
    }
}
