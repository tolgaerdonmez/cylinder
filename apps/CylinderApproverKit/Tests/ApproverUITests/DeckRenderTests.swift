#if os(macOS)
import ApprovalProtocol
import Foundation
import HubClient
import SwiftUI
import Testing

@testable import ApproverCore
@testable import ApproverUI

/// The iPhone's pages, drawn on the Mac: what VoiceOver finds on them, and that everything draws.
@MainActor
@Suite struct DeckRenderTests {
    private let fixtures = Fixtures.fixed

    private func deck(_ session: FixtureSession) -> Deck {
        let deck = Deck(session: session)
        deck.isShown = true
        return deck
    }

    private func screen(
        _ request: RequestModel, textSize: DynamicTypeSize = .large, _ change: (FixtureDecision, Card) -> Void = { _, _ in }
    ) -> Screen {
        let session = FixtureSession(fixtures, pending: [request])
        let deck = deck(session)
        change(session.decision(for: request.id) as! FixtureDecision, deck.top!)
        deck.update()
        return Screen(DeckView(deck: deck), width: 402, height: 1400, textSize: textSize)
    }

    private func isInOrder(_ texts: [String], _ parts: [String]) -> Bool {
        var rest = texts[...]
        return parts.allSatisfy { part in
            guard let index = rest.firstIndex(where: { $0.contains(part) }) else { return false }
            rest = rest[(index + 1)...]
            return true
        }
    }

    @Test func aStrongRequestIsReadInItsOrder() throws {
        let content = try #require(fixtures.partialRequest.content)
        let spoken = screen(fixtures.partialRequest).spoken
        #expect(
            isInOrder(
                spoken,
                [
                    "Strong request", "An agent says: “\(content.explanation.what)", "Tick what you allow",
                    content.capabilities[0].text, "Always included.", "Ends ", "On \(fixtures.partialRequest.box)", "Exact permissions",
                    "Deny", "Later", "Tick first",
                ]), "\(spoken)")
        // The kind of the request and how long there is are one thing to hear.
        #expect(spoken.contains { $0.contains("Strong request") && $0.contains("left") })
    }

    /// A request behind the top one would sound as if the buttons were its own.
    @Test func onlyTheTopCardIsRead() throws {
        let session = FixtureSession(fixtures, pending: [fixtures.wordRequest, fixtures.strongRequest, fixtures.partialRequest])
        let deck = deck(session)
        for _ in 0..<2 {
            let top = try #require(deck.top)
            let screen = Screen(DeckView(deck: deck), width: 402, height: 1400)
            let kinds = screen.spoken.filter { $0.contains("request,") || $0.hasPrefix("Request,") }
            #expect(kinds.count == 1 && kinds.first?.contains(Words.title(top.request)) == true, "\(screen.spoken)")
            let words = try #require(top.content?.explanation.what).description
            for behind in deck.cards.dropFirst() {
                let what = try #require(behind.content?.explanation.what).description
                #expect(what == words || !screen.spoken.contains { $0.contains(what) })
            }
            deck.later()
        }
    }

    @Test func whatIsRefusedIsSaidBeforeTheYes() {
        let spoken = screen(fixtures.partialRequest) { decision, _ in decision.confirm(0, true, of: decision.request!) }.spoken
        #expect(spoken.contains { $0.contains("Will be refused.") })
        #expect(spoken.contains("Allow 1 of 2"))
        #expect(spoken.contains { $0.contains("under the name of the box's App") })
    }

    /// An agent's words are always said to be an agent's, and stand in no sentence of ours.
    @Test func onlyAnAgentSpeaksInABubble() throws {
        let content = try #require(fixtures.hostileTextRequest.content)
        let what = content.explanation.what.description, name = try #require(content.requester.claimedJob).description
        for text in screen(fixtures.hostileTextRequest).spoken {
            if text.contains(what) { #expect(text.hasPrefix("An agent says: “")) }
            if text.contains(name) { #expect(text.contains("“\(name)”")) }
        }
    }

    @Test func whatDoesNotVerifySaysNothingOfItself() throws {
        for request in [fixtures.unverifiedRequest, fixtures.unreadableRequest] {
            let spoken = screen(request).spoken
            #expect(spoken.contains { $0.contains("Not verified") } && spoken.contains("Deny"))
            #expect(!spoken.contains { $0.contains("Approve") || $0.contains("An agent says") })
            guard let content = request.content else { continue }
            #expect(!spoken.contains { $0.contains(content.title) || $0.contains(content.explanation.what.description) })
        }
    }

    /// A notification opens a card before its request is loaded. The decision gets the request
    /// while the phase turns open, and the card must draw all of it, not just its header.
    @Test func aColdNotificationOpenDrawsTheWholeCard() async throws {
        let session = FixtureSession(fixtures, pending: [])
        let deck = Deck(session: session)
        let screen = Screen(DeckView(deck: deck), width: 402, height: 900)
        deck.show(fixtures.strongRequest.id)
        let decision = session.decision(for: fixtures.strongRequest.id) as! FixtureDecision
        decision.phase = .loading
        deck.update()
        for _ in 0..<5 { try? await Task.sleep(for: .milliseconds(10)); screen.settle() }
        #expect(screen.spoken.contains { $0.contains("Asking your Mac") })

        decision.request = fixtures.strongRequest
        decision.phase = .open
        session.fixturePending.requests = [fixtures.strongRequest]
        deck.update()
        for _ in 0..<20 { try? await Task.sleep(for: .milliseconds(10)); screen.settle() }
        #expect(screen.spoken.contains { $0.contains("Strong request") })
        #expect(screen.spoken.contains { $0.contains("An agent says") })
        #expect(screen.spoken.contains { $0.contains("Deny") })
    }

    @Test func anotherDeviceDecides() {
        let spoken = screen(fixtures.notDecidableRequest).spoken
        #expect(spoken.contains { $0.contains("Not on this device") })
        #expect(!spoken.contains("Deny") && !spoken.contains("Approve"))
    }

    @Test func aRiskThatNoCapabilityShowsIsOnTheCard() throws {
        let base = try #require(fixtures.wordRequest.content)
        let waits = "project shop: policy change awaiting acceptance; verdicts use the stricter"
        func content(_ risks: [(RiskLevel, String)]) -> RequestContent {
            RequestContent(
                title: base.title, kind: base.kind, tier: base.tier, severity: base.severity, requester: base.requester,
                explanation: base.explanation, capabilities: base.capabilities,
                risks: risks.enumerated().map { RiskModel(id: $0, level: $1.0, text: $1.1) }, grant: base.grant,
                createdAt: base.createdAt, expiresAt: base.expiresAt)
        }
        #expect(Words.moreRisks(content([(.warn, waits), (.info, "no labels, write or admin access found")])).map(\.text) == [waits])
        // Said with the capability already, or not: then it stays.
        let strong = try #require(fixtures.strongRequest.content)
        #expect(Words.moreRisks(strong).allSatisfy { !$0.text.hasPrefix("write access: ") && !$0.text.hasPrefix("labelled ") })
        #expect(Words.moreRisks(content([(.danger, "admin access: github:acme/app#administration=write")])).count == 1)
        #expect(Words.moreRisks(content([(.danger, "denied: github:acme/app#administration=write")])).count == 1)
    }

    /// An access of a kind this app does not know is not called harmless.
    @Test func unknownAccessIsNotHidden() {
        let capability = RequestedCapability(
            capability: "x:y#z", text: "x:y#z", verdict: .word, labels: [], access: Access(rawValue: "own"), severity: .normal)
        #expect(Words.risk(capability) == "cylinder has no words for this one. Access of an unknown kind.")
        #expect(Words.needsCare(capability))
    }

    @Test func aWordRequestWithAdminAccessIsHighRiskAndNotStrong() throws {
        let request = try #require(fixtures.allRequests.map(\.request).first { $0.isDangerous && $0.content?.tier == .word } ?? Optional(fixtures.wordRequest))
        #expect(Words.title(request) == (request.isDangerous ? "High-risk request" : "Request"))
        #expect(Words.title(fixtures.strongRequest) == "Strong request")
    }

    @Test func eachStateSaysWhatHappened() {
        for (name, phase) in fixtures.allDecisionPhases {
            let screen = screen(fixtures.wordRequest) { decision, _ in decision.phase = phase }
            guard let message = Wording.outcome(phase, box: fixtures.wordRequest.box, now: fixtures.now) else { continue }
            let spoken = screen.spoken
            #expect(spoken.contains { $0.contains(message.title) }, "\(name): \(spoken)")
            #expect(!spoken.contains("Approve") && !spoken.contains("Deny"), "\(name)")
        }
        #expect(screen(fixtures.refusedBeforeRequest).spoken.contains { $0.contains("did not take the last answer") })
        #expect(screen(fixtures.wordRequest) { decision, _ in decision.notice = .changed }.spoken.contains { $0.contains("The request changed") })
    }

    @Test func aRememberedFaceIsSaidAndTheButtonHasToBeHeld() {
        let session = FixtureSession(fixtures, pending: [fixtures.wordRequest])
        session.fixturePresence.rememberedUntil = fixtures.now.addingTimeInterval(200)
        let deck = deck(session)
        #expect(Screen(DeckView(deck: deck), width: 402).spoken.contains("Hold to approve"))
        // The menu that ends it says until when: `TouchTests`, because a Mac's menu is another thing.
        #expect(Words.remembered(until: fixtures.now.addingTimeInterval(200), now: fixtures.now) == "4 min")
        #expect(Words.remembered(until: fixtures.now.addingTimeInterval(59), now: fixtures.now) == "under a minute")
    }

    @Test func withoutTheMac() {
        for (name, problem) in fixtures.allHubProblems {
            let session = FixtureSession.offline(problem, fixtures)
            let spoken = Screen(DeckView(deck: deck(session)), width: 402).spoken
            #expect(spoken.contains { $0.contains(Wording.problem(problem, now: fixtures.now).title) }, "\(name)")
            session.fixturePending.requests = []
            let empty = Screen(DeckView(deck: deck(session)), width: 402).spoken
            #expect(empty.contains("Nothing was waiting") && !empty.contains("Nothing is waiting"), "\(name)")
        }
    }

    /// The bar after an answer says and offers exactly what the owner confirmed.
    @Test(arguments: BarState.all) func theBar(_ state: BarState) async {
        let session = FixtureSession(fixtures, pending: [state.request, fixtures.advisoryRequest])
        let deck = Deck(session: session, pace: .init(told: .seconds(60), rest: .seconds(60), quiet: .zero, done: .milliseconds(1), look: .milliseconds(3)))
        deck.isShown = true
        await state.play(deck, session.decision(for: state.request.id) as! FixtureDecision)
        state.check(Screen(DeckView(deck: deck), width: 402, height: 800).spoken)
    }

    /// Every page draws, also with the largest text, and nothing reaches out of the page.
    @Test func everyPage() async {
        let session = FixtureSession(fixtures, pending: [])
        session.fixtureGrants.grants += [fixtures.partialGrant] + fixtures.jobGrants
        session.fixtureRoster.notices = [fixtures.newDeviceNotice]
        let deck = deck(session), navigation = PhoneNavigation()
        let pages: [(String, AnyView)] = [
            ("deck", AnyView(DeckView(deck: deck))),
            ("access", AnyView(AccessPage(deck: deck, navigation: navigation))),
            ("grant", AnyView(GrantDetails(session: session, reference: fixtures.partialGrant.id))),
            ("gone grant", AnyView(GrantDetails(session: session, reference: GrantRef(box: "x", id: "g_0")))),
            ("automatic", AnyView(AutomaticList(session: session) { _ in })),
            ("earlier", AnyView(EarlierPage(session: session))),
            ("activity", AnyView(ActivityPage(session: session) { _ in })),
            ("machines", AnyView(MachineList(session: session))),
        ]
        for (name, page) in pages {
            for size in [DynamicTypeSize.large, .accessibility5] {
                let screen = Screen(page, width: 402, height: 900, textSize: size)
                #expect(screen.colours > 2, "\(name) at \(size)")
                #expect(!screen.spoken.isEmpty, "\(name) at \(size)")
                try? await Task.sleep(for: .milliseconds(20))
            }
        }
    }

    @Test func anAccessSaysWhatWasRefused() {
        let session = FixtureSession(fixtures)
        session.fixtureGrants.grants = [fixtures.partialGrant]
        let spoken = Screen(AccessPage(deck: deck(session), navigation: PhoneNavigation()), width: 402).spoken
        for thing in fixtures.partialGrant.refused { #expect(spoken.contains { $0.contains("Refused: \(thing.text)") }) }
        #expect(spoken.contains { $0.contains("report from your hub") })
    }

    /// The text in these colours can be read on everything it stands on.
    @Test(arguments: [false, true], [false, true]) func textCanBeRead(dark: Bool, moreContrast: Bool) {
        func light(_ ink: Ink) -> Double {
            func linear(_ part: Double) -> Double { part <= 0.04045 ? part / 12.92 : pow((part + 0.055) / 1.055, 2.4) }
            let colour = ink.rgb(dark: dark, moreContrast: moreContrast)
            return 0.2126 * linear(colour.red) + 0.7152 * linear(colour.green) + 0.0722 * linear(colour.blue)
        }
        func contrast(_ a: Double, _ b: Double) -> Double { (max(a, b) + 0.05) / (min(a, b) + 0.05) }
        for ink in [Ink.yes, .no, .care, .quiet] {
            for ground in [Ink.card, .speech] {
                #expect(contrast(light(ink), light(ground)) >= 4.5, "\(ink) on \(ground)")
            }
        }
        for ground in [Ink.page, .careTint] { #expect(contrast(light(.quiet), light(ground)) >= 4.5, "quiet on \(ground)") }
        for ink in [Ink.care, .no] { #expect(contrast(light(ink), light(.careTint)) >= 4.5, "\(ink) on careTint") }
        // White on the fills.
        for fill in [Ink.yesFill, .noFill, .careFill] { #expect(contrast(1, light(fill)) >= 4.5, "white on \(fill)") }
    }
}
#endif
