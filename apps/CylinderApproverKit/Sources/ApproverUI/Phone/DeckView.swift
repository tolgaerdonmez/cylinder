// The deck: the whole request on one card. It is thrown to the side, and turns into the answer on the way.
import ApprovalProtocol
import ApproverCore
import SwiftUI

struct DeckView: View {
    let deck: Deck
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityVoiceOverEnabled) private var hasVoiceOver
    @Environment(\.accessibilitySwitchControlEnabled) private var hasSwitchControl

    var body: some View {
        VStack(spacing: Space.m) {
            if SessionNotes.hasOne(deck.session) {
                // Never so high that it takes the place of the deck.
                FittedScroll(maxHeight: 260) { SessionNotes(session: deck.session) }
            }
            GeometryReader { room in
                ZStack(alignment: .bottom) {
                    if deck.cards.isEmpty {
                        NothingWaits(session: deck.session).frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    Pile(deck: deck, room: room.size.height)
                }
                .frame(width: room.size.width, height: room.size.height, alignment: .bottom)
            }
            .overlay(alignment: .bottom) {
                if let outcome = deck.outcome {
                    OutcomeBar(deck: deck, outcome: outcome).padding(Space.s).id(outcome.id)
                }
            }
            if let top = deck.top { Answers(deck: deck, card: top) }
        }
        // Above, the two cards behind show their edges.
        .padding(.top, Space.l).padding(.horizontal, Space.m).padding(.bottom, Space.s)
        .background(Ink.page)
        .onChange(of: reduceMotion, initial: true) { deck.reduceMotion = reduceMotion }
        .onChange(of: hasVoiceOver || hasSwitchControl, initial: true) { deck.isAssisted = hasVoiceOver || hasSwitchControl }
        .onChange(of: deck.top?.phase) {
            guard let card = deck.top, let message = Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: .now)
            else { return }
            AccessibilityNotification.Announcement(message.title).post()
        }
    }
}

/// The top card and the two behind it. The deck is as high as its top card needs, and lies at the thumb: a
/// short request has a short card, not an empty one. Those behind come forward with the thumb.
private struct Pile: View {
    let deck: Deck
    let room: CGFloat
    @State private var isDealt = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private func height(of card: Card?) -> CGFloat {
        guard let card, card.height > 0 else { return room }
        return min(room, max(card.height, min(room, 220)))
    }

    var body: some View {
        let shown = Array(deck.cards.prefix(3))
        // One list with those that leave: a card keeps its identity, and so its motion, when it is decided.
        let cards = deck.leaving + shown
        let pull = min(1, abs(deck.top?.x ?? 0) / (Deck.yesAt * 1.4))
        let topHeight = height(of: shown.first)
        ZStack(alignment: .bottom) {
            ForEach(cards.reversed()) { card in
                let index = shown.firstIndex { $0.id == card.id }
                let depth = index.map { $0 == 0 ? 0 : max(0, CGFloat($0) - pull) } ?? 0
                RequestCard(deck: deck, card: card, isTop: index == 0)
                    .frame(height: index == nil ? height(of: card) : topHeight)
                    .scaleEffect(1 - depth * 0.05, anchor: .top)
                    .offset(y: -depth * 11)
                    .brightness(-0.02 * depth)
                    .opacity(isDealt || !reduceMotion ? 1 : 0)
                    .offset(y: isDealt || reduceMotion ? 0 : 900)
                    .animation(.spring(duration: 0.55, bounce: 0.18).delay(Double(2 - (index ?? 0)) * 0.07), value: isDealt)
                    .zIndex(index.map { Double(10 - $0) } ?? 20)
                    .allowsHitTesting(index == 0)
                    .accessibilityHidden(index != 0)
                    .transition(.identity)
            }
        }
        .contentShape(Rectangle())
        #if os(iOS)
        .gesture(SidePan { deck.drag($0) } ended: { deck.letGo(velocity: $0) })
        #endif
        .onAppear { isDealt = true }
    }
}

struct RequestCard: View {
    let deck: Deck
    let card: Card
    let isTop: Bool
    @State private var statusHeight: CGFloat = 0
    @State private var textHeight: CGFloat = 0
    @State private var hasMoreBelow = false
    @State private var isScrolled = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.dynamicTypeSize) private var typeSize

    var body: some View {
        // Very large text leaves no room for a line that always stays.
        let isPinned = !typeSize.isAccessibilitySize
        VStack(spacing: 0) {
            if isPinned {
                StatusLine(card: card)
                    .padding(.horizontal, Space.l).padding(.top, Space.l).padding(.bottom, Space.s)
                    .overlay(alignment: .bottom) { Divider().opacity(isScrolled ? 1 : 0) }
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { measured(status: $0) }
            }
            ScrollViewReader { scroll in
                ScrollView {
                    VStack(alignment: .leading, spacing: Space.l) {
                        if !isPinned { StatusLine(card: card) }
                        CardText(deck: deck, card: card)
                    }
                    .padding(.horizontal, Space.l).padding(.top, isPinned ? Space.m : Space.l).padding(.bottom, Space.l)
                    .id("top")
                    .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { measured(text: $0) }
                }
                .scrollBounceBehavior(.basedOnSize)
                .onScrollPhaseChange { _, phase in if phase == .interacting { deck.reads(card) } }
                .scrollIndicators(.never)
                .onScrollGeometryChange(for: [Bool].self) { shape in
                    [
                        shape.contentSize.height - shape.contentOffset.y - shape.containerSize.height > 4,
                        shape.contentOffset.y > 4,
                    ]
                } action: { _, now in
                    withAnimation(.easeOut(duration: 0.15)) { (hasMoreBelow, isScrolled) = (now[0], now[1]) }
                }
                // What goes on below fades out, so that no line is cut through.
                .mask {
                    VStack(spacing: 0) {
                        Rectangle()
                        LinearGradient(
                            colors: [.black, .black.opacity(hasMoreBelow ? 0 : 1)], startPoint: .top, endPoint: .bottom
                        )
                        .frame(height: 56)
                    }
                }
                .onChange(of: card.bumps) {
                    let isAboutTicks = switch card.strainedBy {
                    case .nothingAllowed?, .ticksMissing?: true
                    default: false
                    }
                    if isAboutTicks { withAnimation(.snappy) { scroll.scrollTo("things", anchor: .center) } }
                }
                // Another request, or another state of it, is read from its start.
                .onChange(of: card.renewals) { scroll.scrollTo("top", anchor: .top) }
                .onChange(of: card.stand) { scroll.scrollTo("top", anchor: .top) }
            }
        }
        .onChange(of: card.showsExact) { deck.reads(card) }
        .overlay { AnswerWash(deck: deck, card: card) }
        .card(lifted: 1 + min(1, abs(card.x) / Deck.noAt))
        .overlay(alignment: .top) { HeldNote(card: card, isTop: isTop) }
        .rotationEffect(reduceMotion ? .zero : card.tilt, anchor: .bottom)
        .offset(x: card.x)
        .opacity(card.opacity)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Words.title(card.request))
        .accessibilityActions {
            // Picked from a list of actions, which is more than a tap.
            if card.stand == .open {
                if card.request?.canApprove == true, card.decision?.readiness == .ready {
                    Button(Words.yes(card.drawn)) { deck.approve(isHeld: true) }
                }
                if card.request?.canDeny == true { Button("Deny") { deck.deny() } }
            }
            if deck.canPutOff { Button("Later") { deck.later() } }
        }
    }

    private func measured(status: CGFloat? = nil, text: CGFloat? = nil) {
        if let status { statusHeight = status }
        if let text { textHeight = text }
        let height = statusHeight + textHeight
        guard textHeight > 0, abs(height - card.height) > 0.5 else { return }
        if card.height == 0 { card.height = height } else { withAnimation(.snappy(duration: 0.25)) { card.height = height } }
    }
}

/// What stands on a card, by where its request is.
struct CardText: View {
    let deck: Deck
    let card: Card

    var body: some View {
        switch card.stand {
        case .loading:
            VStack(spacing: Space.m) {
                ProgressView()
                Text("Asking your Mac…").font(Letters.plain).foregroundStyle(Ink.quiet)
            }
            .frame(maxWidth: .infinity, minHeight: 160)
        case .over, .waitingForBox:
            Live { now in
                if let message = Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: now) {
                    OverPart(message: message, reason: reason)
                }
            }
            request(isEditable: false)
        case .notDelivered:
            Live { now in
                if let message = Wording.outcome(card.phase, box: card.request?.box ?? "the box", now: now) {
                    CareNote(message: message)
                }
            }
            request(isEditable: false)
        case .open:
            notes
            request(isEditable: true)
        }
    }

    private var reason: AgentText? {
        if case .decidedElsewhere(let resolution, _) = card.phase { resolution.orchestratorReason } else { nil }
    }

    /// What happened to it before, over everything else.
    @ViewBuilder private var notes: some View {
        if let decision = card.decision, let notice = decision.notice {
            switch notice {
            case .changed, .refused:
                CareNote(message: Wording.notice(notice)) { Button("OK") { decision.dismissNotice() } }
            default: EmptyView()
            }
        }
        if let request = card.request, let refusal = request.lastRefusal, request.verifiedContent != nil {
            CareNote(message: Wording.refusedBefore(refusal, box: request.box))
        }
        if case .elsewhere(let devices)? = card.request?.decidability {
            CareNote(message: Wording.elsewhere(devices))
        }
    }

    @ViewBuilder private func request(isEditable: Bool) -> some View {
        if let drawn = card.drawn, let content = drawn.content, drawn.request.isSupported {
            let isEditable = isEditable && drawn.request.canApprove
            if !isEditable { Divider() }
            Speech(content)
            // Its last line has room of its own below it.
            Things(
                card: card, drawn: drawn, content: content, tick: isEditable ? { deck.tick($0, of: card) } : nil
            )
            .id("things").padding(.bottom, -Space.s)
            Divider()
            Terms(deck: deck, card: card, drawn: drawn, content: content, isEditable: isEditable)
        } else if let request = card.request, card.stand == .open {
            DenyOnly(request: request)
        }
    }
}

/// The card says what letting go does. Up to the point it is only a hint with a ring that fills; behind it
/// the whole card is the answer, with what is allowed and what is refused.
private struct AnswerWash: View {
    let deck: Deck
    let card: Card
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var isYes: Bool { card.armed.map { $0 == .approve } ?? (card.x > 0) }
    private var way: CGFloat {
        card.strain > 0 || card.stand != .open ? 0 : min(1, abs(card.x) / (isYes ? Deck.yesAt : Deck.noAt))
    }

    var body: some View {
        let isSure = card.armed != nil
        ZStack {
            Rectangle().fill(isYes ? Ink.yesFill : Ink.noFill)
                .opacity(isSure ? 1 : way * 0.12 + card.hold * 0.2)
            if isSure {
                GeometryReader { space in
                    // Only in the part of the card that is still on screen.
                    let lean = reduceMotion ? 0 : abs(sin(card.tilt.radians)) * space.size.height * 0.5
                    let gone = card.motion == .leaving ? 72 : abs(card.x) + lean
                    let seen = max(140, space.size.width - gone)
                    answer
                        .frame(width: seen, height: space.size.height)
                        .offset(x: isYes ? 0 : space.size.width - seen)
                }
                .transition(.scale(scale: 0.86).combined(with: .opacity))
            }
        }
        .overlay(alignment: isYes ? .topLeading : .topTrailing) {
            if !isSure, way > 0.08 { hint }
        }
        .allowsHitTesting(card.motion == .asking)
        .accessibilityHidden(!isSure)
        .accessibilityElement(children: .combine)
    }

    private var isDone: Bool { card.wasApprovedHere || card.motion == .leaving }

    private var answer: some View {
        VStack(spacing: Space.l) {
            VStack(spacing: Space.s) {
                Group {
                    if isYes, card.motion != .resting {
                        FaceMark(isSeen: isDone || card.decision?.isSending == true)
                    } else {
                        Image(systemName: isYes ? "checkmark" : "xmark")
                    }
                }
                .font(.system(size: 60, weight: .semibold)).frame(height: 76)
                Text(verbatim: title).font(Letters.large).lineLimit(1)
                if !detail.isEmpty { Text(verbatim: detail).font(Letters.plain) }
            }
            if isYes, let drawn = card.drawn, drawn.isPartial { split(drawn) }
        }
        .foregroundStyle(.white)
        .multilineTextAlignment(.center)
        .minimumScaleFactor(0.7)
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .padding(.horizontal, Space.m)
    }

    private var hint: some View {
        HStack(spacing: Space.s) {
            ZStack {
                Circle().fill(isYes ? Ink.yes : Ink.no).scaleEffect(card.hold)
                Circle().stroke(.primary.opacity(0.15), lineWidth: 3)
                Circle().trim(from: 0, to: way)
                    .stroke(isYes ? Ink.yes : Ink.no, style: StrokeStyle(lineWidth: 3, lineCap: .round))
                    .rotationEffect(.degrees(-90))
                Image(systemName: isYes ? "checkmark" : "xmark").font(Letters.smallStrong)
                    .foregroundStyle(card.hold > 0.5 ? Ink.card : isYes ? Ink.yes : Ink.no)
            }
            .frame(width: 34, height: 34)
            Text(verbatim: card.hold > 0 ? "Hold" : isYes ? Words.yes(card.drawn) : "Deny").font(Letters.title)
        }
        .foregroundStyle(isYes ? Ink.yes : Ink.no)
        .padding(.leading, Space.s).padding(.trailing, Space.m).padding(.vertical, Space.s)
        .background(Ink.card, in: Capsule())
        .overlay { Capsule().strokeBorder(Ink.line) }
        .dynamicTypeSize(...DynamicTypeSize.accessibility1)
        .padding(Space.m)
        .opacity(min(1, way * 3))
    }

    /// Both halves of a partial yes, before Face ID and until the card is gone.
    private func split(_ drawn: Drawn) -> some View {
        VStack(alignment: .leading, spacing: Space.s) {
            lines(drawn.things(drawn.answer.allowed), "checkmark")
            lines(drawn.things(drawn.answer.refused), "xmark")
            if drawn.answer.worksAsApp { Text("Its work appears under the App's name.").font(Letters.small) }
        }
        .font(Letters.plain)
        .multilineTextAlignment(.leading)
        .padding(Space.m)
        .background(.black.opacity(0.18), in: RoundedRectangle(cornerRadius: Corner.inner, style: .continuous))
    }

    @ViewBuilder private func lines(_ things: [RequestedCapability], _ symbol: String) -> some View {
        ForEach(Array(things.prefix(3).enumerated()), id: \.offset) { _, thing in
            HStack(alignment: .firstTextBaseline, spacing: Space.s) {
                Image(systemName: symbol).font(Letters.strong).frame(width: Space.mark)
                Text(verbatim: thing.text).strikethrough(symbol == "xmark").whole()
            }
        }
        if things.count > 3 {
            Text(verbatim: "and \(things.count - 3) more").padding(.leading, Space.mark + Space.s)
        }
    }

    private var title: String {
        guard isYes else { return card.motion == .leaving ? "Denied" : "Deny" }
        guard isDone else { return card.decision?.isSending == true ? "Sending…" : Words.yes(card.drawn) }
        // The box has not said yes yet.
        return card.stand == .waitingForBox ? "Sent" : Words.done(card.drawn)
    }

    private var detail: String {
        if isDone { return "" }
        guard isYes else { return card.motion == .leaving ? "" : "Let go. You can undo it." }
        if card.motion == .asking { return card.decision?.isSending == true ? "" : PresenceSymbol.word }
        return deck.willAsk ? "Let go for \(PresenceSymbol.word)." : "Let go. No \(PresenceSymbol.word) is asked."
    }
}

/// Shows Face ID inside the motion of a card.
private struct FaceMark: View {
    let isSeen: Bool
    var body: some View {
        ZStack {
            Image(systemName: PresenceSymbol.name).opacity(isSeen ? 0 : 1).scaleEffect(isSeen ? 0.7 : 1)
            Image(systemName: "checkmark").opacity(isSeen ? 1 : 0).scaleEffect(isSeen ? 1 : 0.7)
        }
    }
}

/// Why the card does not move, at the moment it is pulled, and why it came back. On the upper edge, where it
/// covers no word of the request.
private struct HeldNote: View {
    let card: Card
    let isTop: Bool

    var body: some View {
        let isHeld = card.strain > 0 || card.showsMissing
        let text = isHeld ? Words.held(card.strainedBy, card.request) : isTop ? card.said : nil
        Text(text ?? " ").font(Letters.smallStrong).foregroundStyle(.white)
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            .padding(.horizontal, Space.m).padding(.vertical, Space.s)
            .background(Ink.careFill, in: Capsule())
            .alignmentGuide(.top) { $0[VerticalAlignment.center] }
            .opacity(text == nil ? 0 : isHeld && !card.showsMissing ? min(1, card.strain * 2) : 1)
            .accessibilityHidden(text == nil)
            .allowsHitTesting(false)
            .onChange(of: text) {
                if let text { AccessibilityNotification.Announcement(text).post() }
            }
    }
}
