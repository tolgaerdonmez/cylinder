import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore
@testable import ApproverUI

extension CoreTests {
    /// The iPhone's deck on a real session: what a swipe signs, and what becomes of it.
    @MainActor
    @Suite struct DeckOnTheHubTests {
        private func deck(_ rig: Rig) async -> Deck {
            let deck = Deck(
                session: rig.session,
                pace: .init(
                    told: .seconds(1), over: .seconds(60), hold: .milliseconds(30), done: .milliseconds(5),
                    short: .milliseconds(5), look: .milliseconds(5)))
            deck.isShown = true
            await until("the deck is dealt") { deck.count == rig.session.pending.requests.count }
            return deck
        }

        private func ready(_ card: Card) async {
            await until("the first second is over") { card.decision?.readiness != .settling }
        }

        private func swipe(_ deck: Deck, _ dx: CGFloat) {
            for step in 1...6 { deck.drag(dx * CGFloat(step) / 6) }
            deck.letGo(velocity: 0)
        }

        /// The first second counts from the moment a card is on top.
        @Test func aSwipeRightAfterTheLastOneIsTooSoon() async throws {
            let rig = try await Rig.live(.twoPending)
            let deck = await deck(rig)
            await ready(try #require(deck.top))
            deck.later()
            #expect(deck.top?.blockOfYes(rig.session.connection) == .tooSoon)
            swipe(deck, 400)
            #expect(deck.top?.motion == .resting)
            #expect(await rig.decisions.isEmpty)
        }

        /// A notification starts the app: the link is there before the pairing is read and long before the list.
        @Test func aLinkStartsTheApp() async throws {
            let rig = try await Rig.live(.twoPending)
            await until("both are listed") { rig.session.pending.requests.count == 2 }
            // Not the one that would be on top by itself.
            let id = try #require(rig.session.pending.requests.last?.id)
            rig.session = rig.newSession()
            let session = rig.session, navigation = PhoneNavigation()
            session.setForeground(true)
            let deck = Deck(session: session)
            deck.isShown = true
            navigation.showsPages = true
            #expect(session.phase == .starting && deck.cards.isEmpty)
            let starts = Task { await session.start() }
            let route = await session.open(try #require(URL(string: "cylinder-approver://request/\(id)")))
            navigation.follow(try #require(route), deck)
            await starts.value
            #expect(deck.top?.id == id && !navigation.showsPages)
            await until("the list is there") { deck.cards.count == 2 && deck.top?.content != nil }
            await ready(try #require(deck.top))
            #expect(deck.top?.id == id && deck.top?.stand == .open)
            #expect(await rig.decisions.isEmpty)
        }

        @Test func oneOfTwoIsWhatIsSigned() async throws {
            let rig = try await Rig.live(.inPart)
            let deck = await deck(rig)
            func strong() -> Card? { deck.cards.first { $0.request?.isDangerous == true && $0.request?.partial != nil } }
            await until("the hub said that it takes parts") { strong() != nil }
            let card = try #require(strong())
            deck.show(card.id)
            await ready(card)
            let drawn = try #require(card.drawn), content = try #require(card.content)
            #expect(card.blockOfYes(.live) == .nothingAllowed)
            let first = try #require(drawn.request.tickable.sorted().first { content.capabilities[$0].verdict != .auto })
            deck.tick(first, of: card)
            await ready(card)
            let answer = try #require(card.drawn?.answer)
            #expect(answer.allowed.contains(first) && !answer.refused.isEmpty)
            swipe(deck, 200)
            await until("it is over") { deck.top !== card }
            let decisions = await rig.decisions
            #expect(decisions.count == 1 && rig.prompts.reasons.count == 1)
            let constraints = decisions.first?.fields["constraints"] as? [String: Any]
            let signed = try #require(constraints?["capabilities"] as? [String])
            #expect(Set(signed) == Set(answer.allowed.map { content.capabilities[$0].capability }))
            #expect(card.wasApprovedHere && card.receipt?.refused.count == answer.refused.count)
            // And what the deck says afterwards is what was signed, not the ticks it started with.
            await until("the box has it") { if case .decidedHere = card.phase { true } else { false } }
            deck.update()
            #expect(card.drawn?.answer == answer)
        }

        /// Whatever a request says about itself: strong ones wait for ticks, and what does not verify shows
        /// nothing of itself and has no yes.
        @Test func misleadingRequests() async throws {
            for scene in [FakeScene.hostile, .forgedRequest] {
                let rig = try await Rig.live(scene)
                let deck = await deck(rig)
                #expect(!deck.cards.isEmpty)
                for id in deck.cards.map(\.id) {
                    deck.show(id)
                    let card = try #require(deck.top), request = try #require(card.request)
                    await ready(card)
                    if request.failure != nil || !request.isSupported {
                        #expect(card.blockOfYes(.live) == .denyOnly)
                        #expect(request.failure == nil || card.content == nil)
                    } else if request.isDangerous {
                        #expect(card.blockOfYes(.live) != nil, "\(request.content?.title ?? "")")
                    } else {
                        continue
                    }
                    swipe(deck, 400)
                    deck.approve(isHeld: true)
                    #expect(card.motion == .resting)
                }
                #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
            }
        }

        /// The app is left right after the swipe: the denial is on its way, also when the session is in the
        /// background a moment later. Nothing is sent for leaving.
        @Test func aDenialGoesOutWhenTheAppIsLeft() async throws {
            let rig = try await Rig.live(.twoPending)
            let deck = await deck(rig)
            let card = try #require(deck.top)
            card.note = "not now"
            swipe(deck, -200)
            let sending = try #require(deck.appLeaves())
            rig.session.setForeground(false)
            await sending.value
            let decisions = await rig.decisions
            #expect(decisions.count == 1 && decisions.first?.fields["decision"] as? String == "deny")
            #expect(decisions.first?.fields["note"] as? String == "not now")
            #expect(rig.prompts.reasons.isEmpty && deck.appLeaves() == nil)
            #expect(await rig.hub.receivedCommands.isEmpty)
        }

        /// The app is left right after approving a held request (while the signed approval is in flight): the
        /// approval still arrives, nothing is sent for leaving, and it becomes final at the box after the hold
        /// without the app.
        @Test func anApprovalGoesOutWhenTheAppIsLeftAndCounts() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.docsTypo, holdMs: 6000)
            _ = try await rig.hub.addRequest(request)
            let deck = await deck(rig)
            await until("it is there") { deck.count == 1 }
            let card = try #require(deck.top)
            await ready(card)
            let gate = AsyncStream.makeStream(of: Void.self)
            rig.wire.handle { (call, _) async throws(TransportError) in
                if call.path.hasSuffix("/decision") { for await _ in gate.stream { break } }
                return nil
            }
            swipe(deck, 200)
            await until("it is signed and on its way") { rig.wire.calls.contains { $0.hasSuffix("/decision") } }
            let sending = try #require(deck.appLeaves())
            rig.session.setForeground(false)
            gate.continuation.yield()
            await sending.value
            let decisions = await rig.decisions
            #expect(decisions.count == 1 && decisions.first?.fields["decision"] as? String == "approve")
            #expect(rig.prompts.reasons.count == 1 && deck.appLeaves() == nil)
            #expect(await rig.hub.receivedCommands.isEmpty)
            await rig.advance(by: .seconds(7))
            rig.session.setForeground(true)
            await until("it counts") {
                if case .decidedHere = card.phase { true } else { false }
            }
        }

        @Test func withoutTheMacADenialIsNotLostSilently() async throws {
            let rig = try await Rig.live(.twoPending)
            let deck = await deck(rig)
            let card = try #require(deck.top)
            rig.wire.handle { (call, _) async throws(TransportError) in
                if call.path.hasSuffix("/decision") { throw .timedOut }
                return nil
            }
            swipe(deck, -200)
            #expect(deck.outcome != nil && !deck.cards.contains { $0 === card })
            await until("the card is back") { deck.cards.contains { $0 === card } }
            #expect(card.stand == .notDelivered(.deny) && deck.top !== card)
            rig.wire.handle(nil)
            deck.show(card.id)
            deck.sendAgain()
            await until("it is denied") { card.isMine }
            await until("it can be taken back") { deck.outcome?.stage == .undo }
            #expect(await rig.decisions.count == 1)
        }

        /// The orchestrator was faster than the swipe.
        @Test func anOrchestratorWasFaster() async throws {
            let rig = try await Rig.live(.orchestratorFirst)
            let deck = await deck(rig)
            deck.show(try rig.id(titled: "github-worker on acme/docs"))
            let card = try #require(deck.top)
            swipe(deck, -200)
            await until("the bar says so") { deck.outcome?.stage == .sent && card.stand == .over }
            #expect(deck.outcome.map { deck.text($0, now: .now) } == "Your orchestrator denied this")
            await until("the bar goes") { deck.outcomes.isEmpty }
        }

        /// What the hub can do is known a moment later than the list. That changes nothing about what he answers.
        @Test func aSwipeBeforeTheCardKnowsOfUndo() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.docsTypo, holdMs: 6000))
            let shown = try #require(flow.request).undoable(for: nil)
            await flow.deny(shown, note: nil)
            #expect(await rig.decisions.count == 1 && flow.notice == nil && flow.undoEnds != nil)
        }

        /// The app starts, and he answers before it has heard from its hub what that can do.
        @Test func theRingComesWhenTheHubSaysWhatItCan() async throws {
            let rig = try await Rig.live(.quiet)
            _ = try await rig.hub.addRequest(rig.request(.docsTypo, holdMs: 6000))
            await until("it is listed") { rig.session.pending.requests.count == 1 }
            let gate = AsyncStream.makeStream(of: Void.self)
            rig.wire.handle { (call, _) async throws(TransportError) in
                if call.path == "/v1/info" { for await _ in gate.stream { break } }
                return nil
            }
            rig.session = rig.newSession()
            let deck = Deck(session: rig.session, pace: .init(told: .seconds(60), rest: .seconds(60)))
            deck.isShown = true
            Task { await rig.session.start() }
            rig.session.setForeground(true)
            await until("it is there") { deck.top?.stand == .open && deck.top?.blockOfNo(rig.session.connection) == nil }
            #expect(deck.top?.undoTime == nil, "or this tests nothing")
            swipe(deck, -200)
            #expect(deck.outcome?.stage == .sent)
            gate.continuation.finish()
            await until("the ring is there") { deck.outcome?.stage == .undo }
            let outcome = try #require(deck.outcome)
            #expect(outcome.until.timeIntervalSince(outcome.from) < 7)
        }

        /// Undo on a real session: the card is back only after the box took the answer back, and the hub's list
        /// has it again.
        @Test func takenBackOnTheHub() async throws {
            for dx in [-200.0, 200] {
                let rig = try await Rig.live(.quiet)
                // Use the maximum contract hold window so slow CI scheduling cannot expire the real wall-clock
                // hold between the swipe and invoking undo.
                _ = try await rig.hub.addRequest(rig.request(.docsTypo, holdMs: ApprovalRequest.holdRange.upperBound))
                let deck = await deck(rig)
                await until("it is there") { deck.count == 1 }
                let card = try #require(deck.top)
                await ready(card)
                swipe(deck, dx)
                await until("it is held") { if case .held = card.phase { deck.outcome != nil } else { false } }
                await until("it left the list") { rig.session.pending.requests.isEmpty }
                let outcome = try #require(deck.outcome)
                await until("undo is possible") { outcome.stage == .undo && !outcome.isQuiet }
                try #require(
                    outcome.stage == .undo && !outcome.isQuiet,
                    "dx=\(dx) stage=\(outcome.stage) quiet=\(outcome.isQuiet) phase=\(card.phase) undoEnds=\(String(describing: card.decision?.undoEnds))")
                deck.undo(outcome)
                #expect(!deck.cards.contains { $0 === card })
                await until("it is back") { deck.top === card && card.isListed }
                #expect(deck.outcomes.isEmpty && card.stand == .open)
                #expect(rig.prompts.reasons.count == (dx > 0 ? 1 : 0))
                #expect(await rig.hub.receivedCommands.count == 1)
                await rig.advance(by: .seconds(35))
                try await Task.sleep(for: .milliseconds(60))
                #expect(card.stand == .open && deck.count == 1, "it stays there, and nothing was given")
            }
        }

        @Test func theBoxRefusesWhatWasSent() async throws {
            let rig = try await Rig.live(.submittedThenRefused)
            let deck = await deck(rig)
            let card = try #require(deck.cards.first { $0.request?.isDangerous == false })
            deck.show(card.id)
            await ready(card)
            swipe(deck, 200)
            await until("the box refused, and he hears of it") {
                deck.cards.contains { $0 === card } && card.motion == .resting && card.decision?.isSending == false
                    && (card.request?.lastRefusal != nil || card.stand == .over)
            }
            #expect(await rig.decisions.count == 1)
        }

        /// One Face ID, then a tap that does nothing and a hold that approves.
        @Test func whileAFaceIsRemembered() async throws {
            let rig = try await Rig.live(.quiet, lockWatch: PlayedLock())
            for sample in [SampleRequest.docsTypo, .readPulls] { _ = try await rig.hub.addRequest(rig.request(sample)) }
            let deck = await deck(rig)
            await until("both are there") { deck.count == 2 }
            let first = try #require(deck.top)
            await ready(first)
            deck.approve(isHeld: false)
            await until("the second is on top") { deck.top !== first }
            let second = try #require(deck.top)
            await ready(second)
            #expect(!deck.willAsk)
            deck.approve(isHeld: false)
            try await Task.sleep(for: .milliseconds(100))
            #expect(await rig.decisions.count == 1)
            deck.approve(isHeld: true)
            await until("both are approved") { deck.cards.isEmpty }
            #expect(await rig.decisions.count == 2 && rig.prompts.reasons.count == 1)
        }

        /// A card tells the prompt from the answer that is on its way.
        @Test func signedAndOnItsWay() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.docsTypo))
            let (asked, ask) = AsyncStream.makeStream(of: Void.self)
            rig.prompts.answer { () async throws(KeyError) in for await _ in asked { break } }
            let held = AsyncStream.makeStream(of: Void.self)
            rig.wire.handle { request, hub throws(TransportError) in
                guard request.method == "POST" else { return nil }
                for await _ in held.stream { break }
                return nil
            }
            let approving = Task { try await flow.tickAndApprove() }
            await until("it asks") { flow.phase == .working(.approve) }
            #expect(!flow.isSending)
            ask.yield()
            await until("it is on its way") { flow.isSending }
            #expect(flow.phase == .working(.approve))
            held.continuation.yield()
            try await approving.value
            #expect(!flow.isSending)
            guard case .decidedHere = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        }
    }
}
