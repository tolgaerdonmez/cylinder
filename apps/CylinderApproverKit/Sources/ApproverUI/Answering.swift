// What both apps do with the requests that wait: following them, answering, the undo of a denial, ending an
// access that was just given. The iPhone's `Deck` adds the order of its cards and the swiping, the Mac's
// `Inbox` its list and the one request that is open. What an answer says, and whether it may go out, is
// decided by the core (`DecisionProviding`); a card hands back exactly what it draws.
import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

@MainActor @Observable
public class Answering {
    /// The waits both apps have. Tests set shorter ones.
    struct Pace {
        /// How long a denial can be taken back. Nothing is sent in that time.
        var undo: Duration = .seconds(6)
        /// How long an approval can be ended from where it was given.
        var told: Duration = .seconds(9)
        /// Long enough to read what was allowed before the request goes.
        var done: Duration = .milliseconds(480)
        var short: Duration = .milliseconds(120)
        var look: Duration = .milliseconds(200)
    }

    let session: any SessionProviding
    @ObservationIgnored let pace: Pace
    @ObservationIgnored var reduceMotion = false

    /// All that wait, in the order of the app.
    var cards: [Card] = []
    /// Answered here. Kept until the hub's list has them no more, or until they have to come back.
    var answered: [Card] = []
    var outcomes: [Outcome] = []
    /// The requests are in view, and nothing lies over them. Only then one counts as seen.
    var isShown = false { didSet { if isShown != oldValue { watch() } } }

    /// Put away while the hub still listed them, by the digest of what was put away.
    @ObservationIgnored var gone: [String: String] = [:]
    @ObservationIgnored private var sending: Set<String> = []
    @ObservationIgnored private var following: Task<Void, Never>?

    init(session: any SessionProviding, pace: Pace) {
        self.session = session
        self.pace = pace
        update()
        follow()
    }

    isolated deinit { following?.cancel() }

    var outcome: Outcome? { outcomes.last }
    /// How many can still be decided.
    var count: Int { cards.count { $0.stand != .over && $0.stand != .waitingForBox } }
    /// Sent, and the box has not picked it up.
    var underWay: [Card] { (answered + cards).filter { $0.stand == .waitingForBox } }

    // MARK: What each app decides

    /// The one request that can be answered now.
    var current: Card? { nil }
    /// Those that are followed live. Asking the core for a request makes it load and watch it.
    var followed: [Card] { current.map { [$0] } ?? [] }
    /// Every card there is, wherever it lies.
    var all: [Card] { cards + answered }
    /// How long a denial can be taken back.
    var undoTime: Duration { pace.undo }
    /// How a change comes in that is not a motion of its own.
    var change: Animation? { nil }
    /// The same for a tick, and for what else he sets, sends again or ends.
    var changeOfTick: Animation? { change }
    var changeByHand: Animation? { change }
    /// Puts `cards` into their order, with those that are new in the hub's list.
    func arrange(_ listed: [RequestModel]) {}
    /// Other bytes, or nothing to decide any more: what the hand is about to do is not for this.
    func currentChanged(_ card: Card, isOther: Bool) {}
    /// Whether one that is over stays where it is for now.
    func stays(_ card: Card) -> Bool { false }
    /// The question whether it is he comes up, in one step with `change`.
    func asks(_ card: Card, _ change: () -> Void) { change() }
    /// It was not approved, or could not be. `text` says why.
    func putBack(_ card: Card, saying text: String?) {}
    /// The answer is given: the request goes, and the next one comes.
    func leave(_ card: Card, _ verdict: DecisionVerdict) {}
    /// Takes one away that has nothing to decide.
    func putAway() {}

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
        withAnimation(all.isEmpty ? nil : change) {
            for card in answered { followAnswered(card, byID[card.id]) }
            for card in cards { followWaiting(card, byID[card.id]) }
            let current = current
            // Not with `removeAll`: whether one stays may depend on the others.
            let left = cards.filter { $0 === current || stays($0) || !isMoot($0) }
            if left.count != cards.count { cards = left }
            arrange(listed)
        }
        watch()
    }

    private func followWaiting(_ card: Card, _ listed: RequestModel?) {
        let wasListed = card.isListed
        card.isListed = listed != nil
        let isOther = card.take(listed)
        guard card === current else { return }
        if isOther || card.stand != .open { currentChanged(card, isOther: isOther) }
        if wasListed, listed == nil, card.phase == .open, let decision = card.decision { Task { await decision.reload() } }
    }

    /// One that is not in view: nobody has to hear that it is over.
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
                // Somebody was faster. The app says who.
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

    /// An answer came to nothing: its request waits again, behind the one in view, and the app says so.
    func comeBack(_ card: Card) {
        answered.removeAll { $0 === card }
        outcomes.removeAll { $0.card === card }
        card.layBack()
        cards.insert(card, at: min(1, cards.count))
        guard card !== current else { return }
        add(Outcome(.deny, card, .sent, lasting: pace.told))
    }

    /// Cards for what is listed and not here yet, in the order of the list.
    func newCards(_ listed: [RequestModel]) -> [Card] {
        let known = Set((cards + answered).map(\.id))
        return listed.filter { !known.contains($0.id) && gone[$0.id] == nil }.map { Card($0.id, $0) }
    }

    func watch() {
        for card in followed { card.open(session) }
        let seen = isShown ? current : nil
        for card in all where card !== seen { card.decision?.setOnScreen(false) }
        seen?.decision?.setOnScreen(true)
    }

    func clear() {
        for card in all { card.decision?.setOnScreen(false) }
        (cards, answered, outcomes) = ([], [], [])
        (gone, sending) = ([:], [])
    }

    // MARK: Where the app is

    /// The requests leave the screen. Every denial that could still be taken back goes out now: nothing
    /// waits for him to come back. Call it while the session still counts as in front. The task ends when
    /// they are sent; `nil`: there were none.
    public func appLeaves() -> Task<Void, Never>? {
        let open = outcomes.filter { $0.stage == .undo }
        guard !open.isEmpty else { return nil }
        // At once, up to the first wait: a moment later the session may be in the background and sign nothing.
        let sent = open.map { outcome in Task.immediate { await self.send(outcome) } }
        return Task { for one in sent { await one.value } }
    }

    // MARK: What is set on a request

    func tick(_ position: Int, of card: Card) {
        guard card.motion == .resting, let drawn = card.drawn else { return }
        withAnimation(changeOfTick) {
            card.decision?.confirm(position, !drawn.ticks.contains(position), of: drawn.request)
            _ = card.take(nil)
        }
        Feel.now(.tick)
    }

    func pick(_ scope: GrantScope, of card: Card) {
        guard card.motion == .resting, let request = card.request else { return }
        withAnimation(changeByHand) {
            card.decision?.pick(scope, of: request)
            // One run has its own end: a time picked before must not go along unseen.
            card.lifetime = nil
            _ = card.take(nil)
        }
        Feel.now(.tick)
    }

    // MARK: Answering

    /// Touch ID or Face ID, and the signature. The request stays in view until the answer has arrived.
    func ask(_ card: Card) {
        guard card.motion == .resting, card.blockOfYes(session.connection) == nil, let decision = card.decision,
            let request = card.request
        else { return putBack(card, saying: nil) }
        let options = card.options
        asks(card) {
            card.motion = .asking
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
        // He went elsewhere meanwhile: nothing to read any more, but he has to hear of it.
        if card === current { try? await Task.sleep(for: pace.done) }
        guard cards.contains(where: { $0 === card }) else { return }
        leave(card, .approve)
    }

    /// Nobody hears of it before the time to undo it is over.
    func refuse(_ card: Card) {
        guard card.motion == .resting, card.blockOfNo(session.connection) == nil else { return putBack(card, saying: nil) }
        leave(card, .deny)
    }

    /// From the waiting ones to the answered ones, with what can still be done about it.
    func settle(_ card: Card, _ verdict: DecisionVerdict) {
        let isDenied = verdict == .deny
        card.said = nil
        card.isAnswered = true
        cards.removeAll { $0 === card }
        answered.append(card)
        add(Outcome(verdict, card, isDenied ? .undo : .sent, lasting: isDenied ? undoTime : pace.told))
    }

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

    private func remove(_ outcome: Outcome) { withAnimation(changeByHand) { outcomes.removeAll { $0 === outcome } } }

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
        guard let card = current, card.motion == .resting, case .notDelivered(let verdict) = card.stand,
            let decision = card.decision
        else { return }
        withAnimation(changeByHand) { card.motion = .asking }
        Task {
            await decision.sendAgain()
            guard cards.contains(where: { $0 === card }) else { return }
            card.motion = .resting
            if card.wasApprovedHere { return leave(card, .approve) }
            // A denial that arrived says nothing more.
            if card.stand == .over || card.stand == .waitingForBox, verdict == .deny, card.isMine, card === current {
                return putAway()
            }
            update()
        }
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
        withAnimation(changeByHand) {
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

    /// Takes a denial back: from here on nobody sends it. `nil`: it is too late.
    func recall(_ outcome: Outcome) -> Card? {
        guard outcome.stage == .undo, outcomes.contains(where: { $0 === outcome }) else { return nil }
        outcome.stage = .sent
        Feel.now(.tick)
        let card = outcome.card
        answered.removeAll { $0 === card }
        card.isAnswered = false
        card.layBack()
        return card
    }
}

// MARK: - What it says about the last answer

extension Answering {
    /// Its request waits again, because the answer came to nothing.
    func isBack(_ outcome: Outcome) -> Bool { cards.contains { $0 === outcome.card } }

    /// The access of this yes can be ended from here.
    func canEnd(_ outcome: Outcome) -> Bool {
        guard outcome.verdict == .approve, !isBack(outcome), outcome.ended == nil,
            case .decidedHere(let receipt) = outcome.card.phase
        else { return false }
        return receipt.grant != nil
    }

    /// What became of an answer, in a few words.
    func text(_ outcome: Outcome, now: Date) -> String {
        let card = outcome.card, box = card.request?.box ?? "the box"
        if isBack(outcome) {
            switch card.phase {
            case .notDelivered(let verdict, _): return "Your \(verdict == .approve ? "yes" : "no") did not arrive"
            case .refusedByBox: return "\(box) refused your answer"
            default:
                return card.decision?.notice == .changed
                    ? "A request changed" : card.said != nil ? "Not denied" : "\(box) did not take your answer"
            }
        }
        if outcome.stage == .undo { return NoteText.toSend(card.note) == nil ? "Denied" : "Denied, with a note" }
        if let grant = outcome.ended {
            if outcome.isUnlisted { return Words.notEnded }
            let ending = session.grants.grants.first { $0.id == grant }?.ending
            return ending.map { Wording.ending($0, box: box, now: now).title } ?? "Ending…"
        }
        guard outcome.verdict == .approve, card.isMine else {
            return Wording.outcome(card.phase, box: box, now: now)?.title ?? "Denied"
        }
        if card.stand == .waitingForBox { return "Sent to \(box)" }
        let refused = card.drawn.map { $0.things($0.answer.refused).count } ?? 0
        return refused == 0 ? "Allowed" : "Allowed \(card.drawn?.answer.ticked ?? 0), refused \(refused)"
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
