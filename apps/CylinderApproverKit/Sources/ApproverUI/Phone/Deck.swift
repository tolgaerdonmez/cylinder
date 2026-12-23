// What happens to the cards: their order, swiping, answering, the undo of a denial. The views only draw it.
// What an answer says, and whether it may go out, is decided by the core (`DecisionProviding`); a card
// hands back exactly what it draws.
//
// SwiftUI: a change without animation right before an animated one can keep that one from ever starting,
// and the card then stays where it was. So everything that belongs together changes in one animated step.
import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

/// The iPhone app's first page. One per app, held by the app itself, which tells it when it leaves the
/// screen: a denial that can still be undone is sent then.
@MainActor @Observable
public final class Deck {
    /// The waits. Tests set shorter ones.
    struct Pace {
        /// How long a denial can be taken back. Nothing is sent in that time.
        var undo: Duration = .seconds(6)
        /// How long an approval can be ended from the deck.
        var told: Duration = .seconds(9)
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
    }

    /// A yes takes a longer way than a no. Where no Face ID follows, it also has to be held there for a
    /// moment: a flick, a brush of the hand or a phone in the pocket never holds still at the far end.
    static let yesAt: CGFloat = 156
    static let noAt: CGFloat = 120
    /// How far a card goes that leaves the screen.
    private static let away: CGFloat = 760

    let session: any SessionProviding
    @ObservationIgnored let pace: Pace
    @ObservationIgnored var reduceMotion = false

    /// All that wait, the top one first. A new request never takes the place of the top one.
    private(set) var cards: [Card] = []
    /// On their way off the screen.
    private(set) var leaving: [Card] = []
    /// Answered here. Kept until the hub's list has them no more, or until they have to come back.
    private(set) var answered: [Card] = []
    private(set) var outcomes: [Outcome] = []
    /// Nothing lies over the deck. Only then a request counts as seen.
    var isShown = false { didSet { if isShown != oldValue { watch() } } }
    /// VoiceOver or Switch Control is on: reading takes as long as it takes, and no card goes by itself.
    @ObservationIgnored var isAssisted = false { didSet { if isAssisted != oldValue { tellAndGo() } } }

    /// Put away while the hub still listed them, by the digest of what was put away.
    @ObservationIgnored private var gone: [String: String] = [:]
    @ObservationIgnored private var sending: Set<String> = []
    /// A link asked for it while the top card could not give way.
    @ObservationIgnored private var wanted: String?
    /// The card under the thumb. `nil` with `isDragged`: it was taken from it, and the finger does nothing
    /// until it is lifted.
    @ObservationIgnored private var dragged: Card?
    @ObservationIgnored private var isDragged = false
    @ObservationIgnored private var holding: Task<Void, Never>?
    @ObservationIgnored private var going: Task<Void, Never>?
    /// When a card last went by itself.
    @ObservationIgnored private var went: ContinuousClock.Instant?
    @ObservationIgnored private var following: Task<Void, Never>?

    public convenience init(session: any SessionProviding) { self.init(session: session, pace: Pace()) }

    init(session: any SessionProviding, pace: Pace) {
        self.session = session
        self.pace = pace
        update()
        follow()
    }

    isolated deinit { following?.cancel() }

    var top: Card? { cards.first }
    var outcome: Outcome? { outcomes.last }
    /// How many can still be decided.
    var count: Int { cards.count { $0.stand != .over && $0.stand != .waitingForBox } }
    var canPutOff: Bool { cards.count > 1 && top?.isListed == true }
    /// While this is `false` a yes takes more than a tap or a flick.
    var willAsk: Bool { session.presence.willAsk }
    /// Sent, and the box has not picked it up.
    var underWay: [Card] { (answered + cards).filter { $0.stand == .waitingForBox } }

    // MARK: What the core says

    private struct Facts: Equatable {
        struct Held: Equatable {
            let id: String
            let request: RequestModel?
            let phase: DecisionPhase
            let revision: Int
            let ticks: Set<Int>?
            let scope: GrantScope?
        }
        let isPaired: Bool
        let requests: [RequestModel]
        let held: [Held]
    }

    private var isPaired: Bool { if case .paired = session.phase { true } else { false } }

    private var facts: Facts {
        Facts(
            isPaired: isPaired, requests: session.pending.requests,
            held: (cards + answered).compactMap { card in
                card.decision.map {
                    Facts.Held(
                        id: card.id, request: $0.request, phase: $0.phase, revision: $0.revision, ticks: $0.confirmed,
                        scope: $0.scope)
                }
            })
    }

    private func follow() {
        following = Task { [weak self] in
            var last: Facts?
            for await facts in Observations({ [weak self] in self?.facts }) {
                guard let self, let facts else { return }
                if facts != last { update() }
                last = facts
            }
        }
    }

    /// Takes over what the core holds now.
    func update() {
        guard isPaired else { return clear() }
        let listed = session.pending.requests
        let byID = Dictionary(listed.map { ($0.id, $0) }) { first, _ in first }
        gone = gone.filter { byID[$0.key]?.digest == $0.value }
        let isFirst = cards.isEmpty && leaving.isEmpty && answered.isEmpty
        withAnimation(isFirst ? nil : .snappy(duration: 0.3)) {
            for card in answered { followAnswered(card, byID[card.id]) }
            for card in cards { followWaiting(card, byID[card.id]) }
            let top = top
            cards.removeAll { $0 !== top && isMoot($0) }
            arrange(listed)
        }
        if let wanted, top?.motion != .asking {
            self.wanted = nil
            show(wanted)
        }
        watch()
    }

    private func followWaiting(_ card: Card, _ listed: RequestModel?) {
        let wasListed = card.isListed
        card.isListed = listed != nil
        let isOther = card.take(listed)
        guard card === top else { return }
        // Not what the thumb took hold of, or nothing to decide any more.
        if isOther || card.stand != .open, card.motion == .resting, card.x != 0 || card.armed != nil { takeFromThumb(card) }
        if wasListed, listed == nil, card.phase == .open, let decision = card.decision { Task { await decision.reload() } }
    }

    /// Behind the top one nobody has to hear that a request is over.
    private func isMoot(_ card: Card) -> Bool {
        guard !card.isAnswered else { return false }
        switch card.stand {
        case .over:
            if card.isListed { gone[card.id] = card.request?.digest }
            return true
        case .open: return !card.isListed
        case .loading, .notDelivered, .waitingForBox: return false
        }
    }

    private func followAnswered(_ card: Card, _ listed: RequestModel?) {
        card.isListed = listed != nil
        let isOther = card.take(listed)
        if let outcome = outcomes.first(where: { $0.card === card && $0.stage == .undo }) {
            // The denial was for other bytes: nothing is sent.
            if isOther { return comeBack(card) }
            if card.stand == .over {
                // Somebody was faster. The bar says who.
                outcome.stage = .sent
                outcome.until = .now + pace.told / .seconds(1)
            }
            return
        }
        guard !sending.contains(card.id) else { return }
        switch card.phase {
        case .open, .notDelivered, .refusedByBox: comeBack(card)
        case .loading, .working, .waitingForBox: break
        default: if listed == nil { answered.removeAll { $0 === card } }
        }
    }

    /// An answer came to nothing: its card lies behind the top one again, and the bar says so.
    private func comeBack(_ card: Card) {
        answered.removeAll { $0 === card }
        leaving.removeAll { $0 === card }
        outcomes.removeAll { $0.card === card }
        (card.x, card.opacity, card.armed, card.hold, card.motion) = (0, 1, nil, 0, .resting)
        cards.insert(card, at: min(1, cards.count))
        guard card !== top else { return }
        add(Outcome(.deny, card, .sent, lasting: pace.told))
    }

    /// The top one stays. Then what he opened or answered himself, what this device may decide in the order
    /// of the hub's list, what only another device may, and last what he put off.
    private func arrange(_ listed: [RequestModel], keepsTop: Bool = true) {
        let known = Set((cards + answered).map(\.id))
        let new = listed.filter { !known.contains($0.id) && gone[$0.id] == nil }.map { Card($0.id, $0) }
        let places = Dictionary(listed.enumerated().map { ($1.id, $0) }) { first, _ in first }
        let later = Dictionary(session.pending.postponed.enumerated().map { ($1, $0) }) { first, _ in first }
        func rank(_ card: Card, _ place: Int) -> (Int, Int) {
            guard card.isListed, let listedAt = places[card.id] else { return (0, place) }
            if let put = later[card.id] { return (3, put) }
            return (card.request?.canDeny == false ? 2 : 1, listedAt)
        }
        let all = cards + new
        let fixed = keepsTop ? Array(cards.prefix(1)) : []
        let rest = all.dropFirst(fixed.count).enumerated().map { (card: $1, rank: rank($1, $0)) }
            .sorted { $0.rank < $1.rank }.map(\.card)
        let next = fixed + rest
        if next.map(\.id) != cards.map(\.id) { cards = next }
    }

    /// The first three are followed live, the top one counts as seen.
    private func watch() {
        for card in cards.prefix(3) { card.open(session) }
        let seen = isShown ? top : nil
        for card in cards + leaving + answered where card !== seen { card.decision?.setOnScreen(false) }
        seen?.decision?.setOnScreen(true)
        if let seen, seen.stand == .open, seen.request != nil { seen.wasOpen = true }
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
        let goes = DateInterval(start: .now, duration: pace.over / .seconds(1))
        card.goes = goes
        going?.cancel()
        going = Task {
            try? await Task.sleep(for: pace.over)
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
    private var isTooSoon: Bool { went.map { ContinuousClock.now - $0 < pace.safe } ?? false }

    private func clear() {
        holding?.cancel()
        going?.cancel()
        for card in cards + leaving + answered { card.decision?.setOnScreen(false) }
        (cards, leaving, answered, outcomes) = ([], [], [], [])
        (gone, sending, wanted, dragged) = ([:], [], nil, nil)
    }

    // MARK: Where the app is

    /// The app leaves the screen. Every denial that could still be taken back goes out now: nothing waits
    /// for him to come back. Call it while the session still counts as in front. The task ends when they
    /// are sent; `nil`: there were none.
    public func appLeaves() -> Task<Void, Never>? {
        if let top, top.motion == .resting { takeFromThumb(top) }
        let open = outcomes.filter { $0.stage == .undo }
        guard !open.isEmpty else { return nil }
        // At once, up to the first wait: a moment later the session is in the background and signs nothing.
        let sent = open.map { outcome in Task.immediate { await self.send(outcome) } }
        return Task { for one in sent { await one.value } }
    }

    /// Back after it was away: a new look, so the order is that of the list again.
    public func appIsBack() {
        guard top?.motion != .asking else { return }
        if let top, !top.isAnswered, top.stand == .over { drop(top) }
        arrange(session.pending.requests, keepsTop: false)
        watch()
    }

    /// Opens the card of a request, from a link or a notification. One that is over says how it ended.
    func show(_ id: String) {
        guard top?.motion != .asking else { return wanted = id }
        // He denied it a moment ago, and can still undo that where he is.
        guard !outcomes.contains(where: { $0.card.id == id && $0.stage == .undo }) else { return }
        session.pending.bringBack(id)
        let card = (cards + answered).first { $0.id == id }
            ?? Card(id, session.pending.requests.first { $0.id == id })
        guard card !== top else { return }
        if let top { takeFromThumb(top) }
        withAnimation(.spring(duration: 0.45, bounce: 0.12)) {
            answered.removeAll { $0 === card }
            leaving.removeAll { $0 === card }
            cards.removeAll { $0 === card }
            (card.x, card.opacity, card.armed, card.motion) = (0, 1, nil, .resting)
            cards.insert(card, at: 0)
            outcomes.removeAll { $0.card === card }
        }
        watch()
    }

    // MARK: What is set on a card

    func tick(_ position: Int, of card: Card) {
        guard card.motion == .resting, let drawn = card.drawn else { return }
        withAnimation(.snappy(duration: 0.22)) {
            card.decision?.confirm(position, !drawn.ticks.contains(position), of: drawn.request)
            _ = card.take(nil)
        }
        Feel.now(.tick)
    }

    func pick(_ scope: GrantScope, of card: Card) {
        guard card.motion == .resting, let request = card.request else { return }
        withAnimation(.snappy) {
            card.decision?.pick(scope, of: request)
            // One run has its own end: a time picked before must not go along unseen.
            card.lifetime = nil
            _ = card.take(nil)
        }
        Feel.now(.tick)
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
        withAnimation(.linear(duration: pace.hold / .seconds(1))) { (card.x, card.strain, card.hold) = (x, 0, 1) }
        holding?.cancel()
        holding = Task {
            try? await Task.sleep(for: pace.hold)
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
        case .approve? where willAsk || card.isHeld: approve(card)
        case .deny?: deny(card)
        // A quick flick is enough for a no, which can be taken back, and never for a yes: Face ID looks at
        // once, or not at all, so the way of the thumb is the decision.
        case nil where card.x < -36 && velocity < -900 && card.strain == 0: deny(card)
        default: putBack(card)
        }
    }

    /// The finger keeps what it does, but no longer to this card.
    private func takeFromThumb(_ card: Card) {
        holding?.cancel()
        dragged = nil
        if card.x != 0 || card.armed != nil || card.strain != 0 { putBack(card) }
    }

    private func putBack(_ card: Card, saying text: String? = nil, along: () -> Void = {}) {
        withAnimation(.spring(duration: 0.42, bounce: reduceMotion ? 0 : 0.28)) {
            along()
            card.motion = .resting
            (card.x, card.armed, card.strain, card.hold, card.isHeld) = (0, nil, 0, 0, false)
            if let text { card.said = text }
        }
    }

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
        approve(card)
    }

    func deny() {
        guard let card = top, card.motion == .resting, !isTooSoon, card.blockOfNo(session.connection) == nil else { return }
        // For a moment the card says what the button did.
        withAnimation(.snappy(duration: 0.12)) { card.armed = .deny }
        Task {
            try? await Task.sleep(for: pace.short)
            if card === top, card.armed == .deny { deny(card) }
        }
    }

    /// Face ID as a part of the motion: the card waits on its way out until the answer has arrived.
    private func approve(_ card: Card) {
        guard card.motion == .resting, card.blockOfYes(session.connection) == nil, let decision = card.decision,
            let request = card.request
        else { return putBack(card) }
        let options = card.options
        withAnimation(.spring(duration: 0.4, bounce: 0.15)) {
            card.motion = .asking
            card.armed = .approve
            card.hold = 0
            card.x = reduceMotion ? 0 : 72
            card.said = nil
        }
        Task {
            await decision.approve(request, options)
            await approved(card)
        }
    }

    private func approved(_ card: Card) async {
        // It may have gone with the pairing.
        guard cards.contains(where: { $0 === card }) else { return }
        guard card.wasApprovedHere else {
            Feel.now(.blocked)
            let text = card.decision?.notice.flatMap(Words.notApproved)
            if text != nil { card.decision?.dismissNotice() }
            putBack(card, saying: text)
            return update()
        }
        Feel.now(.done)
        try? await Task.sleep(for: pace.done)
        guard card === top else { return }
        leave(card, .approve)
    }

    /// Nobody hears of it before the time to undo it is over.
    private func deny(_ card: Card) {
        guard card.motion == .resting, card.blockOfNo(session.connection) == nil else { return putBack(card) }
        leave(card, .deny)
    }

    private func leave(_ card: Card, _ verdict: DecisionVerdict) {
        let isDenied = verdict == .deny
        let outcome = Outcome(verdict, card, isDenied ? .undo : .sent, lasting: isDenied ? pace.undo : pace.told)
        withAnimation(.spring(duration: 0.42, bounce: 0)) {
            card.motion = .leaving
            card.armed = verdict
            card.said = nil
            card.isAnswered = true
            cards.removeAll { $0 === card }
            answered.append(card)
            fly(card, isDenied ? -1 : 1)
            add(outcome)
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

    private func add(_ outcome: Outcome) {
        outcomes.append(outcome)
        Task {
            while outcomes.contains(where: { $0 === outcome }), outcome.isHeld || outcome.until > .now {
                try? await Task.sleep(for: min(pace.look, max(.milliseconds(5), .seconds(outcome.until.timeIntervalSinceNow))))
            }
            // Taken back, or sent when the app left.
            guard outcomes.contains(where: { $0 === outcome }) else { return }
            if outcome.stage == .undo { await send(outcome) } else { remove(outcome) }
        }
    }

    private func remove(_ outcome: Outcome) { withAnimation(.snappy) { outcomes.removeAll { $0 === outcome } } }

    /// The denial goes out. When it does not, its card comes back.
    private func send(_ outcome: Outcome) async {
        guard outcome.stage == .undo, let request = outcome.card.request else { return }
        let card = outcome.card
        outcome.stage = .sent
        sending.insert(card.id)
        remove(outcome)
        await card.decision?.deny(request, note: NoteText.toSend(card.note))
        sending.remove(card.id)
        if card.phase == .open, card.decision?.notice == nil { card.said = Words.notDenied }
        update()
    }

    func sendAgain() {
        guard let card = top, card.motion == .resting, case .notDelivered(let verdict) = card.stand,
            let decision = card.decision
        else { return }
        withAnimation(.snappy) { card.motion = .asking }
        Task {
            await decision.sendAgain()
            guard cards.contains(where: { $0 === card }) else { return }
            card.motion = .resting
            if card.wasApprovedHere { return leave(card, .approve) }
            // A denial that arrived says nothing more.
            if card.stand == .over || card.stand == .waitingForBox, verdict == .deny, card.isMine { return putAway() }
            update()
        }
    }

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

    /// Takes a card away that has nothing to decide.
    func putAway() {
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

    // MARK: Afterwards

    /// Writing a note stops the time; closing the note sends the no.
    func hold(_ outcome: Outcome, _ isHeld: Bool) {
        outcome.isHeld = isHeld
        if !isHeld { outcome.until = .now + 1.6 }
    }

    /// The undo of an approval: ends the access it gave.
    func end(_ outcome: Outcome) {
        guard outcome.ended == nil, case .decidedHere(let receipt) = outcome.card.phase, let grant = receipt.grant
        else { return }
        Feel.now(.arm)
        withAnimation(.snappy) {
            outcome.ended = grant
            outcome.until = .now + pace.told / .seconds(1)
        }
        Task {
            let grants = session.grants
            // It is new: the hub's list may not have it yet.
            if !grants.grants.contains(where: { $0.id == grant }) { await grants.refresh() }
            outcome.isUnlisted = !grants.grants.contains { $0.id == grant }
            await grants.end(grant)
        }
    }

    func undo(_ outcome: Outcome) {
        guard outcome.stage == .undo, outcomes.contains(where: { $0 === outcome }) else { return }
        let card = outcome.card
        // From here on nobody sends it.
        outcome.stage = .sent
        Feel.now(.tick)
        // First it lies beside the deck again, then it comes back in.
        leaving.removeAll { $0 === card }
        answered.removeAll { $0 === card }
        (card.isAnswered, card.opacity, card.motion) = (false, 1, .resting)
        card.x = reduceMotion ? 0 : -Self.away
        // One that asks for Face ID keeps its place.
        cards.insert(card, at: top?.motion == .asking ? 1 : 0)
        watch()
        Task {
            try? await Task.sleep(for: .milliseconds(30))
            putBack(card) { outcomes.removeAll { $0 === outcome } }
        }
    }
}

extension Card {
    /// The box took this device's answer, or it is on its way there.
    var isMine: Bool {
        switch phase {
        case .decidedHere, .waitingForBox: true
        default: false
        }
    }

    var receipt: DecisionReceipt? {
        switch phase {
        case .decidedHere(let receipt), .waitingForBox(let receipt, _): receipt
        default: nil
        }
    }

    var wasApprovedHere: Bool { receipt?.decision == .approve }
}
