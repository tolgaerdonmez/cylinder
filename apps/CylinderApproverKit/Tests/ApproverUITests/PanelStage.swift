#if os(macOS)
import AppKit
import ApproverCore
import SwiftUI
import Testing

@testable import ApproverUI

/// Suites run side by side, but the text size is one for the whole app: a panel would change its size because of a
/// test of another suite. So of all tests with this only one runs at a time.
struct OnePanelAtATime: SuiteTrait, TestTrait, TestScoping {
    var isRecursive: Bool { true }

    private actor Gate {
        private var isTaken = false
        private var line: [CheckedContinuation<Void, Never>] = []
        func enter() async {
            if isTaken { await withCheckedContinuation { line.append($0) } }
            isTaken = true
        }
        func leave() {
            if line.isEmpty { isTaken = false } else { line.removeFirst().resume() }
        }
    }
    private static let gate = Gate()

    func provideScope(for test: Test, testCase: Test.Case?, performing work: @Sendable () async throws -> Void) async throws {
        await Self.gate.enter()
        do { try await work() } catch {
            await Self.gate.leave()
            throw error
        }
        await Self.gate.leave()
    }
}

extension Trait where Self == OnePanelAtATime {
    static var onePanelAtATime: Self { Self() }
}

/// The Mac's panel in a window outside of every screen, with hands that click and type only in it. Nothing
/// takes the keyboard or the pointer of who works at the Mac.
@MainActor
final class PanelStage {
    let session: FixtureSession
    let inbox: Inbox
    let window: NSWindow
    /// The same window, where it is the one under the menu bar.
    let panel: HangingPanel?
    /// Where the menu bar item would be, and its screen.
    static let item = CGRect(x: 1200, y: 1000, width: 40, height: 22), screen = CGRect(x: 0, y: 0, width: 2000, height: 1000)
    private(set) var hasClosed = false
    /// The clicks of a double click are this far apart, however busy the Mac is.
    private var heldAt: Date?
    /// Shorter than on a Mac, so that the tests are. The second half of a double click comes well before.
    static let settles: TimeInterval = 0.16

    init(_ requests: [RequestModel], scale: CGFloat = 1, room: CGFloat = 780, admin: FixtureDeviceAdmin? = nil, inPanel: Bool = false) {
        // Long enough that no ring ends by itself in a test.
        session = FixtureSession(.fixed, pending: requests.map { $0.undoTime == nil ? $0 : $0.undoable(for: .seconds(60)) })
        inbox = Inbox(
            session: session, admin: admin,
            pace: .init(
                told: .seconds(60), rest: .milliseconds(60), quiet: .milliseconds(100), prompt: .seconds(60), done: .milliseconds(30),
                short: .milliseconds(5), look: .milliseconds(10)))
        inbox.hasVoiceOver = { false }
        inbox.settles = Self.settles
        inbox.room = room
        TextSize.shared.scale = scale
        inbox.opens()
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        panel = inPanel ? HangingPanel(isAway: true) : nil
        window = panel ?? QuietKeyWindow(contentRect: .zero, styleMask: [.borderless], backing: .buffered, defer: false)
        inbox.clock = { [weak self] in self?.heldAt ?? .now }
        let view = PanelView(inbox: inbox, openSettings: {}, quit: {}, close: { [weak self] in self?.hasClosed = true })
            .environment(\.approverClock, ApproverClock { Fixtures.fixed.now })
            .environment(\.controlActiveState, .key)
        if let panel {
            panel.hold(view)
            panel.show(under: Self.item, on: Self.screen)
        } else {
            window.isReleasedWhenClosed = false
            window.setFrameOrigin(NSPoint(x: -20_000, y: -20_000))
            window.contentViewController = NSHostingController(rootView: view)
            window.orderFrontRegardless()
        }
        precondition(!NSScreen.screens.contains { $0.frame.intersects(window.frame) }, "on a screen")
    }

    /// As with “Reduce motion”. The view takes the setting of this Mac when it comes, so this is for afterwards.
    func holdStill() { inbox.reduceMotion = true }

    func close() {
        window.orderOut(nil)
        TextSize.shared.scale = 1
    }

    func decision(_ request: RequestModel) -> FixtureDecision { session.decision(for: request.id) as! FixtureDecision }

    /// Lets the views catch up, and a click count again.
    func rest(_ seconds: TimeInterval = settles + 0.06) async {
        let end = Date.now + seconds
        repeat {
            window.contentView?.layoutSubtreeIfNeeded()
            try? await Task.sleep(for: .milliseconds(15))
        } while Date.now < end
    }

    /// Until it is so, for what takes as long as the Mac needs. A click counts again afterwards.
    func until(_ isSo: () -> Bool) async {
        let end = Date.now + 5
        while !isSo(), Date.now < end { await rest(0.03) }
        await rest()
    }

    /// Until nothing slides any more, so that a place that is measured is where it stays.
    private func standStill() async {
        let end = Date.now + 3
        var last = elements.map(\.frame)
        while Date.now < end {
            await rest(0.03)
            let now = elements.map(\.frame)
            if now == last { return }
            last = now
        }
    }

    // MARK: Looking

    /// Every text VoiceOver finds, with its place in the window.
    private var elements: [(texts: [String], frame: CGRect)] {
        guard let content = window.contentView else { return [] }
        content.layoutSubtreeIfNeeded()
        var found: [([String], CGRect)] = []
        AccessibilityTree.visit(content) { element, texts in
            guard !texts.isEmpty, let frame = AccessibilityTree.frame(element) else { return }
            found.append((texts, window.convertFromScreen(frame)))
        }
        return found
    }
    var spoken: [String] { elements.flatMap(\.texts) }

    /// The place of what is called exactly this, or else begins with it, or has it inside.
    func place(_ name: String) -> CGRect? {
        let elements = elements
        return elements.last { $0.texts.contains(name) }?.frame
            ?? elements.first { $0.texts.contains { $0.hasPrefix(name) } }?.frame
            ?? elements.last { $0.texts.contains { $0.contains(name) } }?.frame
    }
    func shows(_ name: String) -> Bool { place(name) != nil }

    // MARK: Hands

    /// All of this comes sooner than a place that changed takes a click again.
    func atOnce(_ work: () async -> Void) async {
        heldAt = .now
        await work()
        heldAt = nil
        await rest()
    }

    func click(_ name: String, times: Int = 1) async {
        guard let frame = place(name) else { return Issue.missing(name, spoken) }
        await click(at: CGPoint(x: frame.midX, y: frame.midY), times: times)
    }

    /// The panel hangs from the menu bar, so the pointer keeps its distance from the top when it grows.
    func click(at point: CGPoint, times: Int = 1) async {
        let depth = window.frame.height - point.y
        let held = heldAt, began = held ?? .now
        for count in 1...times {
            heldAt = began + Double(count - 1) * Self.settles / 4
            for kind in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
                if let event = NSEvent.mouseEvent(
                    with: kind, location: CGPoint(x: point.x, y: window.frame.height - depth), modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                    windowNumber: window.windowNumber, context: nil, eventNumber: 0, clickCount: count, pressure: 1)
                { window.sendEvent(event) }
            }
            await rest(0.03)
        }
        heldAt = held
        await rest()
        await standStill()
    }

    enum Key { case down, up, enter, escape, delete, letter(String) }
    func key(_ key: Key, command: Bool = false, isHeldDown: Bool = false) async {
        let (characters, code): (String, UInt16) =
            switch key {
            case .down: ("\u{F701}", 125)
            case .up: ("\u{F700}", 126)
            case .enter: ("\r", 36)
            case .escape: ("\u{1B}", 53)
            case .delete: ("\u{7F}", 51)
            case .letter(let letter): (letter, letter == "z" ? 6 : 18)
            }
        if let event = NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: command ? .command : [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: window.windowNumber, context: nil, characters: characters, charactersIgnoringModifiers: characters,
            isARepeat: isHeldDown, keyCode: code)
        { window.sendEvent(event) }
        await rest()
    }
}

/// Draws and takes events as the key window, and never is it.
private final class QuietKeyWindow: NSWindow {
    override var isKeyWindow: Bool { true }
    override var isMainWindow: Bool { true }
    override var canBecomeKey: Bool { false }
    override func constrainFrameRect(_ frame: NSRect, to screen: NSScreen?) -> NSRect { frame }
}
#endif
