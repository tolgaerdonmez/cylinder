#if os(macOS)
import AppKit
import ApproverCore
import ApproverUI
import SwiftUI

/// A stand-in desktop: a wallpaper, the menu bar with the app's item, and the panel under it. A real
/// menu bar panel can only be opened with a click on somebody's screen.
struct Desk: View {
    let shot: Shot
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        VStack(alignment: .trailing, spacing: 8) {
            HStack(spacing: 14) {
                Spacer()
                Text(verbatim: "Tue 9:41").font(.system(size: 13, weight: .medium))
                MenuBarLabel(shot.session.menuBar)
                    .padding(.horizontal, 8).padding(.vertical, 3)
                    .background(.primary.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
            }
            .padding(.horizontal, 14).frame(height: 30).background(.white.opacity(scheme == .dark ? 0.1 : 0.35))
            PanelView(
                session: shot.session, navigation: shot.navigation, maxHeight: 640, openWindow: { _ in },
                openSettings: {}, quit: {}
            )
            .background(Color(nsColor: .windowBackgroundColor), in: RoundedRectangle(cornerRadius: 18))
            .clipShape(RoundedRectangle(cornerRadius: 18))
            .overlay { RoundedRectangle(cornerRadius: 18).strokeBorder(.primary.opacity(0.12)) }
            .shadow(color: .black.opacity(0.25), radius: 18, y: 8)
            .padding(.horizontal, 24).padding(.bottom, 24)
        }
        .fixedSize()
        .background(
            LinearGradient(
                colors: scheme == .dark
                    ? [Color(red: 0.10, green: 0.13, blue: 0.24), Color(red: 0.33, green: 0.18, blue: 0.20)]
                    : [Color(red: 0.55, green: 0.70, blue: 0.93), Color(red: 0.95, green: 0.78, blue: 0.68)],
                startPoint: .topLeading, endPoint: .bottomTrailing))
    }
}

/// Draws its controls as in the key window, without taking the keyboard from whoever works at the Mac.
final class KeyLookWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
    /// macOS would move a window with a title bar back onto the screen.
    override func constrainFrameRect(_ frame: NSRect, to screen: NSScreen?) -> NSRect { frame }
    @objc func hasKeyAppearance() -> Bool { true }
    @objc func _hasActiveAppearance() -> Bool { true }
    @objc func _hasKeyAppearance() -> Bool { true }
}

/// The program's own window. That needs no permission to record the screen.
@MainActor func picture(of window: NSWindow) -> CGImage? {
    typealias Capture = @convention(c) (CGRect, UInt32, UInt32, UInt32) -> Unmanaged<CGImage>?
    guard let symbol = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImage") else { return nil }
    return unsafeBitCast(symbol, to: Capture.self)(.null, 1 << 3, UInt32(window.windowNumber), 1 | 1 << 3)?
        .takeRetainedValue()
}

@main
struct Gallery {
    /// `-out <file.png>` takes a picture and ends; `-dark YES`; `-window YES` shows the window instead
    /// of the panel, `-size 780x480` its size.
    @MainActor static func main() {
        let options = UserDefaults.standard
        let isDark = options.bool(forKey: "dark")
        // `780x480` is the smallest window.
        let sides = (options.string(forKey: "size") ?? "900x640").split(separator: "x").compactMap { Double($0) }
        let size = sides.count == 2 ? CGSize(width: sides[0], height: sides[1]) : CGSize(width: 900, height: 640)
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        Task {
            guard let shot = await Shot.fromArguments() else {
                print("no such screen; names: \(Shot.names.joined(separator: ", "))")
                exit(2)
            }
            let view = Group {
                if options.bool(forKey: "window") {
                    WindowView(session: shot.session, navigation: shot.navigation, admin: FixtureDeviceAdmin(Content.fixtures))
                } else {
                    Desk(shot: shot)
                }
            }
            .environment(\.approverClock, shot.clock)
            .environment(\.controlActiveState, .key)
            .preferredColorScheme(isDark ? .dark : .light)

            let host = NSHostingController(rootView: view)
            // As in the app: the pages give the window its title and its toolbar.
            let isWindow = options.bool(forKey: "window")
            if isWindow {
                host.sceneBridgingOptions = .all
                host.sizingOptions = .minSize
            }
            // With its title bar from the start: a page tells the window its title only once.
            let window = KeyLookWindow(
                contentRect: NSRect(origin: .zero, size: size),
                styleMask: isWindow ? [.titled, .fullSizeContentView, .closable, .resizable] : [.borderless],
                backing: .buffered, defer: false)
            window.contentViewController = host
            window.appearance = NSAppearance(named: isDark ? .darkAqua : .aqua)
            if isWindow { window.setContentSize(size) }
            window.isReleasedWhenClosed = false
            // Off every screen for a picture: nothing appears in front of whoever works at the Mac.
            let isPicture = options.string(forKey: "out") != nil
            window.setFrameOrigin(isPicture ? NSPoint(x: -20_000, y: -20_000) : NSPoint(x: 80, y: 80))
            // A page that is opened later, as with a click on its row.
            let path = shot.navigation[path: shot.navigation.place]
            if isWindow { shot.navigation[path: shot.navigation.place] = [] }
            window.orderFrontRegardless()
            if isWindow {
                try? await Task.sleep(for: .seconds(0.5))
                shot.navigation[path: shot.navigation.place] = path
            }
            guard let out = options.string(forKey: "out") else { return }
            try? await Task.sleep(for: .seconds(1.5))
            guard !NSScreen.screens.contains(where: { $0.frame.intersects(window.frame) }) else {
                print("the window is on the screen")
                exit(1)
            }
            guard let image = picture(of: window),
                let png = NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])
            else {
                print("no picture")
                exit(1)
            }
            try? png.write(to: URL(fileURLWithPath: out))
            if isWindow { print("“\(window.title)”, \(Int(window.frame.width))x\(Int(window.frame.height)), at least \(window.contentMinSize)") }
            exit(0)
        }
        app.run()
    }
}
#endif
