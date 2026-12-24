import ApprovalProtocol
import Foundation
import HubClient
import Testing

@testable import ApproverCore
@testable import ApproverUI

/// The deck without its views, on made-up requests. On a real session: `DeckOnTheHubTests`.
@MainActor
@Suite struct DeckTests {
    private static let fixtures = Fixtures.fixed
    private var fixtures: Fixtures { Self.fixtures }

    private func deck(
        _ requests: RequestModel..., undo: Duration? = .milliseconds(80), over: Duration = .seconds(60),
        safe: Duration = .zero, rest: Duration = .milliseconds(20), quiet: Duration = .zero, prompt: Duration = .seconds(60)
    ) -> (Deck, FixtureSession) {
        let session = FixtureSession(fixtures, pending: requests.map { $0.undoable(for: undo) })
        let deck = Deck(
            session: session,
            pace: .init(
                told: .seconds(60), rest: rest, quiet: quiet, prompt: prompt, over: over, safe: safe,
                hold: .milliseconds(30), done: .milliseconds(5), short: .milliseconds(5), look: .milliseconds(5)))
        deck.isShown = true
        return (deck, session)
    }

    private func decision(_ session: FixtureSession, _ request: RequestModel) -> FixtureDecision {
        session.decision(for: request.id) as! FixtureDecision
    }

    private func text(_ deck: Deck) -> String? { deck.outcome.map { deck.text($0, now: fixtures.now) } }

    private func until(_ what: String, at location: SourceLocation = #_sourceLocation, _ check: () -> Bool) async {
        // Counts turns and not seconds: the tests that draw hold the main thread for seconds at a time.
        for _ in 0..<2000 {
            if check() { return }
            try? await Task.sleep(for: .milliseconds(3))
        }
        Issue.record("waited in vain until \(what)", sourceLocation: location)
    }

    /// Everything that is under way comes to its end.
    private func settle() async { try? await Task.sleep(for: .milliseconds(60)) }

    /// `untilArmed`: holds the card at the far end until it says what letting go does.
    private func swipe(_ deck: Deck, _ dx: CGFloat, untilArmed: Bool = false, velocity: CGFloat = 0) async {
        for step in 1...6 { deck.drag(dx * CGFloat(step) / 6) }
        if untilArmed { await until("the hold is over") { deck.top?.armed != nil } }
        deck.letGo(velocity: velocity)
    }

    // MARK: Order

    @Test func aNewRequestNeverTakesThePlaceOfTheTopOne() async {
        let (deck, session) = deck(fixtures.wordRequest)
        #expect(deck.top?.id == fixtures.wordRequest.id)
        session.fixturePending.requests = [fixtures.strongRequest, fixtures.wordRequest, fixtures.advisoryRequest]
        await until("the new ones are there") { deck.count == 3 }
        #expect(deck.cards.map(\.id) == [fixtures.wordRequest, fixtures.strongRequest, fixtures.advisoryRequest].map(\.id))
        // Coming back is a new look: then the strong one is first.
        deck.appIsBack()
        #expect(deck.cards.map(\.id) == [fixtures.strongRequest, fixtures.wordRequest, fixtures.advisoryRequest].map(\.id))
    }

    @Test func whatThisDeviceMayNotDecideComesLast() {
        let (deck, _) = deck(fixtures.notDecidableRequest, fixtures.wordRequest)
        #expect(deck.cards.map(\.id) == [fixtures.wordRequest, fixtures.notDecidableRequest].map(\.id))
    }

    @Test func laterPutsItAtTheEndAndAnswersNothing() {
        let (deck, session) = deck(fixtures.strongRequest, fixtures.wordRequest, fixtures.advisoryRequest)
        deck.later()
        #expect(deck.cards.map(\.id) == [fixtures.wordRequest, fixtures.advisoryRequest, fixtures.strongRequest].map(\.id))
        deck.later()
        deck.later()
        #expect(deck.top?.id == fixtures.strongRequest.id && deck.count == 3)
        #expect(session.pending.requests.count == 3)
    }

    @Test func onlyTheTopOneCountsAsSeen() {
        let session = FixtureSession(fixtures, pending: [fixtures.strongRequest, fixtures.wordRequest])
        let deck = Deck(session: WatchedSession(session), pace: .init())
        func seen() -> [String] {
            deck.cards.filter { ($0.decision as? WatchedDecision)?.isOnScreen == true }.map(\.id)
        }
        // Nothing before the deck is on screen, and nothing under a page.
        #expect(seen().isEmpty)
        deck.isShown = true
        #expect(seen() == [fixtures.strongRequest.id])
        deck.later()
        #expect(seen() == [fixtures.wordRequest.id])
        deck.isShown = false
        #expect(seen().isEmpty)
    }

    // MARK: A yes

    @Test func aStrongOneWithoutTicksGoesNowhere() async {
        let (deck, session) = deck(fixtures.partialRequest)
        await swipe(deck, 400)
        deck.approve(isHeld: true)
        await settle()
        await until("it is back") { deck.top?.x == 0 }
        #expect(decision(session, fixtures.partialRequest).approvals.isEmpty)
        #expect(deck.top?.id == fixtures.partialRequest.id)
        #expect(deck.top?.strainedBy == .nothingAllowed)
    }

    /// What is refused on screen is what is handed back.
    @Test func allowingOneOfTwo() async throws {
        let (deck, session) = deck(fixtures.partialRequest, fixtures.wordRequest)
        let card = try #require(deck.top)
        deck.tick(0, of: card)
        #expect(Words.yes(card.drawn) == "Allow 1 of 2" && card.drawn?.answer.refused == [1])
        await swipe(deck, 200)
        await until("it is gone") { deck.top?.id == fixtures.wordRequest.id }
        #expect(decision(session, fixtures.partialRequest).approvals == [ApprovalOptions(refused: [1])])
        #expect(deck.outcome?.verdict == .approve)
    }

    @Test func aShortOrAQuickSwipeIsNoYes() async {
        let (deck, session) = deck(fixtures.wordRequest)
        await swipe(deck, Deck.yesAt - 5, velocity: 4000)
        await settle()
        #expect(decision(session, fixtures.wordRequest).approvals.isEmpty && deck.top?.x == 0)
    }

    /// While one Face ID still counts nothing stands between a touch and the signature.
    @Test func whileAFaceIsRememberedATapOrAFlickIsNoYes() async {
        let (deck, session) = deck(fixtures.wordRequest)
        session.fixturePresence.rememberedUntil = .now + 200
        #expect(!deck.willAsk)
        deck.approve(isHeld: false)
        await settle()
        // To the far end, and gone again before the hold is over.
        await swipe(deck, 300, velocity: 4000)
        await settle()
        #expect(decision(session, fixtures.wordRequest).approvals.isEmpty && deck.top?.motion == .resting)
        await swipe(deck, 300, untilArmed: true)
        await until("it is approved") { deck.cards.isEmpty }
        #expect(decision(session, fixtures.wordRequest).approvals.count == 1)
    }

    /// Nothing asked at the start of the swipe, and at its end nothing would ask: it was not held.
    @Test func aFaceRememberedUnderTheThumbAsksForTheHold() async {
        let (deck, session) = deck(fixtures.wordRequest)
        for step in 1...6 { deck.drag(200 * CGFloat(step) / 6) }
        #expect(deck.top?.armed == .approve)
        session.fixturePresence.rememberedUntil = .now + 200
        deck.letGo(velocity: 0)
        await settle()
        #expect(decision(session, fixtures.wordRequest).approvals.isEmpty)
    }

    @Test func theWideScopeAloneHasToBePicked() async throws {
        let (deck, session) = deck(fixtures.jobOnlyRequest)
        let card = try #require(deck.top)
        for position in fixtures.jobOnlyRequest.tickable { deck.tick(position, of: card) }
        #expect(card.blockOfYes(.live) == .scope)
        deck.pick(.job, of: card)
        await swipe(deck, 200)
        await until("it is approved") { deck.cards.isEmpty }
        #expect(decision(session, fixtures.jobOnlyRequest).approvals.map(\.scope) == [.job])
    }

    /// One run has its own end: a time picked before must not go along unseen.
    @Test func anotherScopeForgetsTheShorterTime() throws {
        let (deck, _) = deck(fixtures.jobRequest)
        let card = try #require(deck.top)
        deck.pick(.job, of: card)
        card.lifetime = .seconds(3600)
        deck.pick(.once, of: card)
        #expect(card.lifetime == nil && card.options.scope == .once)
    }

    @Test func aYesThatDidNotHappenBringsTheCardBackAndSaysWhy() async {
        for (notice, text) in [(DecisionNotice.presenceCancelled, "Not approved. You stopped it."), (.changed, nil)] {
            let session = FixtureSession(fixtures, pending: [fixtures.wordRequest])
            let deck = Deck(session: WatchedSession(session) { $0.notice = notice }, pace: .init(short: .milliseconds(5)))
            deck.isShown = true
            deck.approve(isHeld: false)
            await until("it is back") { deck.top?.motion == .resting }
            #expect(deck.top?.said == text && deck.outcomes.isEmpty)
        }
    }

    // MARK: A no

    @Test func aDenialIsSentOnTheSwipe() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        try #require(deck.top).note = "use the reader profile"
        await swipe(deck, -200)
        #expect(decision(session, fixtures.wordRequest).denials == ["use the reader profile"])
        #expect(deck.cards.isEmpty && text(deck) == "Denied, with a note")
        // The hub may still list it. It does not come back into the deck by itself.
        deck.update()
        #expect(deck.cards.isEmpty)
    }

    /// Of a no that nobody signed the card stays, and says so.
    @Test func aDenialThatWasNotSignedLeavesNothing() async throws {
        let (deck, session) = deck(fixtures.wordRequest)
        let decision = decision(session, fixtures.wordRequest)
        // Changed a moment ago, and the card does not show it yet.
        decision.request = fixtures.wordRequest.with(title: "another one")
        await swipe(deck, -200)
        #expect(decision.denials.isEmpty && deck.outcomes.isEmpty && deck.count == 1)
        #expect(deck.top?.said == "Not denied. Nothing was sent." && deck.top?.motion == .resting)
    }

    @Test func undoAfterANo() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60), rest: .seconds(60))
        await swipe(deck, -60, velocity: -2000)
        let outcome = try #require(deck.outcome)
        #expect(text(deck) == "Denied" && outcome.stage == .undo && deck.offersNote(outcome))
        #expect(abs(outcome.until.timeIntervalSince(outcome.from) - 60) < 1)
        decision(session, fixtures.wordRequest).undoEnds = .now
        await until("its time is over") { outcome.stage == .sent }
        // A finger that comes too late meets the bar, and not what is behind it.
        #expect(deck.outcome === outcome && text(deck) == "Denied" && !deck.offersNote(outcome) && !deck.canEnd(outcome))
        deck.undo(outcome)
        outcome.until = .now
        await until("the bar goes") { deck.outcomes.isEmpty }
        #expect(decision(session, fixtures.wordRequest).takeBacks == 0 && decision(session, fixtures.wordRequest).denials.count == 1)
    }

    /// Writing the reason stops the time, here and at the box.
    @Test func theTimeStandsStillWhileHeWrites() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(20))
        let decision = decision(session, fixtures.wordRequest)
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(deck.startNote(outcome) && !deck.startNote(outcome))
        #expect(decision.holds == [.seconds(120)])
        decision.undoEnds = .now
        await settle()
        #expect(decision.denials == [nil] && deck.outcome === outcome && outcome.stage == .undo)
        outcome.card.note = "ask for less"
        deck.endNote(outcome)
        await until("it is sent") { decision.denials == [nil, "ask for less"] }
        #expect(text(deck) == "Denied, with a note" && outcome.stage == .undo && !outcome.isHeld && !deck.offersNote(outcome))
        #expect(abs(outcome.until.timeIntervalSince(outcome.from) - 20) < 1, "a new ring, and not two minutes")
    }

    @Test func aNoteThatIsNotTakenIsSaid() async throws {
        for (box, said) in [(FixtureBox.isFaster, "Denied. The note came too late."), (.isRefused, "Denied. The note did not arrive.")] {
            let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
            await swipe(deck, -200)
            let outcome = try #require(deck.outcome)
            #expect(deck.startNote(outcome))
            decision(session, fixtures.wordRequest).box = box
            outcome.card.note = "ask for less"
            deck.endNote(outcome)
            await until("it is said") { text(deck) == said }
            // What did not arrive can be sent again as long as the first no can be taken back.
            #expect((outcome.stage == .undo) == (box == .isRefused) && deck.offersNote(outcome) == (box == .isRefused))
        }
    }

    /// The box was away when he sent it, and says a while later that the first no had counted.
    @Test func theNoteWasLostLongAfterTheBar() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        decision.box = .isAway
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(deck.startNote(outcome))
        outcome.card.note = "ask for less"
        deck.endNote(outcome)
        await until("it is sent") { !outcome.isHeld }
        decision.undoEnds = .now
        await until("the bar goes") { deck.outcomes.isEmpty }
        decision.phase = .decidedHere(
            DecisionReceipt(decision: .deny, at: fixtures.now, digest: fixtures.deniedReceipt.digest, grant: nil, noteIsLost: true))
        await until("he hears of it") { text(deck) == "Denied. The note came too late." }
        deck.outcome?.until = .now
        await until("the bar goes again") { deck.outcomes.isEmpty }
        deck.update()
        #expect(deck.outcomes.isEmpty, "once is enough")
    }

    /// Closed without a word: the no stands, and the box need not wait two minutes.
    @Test func noNoteAfterAll() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(deck.startNote(outcome))
        deck.endNote(outcome)
        await until("it is sent") { decision(session, fixtures.wordRequest).denials == [nil, nil] }
        #expect(text(deck) == "Denied" && deck.offersNote(outcome))
    }

    // MARK: Leaving the app

    @Test func leavingSendsNothing() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60))
        await swipe(deck, -200)
        await swipe(deck, 200)
        await until("both are answered") { deck.outcomes.count == 2 }
        #expect(deck.appLeaves() == nil)
        await settle()
        #expect(decision(session, fixtures.wordRequest).denials.count == 1)
        #expect(decision(session, fixtures.advisoryRequest).approvals.count == 1)
        // He is back within the six seconds.
        deck.appIsBack()
        #expect(deck.outcome?.stage == .undo)
    }

    /// What he did a moment ago still arrives.
    @Test func leavingWaitsForWhatIsOnItsWay() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        await swipe(deck, -200)
        decision.isSlow = true
        deck.undo(try #require(deck.outcome))
        let arrives = try #require(deck.appLeaves())
        decision.isSlow = false
        await arrives.value
        #expect(decision.phase == .open && deck.appLeaves() == nil)
    }

    @Test func leavingWithTheNoteOpenSendsNothing() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(deck.startNote(outcome))
        outcome.card.note = "half a sen"
        #expect(deck.appLeaves() == nil)
        await settle()
        #expect(decision(session, fixtures.wordRequest).denials == [nil])
    }

    // MARK: A yes

    @Test func undoAfterAYesThenEndIt() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60), quiet: .seconds(60))
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome)
        #expect(text(deck) == "Allowed" && outcome.stage == .undo && !deck.canEnd(outcome) && !deck.offersNote(outcome))
        decision(session, fixtures.wordRequest).count()
        // "End it" comes where "Undo" was: not at once, and nothing is pressed there before.
        await until("the ring is gone") { outcome.stage == .sent }
        #expect(outcome.isQuiet && !deck.canEnd(outcome))
        deck.end(outcome)
        #expect(outcome.ended == nil)
        outcome.quietUntil = .now
        await until("it can be ended") { deck.canEnd(outcome) }
        #expect(text(deck) == "Allowed" && decision(session, fixtures.wordRequest).approvals.count == 1)
        deck.end(outcome)
        #expect(outcome.ended != nil)
    }

    @Test func undoAfterAPartialYes() async throws {
        let (deck, session) = deck(fixtures.partialRequest, undo: .seconds(60))
        let card = try #require(deck.top), drawn = try #require(card.drawn)
        let first = try #require(drawn.own.first(where: drawn.request.tickable.contains))
        if !drawn.ticks.contains(first) { deck.tick(first, of: card) }
        let ticks = try #require(card.drawn?.ticks), answer = try #require(card.drawn?.answer)
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome), refused = card.drawn?.things(answer.refused).count ?? 0
        #expect(refused > 0 && text(deck) == "Allowed \(answer.ticked), refused \(refused)" && outcome.stage == .undo)
        deck.undo(outcome)
        await until("it is back") { deck.top === card }
        // As it was before, down to the ticks, and it was not asked again.
        #expect(card.drawn?.ticks == ticks && decision(session, fixtures.partialRequest).approvals.count == 1)
    }

    @Test func undoWhileTheBoxHasNotGotIt() async throws {
        for dx in [-200.0, 200] {
            let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
            decision(session, fixtures.wordRequest).box = .isAway
            await swipe(deck, dx)
            await until("it is answered") { deck.outcome != nil }
            #expect(text(deck) == "Sent to \(fixtures.wordRequest.box)" && deck.outcome?.stage == .undo && deck.underWay.count == 1)
        }
    }

    @Test func noUndoWithoutHoldMs() async throws {
        let (deck, _) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: nil)
        await swipe(deck, -200)
        let no = try #require(deck.outcome)
        #expect(text(deck) == "Denied" && no.stage == .sent && !deck.offersNote(no) && !deck.canEnd(no) && !deck.startNote(no))
        deck.undo(no)
        await swipe(deck, 200)
        await until("the yes is there") { deck.outcome?.verdict == .approve }
        let yes = try #require(deck.outcome)
        #expect(text(deck) == "Allowed" && yes.stage == .sent)
        await until("it can be ended") { deck.canEnd(yes) }
        deck.undo(yes)
        #expect(deck.cards.isEmpty)
    }

    // MARK: Taking back

    @Test func takenBackOnlyWhenApplied() async throws {
        for dx in [-200.0, 200] {
            let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60))
            let decision = decision(session, fixtures.wordRequest), card = try #require(deck.top)
            decision.isSlow = true
            await swipe(deck, dx)
            await until("it is answered") { deck.outcome != nil }
            let outcome = try #require(deck.outcome)
            deck.undo(outcome)
            // A second tap does nothing.
            deck.undo(outcome)
            await settle()
            #expect(decision.takeBacks == 1 && text(deck) == "Taking back…" && outcome.stage == .takingBack)
            #expect(deck.top?.id == fixtures.advisoryRequest.id && deck.count == 1, "not on its own guess")
            decision.isSlow = false
            await until("it is back") { deck.top === card }
            await until("it lies in its place") { card.x == 0 && deck.outcomes.isEmpty }
            #expect(deck.count == 2 && card.stand == .open && !card.isTakingBack && deck.underWay.isEmpty)
            // And it can be answered anew.
            await swipe(deck, -200)
            #expect(decision.denials.count == (dx < 0 ? 2 : 1))
        }
    }

    /// A note that was written after the no goes with it.
    @Test func aNoteIsNotLeftBehind() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(deck.startNote(outcome))
        outcome.card.note = "ask for less"
        deck.endNote(outcome)
        await until("the note is there") { decision(session, fixtures.wordRequest).denials.count == 2 }
        await until("it can be taken back") { !outcome.isHeld }
        deck.undo(outcome)
        await until("it is back") { deck.count == 1 }
        #expect(deck.top?.options.note == nil)
    }

    @Test func tooLateForAYesOffersEndIt() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60), quiet: .seconds(60))
        decision(session, fixtures.wordRequest).box = .isFaster
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome)
        deck.undo(outcome)
        await until("it is said") { text(deck) == "Too late. Already allowed." }
        #expect(deck.cards.isEmpty && !deck.canEnd(outcome), "not where he just pressed")
        outcome.quietUntil = .now
        await until("it can be ended") { deck.canEnd(outcome) }
        #expect(!deck.canShow(outcome))
    }

    @Test func tooLateForANo() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        decision(session, fixtures.wordRequest).box = .isFaster
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        deck.undo(outcome)
        await until("it is said") { text(deck) == "Too late. Already denied." }
        await settle()
        #expect(deck.cards.isEmpty && !deck.canEnd(outcome) && !deck.canShow(outcome) && !deck.offersNote(outcome))
    }

    @Test func takingBackWaitsForTheBox() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60), prompt: .milliseconds(1))
        let decision = decision(session, fixtures.wordRequest)
        decision.box = .isAway
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome), card = outcome.card
        deck.undo(outcome)
        await until("it is said") { text(deck) == "Taking back… waiting for \(fixtures.wordRequest.box)" }
        #expect(deck.underWay.map(\.id) == [card.id] && card.news(fixtures.now)?.title == "Taking back, waiting for \(fixtures.wordRequest.box)")
        // The bar goes after a while, and it is still among those under way.
        outcome.until = .now
        await until("the bar goes") { deck.outcomes.isEmpty }
        #expect(deck.underWay.count == 1 && deck.count == 1)
        decision.waitAgain()
        await until("it is back") { deck.count == 2 }
        // He is at another one by now, and that keeps its place.
        #expect(deck.top?.id == fixtures.advisoryRequest.id && text(deck) == "It waits again" && deck.underWay.isEmpty)
        #expect(deck.canShow(try #require(deck.outcome)))
    }

    /// It was in the list of those under way when the box said that it was too late.
    @Test func tooLateLongAfterTheBar() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        decision.box = .isAway
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome)
        deck.undo(outcome)
        await until("the box is away") { decision.takingBack == .waitingForBox }
        outcome.until = .now
        await until("the bar goes") { deck.outcomes.isEmpty }
        decision.count()
        await until("he hears of it") { text(deck) == "Too late. Already allowed." }
        #expect(deck.canEnd(try #require(deck.outcome)) && deck.underWay.isEmpty && deck.cards.isEmpty)
    }

    @Test func undoThatCouldNotBeSent() async throws {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        decision.box = .isRefused
        await swipe(deck, 200)
        await until("it is answered") { deck.outcome != nil }
        let outcome = try #require(deck.outcome)
        deck.undo(outcome)
        await until("it is said") { text(deck) == "Could not take it back" }
        #expect(deck.cards.isEmpty && !deck.canEnd(outcome))
        await until("it leads to its request") { deck.canShow(outcome) }
        deck.show(outcome.card.id)
        // It says what the hub says of it, and nothing about it can be decided.
        #expect(deck.top?.news(fixtures.now)?.title == "Approved, not final yet" && deck.top?.stand == .waitingForBox)
        decision.count()
        await until("it counts") { deck.top?.news(fixtures.now)?.title == "Approved" }
    }

    // MARK: Nothing hits the wrong one

    /// The bar of the last answer stands where the one before it stood.
    @Test func anUndoMeantForTheOneBefore() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60), quiet: .seconds(60))
        await swipe(deck, -200)
        await swipe(deck, -200)
        let outcome = try #require(deck.outcome)
        #expect(outcome.card.id == fixtures.advisoryRequest.id)
        deck.undo(outcome)
        #expect(!deck.startNote(outcome) && decision(session, fixtures.advisoryRequest).holds.isEmpty)
        #expect(decision(session, fixtures.advisoryRequest).takeBacks == 0 && outcome.stage == .undo)
        outcome.quietUntil = .now
        await until("a moment later it can") { !outcome.isQuiet }
        deck.undo(outcome)
        await until("it is back") { deck.top?.id == fixtures.advisoryRequest.id }
        #expect(decision(session, fixtures.wordRequest).takeBacks == 0)
    }

    /// He is pulling at the next one when the card comes back.
    @Test func whatComesBackLeavesTheThumbItsCard() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        decision.isSlow = true
        await swipe(deck, -200)
        deck.undo(try #require(deck.outcome))
        deck.drag(-140)
        decision.isSlow = false
        await until("it is back") { deck.count == 2 }
        #expect(deck.top?.id == fixtures.advisoryRequest.id && deck.top?.armed == .deny)
        deck.letGo(velocity: 0)
        #expect(self.decision(session, fixtures.advisoryRequest).denials.count == 1 && decision.denials.count == 1)
    }

    /// A tap on its way to the card that was there does not answer the one that came back.
    @Test func aTapRightAfterItCameBack() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60), safe: .seconds(60))
        let decision = decision(session, fixtures.wordRequest)
        await swipe(deck, -200)
        deck.undo(try #require(deck.outcome))
        await until("it is back") { deck.top?.id == fixtures.wordRequest.id }
        deck.deny()
        deck.approve(isHeld: true)
        await swipe(deck, -200)
        #expect(decision.denials.count == 1 && decision.approvals.isEmpty && deck.count == 2)
    }

    /// The hub's list is asked for by itself, so it may be older than what the request says.
    @Test func itIsBackBeforeTheListKnows() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60))
        await swipe(deck, -200)
        session.fixturePending.requests.removeAll { $0.id == fixtures.wordRequest.id }
        await settle()
        deck.undo(try #require(deck.outcome))
        await until("it is back") { deck.count == 2 }
        deck.update()
        #expect(deck.top?.id == fixtures.wordRequest.id && deck.top?.isAhead == true)
        session.fixturePending.requests.append(fixtures.wordRequest.undoable(for: .seconds(60)))
        await until("the list has it") { deck.top?.isAhead == false }
        #expect(deck.count == 2)
    }

    // MARK: What cannot be allowed

    @Test func aRequestThatCannotBeCheckedOnlyGoesLeft() async {
        for request in [fixtures.unverifiedRequest, fixtures.unreadableRequest, fixtures.unknownKindRequest] {
            let (deck, session) = deck(request)
            #expect(deck.top?.blockOfYes(.live) == .denyOnly)
            await swipe(deck, 300)
            deck.approve(isHeld: true)
            await settle()
            #expect(decision(session, request).approvals.isEmpty && deck.count == 1)
            await swipe(deck, -200)
            #expect(decision(session, request).denials.count == 1)
        }
    }

    @Test func whatAnotherDeviceDecidesGoesNowhere() async {
        let (deck, session) = deck(fixtures.notDecidableRequest)
        for dx in [300.0, -300] { await swipe(deck, dx, velocity: dx * 10) }
        deck.deny()
        deck.approve(isHeld: true)
        await settle()
        #expect(decision(session, fixtures.notDecidableRequest).approvals.isEmpty)
        #expect(decision(session, fixtures.notDecidableRequest).denials.isEmpty && deck.count == 1)
    }

    @Test func withoutTheMacNothingIsAnswered() async throws {
        let (deck, session) = deck(fixtures.wordRequest)
        session.connection = .unavailable(.hubMachineSilent, since: nil)
        decision(session, fixtures.wordRequest).isConnected = false
        #expect(deck.top?.blockOfYes(session.connection) == .notConnected)
        #expect(deck.top?.blockOfNo(session.connection) == .notConnected)
        await swipe(deck, -300, velocity: -3000)
        deck.deny()
        await settle()
        #expect(deck.outcomes.isEmpty && deck.count == 1)
    }

    // MARK: What happens elsewhere

    /// The swipe that was meant for this request does not hit the next one.
    @Test func decidedElsewhereUnderTheThumb() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest)
        deck.drag(-100)
        let phase = DecisionPhase.decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false)
        decision(session, fixtures.wordRequest).phase = phase
        session.fixturePending.requests = [fixtures.advisoryRequest]
        await until("the card is taken from the thumb") { deck.top?.x == 0 }
        deck.drag(-260)
        deck.letGo(velocity: -3000)
        await settle()
        // It says how it ended. He pulled at it, so he puts it away himself.
        #expect(deck.top?.id == fixtures.wordRequest.id && deck.top?.stand == .over && deck.count == 1)
        #expect(deck.outcomes.isEmpty && deck.top?.x == 0)
        await swipe(deck, 200)
        #expect(deck.top?.id == fixtures.advisoryRequest.id)
        #expect(decision(session, fixtures.advisoryRequest).approvals.isEmpty)
        #expect(decision(session, fixtures.advisoryRequest).denials.isEmpty)
    }

    private func somebodyElseAnswers(_ session: FixtureSession, _ request: RequestModel) {
        decision(session, request).phase = .decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false)
        session.fixturePending.requests.removeAll { $0.id == request.id }
    }

    /// And what he does at that moment was meant for the card that went.
    @Test func whatSomebodyElseAnsweredGoesByItself() async throws {
        let (deck, session) = deck(
            fixtures.wordRequest, fixtures.advisoryRequest, fixtures.strongRequest, over: .milliseconds(100), safe: .seconds(60))
        #expect(deck.top?.goes == nil)
        somebodyElseAnswers(session, fixtures.wordRequest)
        await until("it says that it goes") { deck.top?.goes != nil }
        #expect(deck.top?.id == fixtures.wordRequest.id && deck.top?.stand == .over)
        await until("it is gone") { deck.top?.id != fixtures.wordRequest.id }
        let next = try #require(deck.top?.id)
        deck.deny()
        deck.later()
        deck.approve(isHeld: true)
        await swipe(deck, -300, velocity: -3000)
        await swipe(deck, 300)
        await settle()
        #expect(deck.top?.id == next && deck.top?.motion == .resting && deck.outcomes.isEmpty)
        for request in [fixtures.advisoryRequest, fixtures.strongRequest] {
            #expect(decision(session, request).approvals.isEmpty && decision(session, request).denials.isEmpty)
        }
    }

    @Test func aMomentAfterACardWentTheNextOneCanBeAnswered() async {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, over: .milliseconds(5))
        somebodyElseAnswers(session, fixtures.wordRequest)
        await until("it is gone") { deck.top?.id == fixtures.advisoryRequest.id }
        await swipe(deck, -200)
        #expect(deck.outcome?.stage == .undo && deck.cards.isEmpty)
    }

    /// While he reads it, or is on another page, or listens to it.
    @Test func aCardHeReadsStays() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, over: .milliseconds(200))
        deck.isAssisted = true
        somebodyElseAnswers(session, fixtures.wordRequest)
        await until("it is over") { deck.top?.stand == .over }
        #expect(deck.top?.goes == nil)
        deck.isShown = false
        deck.isAssisted = false
        #expect(deck.top?.goes == nil)
        deck.isShown = true
        #expect(deck.top?.goes != nil)
        deck.reads(try #require(deck.top))
        #expect(deck.top?.goes == nil && deck.top?.stays == true)
        try await Task.sleep(for: .milliseconds(400))
        #expect(deck.top?.id == fixtures.wordRequest.id)
        deck.putAway()
        #expect(deck.top?.id == fixtures.advisoryRequest.id)
    }

    /// The box refused his own answer: he has to hear that, however long it takes.
    @Test func whatHisOwnAnswerCameToStays() async {
        let (deck, session) = deck(fixtures.wordRequest, over: .milliseconds(5))
        decision(session, fixtures.wordRequest).phase = .refusedByBox(fixtures.boxRefusal)
        await until("it is over") { deck.top?.stand == .over }
        await settle()
        #expect(deck.top?.id == fixtures.wordRequest.id && deck.top?.goes == nil)
    }

    @Test func otherBytesUnderTheThumb() async throws {
        let (deck, session) = deck(fixtures.wordRequest)
        let card = try #require(deck.top)
        (card.note, card.lifetime) = ("ok", .seconds(3600))
        for step in 1...6 { deck.drag(200 * CGFloat(step) / 6) }
        #expect(card.armed == .approve)
        let decision = decision(session, fixtures.wordRequest)
        decision.request = fixtures.wordRequest.with(title: "another")
        decision.revision += 1
        await until("the card is back") { card.x == 0 }
        deck.letGo(velocity: 0)
        await settle()
        #expect(card.note.isEmpty && card.lifetime == nil && card.renewals == 1)
        #expect(decision.approvals.isEmpty && card.request?.content?.title == "another")
    }

    @Test func behindTheTopOneWhatIsOverGoesSilently() async {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, fixtures.strongRequest)
        #expect(deck.top?.id == fixtures.wordRequest.id)
        decision(session, fixtures.advisoryRequest).phase = .expired
        await until("it is gone") { deck.cards.count == 2 }
        // Also when the hub's list is slower.
        deck.update()
        #expect(deck.cards.map(\.id) == [fixtures.wordRequest, fixtures.strongRequest].map(\.id))
    }

    /// The request was changed while the denial could be taken back: that was for other bytes.
    @Test func aDenialOfOtherBytesComesBack() async {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        await swipe(deck, -200)
        let decision = decision(session, fixtures.wordRequest)
        decision.waitAgain()
        decision.notice = .changed
        decision.revision += 1
        await until("the card is back") { deck.count == 1 }
        #expect(deck.outcomes.isEmpty && deck.top?.id == fixtures.wordRequest.id)
    }

    @Test func aDenialThatDidNotArriveComesBackBehindTheTopOne() async throws {
        let (deck, session) = deck(fixtures.wordRequest, fixtures.advisoryRequest, undo: .seconds(60))
        await swipe(deck, -200)
        // As the core does: signed, and nobody took it.
        let decision = decision(session, fixtures.wordRequest)
        decision.phase = .notDelivered(.deny, .hubMachineSilent)
        await until("it is back") { deck.count == 2 }
        #expect(deck.top?.id == fixtures.advisoryRequest.id)
        #expect(deck.outcome?.card.id == fixtures.wordRequest.id)
        deck.show(fixtures.wordRequest.id)
        #expect(deck.top?.stand == .notDelivered(.deny) && deck.outcomes.isEmpty)
        // It is signed: neither side does anything but "Send again".
        await swipe(deck, 300)
        #expect(deck.top?.id == fixtures.wordRequest.id)
        deck.sendAgain()
        await until("it is answered") { deck.top?.id == fixtures.advisoryRequest.id }
        #expect(deck.outcome?.stage == .undo, "now it can be taken back like every other")
    }

    @Test func theBoxRefusesLater() async throws {
        let (deck, session) = deck(fixtures.wordRequest)
        let decision = decision(session, fixtures.wordRequest)
        await swipe(deck, 200)
        await until("it is approved") { deck.cards.isEmpty }
        decision.phase = .waitingForBox(fixtures.approvedReceipt, boxLastSeen: nil)
        await until("it is under way") { deck.underWay.count == 1 }
        #expect(deck.count == 0)
        decision.phase = .refusedByBox(fixtures.boxRefusal)
        await until("he hears of it") { deck.top?.id == fixtures.wordRequest.id }
        #expect(deck.top?.stand == .over)
        deck.putAway()
        #expect(deck.cards.isEmpty)
    }

    // MARK: Links

    @Test func aLinkBringsItsCardToTheTop() {
        let (deck, _) = deck(fixtures.strongRequest, fixtures.wordRequest, fixtures.advisoryRequest)
        let navigation = PhoneNavigation()
        navigation.open([.settings])
        navigation.follow(.request(id: fixtures.advisoryRequest.id), deck)
        #expect(deck.top?.id == fixtures.advisoryRequest.id && deck.count == 3 && navigation.showsDeck)
        navigation.open()
        navigation.follow(.pending, deck)
        #expect(navigation.showsDeck && deck.top?.id == fixtures.advisoryRequest.id)
        navigation.follow(.alreadyPaired, deck)
        #expect(navigation.showsAlreadyPaired)
    }

    @Test func aLinkToARequestThatIsOverSaysSo() {
        let (deck, session) = deck(fixtures.wordRequest)
        deck.show("ar_gone")
        #expect(deck.top?.id == "ar_gone" && deck.top?.stand == .over && deck.top?.phase == .notFound)
        deck.putAway()
        #expect(deck.top?.id == fixtures.wordRequest.id)
        #expect(decision(session, fixtures.wordRequest).denials.isEmpty)
    }

    /// iOS hands over the tap on a notification before it says that the app is in front.
    @Test func whatWasOpenedOnTheWayBackStaysOnTop() {
        let (deck, _) = deck(fixtures.strongRequest, fixtures.wordRequest)
        // Started by the tap, and then back from the Home Screen.
        for _ in 1...2 {
            deck.show(fixtures.wordRequest.id)
            deck.appIsBack()
            #expect(deck.cards.map(\.id) == [fixtures.wordRequest, fixtures.strongRequest].map(\.id))
            _ = deck.appLeaves()
        }
        // Also when it was on top already, and when it is over: then it says so.
        deck.show("ar_gone")
        deck.appIsBack()
        #expect(deck.top?.id == "ar_gone" && deck.top?.stand == .over)
        // The next look is a new one.
        _ = deck.appLeaves()
        deck.appIsBack()
        #expect(deck.cards.map(\.id) == [fixtures.strongRequest, fixtures.wordRequest].map(\.id))
    }

    /// He asked for it, so it does not go by itself.
    @Test func aLinkToWhatSomebodyElseAnsweredStays() async {
        let (deck, session) = deck(fixtures.wordRequest, over: .milliseconds(5))
        decision(session, fixtures.advisoryRequest).phase = .decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false)
        deck.show(fixtures.advisoryRequest.id)
        await settle()
        #expect(deck.top?.id == fixtures.advisoryRequest.id && deck.top?.stand == .over && deck.top?.goes == nil)
    }

    @Test func unpairedTheDeckIsEmpty() async {
        let (deck, session) = deck(fixtures.wordRequest, undo: .seconds(60))
        await swipe(deck, -200)
        session.phase = .unpaired(.unpairedHere)
        await until("nothing is left") { deck.cards.isEmpty && deck.outcomes.isEmpty }
        #expect(decision(session, fixtures.wordRequest).takeBacks == 0)
    }
}

extension RequestModel {
    /// Other signed bytes with the same id.
    fileprivate func with(title: String) -> RequestModel {
        let old = content!
        return RequestModel(
            id: id, box: box, boxIsEnforced: boxIsEnforced,
            content: RequestContent(
                title: title, kind: old.kind, tier: old.tier, severity: old.severity, requester: old.requester,
                explanation: old.explanation, capabilities: old.capabilities, risks: old.risks, grant: old.grant,
                createdAt: old.createdAt, expiresAt: old.expiresAt),
            failure: nil, isSupported: isSupported, decidability: decidability, shorterLifetimes: shorterLifetimes,
            lastRefusal: lastRefusal, rawJSON: rawJSON, digest: digest + "0", boxKeyFingerprint: boxKeyFingerprint)
    }
}

/// Tells which requests count as on screen, and can refuse a yes.
@MainActor
@Observable
final class WatchedDecision: DecisionProviding {
    private let inner: FixtureDecision
    private(set) var isOnScreen = false
    private let instead: ((FixtureDecision) -> Void)?
    init(_ inner: FixtureDecision, _ instead: ((FixtureDecision) -> Void)? = nil) { (self.inner, self.instead) = (inner, instead) }

    var requestID: String { inner.requestID }
    var request: RequestModel? { inner.request }
    var phase: DecisionPhase { inner.phase }
    var notice: DecisionNotice? { inner.notice }
    var revision: Int { inner.revision }
    var confirmed: Set<Int> { inner.confirmed }
    var answer: ApprovalAnswer { inner.answer }
    var scope: GrantScope? { inner.scope }
    var readiness: ApprovalReadiness { inner.readiness }
    var isSending: Bool { inner.isSending }
    var undoEnds: ContinuousClock.Instant? { inner.undoEnds }
    var takingBack: TakingBack? { inner.takingBack }
    func takeBack() async { await inner.takeBack() }
    func hold(for duration: Duration) async { await inner.hold(for: duration) }
    func denyAgain(note: String?) async -> SecondDenial { await inner.denyAgain(note: note) }
    func setOnScreen(_ isOnScreen: Bool) { self.isOnScreen = isOnScreen }
    func confirm(_ capability: Int, _ isConfirmed: Bool, of shown: RequestModel) { inner.confirm(capability, isConfirmed, of: shown) }
    func pick(_ scope: GrantScope, of shown: RequestModel) { inner.pick(scope, of: shown) }
    func reload() async {}
    func approve(_ shown: RequestModel, _ options: ApprovalOptions) async {
        if let instead { instead(inner) } else { await inner.approve(shown, options) }
    }
    func deny(_ shown: RequestModel, note: String?) async { await inner.deny(shown, note: note) }
    func sendAgain() async { await inner.sendAgain() }
    func dismissNotice() { inner.dismissNotice() }
}

@MainActor
@Observable
final class WatchedSession: SessionProviding {
    private let inner: FixtureSession
    private let instead: ((FixtureDecision) -> Void)?
    @ObservationIgnored private var made: [String: WatchedDecision] = [:]
    init(_ inner: FixtureSession, _ instead: ((FixtureDecision) -> Void)? = nil) { (self.inner, self.instead) = (inner, instead) }

    func decision(for requestID: String) -> any DecisionProviding {
        if let known = made[requestID] { return known }
        let decision = WatchedDecision(inner.decision(for: requestID) as! FixtureDecision, instead)
        made[requestID] = decision
        return decision
    }
    var phase: SessionPhase { inner.phase }
    var connection: Connection { inner.connection }
    var mustPairAgainToApprove: Bool { inner.mustPairAgainToApprove }
    var phoneAccess: PhoneAccess { inner.phoneAccess }
    var menuBar: MenuBarState { inner.menuBar }
    var badge: Int { inner.badge }
    var pairing: any PairingProviding { inner.pairing }
    var pending: any PendingProviding { inner.pending }
    var grants: any GrantsProviding { inner.grants }
    var activity: any ActivityProviding { inner.activity }
    var roster: any RosterProviding { inner.roster }
    var notifications: any NotificationsProviding { inner.notifications }
    var push: any PushProviding { inner.push }
    var presence: any PresenceProviding { inner.presence }
    func start() async {}
    func setForeground(_ isForeground: Bool) {}
    func reconnect() async {}
    func open(_ url: URL) async -> LaunchRoute? { nil }
    func refreshInBackground() async -> Bool { true }
    func backgroundWait() async -> URLRequest? { nil }
    func forgetPairing() async {}
    func unpair() async {}
}
