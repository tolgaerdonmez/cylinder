#if os(macOS)
// The window of the panel under the menu bar, and the one way it moves.
import AppKit
import SwiftUI

/// A window that stands still, and in it a card that is as tall as the page on it and glides from one height to the
/// next.
///
/// Not an `NSPopover`. That one has to change its window's size, and a window's size and what is drawn in it do not
/// reach the screen together: photographed while it moved, the whole panel was up to 18 points too high or too low,
/// for up to three frames. Here the window has room for the tallest page from the start and is empty where there is no
/// card; there a click goes to what is behind it. The card has the outline of a popover, arrow included.
///
/// The page hangs from the top of the card and has its last size at once. So nothing moves but the lower edge of the
/// card, on the clock of the display and with the curve of everything else that moves (`Motion`).
@MainActor
public final class HangingPanel: NSPanel {
    /// Under the menu bar there is room for the arrow, and as much is left to the edge of the screen.
    static let margin: CGFloat = 13

    /// For pictures and tests: outside of every screen, behind everything, and never with the keyboard.
    private let isAway: Bool
    private let ground = PanelGround()
    private var card = CGSize(width: Size.panel, height: Size.request(in: .infinity))
    private var item = NSRect.zero
    private var on = NSRect.zero
    private var link: CADisplayLink?
    private var glide: Glide?
    /// While there is a sheet.
    private var sheetHolder: SheetHolder?
    /// Under a sheet the card keeps its size. What is wanted then comes afterwards.
    private var wanted: (size: CGSize, glides: Bool)?
    /// The last fade that began. An older one that ends does nothing any more.
    private var fade = 0

    /// It is there for him: not while it fades out.
    public private(set) var isShown = false
    /// ⌘W.
    public var wantsClose: (() -> Void)?

    public convenience init() { self.init(isAway: false) }

    init(isAway: Bool) {
        self.isAway = isAway
        super.init(contentRect: .zero, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: true)
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = true
        isMovable = false
        hidesOnDeactivate = false
        animationBehavior = .none
        // As the menu bar item. The Touch ID prompt is above it.
        level = .statusBar
        // Wherever there is a menu bar, also over an app in full screen.
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        contentView = ground
    }

    public func hold(_ content: some View) {
        let page = PanelHost(
            rootView: content.frame(maxHeight: .infinity, alignment: .top)
                .environment(\.panelWindow, PanelWindow { [weak self] in self?.go(to: $0, glides: $1) }))
        page.sizingOptions = []
        page.safeAreaRegions = []
        ground.hold(page)
    }

    // MARK: Open and closed

    /// Under `item`, on a screen with this frame. Both on the screen, the item with its lower edge on that of the menu bar.
    public func show(under item: NSRect, on screen: NSRect) {
        (self.item, on) = (item, screen)
        // With the size of what it shows from the first moment.
        ground.show(card, arrowAt: card.width / 2)
        ground.layoutSubtreeIfNeeded()
        isShown = true
        settle()
        if !isVisible { alphaValue = 0 }
        if isAway { orderBack(nil) } else { orderFrontRegardless() }
        placeHolder()
        fade(to: 1, 0.12) {}
    }

    /// `gone`: when nothing of it can be seen any more, and not if it was opened again before.
    public func hide(_ gone: @escaping @MainActor () -> Void = {}) {
        guard isShown else { return }
        isShown = false
        stop()
        // It comes back with the panel.
        sheetHolder?.orderOut(nil)
        fade(to: 0, 0.15) { [weak self] in
            self?.orderOut(nil)
            gone()
        }
    }

    /// The item or the screen is somewhere else.
    public func move(under item: NSRect, on screen: NSRect) {
        guard isShown else { return }
        (self.item, on) = (item, screen)
        settle()
        placeHolder()
    }

    /// What fades out takes no click and no key any more.
    public override func sendEvent(_ event: NSEvent) {
        let isInput = [.leftMouseDown, .rightMouseDown, .otherMouseDown, .keyDown].contains(event.type)
        if isShown || !isInput { super.sendEvent(event) }
    }

    private func fade(to alpha: CGFloat, _ time: TimeInterval, _ done: @escaping @MainActor () -> Void) {
        fade += 1
        let this = fade
        NSAnimationContext.runAnimationGroup {
            $0.duration = time
            animator().alphaValue = alpha
        } completionHandler: { [weak self] in
            MainActor.assumeIsolated { if self?.fade == this { done() } }
        }
    }

    // MARK: Its size

    /// The window itself: when it opens, and when larger text makes the card wider.
    private func settle() {
        let left = min(max(item.midX - card.width / 2, on.minX + Self.margin), on.maxX - Self.margin - card.width).rounded()
        setFrame(
            NSRect(x: left - (isAway ? 20_000 : 0), y: on.minY, width: card.width, height: item.minY - on.minY), display: false)
        draw()
    }

    private func draw() {
        let left = frame.minX + (isAway ? 20_000 : 0)
        ground.show(CGSize(width: card.width, height: card.height.rounded()), arrowAt: item.midX - left)
        invalidateShadow()
    }

    /// Where the card is in the window, from its top.
    var cardFrame: CGRect { CGRect(x: 0, y: Self.margin, width: card.width, height: card.height.rounded()) }

    private func go(to wanted: CGSize, glides: Bool) {
        self.wanted = sheetHolder == nil ? nil : (wanted, glides)
        if sheetHolder != nil { return }
        guard glides, isShown, wanted.width == card.width, let screen = screen ?? NSScreen.main else {
            stop()
            let isWider = wanted.width != card.width
            card = wanted
            if isShown { if isWider { settle() } else { draw() } }
            return
        }
        glide = Glide(from: card.height, to: wanted.height)
        guard link == nil else { return }
        link = screen.displayLink(target: self, selector: #selector(tick))
        link?.add(to: .main, forMode: .common)
    }

    @objc private func tick(_ link: CADisplayLink) {
        // It begins with the first frame that is drawn: until then the new page is being made.
        if glide?.began == nil { glide?.began = link.timestamp }
        guard let glide else { return stop() }
        // Where it is when this frame is seen.
        card.height = glide.height(at: link.targetTimestamp)
        draw()
        if glide.isOver(at: link.targetTimestamp) { stop() }
    }

    private func stop() {
        link?.invalidate()
        if let glide { card.height = glide.to }
        (link, glide) = (nil, nil)
    }

    // MARK: Alerts and sheets

    // AppKit puts them in the middle of the window and darkens all of it. Of this one most is empty. So they belong
    // to a window over the card that has its size and its outline. It is no child of this one: AppKit would darken
    // both.

    private func holder() -> SheetHolder {
        if let sheetHolder { return sheetHolder }
        // It may still be on its way.
        stop()
        draw()
        let holder = SheetHolder(
            size: cardFrame.insetBy(dx: -Self.margin, dy: -Self.margin).size,
            outline: ground.outline.moved(CGAffineTransform(translationX: Self.margin, y: 0)), canBecomeKey: canBecomeKey)
        holder.level = level
        holder.collectionBehavior = collectionBehavior
        holder.appearance = appearance
        holder.ended = { [weak self] in self?.sheetEnded() }
        sheetHolder = holder
        placeHolder()
        return holder
    }

    private func placeHolder() {
        guard let sheetHolder else { return }
        sheetHolder.setFrameOrigin(NSPoint(x: frame.minX - Self.margin, y: frame.maxY - sheetHolder.frame.height))
        sheetHolder.order(.above, relativeTo: windowNumber)
    }

    private func sheetEnded() {
        guard let holder = sheetHolder, holder.sheets.isEmpty else { return }
        sheetHolder = nil
        let hadKeys = holder.isKeyWindow
        holder.orderOut(nil)
        if hadKeys, isShown { makeKey() }
        if let wanted { go(to: wanted.size, glides: wanted.glides) }
    }

    public override func beginSheet(_ sheet: NSWindow, completionHandler handler: ((NSApplication.ModalResponse) -> Void)? = nil) {
        holder().beginSheet(sheet, completionHandler: handler)
    }
    public override func beginCriticalSheet(_ sheet: NSWindow, completionHandler handler: ((NSApplication.ModalResponse) -> Void)? = nil) {
        holder().beginCriticalSheet(sheet, completionHandler: handler)
    }
    public override func endSheet(_ sheet: NSWindow) { sheetHolder?.endSheet(sheet) }
    public override func endSheet(_ sheet: NSWindow, returnCode: NSApplication.ModalResponse) { sheetHolder?.endSheet(sheet, returnCode: returnCode) }
    public override var attachedSheet: NSWindow? { sheetHolder?.attachedSheet }
    public override var sheets: [NSWindow] { sheetHolder?.sheets ?? [] }

    /// This one, or a sheet or a menu of it.
    public func owns(_ window: NSWindow) -> Bool {
        var next: NSWindow? = window
        while let window = next {
            if window == self || window == sheetHolder { return true }
            next = window.sheetParent ?? window.parent
        }
        return false
    }

    public override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }

    // MARK: The keyboard, and who listens

    public override var canBecomeKey: Bool { !isAway }
    public override var canBecomeMain: Bool { false }
    public override func performClose(_ sender: Any?) { wantsClose?() }
    public override func validateUserInterfaceItem(_ item: any NSValidatedUserInterfaceItem) -> Bool {
        item.action == #selector(performClose) || super.validateUserInterfaceItem(item)
    }

    public override func accessibilityRole() -> NSAccessibility.Role? { .popover }
    public override func accessibilityFrame() -> NSRect {
        NSRect(x: frame.minX, y: frame.maxY - cardFrame.maxY, width: card.width, height: cardFrame.height)
    }
}

extension CGPath {
    fileprivate func moved(_ by: CGAffineTransform) -> CGPath {
        let path = CGMutablePath()
        path.addPath(self, transform: by)
        return path
    }
}

/// Empty, and in front of the card: what macOS darkens under a sheet is this, in the outline of the card.
private final class SheetHolder: NSPanel {
    private let takesKeys: Bool
    /// The last sheet is gone.
    var ended: () -> Void = {}

    init(size: CGSize, outline: CGPath, canBecomeKey: Bool) {
        takesKeys = canBecomeKey
        super.init(contentRect: CGRect(origin: .zero, size: size), styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        hidesOnDeactivate = false
        animationBehavior = .none
        delegate = self
        guard let all = contentView?.superview else { return }
        all.wantsLayer = true
        let mask = CAShapeLayer()
        mask.frame = CGRect(origin: .zero, size: size)
        // The outline counts from the top.
        let isFlipped = all.isFlipped
        mask.path = outline.moved(CGAffineTransform(a: 1, b: 0, c: 0, d: isFlipped ? 1 : -1, tx: 0, ty: isFlipped ? 0 : size.height))
        all.layer?.mask = mask
    }

    override func constrainFrameRect(_ frameRect: NSRect, to screen: NSScreen?) -> NSRect { frameRect }
    override var canBecomeKey: Bool { takesKeys }
    override var canBecomeMain: Bool { false }
}

extension SheetHolder: NSWindowDelegate {
    func windowDidEndSheet(_ notification: Notification) {
        // It is still counted while this is told.
        Task { ended() }
    }
}

/// The first click counts, also while another app is in front.
private final class PanelHost<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

/// The card and its arrow. They change in one step, together with what is on them.
private final class PanelGround: NSView {
    private let sheet = Sheet()
    private let arrow = CAShapeLayer()

    init() {
        super.init(frame: .zero)
        wantsLayer = true
        layer?.addSublayer(arrow)
        arrow.path = Self.arrow
        addSubview(sheet)
    }
    @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:)") }

    func hold(_ page: NSView) {
        for old in sheet.subviews { old.removeFromSuperview() }
        sheet.addSubview(page)
    }

    func show(_ size: CGSize, arrowAt x: CGFloat) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        sheet.frame = CGRect(origin: CGPoint(x: 0, y: HangingPanel.margin), size: size)
        // More than any page: those are at most as tall as a screen. So nothing is laid out anew while the card grows.
        sheet.subviews.first?.frame = CGRect(x: 0, y: 0, width: size.width, height: 3000)
        // Never on the round corner.
        arrow.position = CGPoint(x: min(max(x, 47), size.width - 47), y: HangingPanel.margin)
        CATransaction.commit()
    }

    /// Of the card and its arrow, in the window.
    var outline: CGPath {
        let path = CGMutablePath()
        path.addPath(RoundedRectangle(cornerRadius: Sheet.corner, style: .continuous).path(in: sheet.frame).cgPath)
        path.addPath(Self.arrow, transform: CGAffineTransform(translationX: arrow.position.x, y: arrow.position.y))
        return path
    }

    override var isFlipped: Bool { true }
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        let look = effectiveAppearance.bestMatch(from: [.aqua, .darkAqua, .accessibilityHighContrastAqua, .accessibilityHighContrastDarkAqua])
        let color = NSColor(
            Ink.card.rgb(
                dark: look == .darkAqua || look == .accessibilityHighContrastDarkAqua,
                moreContrast: look == .accessibilityHighContrastAqua || look == .accessibilityHighContrastDarkAqua
            ).color
        ).cgColor
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        sheet.layer?.backgroundColor = color
        arrow.fillColor = color
        CATransaction.commit()
    }

    /// The arrow of a popover on macOS 27, upwards from the middle of its foot.
    private static let arrow: CGPath = {
        let path = CGMutablePath()
        func at(_ x: CGFloat, _ height: CGFloat) -> CGPoint { CGPoint(x: x, y: -height) }
        path.move(to: at(-15.993, 0))
        path.addCurve(to: at(-10.415, 2.347), control1: at(-13.893, 0), control2: at(-11.883, 0.846))
        path.addLine(to: at(-3.904, 9.007))
        path.addCurve(to: at(3.904, 9.007), control1: at(-1.796, 11.163), control2: at(1.796, 11.163))
        path.addLine(to: at(10.415, 2.347))
        path.addCurve(to: at(15.993, 0), control1: at(11.883, 0.846), control2: at(13.893, 0))
        path.closeSubpath()
        return path
    }()

    private final class Sheet: NSView {
        static let corner: CGFloat = 20
        init() {
            super.init(frame: .zero)
            wantsLayer = true
            clipsToBounds = true
            layer?.cornerCurve = .continuous
            layer?.cornerRadius = Self.corner
        }
        @available(*, unavailable) required init?(coder: NSCoder) { fatalError("init(coder:)") }
        override var isFlipped: Bool { true }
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
    var began: CFTimeInterval?

    /// By then less than a tenth of a point is left of the curve.
    func isOver(at time: CFTimeInterval) -> Bool { began.map { time - $0 >= 0.4 } ?? false }

    func height(at time: CFTimeInterval) -> CGFloat {
        isOver(at: time) ? to : Motion.spring.value(fromValue: from, toValue: to, initialVelocity: 0, time: max(0, time - (began ?? time)))
    }
}
#endif
