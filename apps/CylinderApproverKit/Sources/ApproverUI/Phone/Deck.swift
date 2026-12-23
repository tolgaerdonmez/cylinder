// What happens to the cards of the iPhone: their order, swiping, and how a card leaves. What becomes of an
// answer is in `Answering`; the views only draw it.
//
// SwiftUI: a change without animation right before an animated one can keep that one from ever starting,
// and the card then stays where it was. So everything that belongs together changes in one animated step.
import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

/// The iPhone app's first page. One per app, held by the app itself, which tells it when it leaves the
/// screen.
@MainActor @Observable
public final class Deck: Answering {
    /// The waits of the iPhone. Tests set shorter ones.
    struct Pace {
        /// How long an approval can be ended from the deck, and other news stands there.
        var told: Duration = .seconds(9)
        /// How long a no stands there when nothing can be done about it any more.
        var rest: Duration = .seconds(2)
        /// How long nothing can be pressed where something else could be pressed a moment ago.
        var quiet: Duration = .milliseconds(700)
        /// So long after "Undo" its card comes back on top.
        var prompt: Duration = .seconds(2)
        /// How long a card says that somebody else answered it, before it goes by itself.
        var over: Duration = .seconds(6)
        /// After that nothing he does counts for a moment: it was meant for the card that went.
        var safe: Duration = .milliseconds(700)
        /// How long a card has to be held at the far end when no Face ID follows.
        var hold: Duration = .milliseconds(400)
        /// Long enough to read what was allowed before the card goes.
        var done: Duration = .milliseconds(480)
        var short: Duration = .milliseconds(120)
        var look: Duration = .milliseconds(200)

        /// Those that both apps have.
        fileprivate var shared: Answering.Pace {
            .init(told: told, rest: rest, quiet: quiet, prompt: prompt, done: done, short: short, look: look)
        }
    }

    /// A yes takes a longer way than a no. Where no Face ID follows, it also has to be held there for a
    /// moment: a flick, a brush of the hand or a phone in the pocket never holds still at the far end.
    static let yesAt: CGFloat = 156
    static let noAt: CGFloat = 120
    /// How far a card goes that leaves the screen.
    private static let away: CGFloat = 760

    /// On their way off the screen.
    private(set) var leaving: [Card] = []
    /// VoiceOver or Switch Control is on: reading takes as long as it takes, and no card goes by itself.
    @ObservationIgnored var isAssisted = false { didSet { if isAssisted != oldValue { tellAndGo() } } }
    @ObservationIgnored private let waits: Pace

    /// A link asked for it while the top card could not give way.
    @ObservationIgnored private var wanted: String?
    @ObservationIgnored private var isAway = true
    /// What a link or a notification opened while the app was away. The system says that first, and only
    /// then that the app is back.
    @ObservationIgnored private var openedAway: String?
    /// The card under the thumb. `nil` with `isDragged`: it was taken from it, and the finger does nothing
    /// until it is lifted.
    @ObservationIgnored private var dragged: Card?
    @ObservationIgnored private var isDragged = false
    @ObservationIgnored private var holding: Task<Void, Never>?
    @ObservationIgnored private var going: Task<Void, Never>?
    /// When a card last went or came by itself.
    @ObservationIgnored private var went: ContinuousClock.Instant?

    public convenience init(session: any SessionProviding) { self.init(session: session, pace: Pace()) }

    init(session: any SessionProviding, pace: Pace) {
        waits = pace
        super.init(session: session, pace: pace.shared)
    }

    /// The first of `cards`. A new request never takes its place.
    var top: Card? { cards.first }
    var canPutOff: Bool { cards.count > 1 && top?.isListed == true }
    /// While this is `false` a yes takes more than a tap or a flick.
    var willAsk: Bool { session.presence.willAsk }

    // MARK: What the core says

    override var current: Card? { top }
    /// The first three are followed live.
    override var followed: [Card] { Array(cards.prefix(3)) }
    override var all: [Card] { cards + leaving + answered }
    override var change: Animation? { .snappy(duration: 0.3) }
    override var changeOfTick: Animation? { .snappy(duration: 0.22) }
    override var changeByHand: Animation? { .snappy }

    override func update() {
        super.update()
        if let wanted, top?.motion != .asking {
            self.wanted = nil
            show(wanted)
        }
    }

    /// Not what the thumb took hold of, or nothing to decide any more.
    override func currentChanged(_ card: Card, isOther: Bool) {
        if card.motion == .resting, card.x != 0 || card.armed != nil { takeFromThumb(card) }
    }

    override func comeBack(_ card: Card) {
        leaving.removeAll { $0 === card }
        super.comeBack(card)
    }

    /// The top one stays. Then what he opened or answered himself, what this device may decide in the order
    /// of the hub's list, what only another device may, and last what he put off.
    override func arrange(_ listed: [RequestModel]) { arrange(listed, keepsTop: true) }

    private func arrange(_ listed: [RequestModel], keepsTop: Bool) {
        let places = Dictionary(listed.enumerated().map { ($1.id, $0) }) { first, _ in first }
        let later = Dictionary(session.pending.postponed.enumerated().map { ($1, $0) }) { first, _ in first }
        func rank(_ card: Card, _ place: Int) -> (Int, Int) {
            guard card.isListed, let listedAt = places[card.id] else { return (0, place) }
            if let put = later[card.id] { return (3, put) }
            return (card.request?.canDeny == false ? 2 : 1, listedAt)
        }
        let all = cards + newCards(listed)
        let fixed = keepsTop ? Array(cards.prefix(1)) : []
        let rest = all.dropFirst(fixed.count).enumerated().map { (card: $1, rank: rank($1, $0)) }
            .sorted { $0.rank < $1.rank }.map(\.card)
        let next = fixed + rest
        if next.map(\.id) != cards.map(\.id) { cards = next }
    }

    /// The top one counts as seen, and one that is over there goes by itself.
    override func watch() {
        super.watch()
        if isShown, let top, top.stand == .open, top.request != nil { top.wasOpen = true }
        tellAndGo()
    }

    /// The top card says for some seconds that somebody else answered it, or that it ended, and goes by
    /// itself. Not while he reads it or something lies over it; then he puts it away.
    private func tellAndGo() {
        let card = top.flatMap { card in
            isShown && !isAssisted && card.endedElsewhere && !card.stays && !card.showsExact && card.motion == .resting
                ? card : nil
        }
        for other in cards where other !== card && other.goes != nil { other.goes = nil }
        guard let card else {
            going?.cancel()
            return
        }
        guard card.goes == nil else { return }
        let goes = DateInterval(start: .now, duration: waits.over / .seconds(1))
        card.goes = goes
        going?.cancel()
        going = Task {
            try? await Task.sleep(for: waits.over)
            guard !Task.isCancelled, card === top, card.goes == goes, card.endedElsewhere else { return }
            went = .now
            putAway()
        }
    }

    /// He scrolls the card, opens a part of it or pulls it.
    func reads(_ card: Card) {
        if card.stand == .over, !card.stays { card.stays = true }
        tellAndGo()
    }

    /// A card went by itself a moment ago, so what he does now was meant for that one.
    private var isTooSoon: Bool { went.map { ContinuousClock.now - $0 < waits.safe } ?? false }

    override func clear() {
        holding?.cancel()
        going?.cancel()
        super.clear()
        (leaving, wanted, dragged) = ([], nil, nil)
    }

    // MARK: Where the app is

    public override func appLeaves() -> Task<Void, Never>? {
        isAway = true
        if let top, top.motion == .resting { takeFromThumb(top) }
        return super.appLeaves()
    }

    /// Back after it was away: a new look, so the order is that of the list again. Only what he came for
    /// stays on top.
    public func appIsBack() {
        let cameFor = openedAway
        (isAway, openedAway) = (false, nil)
        guard top?.motion != .asking else { return }
        let keepsTop = cameFor != nil && top?.id == cameFor
        if !keepsTop, let top, !top.isAnswered, top.stand == .over { drop(top) }
        arrange(session.pending.requests, keepsTop: keepsTop)
        watch()
    }

    /// Opens the card of a request, from a link or a notification. One that is over says how it ended.
    func show(_ id: String) {
        guard top?.motion != .asking else { return wanted = id }
        // He answered it a moment ago, and can still undo that where he is.
        guard !outcomes.contains(where: { $0.card.id == id && $0.stage != .sent }) else { return }
        if isAway { openedAway = id }
        session.pending.bringBack(id)
        let card = (cards + answered).first { $0.id == id }
            ?? Card(id, session.pending.requests.first { $0.id == id })
        guard card !== top else { return }
        if let top { takeFromThumb(top) }
        withAnimation(.spring(duration: 0.45, bounce: 0.12)) {
            answered.removeAll { $0 === card }
            leaving.removeAll { $0 === card }
            cards.removeAll { $0 === card }
            card.layBack()
            cards.insert(card, at: 0)
            outcomes.removeAll { $0.card === card }
        }
        watch()
    }

    // MARK: Swiping

    func drag(_ dx: CGFloat) {
        guard let card = top, card.motion == .resting else { return }
        if !isDragged {
            (isDragged, dragged) = (true, isTooSoon ? nil : card)
            if card.said != nil { card.said = nil }
            if dragged != nil { reads(card) }
        }
        guard dragged === card else { return }
        // Nothing to decide: either way puts it away.
        if card.stand == .over || card.stand == .waitingForBox { return card.x = dx }
        let block = dx > 0 ? card.blockOfYes(session.connection) : card.blockOfNo(session.connection)
        if let block, dx != 0 { return strain(card, dx, block) }
        // Behind the point it follows the thumb less and less: it has got there, and its answer stays readable.
        let far = dx > 0 ? Self.yesAt : Self.noAt
        let x = abs(dx) <= far ? dx : (dx > 0 ? 1 : -1) * (far + (abs(dx) - far) * 0.25)
        // Once armed it takes a clear way back to change his mind.
        let slack: CGFloat = card.armed == nil && card.hold == 0 ? 0 : 16
        let isFar = dx >= Self.yesAt - slack
        if isFar, card.armed == nil, !willAsk {
            if card.hold == 0 { startHold(card, x) } else { card.x = x }
            return
        }
        let verdict: DecisionVerdict? = isFar ? .approve : dx <= -(Self.noAt - slack) ? .deny : nil
        if verdict != card.armed || (card.hold > 0 && !isFar) {
            holding?.cancel()
            Feel.now(verdict == nil ? .disarm : .arm)
            withAnimation(.snappy(duration: 0.18)) {
                (card.x, card.strain, card.hold, card.armed, card.isHeld) = (x, 0, 0, verdict, false)
            }
        } else {
            card.x = x
            if card.strain != 0 { card.strain = 0 }
        }
    }

    /// It gives a little and less and less, like something held by a bolt.
    private func strain(_ card: Card, _ dx: CGFloat, _ block: Block) {
        let strain = min(1, abs(dx) / Self.yesAt)
        let x = (dx > 0 ? 40 : -40) * (1 - exp(-abs(dx) / 80))
        if strain >= 1, card.strain < 1 {
            bump(card, block) { (card.x, card.strain, card.armed) = (x, strain, nil) }
        } else {
            (card.x, card.strain) = (x, strain)
            if card.strainedBy != block { card.strainedBy = block }
            if card.armed != nil { card.armed = nil }
        }
    }

    private func startHold(_ card: Card, _ x: CGFloat) {
        Feel.now(.load)
        withAnimation(.linear(duration: waits.hold / .seconds(1))) { (card.x, card.strain, card.hold) = (x, 0, 1) }
        holding?.cancel()
        holding = Task {
            try? await Task.sleep(for: waits.hold)
            guard !Task.isCancelled, dragged === card, card.hold > 0, card.motion == .resting else { return }
            Feel.now(.arm)
            withAnimation(.snappy(duration: 0.18)) { (card.hold, card.armed, card.isHeld) = (0, .approve, true) }
        }
    }

    func letGo(velocity: CGFloat) {
        let card = dragged
        (isDragged, dragged) = (false, nil)
        holding?.cancel()
        guard let card, card === top, card.motion == .resting else { return }
        if card.stand == .over || card.stand == .waitingForBox {
            return abs(card.x) > 90 || abs(velocity) > 900 && abs(card.x) > 24 ? putAway() : putBack(card)
        }
        switch card.armed {
        case .approve? where willAsk || card.isHeld: ask(card)
        case .deny?: refuse(card)
        // A quick flick is enough for a no, which can be taken back, and never for a yes: Face ID looks at
        // once, or not at all, so the way of the thumb is the decision.
        case nil where card.x < -36 && velocity < -900 && card.strain == 0: refuse(card)
        default: putBack(card)
        }
    }

    /// The finger keeps what it does, but no longer to this card.
    private func takeFromThumb(_ card: Card) {
        holding?.cancel()
        dragged = nil
        if card.x != 0 || card.armed != nil || card.strain != 0 { putBack(card) }
    }

    private func putBack(_ card: Card, saying text: String? = nil, along: () -> Void) {
        withAnimation(.spring(duration: 0.42, bounce: reduceMotion ? 0 : 0.28)) {
            along()
            card.motion = .resting
            (card.x, card.armed, card.strain, card.hold, card.isHeld) = (0, nil, 0, 0, false)
            if let text { card.said = text }
        }
    }

    override func putBack(_ card: Card, saying text: String? = nil) { putBack(card, saying: text) {} }

    /// The card says what is missing. `along` changes in the same step.
    private func bump(_ card: Card, _ block: Block?, along: () -> Void = {}) {
        Feel.now(.blocked)
        withAnimation(.snappy(duration: 0.2)) {
            card.bumps += 1
            card.showsMissing = true
            card.strainedBy = block
            along()
        }
        let bumps = card.bumps
        Task {
            try? await Task.sleep(for: .seconds(1.5))
            if card.bumps == bumps { withAnimation(.easeOut(duration: 0.4)) { card.showsMissing = false } }
        }
    }

    // MARK: Answering

    /// `isHeld`: it took more than a tap. Without that nothing is approved while no Face ID follows,
    /// whatever button was on screen.
    func approve(isHeld: Bool) {
        guard let card = top, card.motion == .resting, !isTooSoon else { return }
        let block = card.blockOfYes(session.connection)
        guard block == nil, willAsk || isHeld else {
            bump(card, block) { card.x = reduceMotion ? 0 : 16 }
            Task {
                try? await Task.sleep(for: pace.short)
                if card.motion == .resting, dragged !== card { putBack(card) }
            }
            return
        }
        ask(card)
    }

    func deny() {
        guard let card = top, card.motion == .resting, !isTooSoon, card.blockOfNo(session.connection) == nil else { return }
        // For a moment the card says what the button did.
        withAnimation(.snappy(duration: 0.12)) { card.armed = .deny }
        Task {
            try? await Task.sleep(for: pace.short)
            if card === top, card.armed == .deny { refuse(card) }
        }
    }

    /// Face ID as a part of the motion: the card waits on its way out until the answer has arrived.
    override func asks(_ card: Card, _ change: () -> Void) {
        withAnimation(.spring(duration: 0.4, bounce: 0.15)) {
            change()
            card.armed = .approve
            card.hold = 0
            card.x = reduceMotion ? 0 : 72
        }
    }

    override func leave(_ card: Card, _ verdict: DecisionVerdict) {
        withAnimation(.spring(duration: 0.42, bounce: 0)) {
            card.motion = .leaving
            card.armed = verdict
            fly(card, verdict == .deny ? -1 : 1)
            settle(card, verdict)
        } completion: {
            self.landed(card)
        }
        watch()
    }

    private func fly(_ card: Card, _ side: CGFloat) {
        leaving.append(card)
        if reduceMotion || side == 0 { card.opacity = 0 } else { card.x = side * Self.away }
    }

    private func landed(_ card: Card) { leaving.removeAll { $0 === card && $0.motion == .leaving } }

    /// The next card, without a decision on this one: it goes to the end.
    func later() {
        guard let card = top, card.motion == .resting, !isTooSoon, canPutOff else { return }
        Feel.now(.tick)
        withAnimation(.spring(duration: 0.45, bounce: 0.12)) {
            card.said = nil
            session.pending.postpone(card.id)
            arrange(session.pending.requests, keepsTop: false)
        }
        watch()
    }

    override func putAway() {
        guard let card = top, card.motion == .resting, card.stand != .open else { return }
        withAnimation(.spring(duration: 0.42, bounce: 0)) { drop(card) } completion: { self.landed(card) }
        watch()
    }

    private func drop(_ card: Card) {
        card.motion = .leaving
        if card.isListed { gone[card.id] = card.request?.digest }
        cards.removeAll { $0 === card }
        if card.stand == .waitingForBox { answered.append(card) }
        fly(card, card.x == 0 ? 0 : card.x > 0 ? 1 : -1)
    }

    /// To the top, from the side it went to. When he has something in his hand there, or it took so long that he
    /// is reading the next one, it comes in behind that, like everything that is new.
    override func bringBack(_ card: Card, isPrompt: Bool) -> Return {
        leaving.removeAll { $0 === card }
        let isFree = top.map { $0.motion == .resting && $0.x == 0 && !isDragged && $0.armed == nil } ?? true
        guard isFree, isPrompt || cards.isEmpty else {
            cards.insert(card, at: min(1, cards.count))
            return card === top ? .inView : .elsewhere
        }
        // First it lies beside the deck again, then it comes back in.
        card.x = reduceMotion ? 0 : card.receipt?.decision == .approve ? Self.away : -Self.away
        cards.insert(card, at: 0)
        // What he does now was meant for the one that was there.
        went = .now
        Task {
            try? await Task.sleep(for: .milliseconds(30))
            if card.motion == .resting, dragged !== card { putBack(card) }
        }
        return .inView
    }
}
