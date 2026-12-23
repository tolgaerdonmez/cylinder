#if os(macOS)
import ApproverCore
import SwiftUI

/// The menu bar item: the symbol alone when nothing waits, the count when something does, and another,
/// filled symbol when a dangerous request is among it.
public struct MenuBarLabel: View {
    private let state: MenuBarState
    private let symbol: Image
    private let strongSymbol: Image

    /// The app passes its own template images, which are in its catalog. Without them: system symbols.
    public init(_ state: MenuBarState, symbol: Image? = nil, strongSymbol: Image? = nil) {
        self.state = state
        self.symbol = symbol ?? Image(systemName: "shield")
        self.strongSymbol = strongSymbol ?? Image(systemName: "exclamationmark.shield.fill")
    }

    public var body: some View {
        HStack(spacing: 4) {
            state.hasDangerous ? strongSymbol : symbol
            if state.pending > 0 { Text(verbatim: "\(state.pending)") }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.spoken(state))
    }

    /// What VoiceOver says. A menu bar item hides the text of its content, so its button needs it too.
    public static func spoken(_ state: MenuBarState) -> String {
        let waiting =
            switch (state.pending, state.hasDangerous) {
            case (0, _): "nothing waits"
            case (1, true): "1 high-risk request waiting"
            case (let count, true): "\(count) requests waiting, at least one of them high-risk"
            case (let count, false): "\(Wording.count(count, "request")) waiting"
            }
        return "Cylinder Approver, \(waiting)"
    }
}

/// The whole Mac app: the pairing, the list, one request at a time, and what is looked up. The app shows it under
/// its menu bar item, or in a small window where there is no menu bar. It sets its own size.
public struct PanelView: View {
    private let inbox: Inbox
    private let openSettings: () -> Void
    private let quit: () -> Void
    private let close: () -> Void
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    /// `close`: Escape in the list.
    public init(inbox: Inbox, openSettings: @escaping () -> Void, quit: @escaping () -> Void, close: @escaping () -> Void) {
        self.inbox = inbox
        self.openSettings = openSettings
        self.quit = quit
        self.close = close
    }

    /// What it stands on, for the parts of its window around it.
    public static var ground: some View { Rectangle().fill(Ink.card) }

    private var isPaired: Bool { if case .paired = inbox.session.phase { true } else { false } }

    public var body: some View {
        @Bindable var inbox = inbox
        Group {
            if isPaired {
                PanelPages(inbox: inbox, openSettings: openSettings, quit: quit).modifier(Keys(inbox: inbox, close: close))
            } else {
                VStack(spacing: 0) {
                    HStack {
                        Spacer()
                        MoreMenu(openSettings: openSettings, quit: quit)
                    }
                    .padding(.horizontal, Space.m).frame(height: Size.head)
                    SessionGate<EmptyView, EmptyView>(
                        session: inbox.session, deviceName: Host.current().localizedName ?? "Mac", scanner: nil
                    ) { EmptyView() }
                }
                .frame(height: Size.request(in: inbox.room))
            }
        }
        .frame(width: Size.panel)
        .background(Self.ground)
        .foregroundStyle(.primary)
        .environment(\.isFlat, true)
        .onChange(of: reduceMotion, initial: true) { inbox.reduceMotion = reduceMotion }
        .alreadyPairedAlert($inbox.showsAlreadyPaired, place: Words.settingsPlace)
    }
}

/// One thing at a time.
struct PanelPages: View {
    let inbox: Inbox
    let openSettings: () -> Void
    let quit: () -> Void

    /// What was there is gone before the new comes: two texts on top of each other are no calm sight.
    static func change(from x: CGFloat, isStill: Bool) -> AnyTransition {
        isStill
            ? .identity
            : .asymmetric(
                insertion: .opacity.combined(with: .offset(x: x)).animation(.smooth(duration: 0.22).delay(0.07)),
                removal: .opacity.animation(.easeOut(duration: 0.07)))
    }

    var body: some View {
        // The next request comes a little from the right, the list from the left.
        let come = Self.change(from: 12, isStill: inbox.reduceMotion), back = Self.change(from: -12, isStill: inbox.reduceMotion)
        let height = Size.request(in: inbox.room)
        ZStack(alignment: .top) {
            if let outcome = inbox.writing {
                NotePage(inbox: inbox, outcome: outcome).frame(height: height).transition(come)
            } else if let place = inbox.pages.last {
                PlacePage(inbox: inbox, place: place).id(place).transition(come)
            } else if let card = inbox.current {
                RequestPage(inbox: inbox, card: card).frame(height: height).transition(come)
            } else {
                RequestList(inbox: inbox, openSettings: openSettings, quit: quit).transition(back)
            }
        }
    }
}

/// The keys, for who wants them; everything works without.
private struct Keys: ViewModifier {
    let inbox: Inbox
    let close: () -> Void
    @FocusState private var isFocused: Bool

    func body(content: Content) -> some View {
        content
            .focusable().focused($isFocused).focusEffectDisabled()
            .onAppear { isFocused = true }
            // A note had them for itself.
            .onChange(of: inbox.isTyping) { if !inbox.isTyping { isFocused = true } }
            // Only a key that is pressed anew: one that is held down answers one request, not all of them.
            .onKeyPress(phases: .down) { take($0) ? .handled : .ignored }
    }

    private func take(_ press: KeyPress) -> Bool {
        if press.key == .escape {
            if !inbox.escape() { close() }
            return true
        }
        guard !inbox.isTyping, inbox.writing == nil else { return false }
        let hasCommand = press.modifiers.contains(.command)
        switch press.key {
        case .downArrow: inbox.step(1)
        case .upArrow: inbox.step(-1)
        case .return where hasCommand: if inbox.current != nil { inbox.approve() } else { inbox.openByKey() }
        case .return: inbox.openByKey()
        case _ where hasCommand && press.characters == "\u{7F}": inbox.deny()
        case "z" where hasCommand: if let outcome = inbox.outcome { inbox.undo(outcome) }
        default:
            guard !hasCommand, let card = inbox.current, let drawn = card.drawn, drawn.hasTicks, let number = Int(press.characters)
            else { return false }
            let ticks = drawn.own.filter(drawn.request.tickable.contains)
            guard ticks.indices.contains(number - 1) else { return false }
            inbox.tick(ticks[number - 1], of: card)
        }
        return true
    }
}
#endif
