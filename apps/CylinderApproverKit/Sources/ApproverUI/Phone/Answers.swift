// The same answers as buttons, always in the same places. The yes says what it allows, and what is missing.
import ApprovalProtocol
import ApproverCore
import SwiftUI

struct Answers: View {
    let deck: Deck
    let card: Card
    static let height: CGFloat = 40
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // With very large text the yes gets a line of its own, so that nothing is cut.
        let isLarge = typeSize.isAccessibilitySize
        Group {
            switch card.stand {
            case .open:
                if card.request?.canApprove == true, isLarge {
                    VStack(spacing: Space.s) {
                        approve
                        HStack(spacing: Space.s) {
                            deny(isWide: true)
                            later
                        }
                    }
                } else {
                    HStack(spacing: Space.s) {
                        if card.request?.canDeny == true { deny(isWide: card.request?.canApprove != true) }
                        if card.request?.canDeny == true { later } else { wideLater }
                        if card.request?.canApprove == true { approve }
                    }
                }
            case .notDelivered:
                HStack(spacing: Space.s) {
                    later
                    Button { deck.sendAgain() } label: { label("Send again", "paperplane") }
                        .buttonStyle(.glassProminent).tint(Color.primary.opacity(0.85))
                }
            case .loading, .over, .waitingForBox:
                Button { deck.putAway() } label: {
                    HStack(spacing: Space.s) {
                        if let goes = card.goes { Drain(from: goes.start, until: goes.end) }
                        Text(deck.cards.count > 1 ? "Next" : "Done")
                    }
                    .frame(maxWidth: .infinity, minHeight: Self.height)
                }
                .buttonStyle(.glass)
            }
        }
        .font(Letters.strong).lineLimit(1).minimumScaleFactor(0.7)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }

    private func label(_ text: String, _ symbol: String?) -> some View {
        HStack(spacing: Space.s) {
            if let symbol { Image(systemName: symbol).accessibilityHidden(true) }
            Text(verbatim: text)
        }
        .frame(maxWidth: .infinity, minHeight: Self.height)
    }

    /// The connection is gone, and a note above the deck says so.
    private var isCutOff: Bool { if case .unavailable = deck.session.connection { true } else { false } }

    private func deny(isWide: Bool) -> some View {
        Button { deck.deny() } label: {
            Label("Deny", systemImage: "xmark")
                .frame(maxWidth: isWide ? .infinity : nil, minHeight: Self.height)
                .padding(.horizontal, Space.s)
        }
        .buttonStyle(.glass)
        .disabled(isCutOff)
    }

    private var later: some View {
        Button { deck.later() } label: {
            Image(systemName: "arrow.uturn.down").frame(width: Self.height - Space.s, height: Self.height)
        }
        .buttonStyle(.glass)
        .disabled(!deck.canPutOff)
        .accessibilityLabel("Later")
    }

    @ViewBuilder private var wideLater: some View {
        if deck.canPutOff {
            Button { deck.later() } label: { label("Later", "arrow.uturn.down") }.buttonStyle(.glass)
        }
    }

    /// What keeps him from a yes, where it can be said in two words.
    private var missing: String? {
        switch card.decision?.readiness {
        case .nothingAllowed?: "Tick first"
        case .unconfirmed(let missing)?: missing.count == 1 ? "One more tick" : "Tick \(missing.count)"
        case .noScopePicked?: "Pick how long"
        case .pairAgain?: "Pair again"
        default: nil
        }
    }

    @ViewBuilder private var approve: some View {
        let yes = Words.yes(card.drawn)
        if let missing {
            Button { deck.approve(isHeld: false) } label: { label(missing, nil) }
                .buttonStyle(.glass).foregroundStyle(Ink.quiet)
        } else if deck.willAsk || isCutOff {
            Button { deck.approve(isHeld: false) } label: { label(yes, PresenceSymbol.name) }
                .buttonStyle(.glassProminent).tint(Ink.yesButton)
                .disabled(isCutOff)
        } else {
            HoldButton(title: yes == "Approve" ? "Hold to approve" : "Hold to \(yes.lowercased())") {
                deck.approve(isHeld: true)
            }
        }
    }
}

/// Stands for the approve button while no Face ID follows: a touch is not enough, it has to stay. With
/// VoiceOver, Voice Control and Switch Control, which cannot hold, it takes two.
private struct HoldButton: View {
    let title: String
    let act: () -> Void
    @State private var progress: CGFloat = 0
    @State private var isAskingAgain = false
    static let seconds = 0.6

    var body: some View {
        Text(verbatim: title)
            .foregroundStyle(.white)
            .padding(.horizontal, Space.m)
            .frame(maxWidth: .infinity, minHeight: Answers.height + 14)
            .background {
                GeometryReader { space in
                    Rectangle().fill(.white.opacity(0.28)).frame(width: space.size.width * progress)
                }
            }
            .background(Ink.yesFill)
            .clipShape(Capsule())
            .contentShape(Capsule())
            .onLongPressGesture(minimumDuration: Self.seconds, maximumDistance: 40) {
                Feel.now(.arm)
                act()
            } onPressingChanged: { isPressed in
                if isPressed { Feel.now(.load) }
                withAnimation(isPressed ? .linear(duration: Self.seconds) : .snappy(duration: 0.2)) { progress = isPressed ? 1 : 0 }
            }
            .accessibilityElement()
            .accessibilityLabel(isAskingAgain ? "Once more to approve" : title)
            .accessibilityAddTraits(.isButton)
            .accessibilityAction { activated() }
    }

    private func activated() {
        guard !isAskingAgain else {
            isAskingAgain = false
            return act()
        }
        isAskingAgain = true
        AccessibilityNotification.Announcement("Once more to approve").post()
        Task {
            try? await Task.sleep(for: .seconds(8))
            isAskingAgain = false
        }
    }
}
