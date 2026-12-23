#if os(macOS)
import AppKit
import ApproverCore
import SwiftUI

@testable import ApproverUI

/// A view in a window that is never shown: its picture, and what VoiceOver finds in it.
@MainActor
struct Screen {
    private let window: NSWindow
    private let host: NSHostingView<AnyView>

    init(
        _ view: some View, width: CGFloat = 400, height: CGFloat = 900, textSize: DynamicTypeSize = .large,
        dark: Bool = false
    ) {
        // As with VoiceOver on: without it SwiftUI makes no accessibility elements.
        NSApplication.shared.accessibilitySetValue(true, forAttribute: .init(rawValue: "AXEnhancedUserInterface"))
        host = NSHostingView(
            rootView: AnyView(
                view
                    .environment(\.approverClock, ApproverClock { Fixtures.fixed.now })
                    .environment(\.dynamicTypeSize, textSize)
                    .environment(\.colorScheme, dark ? .dark : .light)
                    .frame(width: width, height: height, alignment: .top)))
        window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: width, height: height), styleMask: [.borderless],
            backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        window.contentView = host
        settle()
    }

    /// Lets `onAppear` and the state it changes come through.
    func settle() {
        for _ in 0..<3 {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date().addingTimeInterval(0.01))
        }
    }

    /// How many different colours the picture has, counted up to five. One: nothing was drawn.
    var colours: Int {
        guard let picture = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return 0 }
        host.cacheDisplay(in: host.bounds, to: picture)
        var seen: Set<[Int]> = []
        for y in stride(from: 0, to: picture.pixelsHigh, by: 3) {
            for x in stride(from: 0, to: picture.pixelsWide, by: 7) {
                var pixel = [0, 0, 0, 0]
                picture.getPixel(&pixel, atX: x, y: y)
                // Enough to know. These tests share the main thread with those of ApproverCore.
                if seen.insert(pixel).inserted, seen.count == 5 { return 5 }
            }
        }
        return seen.count
    }

    /// The picture itself, to compare two of them.
    var picture: Data? {
        guard let picture = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { return nil }
        host.cacheDisplay(in: host.bounds, to: picture)
        return picture.tiffRepresentation
    }

    /// Everything VoiceOver reads, in its order.
    var spoken: [String] {
        var found: [String] = []
        visit { _, texts in
            for text in texts where found.last != text { found.append(text) }
        }
        return found
    }

    /// Whether the button with this text can be pressed. `nil`: there is none.
    func isEnabled(_ button: String) -> Bool? {
        var isEnabled: Bool?
        visit { element, texts in
            let question = NSSelectorFromString("isAccessibilityEnabled")
            guard texts.contains(button), element.responds(to: question) else { return }
            typealias Answer = @convention(c) (NSObject, Selector) -> Bool
            isEnabled = unsafeBitCast(element.method(for: question), to: Answer.self)(element, question)
        }
        return isEnabled
    }

    /// What reaches into the left or right margin or beyond it. A band over the whole width may.
    func inTheMargin(_ margin: CGFloat) -> [String] {
        var found: [String] = []
        let all = window.convertToScreen(host.convert(host.bounds, to: nil))
        let edges = all.insetBy(dx: margin, dy: 0)
        visit { element, texts in
            let question = NSSelectorFromString("accessibilityFrame")
            guard let text = texts.first, element.responds(to: question) else { return }
            typealias Answer = @convention(c) (NSObject, Selector) -> NSRect
            let frame = unsafeBitCast(element.method(for: question), to: Answer.self)(element, question)
            if frame.minX == all.minX, frame.maxX == all.maxX { return }
            if frame.minX < edges.minX - 0.5 || frame.maxX > edges.maxX + 0.5 { found.append("\(text): \(frame) in \(edges)") }
        }
        return found
    }

    private func visit(_ body: (NSObject, [String]) -> Void) { AccessibilityTree.visit(host, body) }
}

/// What VoiceOver finds in a view.
@MainActor
enum AccessibilityTree {
    static func visit(_ root: NSObject, _ body: (NSObject, [String]) -> Void) {
        // Not every element answers every question.
        func ask(_ element: NSObject, _ name: String) -> Any? {
            let question = NSSelectorFromString(name)
            return element.responds(to: question) ? element.perform(question)?.takeUnretainedValue() : nil
        }
        let texts = ["accessibilityLabel", "accessibilityTitle", "accessibilityValue"].compactMap { ask(root, $0) as? String }
        body(root, texts.filter { !$0.isEmpty })
        for child in ask(root, "accessibilityChildren") as? [NSObject] ?? [] { visit(child, body) }
    }

    /// On the screen.
    static func frame(_ element: NSObject) -> NSRect? {
        let question = NSSelectorFromString("accessibilityFrame")
        guard element.responds(to: question) else { return nil }
        typealias Answer = @convention(c) (NSObject, Selector) -> NSRect
        return unsafeBitCast(element.method(for: question), to: Answer.self)(element, question)
    }
}
#endif
