// What both apps do with the requests that wait: following them, answering, taking an answer back, ending an
// access that was just given. The iPhone's `Deck` adds the order of its cards and the swiping, the Mac's
// `Inbox` its list and the one request that is open. What an answer says, and whether it may go out, is
// decided by the core (`DecisionProviding`); a card hands back exactly what it draws.
//
// Every answer goes out when it is given, and the time to take it back runs at its box. So nothing depends
// on the app after that, and that an answer is taken back is said only when the box said so.
import ApprovalProtocol
import ApproverCore
import Observation
import SwiftUI

@MainActor @Observable
public class Answering {
    /// The waits both apps have. Tests set shorter ones.
    struct Pace {
        /// How long an approval can be ended from where it was given, and other news stands there.
        var told: Duration = .seconds(9)
        /// How long a denial stands there when nothing can be done about it any more. A finger that was on its
        /// way to "Undo" meets that, and not what is behind it.
        var rest: Duration = .seconds(2)
        /// How long nothing can be pressed where something else could be pressed a moment ago.
        var quiet: Duration = .milliseconds(700)
        /// So long after "Undo" a request comes back to where he is. Later he may be at another one.
        var prompt: Duration = .seconds(2)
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
    /// What is on its way to the hub.
    @ObservationIgnored private var calls: [UUID: Task<Void, Never>] = [:]
    @ObservationIgnored private var running: Set<UUID> = []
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
    /// Sent, and the box has not picked it up: an answer, or that it is taken back.
    var underWay: [Card] {
        (answered + cards).filter { card in
            if case .waitingForBox = card.phase { true } else { card.isTakingBack }
        }
    }

    // MARK: What each app decides

    /// The one request that can be answered now.
    var current: Card? { nil }
    /// Those that are followed live. Asking the core for a request makes it load and watch it.
    var followed: [Card] { current.map { [$0] } ?? [] }
    /// Every card there is, wherever it lies.
    var all: [Card] { cards + answered }
    /// How long a box should keep a denial for him, where its own time is too short.
    var longerUndo: Duration? { nil }
    /// How long it should keep one while he writes a note. No box keeps one longer.
    static let noteTime: Duration = .seconds(120)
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

    enum Return {
        /// He sees it.
        case inView
        /// It is somewhere else than where he looks.
        case elsewhere
        /// Something would move under his hand now. It is asked again at the next change.
        case notNow
    }
    /// Its answer is taken back: puts it into `cards` again. `isPrompt`: he waits for it.
    func bringBack(_ card: Card, isPrompt: Bool) -> Return {
        cards.insert(card, at: min(1, cards.count))
        return card === current ? .inView : .elsewhere
    }

    // MARK: What the core says

    private struct Facts: Equatable {
        struct Held: Equatable {
            let id: String
            let request: RequestModel?
            let phase: DecisionPhase
            let revision: Int
            let ticks: Set<Int>?
            let scope: GrantScope?
            let undoEnds: ContinuousClock.Instant?
            let takingBack: TakingBack?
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
                        scope: $0.scope, undoEnds: $0.undoEnds, takingBack: $0.takingBack)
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
        if card.isListed { card.isAhead = false }
        // A link opened it while it was on its way back. Now it says itself where it stands.
        if card.isTakingBack, !card.isUnderWay { card.isTakingBack = false }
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
        case .open: return !card.isListed && !card.isAhead
        case .loading, .notDelivered, .waitingForBox: return false
        }
    }

    private func followAnswered(_ card: Card, _ listed: RequestModel?) {
        card.isListed = listed != nil
        let isOther = card.take(listed)
        let outcome = outcomes.first { $0.card === card }
        switch card.phase {
        case .open:
            let isRefused = card.request?.lastRefusal.map { $0 != card.before.refusal } ?? false
            if card.isTakingBack, !isOther, !isRefused { isBackAgain(card) } else { comeBack(card) }
        // It may have arrived all the same. That comes out when it is taken back.
        case .notDelivered where card.decision?.takingBack == .sending: break
        case .notDelivered, .refusedByBox: comeBack(card)
        case .loading, .working: break
        case .waitingForBox, .held:
            if card.isTakingBack, card.decision?.takingBack == .failed { return tookBack(card, .failed) }
            guard let outcome, let ends = card.decision?.undoEnds else { return }
            if outcome.stage == .undo {
                outcome.runs(until: ends)
            } else if outcome.stage == .sent, outcome.end == nil, outcome.most == .distantFuture, ends > .now + .seconds(1) {
                // He answered before the app had heard that this can be taken back.
                startRing(outcome, until: ends)
                rest(outcome)
            }
        case .decidedHere(let receipt):
            if card.isTakingBack {
                tookBack(card, .tooLate)
            } else if receipt.noteIsLost, !card.knowsOfItsNote {
                noteIsLost(card)
            } else if let outcome, outcome.stage == .undo {
                timeIsOver(outcome)
            }
            isOver(card)
        default:
            card.isTakingBack = false
            // Somebody was faster, or it ended. The app says who.
            if let outcome, outcome.stage != .sent {
                (outcome.stage, outcome.until) = (.sent, .now + pace.told / .seconds(1))
                rest(outcome)
            }
            isOver(card)
        }
    }

    private func isOver(_ card: Card) { if !card.isListed { answered.removeAll { $0 === card } } }

    /// An answer came to nothing: its request waits again, behind the one in view, and the app says so.
    func comeBack(_ card: Card) {
        answered.removeAll { $0 === card }
        outcomes.removeAll { $0.card === card }
        card.isTakingBack = false
        card.layBack()
        cards.insert(card, at: min(1, cards.count))
        guard card !== current else { return }
        add(Outcome(.deny, card, .sent, lasting: pace.told))
    }

    /// The box took the answer back: the request is as it was before it.
    private func isBackAgain(_ card: Card) {
        let asked = outcomes.first { $0.card === card && $0.stage == .takingBack }
        let isPrompt = asked != nil && Date.now.timeIntervalSince(card.askedBackAt) < pace.prompt / .seconds(1)
        card.layBack()
        let place = bringBack(card, isPrompt: isPrompt)
        guard place != .notNow else { return }
        answered.removeAll { $0 === card }
        outcomes.removeAll { $0.card === card }
        gone[card.id] = nil
        (card.isTakingBack, card.isAnswered, card.isAhead, card.note) = (false, false, !card.isListed, card.before.note)
        AccessibilityNotification.Announcement("Taken back. It waits again.").post()
        guard place == .elsewhere else { return }
        let news = Outcome(asked?.verdict ?? .deny, card, .sent, lasting: pace.told)
        news.end = .back
        add(news)
    }

    /// It was not taken back. The bar may have gone meanwhile.
    private func tookBack(_ card: Card, _ end: Outcome.End) {
        card.isTakingBack = false
        let known = outcomes.first { $0.card === card }
        let outcome = known ?? Outcome(card.receipt?.decision ?? .deny, card, .sent, lasting: pace.told)
        (outcome.stage, outcome.end, outcome.until) = (.sent, end, .now + pace.told / .seconds(1))
        if known == nil { add(outcome) } else { rest(outcome) }
    }

    /// The box was away when he sent it, and the denial before it counted. The bar may have gone meanwhile.
    private func noteIsLost(_ card: Card) {
        card.knowsOfItsNote = true
        let known = outcomes.first { $0.card === card }
        let outcome = known ?? Outcome(.deny, card, .sent, lasting: pace.told)
        (outcome.stage, outcome.note, outcome.until) = (.sent, .tooLate, .now + pace.told / .seconds(1))
        if known == nil { add(outcome) } else { rest(outcome) }
    }

    /// Nothing can be taken back any more.
    private func timeIsOver(_ outcome: Outcome) {
        outcome.stage = .sent
        // He still writes. What comes of the note is said when it is sent.
        guard !outcome.isHeld else { return }
        outcome.until = .now + (outcome.verdict == .approve ? pace.told : pace.rest) / .seconds(1)
        rest(outcome)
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
        gone = [:]
    }

    // MARK: Where the app is

    /// Sends something. It goes at once, up to its first wait: a moment later the app may be in the background.
    @discardableResult
    private func send(_ work: @escaping @MainActor () async -> Void) -> Task<Void, Never> {
        let id = UUID()
        running.insert(id)
        let call = Task.immediate {
            await work()
            self.running.remove(id)
            self.calls[id] = nil
        }
        if running.contains(id) { calls[id] = call }
        return call
    }

    /// The requests leave the screen. Nothing is sent for that. The task ends when what he did before has
    /// arrived; `nil`: it has.
    public func appLeaves() -> Task<Void, Never>? {
        let open = Array(calls.values)
        guard !open.isEmpty else { return nil }
        return Task { for one in open { await one.value } }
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
        let sending = send { await decision.approve(request, options) }
        Task {
            await sending.value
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

    /// It goes out now, and its card only when it does.
    func refuse(_ card: Card) {
        guard card.motion == .resting, card.blockOfNo(session.connection) == nil, let decision = card.decision,
            let request = card.request
        else { return putBack(card, saying: nil) }
        send { await decision.deny(request, note: NoteText.toSend(card.note)) }
        guard card.phase != .open else {
            putBack(card, saying: decision.notice == nil ? Words.notDenied : nil)
            return update()
        }
        leave(card, .deny)
        keepLonger(card)
    }

    /// After a no, for who needs longer than the box gives.
    private func keepLonger(_ card: Card) {
        guard let longer = longerUndo, let own = card.undoTime, own < longer, let decision = card.decision else { return }
        send { await decision.hold(for: longer) }
    }

    /// From the waiting ones to the answered ones, with what can still be done about it.
    func settle(_ card: Card, _ verdict: DecisionVerdict) {
        card.said = nil
        (card.isAnswered, card.knowsOfItsNote) = (true, false)
        card.before = (card.request?.lastRefusal, card.note)
        cards.removeAll { $0 === card }
        answered.append(card)
        let outcome = Outcome(verdict, card, .sent, lasting: verdict == .approve ? pace.told : pace.rest)
        // A no is still being signed. Its time starts with the swipe.
        let ends = card.decision?.undoEnds ?? (card.stand == .open ? card.undoTime.map { .now + $0 } : nil)
        if let ends, ends > .now { startRing(outcome, until: ends) }
        if verdict == .deny, NoteText.toSend(card.note) != nil { outcome.note = .arrived }
        add(outcome)
    }

    /// All around when he gave the answer, and gone when it counts.
    private func startRing(_ outcome: Outcome, until ends: ContinuousClock.Instant) {
        guard let time = outcome.card.undoTime else { return }
        (outcome.stage, outcome.most) = (.undo, .distantFuture)
        outcome.runs(until: ends)
        outcome.from = min(.now, outcome.until - time / .seconds(1))
    }

    private func add(_ outcome: Outcome) {
        // His finger may still be on its way to what stood there.
        if !outcomes.isEmpty { rest(outcome) }
        outcomes.append(outcome)
        Task {
            while outcomes.contains(where: { $0 === outcome }) {
                if outcome.isQuiet, outcome.quietUntil <= .now { withAnimation(changeByHand) { outcome.isQuiet = false } }
                if !outcome.isHeld, outcome.until <= .now {
                    if outcome.stage == .undo { withAnimation(changeByHand) { timeIsOver(outcome) } } else { remove(outcome) }
                    continue
                }
                let next = min(outcome.isHeld ? .distantFuture : outcome.until, outcome.isQuiet ? outcome.quietUntil : .distantFuture)
                let wait = min(pace.look / .seconds(1), max(0.005, next.timeIntervalSinceNow))
                try? await Task.sleep(for: .seconds(wait))
            }
        }
    }

    private func rest(_ outcome: Outcome) {
        (outcome.isQuiet, outcome.quietUntil) = (true, .now + pace.quiet / .seconds(1))
    }

    private func remove(_ outcome: Outcome) {
        let wasLast = outcome === outcomes.last
        withAnimation(changeByHand) { outcomes.removeAll { $0 === outcome } }
        if wasLast, let next = outcomes.last { rest(next) }
    }

    func sendAgain() {
        guard let card = current, card.motion == .resting, case .notDelivered(let verdict) = card.stand,
            let decision = card.decision
        else { return }
        withAnimation(changeByHand) { card.motion = .asking }
        let sending = send { await decision.sendAgain() }
        Task {
            await sending.value
            guard cards.contains(where: { $0 === card }) else { return }
            card.motion = .resting
            guard card.isMine else { return update() }
            leave(card, verdict)
            if verdict == .deny { keepLonger(card) }
        }
    }

    // MARK: Afterwards

    func offersNote(_ outcome: Outcome) -> Bool {
        outcome.stage == .undo && outcome.verdict == .deny && !outcome.isHeld
            && (NoteText.toSend(outcome.card.note) == nil || outcome.note == .lost)
    }

    /// The box keeps the no while he writes, and the ring stands still. `false`: no note can be written now.
    func startNote(_ outcome: Outcome) -> Bool {
        guard offersNote(outcome), !outcome.isQuiet, let decision = outcome.card.decision else { return false }
        outcome.isHeld = true
        send { await decision.hold(for: Self.noteTime) }
        return true
    }

    /// The no once more, with the note when there is one. Its time starts anew.
    func endNote(_ outcome: Outcome) {
        guard outcome.isHeld, outcomes.contains(where: { $0 === outcome }), let decision = outcome.card.decision else { return }
        let note = NoteText.toSend(outcome.card.note)
        send {
            let answer = await decision.denyAgain(note: note)
            guard self.outcomes.contains(where: { $0 === outcome }) else { return }
            outcome.isHeld = false
            withAnimation(self.changeByHand) { self.noteEnded(outcome, note, answer) }
            self.update()
        }
    }

    private func noteEnded(_ outcome: Outcome, _ note: String?, _ answer: SecondDenial) {
        guard outcome.stage != .takingBack else { return }
        let card = outcome.card, ends = card.decision?.undoEnds
        card.knowsOfItsNote = answer == .tooLate
        if answer == .taken {
            outcome.note = note == nil ? nil : .arrived
            guard let ends else { return timeIsOver(outcome) }
            startRing(outcome, until: ends)
            keepLonger(card)
        } else {
            // Without a note there is nothing to say about it: the first no stands.
            outcome.note = note == nil ? nil : answer == .tooLate ? .tooLate : .lost
            if answer == .failed, let ends, ends > .now { return staysFor(pace.told, outcome, ends) }
            timeIsOver(outcome)
            if note != nil { outcome.until = .now + pace.told / .seconds(1) }
        }
    }

    /// The panel closed over his note: nothing is sent, and the no stands without one.
    func dropNote(_ outcome: Outcome) {
        outcome.isHeld = false
        outcome.card.note = ""
        guard outcome.stage == .undo, let ends = outcome.card.decision?.undoEnds, let time = outcome.card.undoTime
        else { return timeIsOver(outcome) }
        staysFor(time, outcome, ends)
    }

    /// A new ring. The box may keep the no longer than it runs.
    private func staysFor(_ time: Duration, _ outcome: Outcome, _ ends: ContinuousClock.Instant) {
        (outcome.from, outcome.most) = (.now, .now + time / .seconds(1))
        outcome.runs(until: ends)
    }

    /// Ends the access that an approval gave.
    func end(_ outcome: Outcome) {
        guard outcome.ended == nil, !outcome.isQuiet, case .decidedHere(let receipt) = outcome.card.phase, let grant = receipt.grant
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

    /// Asks the box to forget the answer. Its request comes back when the box did.
    func undo(_ outcome: Outcome) {
        guard outcome.stage == .undo, !outcome.isQuiet, outcomes.contains(where: { $0 === outcome }),
            let decision = outcome.card.decision
        else { return }
        Feel.now(.tick)
        let card = outcome.card
        (card.isTakingBack, card.askedBackAt) = (true, .now)
        withAnimation(changeByHand) { (outcome.stage, outcome.until) = (.takingBack, .distantFuture) }
        send {
            await decision.takeBack()
            self.update()
            guard outcome.stage == .takingBack else { return }
            // The box is away. The bar goes after a while, and the request is among those under way.
            if decision.takingBack == .waitingForBox {
                outcome.until = .now + self.pace.told / .seconds(1)
            } else if card.isTakingBack, card.isUnderWay {
                // The answer still stands, and nobody is asked to take it back.
                self.tookBack(card, .failed)
            }
        }
    }
}

// MARK: - What it says about the last answer

extension Answering {
    /// Its request waits again, because the answer came to nothing.
    func isBack(_ outcome: Outcome) -> Bool { cards.contains { $0 === outcome.card } }

    /// It leads to its request.
    func canShow(_ outcome: Outcome) -> Bool { !outcome.isQuiet && (isBack(outcome) || outcome.end == .failed) }

    /// The access of this yes can be ended from here.
    func canEnd(_ outcome: Outcome) -> Bool {
        guard outcome.verdict == .approve, outcome.stage == .sent, !outcome.isQuiet, !isBack(outcome), outcome.end != .failed,
            outcome.ended == nil, case .decidedHere(let receipt) = outcome.card.phase
        else { return false }
        return receipt.grant != nil
    }

    /// What became of an answer, in a few words.
    func text(_ outcome: Outcome, now: Date) -> String {
        let card = outcome.card, box = card.request?.box ?? "the box"
        if isBack(outcome) {
            if outcome.end == .back { return "It waits again" }
            switch card.phase {
            case .notDelivered(let verdict, _): return "Your \(verdict == .approve ? "yes" : "no") did not arrive"
            case .refusedByBox: return "\(box) refused your answer"
            default:
                return card.decision?.notice == .changed
                    ? "A request changed" : card.said != nil ? "Not denied" : "\(box) did not take your answer"
            }
        }
        if outcome.stage == .takingBack {
            return card.decision?.takingBack == .waitingForBox ? "Taking back… waiting for \(box)" : "Taking back…"
        }
        if let grant = outcome.ended {
            if outcome.isUnlisted { return Words.notEnded }
            let ending = session.grants.grants.first { $0.id == grant }?.ending
            return ending.map { Wording.ending($0, box: box, now: now).title } ?? "Ending…"
        }
        switch outcome.end {
        case .tooLate?: return "Too late. Already \(outcome.verdict == .approve ? "allowed" : "denied")."
        case .failed?: return "Could not take it back"
        case .back?, nil: break
        }
        guard card.isMine || card.stand == .open else {
            return Wording.outcome(card.phase, box: box, now: now)?.title ?? "Denied"
        }
        switch outcome.note {
        case .tooLate?: return "Denied. The note came too late."
        case .lost?: return "Denied. The note did not arrive."
        case .arrived?, nil: break
        }
        if case .waitingForBox = card.phase { return "Sent to \(box)" }
        if outcome.verdict == .deny { return outcome.note == nil ? "Denied" : "Denied, with a note" }
        let refused = card.drawn.map { $0.things($0.answer.refused).count } ?? 0
        return refused == 0 ? "Allowed" : "Allowed \(card.drawn?.answer.ticked ?? 0), refused \(refused)"
    }
}

extension Card {
    /// The box took this device's answer, or it is on its way there.
    var isMine: Bool {
        switch phase {
        case .decidedHere, .waitingForBox, .held: true
        default: false
        }
    }

    var receipt: DecisionReceipt? {
        switch phase {
        case .decidedHere(let receipt), .waitingForBox(let receipt, _), .held(let receipt): receipt
        default: nil
        }
    }

    /// Answered, and nobody has said yet what came of it.
    var isUnderWay: Bool {
        switch phase {
        case .working, .loading, .waitingForBox, .held, .notDelivered: true
        default: false
        }
    }

    /// How it ended, or where its answer is. `nil` while it can be decided.
    func news(_ now: Date) -> Message? {
        let box = request?.box ?? "the box"
        return isTakingBack ? Wording.takingBack(phase, box: box, now: now) : Wording.outcome(phase, box: box, now: now)
    }

    var wasApprovedHere: Bool { receipt?.decision == .approve }
}
