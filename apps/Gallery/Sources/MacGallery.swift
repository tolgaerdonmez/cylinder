#if os(macOS)
import AppKit
import ApproverCore
@testable import ApproverUI
import SwiftUI

/// A stand-in desktop: a wallpaper, the menu bar with the app's item, and the panel under it. A real
/// menu bar panel can only be opened with a click on somebody's screen.
struct Desk: View {
    let inbox: Inbox
    @Environment(\.colorScheme) private var scheme

    /// The app's own, from its catalog in this checkout.
    private static func symbol(_ name: String) -> Image? {
        let set = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../ApproverMac/Assets.xcassets/\(name).imageset")
        let files = (try? FileManager.default.contentsOfDirectory(at: set, includingPropertiesForKeys: nil)) ?? []
        guard let file = files.filter({ $0.pathExtension != "json" }).max(by: { $0.lastPathComponent < $1.lastPathComponent }),
            let image = NSImage(contentsOf: file)
        else { return nil }
        image.size = NSSize(width: 18, height: 18)
        image.isTemplate = true
        return Image(nsImage: image)
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 8) {
            HStack(spacing: 14) {
                Spacer()
                Text(verbatim: "Tue 9:41").font(.system(size: 13, weight: .medium))
                MenuBarLabel(inbox.session.menuBar, symbol: Self.symbol("MenuBarSymbol"), strongSymbol: Self.symbol("MenuBarSymbolStrong"))
                    .padding(.horizontal, 8).padding(.vertical, 3)
                    .background(.primary.opacity(0.14), in: RoundedRectangle(cornerRadius: 6))
            }
            .padding(.horizontal, 14).frame(height: 30).background(.white.opacity(scheme == .dark ? 0.1 : 0.35))
            PanelView(inbox: inbox, openSettings: {}, quit: {}, close: {})
                .clipShape(RoundedRectangle(cornerRadius: 20))
                .overlay { RoundedRectangle(cornerRadius: 20).strokeBorder(.primary.opacity(0.12), lineWidth: 0.5) }
                .shadow(color: .black.opacity(0.22), radius: 16, y: 7)
                .padding(.horizontal, 24).padding(.bottom, 24)
        }
        .fixedSize()
        .background(scheme == .dark ? Color(red: 0.16, green: 0.18, blue: 0.22) : Color(red: 0.62, green: 0.69, blue: 0.77))
    }
}

/// What a hand does, one after the other: `-do "open 0, tick 0, approve, wait 1, deny, say, note, undo, page machines"`.
@MainActor func play(_ steps: String, _ inbox: Inbox) async {
    func rest(_ seconds: Double) async { try? await Task.sleep(for: .seconds(seconds)) }
    let places: [String: Inbox.Place] = [
        "access": .access, "automatic": .automatic, "earlier": .earlier, "happened": .happened, "machines": .machines,
        "add": .addDevice,
    ]
    for step in steps.split(separator: ",") {
        let words = step.split(separator: " ").map(String.init), number = words.count > 1 ? Int(words[1]) : nil
        // Until a click counts, and the core's first second is over.
        await rest(1.2)
        switch words[0] {
        case "open": if let number, inbox.cards.indices.contains(number) { inbox.show(inbox.cards[number].id) }
        case "tick": if let card = inbox.current, let drawn = card.drawn, let number { inbox.tick(drawn.own[number], of: card) }
        case "all": if let card = inbox.current, let drawn = card.drawn { for one in drawn.own where !drawn.ticks.contains(one) { inbox.tick(one, of: card) } }
        case "pick": if let card = inbox.current { inbox.pick(words[1] == "job" ? .job : .once, of: card) }
        case "exact": inbox.current?.showsExact = true
        case "approve": inbox.approve()
        case "cancel": inbox.cancel()
        case "deny": inbox.deny()
        // The pointer on a line, and a click on its "Deny".
        case "point":
            if let number, inbox.lines.indices.contains(number) {
                inbox.pointer = { .lines }
                inbox.pointed = inbox.lines[number].id
            }
        case "line-deny": if let number, inbox.lines.indices.contains(number) { inbox.deny(inbox.lines[number]) }
        case "end": if let outcome = inbox.outcome { inbox.end(outcome) }
        case "say": if let outcome = inbox.outcome { inbox.write(outcome) }
        case "note": inbox.send(note: "Ask for less.")
        case "undo": if let outcome = inbox.outcome { inbox.undo(outcome) }
        case "back": inbox.back()
        case "page": if let place = places[words[1]] { inbox.go(to: place) }
        case "grant": if let grant = inbox.session.grants.grants.first(where: { $0.tier != .auto }) { inbox.go(to: .grant(grant.id)) }
        case "wait": await rest(Double(words[1]) ?? 1)
        default: print("no such step: \(words[0])")
        }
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
    /// `-out <file.png>` takes a picture and ends; `-dark YES`; `-scale 1.4` for larger text; `-room 420` for a
    /// small screen; `-do` for steps, see `play`; `-settings YES` shows the settings instead of the panel.
    @MainActor static func main() {
        let options = UserDefaults.standard
        let isDark = options.bool(forKey: "dark")
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        Task {
            if let folder = options.string(forKey: "film") { return await Film.run(into: folder) }
            guard let shot = await Shot.fromArguments() else {
                print("no such screen; names: \(Shot.names.joined(separator: ", "))")
                exit(2)
            }
            if options.object(forKey: "scale") != nil { TextSize.shared.scale = options.double(forKey: "scale") }
            let admin = FixtureDeviceAdmin(Content.fixtures)
            if let name = options.string(forKey: "admin"), let phase = Content.fixtures.allDeviceAdminPhases.first(where: { $0.name == name }) {
                admin.phase = phase.phase
            }
            let inbox = Inbox(session: shot.session, admin: admin)
            if options.object(forKey: "room") != nil { inbox.room = options.double(forKey: "room") }
            setBoxes(shot.session)
            inbox.opens()
            if let id = shot.requestID { inbox.open(id) }
            let view = Group {
                if options.bool(forKey: "settings") {
                    SettingsView(session: shot.session).frame(width: 520, height: 700)
                } else {
                    Desk(inbox: inbox)
                }
            }
            .environment(\.approverClock, shot.clock)
            .environment(\.controlActiveState, .key)
            .preferredColorScheme(isDark ? .dark : .light)

            let window = KeyLookWindow(
                contentRect: NSRect(x: 0, y: 0, width: 500, height: 700), styleMask: [.borderless], backing: .buffered, defer: false)
            window.contentViewController = NSHostingController(rootView: view)
            window.appearance = NSAppearance(named: isDark ? .darkAqua : .aqua)
            window.isReleasedWhenClosed = false
            // Off every screen for a picture: nothing appears in front of whoever works at the Mac.
            let isPicture = options.string(forKey: "out") != nil
            window.setFrameOrigin(isPicture ? NSPoint(x: -20_000, y: -20_000) : NSPoint(x: 80, y: 80))
            window.orderFrontRegardless()
            if let steps = options.string(forKey: "do") { await play(steps, inbox) }
            guard let out = options.string(forKey: "out") else { return }
            try? await Task.sleep(for: .seconds(options.object(forKey: "rest") == nil ? 0.8 : options.double(forKey: "rest")))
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
            exit(0)
        }
        app.run()
    }
}
#endif
