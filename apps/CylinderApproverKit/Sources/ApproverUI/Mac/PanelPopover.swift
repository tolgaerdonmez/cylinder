#if os(macOS)
// The window of the panel under the menu bar, and the one way it moves.
import AppKit
import SwiftUI

/// A popover that is as tall as the page in it, and glides from one height to the next.
///
/// AppKit can give a popover the size of its content by itself, but then it jumps, around a page that is still on
/// its way: it asks only for the last height of an animation. Here the window moves on the clock of the display, with
/// the curve of everything else that moves (`Motion`).
///
/// The page hangs from the top of a view that is always taller than it, and the window shows as much of it as there is
/// room. So SwiftUI has nothing to draw anew while the window moves, and can never be a frame late.
@MainActor
public final class PanelPopover: NSPopover {
    private var link: CADisplayLink?
    private var glide: Glide?
    private var size = CGSize(width: Size.panel, height: Size.request(in: .infinity))
    /// Another size would tear AppKit's own movement while it opens. What is wanted then comes right after.
    private var isOpening = false
    private var wanted: CGSize?
    private var opened: (any NSObjectProtocol)?

    public func hold(_ content: some View) {
        // The background reaches into the arrow.
        hasFullSizeContent = true
        let page = NSHostingController(
            rootView: content.frame(maxHeight: .infinity, alignment: .top)
                .environment(\.panelWindow, PanelWindow { [weak self] in self?.go(to: $0, glides: $1) }))
        page.sizingOptions = []
        page.view.translatesAutoresizingMaskIntoConstraints = false
        let ground = PanelGround(frame: CGRect(origin: .zero, size: size))
        ground.addSubview(page.view)
        let controller = NSViewController()
        controller.view = ground
        controller.addChild(page)
        NSLayoutConstraint.activate([
            page.view.topAnchor.constraint(equalTo: ground.safeAreaLayoutGuide.topAnchor),
            page.view.leadingAnchor.constraint(equalTo: ground.safeAreaLayoutGuide.leadingAnchor),
            page.view.trailingAnchor.constraint(equalTo: ground.safeAreaLayoutGuide.trailingAnchor),
            // More than any page: those are at most as tall as a screen.
            page.view.heightAnchor.constraint(equalToConstant: 3000),
        ])
        contentViewController = controller
    }

    /// With the size of what it shows from the first moment.
    public override func show(relativeTo positioningRect: NSRect, of positioningView: NSView, preferredEdge: NSRectEdge) {
        contentViewController?.view.layoutSubtreeIfNeeded()
        opened = opened ?? NotificationCenter.default.addObserver(forName: NSPopover.didShowNotification, object: self, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.didOpen() }
        }
        super.show(relativeTo: positioningRect, of: positioningView, preferredEdge: preferredEdge)
        // Only now is it known how much of it the arrow takes.
        set(size)
        isOpening = true
    }

    private func didOpen() {
        isOpening = false
        if let wanted { go(to: wanted, glides: !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion) }
    }

    private func go(to wanted: CGSize, glides: Bool) {
        self.wanted = isOpening ? wanted : nil
        if isOpening { return }
        // Another width is another text size: nothing of that glides.
        guard glides, isShown, wanted.width == size.width, let screen = contentViewController?.view.window?.screen ?? NSScreen.main
        else {
            stop()
            return set(wanted)
        }
        glide = Glide(from: size.height, to: wanted.height, began: CACurrentMediaTime())
        guard link == nil else { return }
        link = screen.displayLink(target: self, selector: #selector(tick))
        link?.add(to: .main, forMode: .common)
    }

    @objc private func tick(_ link: CADisplayLink) {
        guard let glide else { return stop() }
        // Where it is when this frame is seen.
        set(CGSize(width: size.width, height: glide.height(at: link.targetTimestamp)))
        if glide.isOver(at: link.targetTimestamp) { stop() }
    }

    private func stop() {
        link?.invalidate()
        (link, glide) = (nil, nil)
    }

    private func set(_ size: CGSize) {
        self.size = size
        // The margin around the panel, for its arrow, is part of what AppKit calls the size of the content. Whole
        // points: else the upper edge would shimmer.
        let margin = contentViewController?.view.safeAreaInsets ?? NSEdgeInsets()
        let next = NSSize(width: size.width + margin.left + margin.right, height: size.height.rounded() + margin.top + margin.bottom)
        guard next != contentSize else { return }
        // It still fades in and out by itself.
        let fades = animates
        animates = false
        contentSize = next
        animates = fades
    }
}

/// What the page stands on, up into the arrow.
private final class PanelGround: NSView {
    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        clipsToBounds = true
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:)") }

    override var isFlipped: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        let look = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua])
        let color = Ink.card.rgb(
            dark: look == .darkAqua || look == .accessibilityHighContrastDarkAqua,
            moreContrast: look == .accessibilityHighContrastAqua || look == .accessibilityHighContrastDarkAqua
        ).color
        layer?.backgroundColor = NSColor(color).cgColor
    }
}

/// What a page tells the window it is in: its size, and whether to glide there.
struct PanelWindow { let go: @MainActor (_ size: CGSize, _ glides: Bool) -> Void }

extension EnvironmentValues {
    /// `nil`: the window takes its size from its content, at once.
    @Entry var panelWindow: PanelWindow?
}

/// How everything in the panel moves, and its lower edge with it.
enum Motion {
    static let spring = Spring.smooth(duration: 0.24)
    static let animation = Animation.spring(spring)
}

/// The lower edge on its way.
struct Glide {
    let from: CGFloat
    let to: CGFloat
    let began: CFTimeInterval

    /// By then less than a tenth of a point is left of the curve.
    func isOver(at time: CFTimeInterval) -> Bool { time - began >= 0.4 }

    func height(at time: CFTimeInterval) -> CGFloat {
        isOver(at: time) ? to : Motion.spring.value(fromValue: from, toValue: to, initialVelocity: 0, time: max(0, time - began))
    }
}
#endif
