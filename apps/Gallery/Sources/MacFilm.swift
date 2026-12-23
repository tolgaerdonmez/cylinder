#if os(macOS)
import AppKit
import ApproverCore
@testable import ApproverUI
import SwiftUI

/// Films the panel as it hangs under the menu bar: `Gallery -film <folder>`. A picture of every moment of each change
/// of page, and `frames.tsv` with the time and the edges of the panel. Outside of every screen, and never with the
/// keyboard.
@MainActor
enum Film {
    struct Frame: Sendable {
        let at: Double
        let image: CGImage

        /// The upper and the lower edge of the panel, in points: where the grey behind it ends, in a column beside
        /// the arrow.
        var edges: (top: Int, bottom: Int) {
            guard let data = image.dataProvider?.data, let bytes = CFDataGetBytePtr(data) else { return (0, 0) }
            func pixel(_ line: Int) -> [UInt8] { (0..<3).map { bytes[line * image.bytesPerRow + image.width / 4 * 4 + $0] } }
            let behind = pixel(0), filled = (0..<image.height).filter { line in zip(pixel(line), behind).contains { abs(Int($0) - Int($1)) > 24 } }
            return (filled.first ?? 0, filled.last ?? 0)
        }
    }

    private static func isAway(_ window: NSWindow) -> Bool { !NSScreen.screens.contains { $0.frame.intersects(window.frame) } }

    // MARK: Filming

    /// Photographs on a thread of its own, so that the app draws as it always does.
    private final class Camera: @unchecked Sendable {
        private let lock = NSLock()
        private var frames: [Frame] = []
        private var isRunning = true
        private let done = DispatchSemaphore(value: 0)

        /// Both windows in one picture. The one behind never changes, so the picture is always of the same area: a page
        /// that moves in it has really moved.
        init(_ window: NSWindow, before behind: NSWindow) {
            typealias Capture = @convention(c) (CGRect, CFArray, UInt32) -> Unmanaged<CGImage>?
            let capture = unsafeBitCast(dlsym(UnsafeMutableRawPointer(bitPattern: -2), "CGWindowListCreateImageFromArray"), to: Capture.self)
            var both = [window, behind].map { UnsafeRawPointer(bitPattern: $0.windowNumber) }
            nonisolated(unsafe) let windows = CFArrayCreate(nil, &both, 2, nil)!
            let began = ProcessInfo.processInfo.systemUptime
            Thread.detachNewThread { [self] in
                while lock.withLock({ isRunning }) {
                    let at = ProcessInfo.processInfo.systemUptime
                    // Without the shadow, one pixel for a point.
                    let image = capture(.null, windows, 1 | 1 << 4)?.takeRetainedValue()
                    if let image { lock.withLock { frames.append(Frame(at: at - began, image: image)) } }
                    let rest = 0.008 - (ProcessInfo.processInfo.systemUptime - at)
                    if rest > 0 { Thread.sleep(forTimeInterval: rest) }
                }
                done.signal()
            }
        }

        func stop() -> [Frame] {
            lock.withLock { isRunning = false }
            done.wait()
            return lock.withLock { frames }
        }
    }

    static func run(into folder: String) async {
        let fixtures = Fixtures.fixed
        let session = FixtureSession(fixtures, pending: [
            fixtures.partialRequest, fixtures.jobRequest, fixtures.strongRequest, fixtures.longRequest, fixtures.wordRequest,
            fixtures.partialReadRequest, fixtures.advisoryRequest, fixtures.unverifiedRequest,
        ])
        let inbox = Inbox(session: session, admin: FixtureDeviceAdmin(fixtures), pace: .init(undo: .seconds(60), told: .seconds(60)))
        inbox.settles = 0
        inbox.pointer = { .elsewhere }

        // Where a menu bar item would be, and a screen with just enough room.
        let item = NSRect(x: 1200, y: 1400, width: 40, height: 22), screen = NSRect(x: 0, y: item.minY - 730, width: 2560, height: 752)
        let window = HangingPanel(isAway: true)
        window.appearance = NSAppearance(named: UserDefaults.standard.bool(forKey: "dark") ? .darkAqua : .aqua)
        window.hold(
            PanelView(inbox: inbox, openSettings: {}, quit: {}, close: {})
                .environment(\.approverClock, ApproverClock { fixtures.now })
                .environment(\.controlActiveState, .key))
        func open() {
            inbox.willOpen()
            window.show(under: item, on: screen)
            guard isAway(window) else { print("it would have been on a screen"); exit(1) }
            inbox.opens()
        }
        open()
        let behind = NSWindow(
            contentRect: NSRect(x: window.frame.minX - 23, y: window.frame.maxY - 730, width: window.frame.width + 46, height: 740),
            styleMask: .borderless, backing: .buffered, defer: false)
        behind.isReleasedWhenClosed = false
        behind.backgroundColor = NSColor(white: 0.55, alpha: 1)
        guard isAway(behind) else { return print("the grey would have been on a screen") }
        behind.orderBack(nil)

        // The panel takes the setting of this Mac when it comes, so this is for afterwards. A page that is there already
        // would still fade: it gives way to one that knows.
        if UserDefaults.standard.bool(forKey: "still") {
            try? await Task.sleep(for: .seconds(0.2))
            inbox.reduceMotion = true
            inbox.go(to: .machines)
            try? await Task.sleep(for: .seconds(0.3))
            inbox.back()
        }

        let all = session.fixturePending.requests
        func film(_ name: String, _ seconds: Double = 0.48, _ change: () -> Void) async {
            try? await Task.sleep(for: .seconds(0.42))
            let camera = Camera(window, before: behind)
            try? await Task.sleep(for: .seconds(0.06))
            change()
            try? await Task.sleep(for: .seconds(seconds))
            save(camera.stop(), name, folder)
            if !isAway(window) { print("on a screen after \(name)") ; exit(1) }
        }
        // The first moment of a panel that has another page than when it was closed.
        func reopen(_ name: String, then link: () -> Void = {}, _ change: () -> Void) async {
            window.hide()
            _ = inbox.closes()
            try? await Task.sleep(for: .seconds(0.5))
            change()
            let camera = Camera(window, before: behind)
            open()
            link()
            try? await Task.sleep(for: .seconds(0.7))
            save(camera.stop(), name, folder)
        }
        await film("01-list-to-request") { inbox.pick(inbox.cards[0]) }
        await film("02-request-to-next") { inbox.deny() }
        await film("03-request-to-list") { inbox.back() }
        await film("04-list-to-short-request") { inbox.pick(inbox.cards.first { $0.id == fixtures.wordRequest.id }!) }
        await film("05-note") { inbox.deny(); inbox.write(inbox.outcome!) }
        await film("06-note-to-request") { inbox.send(note: "Ask for less.") }
        inbox.back()
        await film("07-list-to-access") { inbox.go(to: .access) }
        await film("08-access-to-list") { inbox.back() }
        await film("09-list-to-earlier") { inbox.go(to: .earlier) }
        await film("10-earlier-to-happened") { inbox.go(to: .happened) }
        await film("11-happened-to-earlier") { inbox.back() }
        await film("12-earlier-to-list") { inbox.back() }
        await film("13-list-to-machines") { inbox.go(to: .machines) }
        await film("14-machines-to-list") { inbox.back() }
        await film("15-list-gets-shorter") { session.fixturePending.requests = Array(all.prefix(3)) }
        await film("16-list-gets-longer") { session.fixturePending.requests = all }
        await reopen("18-opens-on-the-list") {}
        await reopen("19-opens-on-a-request") { inbox.open(all[0].id) }
        inbox.openList()
        await reopen("21-opens-for-a-link", then: { inbox.open(all[1].id) }) {}
        await reopen("20-opens-on-a-short-list") {
            inbox.openList()
            session.fixturePending.requests = Array(all.prefix(2))
        }
        exit(0)
    }

    /// The pictures from the last one before the change to the last one that is different, as PNG files.
    private static func save(_ frames: [Frame], _ name: String, _ folder: String) {
        let place = URL(fileURLWithPath: folder).appending(path: name)
        try? FileManager.default.createDirectory(at: place, withIntermediateDirectories: true)
        var different: [Frame] = [], last: Data?
        for frame in frames {
            let data = frame.image.dataProvider?.data as Data?
            if data != last { different.append(frame) }
            last = data
        }
        let kept = different, count = kept.count
        DispatchQueue.concurrentPerform(iterations: count) { number in
            let png = NSBitmapImageRep(cgImage: kept[number].image).representation(using: .png, properties: [:])
            try? png?.write(to: place.appending(path: String(format: "%03d.png", number)))
        }
        let lines = ["frame\tms\ttop\tbottom"] + kept.enumerated().map { number, frame in
            let edges = frame.edges
            return "\(number)\t\(Int(frame.at * 1000))\t\(edges.top)\t\(edges.bottom)"
        }
        try? lines.joined(separator: "\n").write(to: place.appending(path: "frames.tsv"), atomically: true, encoding: .utf8)
        print("\(name): \(frames.count) photographed, \(count) different")
    }
}
#endif
