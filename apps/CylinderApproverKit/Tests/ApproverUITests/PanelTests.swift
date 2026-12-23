#if os(macOS)
import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient
import Testing

@testable import ApproverUI

extension Issue {
    static func missing(_ name: String, _ spoken: [String]) { record("nothing is called “\(name)” in \(spoken)") }
}

/// What must hold when somebody clicks and types in the Mac's panel: the checks of the study he tried, on the
/// real views. One window at a time.
@MainActor
@Suite(.serialized, .onePanelAtATime) struct PanelTests {
    private let fixtures = Fixtures.fixed
    /// Seven of them can be answered with a yes; the last names no access that was checked.
    private var eight: [RequestModel] {
        [
            fixtures.partialRequest, fixtures.jobRequest, fixtures.strongRequest, fixtures.longRequest, fixtures.wordRequest,
            fixtures.partialReadRequest, fixtures.advisoryRequest, fixtures.unverifiedRequest,
        ]
    }

    private func stage(_ requests: [RequestModel], scale: CGFloat = 1, room: CGFloat = 780) async -> PanelStage {
        let stage = PanelStage(requests, scale: scale, room: room)
        await stage.rest(0.5)
        return stage
    }

    // MARK: Clicks

    @Test func aStrongOneFromTheListToTheYes() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let inbox = stage.inbox, request = fixtures.partialRequest, decision = stage.decision(request)
        #expect(inbox.showsList && stage.shows("8 waiting"))
        await stage.click("Look closely. Change code in acme/lib", times: 2)
        #expect(inbox.current?.id == request.id, "a double click on a line opens it")
        #expect(decision.confirmed.isEmpty, "and ticks nothing")
        await scrollToEnd(stage)
        await stage.click("Tick first")
        #expect(inbox.current?.motion == .resting && decision.approvals.isEmpty)
        await stage.click("Change code in acme/lib")
        #expect(decision.confirmed == [0], "a click ticks one thing")
        // The line about the App's name has come in, so there is more to read.
        await scrollToEnd(stage)
        let no = try #require(stage.place("Deny")), yes = try #require(stage.place("Allow 1 of 2"))
        decision.waitsForPresence = true
        await stage.click("Allow 1 of 2", times: 2)
        #expect(inbox.current?.motion == .asking && decision.approvals.isEmpty, "a double click asks, and gives nothing")
        #expect(stage.place("Touch ID") == yes && stage.place("Cancel") == no, "Touch ID stands where the yes was")
        await stage.click("Cancel", times: 2)
        #expect(inbox.current?.id == request.id && inbox.current?.motion == .resting && inbox.waiting.count == 8)
        #expect(decision.confirmed == [0] && decision.approvals.isEmpty && decision.denials.isEmpty)
        #expect(stage.shows("Not approved. You stopped it."))
        #expect(stage.place("Deny") == no && stage.place("Allow 1 of 2") == yes)
        decision.waitsForPresence = false
        await stage.click("Allow 1 of 2")
        // The third is always included, so only the second is refused.
        #expect(decision.approvals == [ApprovalOptions(refused: [1])], "\(decision.approvals)")
        #expect(inbox.current?.id == fixtures.jobRequest.id && inbox.waiting.count == 7, "the next one opens by itself")
        #expect(stage.shows("Allowed 1, refused 1") && stage.shows("End it"))
    }

    @Test func theSecondHalfOfADoubleClickOpensNothingMore() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let inbox = stage.inbox
        await stage.click("Earlier", times: 2)
        #expect(inbox.pages == [.earlier], "one page, so one way back")
        await stage.click("Back", times: 2)
        #expect(inbox.showsList)
        // The list is fading out, and the pointer has moved to another line.
        inbox.pick(inbox.cards[0])
        inbox.pick(inbox.cards[3])
        #expect(inbox.openID == inbox.cards[0].id)
    }

    private func scrollToEnd(_ stage: PanelStage) async {
        guard stage.inbox.isRead != true else { return }
        await stage.click("Read on")
        await stage.until { stage.inbox.isRead == true }
    }

    @Test func aNoItsUndoAndItsNote() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let inbox = stage.inbox, first = fixtures.wordRequest, second = fixtures.partialReadRequest
        await stage.click("Read pull requests in acme/site")
        await stage.click("Deny", times: 2)
        #expect(inbox.waiting.count == 7 && inbox.current?.id == second.id, "a double click denies one, not two")
        await stage.click("Undo")
        #expect(inbox.waiting.count == 8 && inbox.current?.id == first.id, "undo brings it back and opens it")
        #expect(inbox.cards.map(\.id) == eight.map(\.id), "in its place")
        await stage.click("Deny")
        await stage.click("Say why")
        #expect(inbox.writing != nil && stage.shows("Denied. Why?"))
        #expect(stage.decision(first).denials.isEmpty, "nobody has heard of it")
        await stage.click("Ask for less.")
        #expect(inbox.writing == nil && inbox.current?.id == second.id, "back to where he was")
        #expect(stage.shows("Denied, with a note"))
        inbox.outcome?.until = .now
        await stage.rest(0.3)
        #expect(stage.decision(first).denials == ["Ask for less."])
        await stage.click("Back to the list")
        #expect(inbox.showsList)
    }

    /// Under the pointer a line has a "Deny", and never a yes. The line stays where it is.
    @Test func denyingFromALine() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let inbox = stage.inbox, first = fixtures.wordRequest, second = fixtures.partialReadRequest
        #expect(!stage.shows("Deny"), "nothing before the pointer is there")
        let line = try #require(stage.place("Read pull requests in acme/site"))
        inbox.pointer = { .lines }
        inbox.pointed = first.id
        await stage.rest()
        let no = try #require(stage.place("Deny"))
        #expect(line.contains(no) && no.height >= 32 && no.width >= 44 && !stage.shows("Approve"))
        #expect(stage.place("Read pull requests in acme/site") == line, "it covers the time and moves nothing")
        await stage.click("Deny", times: 2)
        #expect(inbox.showsList && inbox.waiting.count == 7 && inbox.lines.map(\.id) == eight.map(\.id))
        #expect(stage.place("Read pull requests in acme/site") == line && stage.shows("Read pull requests in acme/site. Denied"))
        inbox.pointed = second.id
        await stage.rest()
        await stage.click("Deny")
        #expect(inbox.waiting.count == 6 && inbox.lines.map(\.id) == eight.map(\.id))
        // The pointer goes up to "Undo": the lines close up, and only that one is back, not opened.
        inbox.pointer = { .elsewhere }
        inbox.pointed = nil
        inbox.update()
        #expect(inbox.lines.count == 6)
        await stage.rest(0.4)
        await stage.click("Undo")
        #expect(inbox.showsList && inbox.waiting.count == 7 && inbox.lines.map(\.id) == eight.map(\.id).filter { $0 != first.id })
        #expect(stage.decision(first).denials.isEmpty && stage.decision(second).denials.isEmpty, "nobody has heard of either")
        inbox.outcomes.forEach { $0.until = .now }
        await stage.until { !stage.decision(first).denials.isEmpty }
        #expect(stage.decision(first).denials.count == 1 && stage.decision(second).denials.isEmpty)
    }

    /// The pointer rests on one place, and he says no to all.
    @Test func allOfThemWithoutMovingThePointer() async throws {
        let requests = eight
        let stage = await stage(requests)
        defer { stage.close() }
        await stage.click("Look closely. Change code in acme/lib")
        let place = try #require(stage.place("Deny"))
        for left in stride(from: requests.count - 1, through: 0, by: -1) {
            await stage.click(at: CGPoint(x: place.midX, y: place.midY))
            #expect(stage.inbox.waiting.count == left)
        }
        #expect(stage.inbox.showsList && stage.shows("Nothing is waiting"))
        await stage.click("Undo")
        #expect(stage.inbox.waiting.count == 1, "the last no can still be taken back")
    }

    @Test func endingAnAccess() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let grants = stage.session.fixtureGrants
        let first = try #require(grants.grants.first { $0.tier != .auto && $0.canEnd })
        await stage.click("with access")
        #expect(stage.shows("Access now"))
        let end = "End \(first.claimedJob.quoted)"
        await stage.click(end)
        #expect(grants.grants.first { $0.id == first.id }?.ending == nil, "one click ends nobody's access")
        await stage.rest(0.2)
        await stage.click("End it now")
        #expect(grants.grants.first { $0.id == first.id }?.ending != nil, "the second one does")
        await stage.click("Back to the list")
        #expect(stage.inbox.showsList)
    }

    @Test func theRestOfTheApp() async throws {
        let admin = FixtureDeviceAdmin(.fixed)
        let stage = PanelStage(eight, admin: admin)
        defer { stage.close() }
        await stage.rest(0.5)
        await stage.click("Earlier")
        await stage.click("Everything that happened")
        #expect(stage.inbox.pages == [.earlier, .happened])
        await stage.click("Back")
        #expect(stage.inbox.pages == [.earlier])
        await stage.click("Back to the list")
        await stage.click("Machines")
        await stage.click("Add a phone")
        #expect(stage.shows("QR code for the new device") && stage.inbox.isAnswering, "the panel stays open for it")
        await stage.click("Cancel")
        await stage.rest(0.2)
        #expect(stage.inbox.pages == [.machines] && !stage.inbox.isAnswering)
    }

    /// A request that is over says how it ended, and the way on stands where the yes was.
    @Test func decidedElsewhereWhileItIsOpen() async throws {
        let stage = await stage([fixtures.wordRequest, fixtures.advisoryRequest])
        defer { stage.close() }
        await stage.click("Read pull requests in acme/site")
        let yes = try #require(stage.place("Approve"))
        await stage.atOnce {
            stage.decision(fixtures.wordRequest).phase = .decidedElsewhere(fixtures.approvedElsewhere, answerDropped: false)
            stage.session.fixturePending.requests = [fixtures.advisoryRequest]
            await stage.until { stage.shows("Next") }
            #expect(stage.place("Next") == yes && !stage.shows("Deny") && stage.shows("Already decided"))
            // The click that was meant for the yes does nothing.
            await stage.click(at: CGPoint(x: yes.midX, y: yes.midY))
        }
        #expect(stage.inbox.current?.id == fixtures.wordRequest.id)
        await stage.click("Next")
        #expect(stage.inbox.current?.id == fixtures.advisoryRequest.id)
        #expect(stage.decision(fixtures.advisoryRequest).approvals.isEmpty)
    }

    // MARK: Keys

    @Test func keys() async throws {
        let stage = await stage(eight)
        defer { stage.close() }
        let inbox = stage.inbox
        await stage.key(.down)
        await stage.key(.down)
        await stage.key(.down)
        await stage.key(.enter)
        let third = fixtures.strongRequest, decision = stage.decision(third)
        #expect(inbox.current?.id == third.id, "three down and return open the third")
        await stage.key(.letter("1"))
        #expect(decision.confirmed.count == 1)
        await stage.key(.letter("2"))
        #expect(decision.confirmed == [0, 1])
        await scrollToEnd(stage)
        decision.waitsForPresence = true
        await stage.key(.enter, command: true)
        #expect(inbox.current?.motion == .asking, "command return asks for Touch ID")
        await stage.key(.delete, command: true)
        #expect(inbox.waiting.count == 8, "while it is asked no key denies")
        await stage.key(.escape)
        #expect(inbox.current?.motion == .resting && inbox.current?.id == third.id, "escape takes that back")
        await stage.key(.down)
        #expect(inbox.current?.id == fixtures.longRequest.id, "down goes on to the next request")
        for _ in 0..<3 { await stage.key(.delete, command: true, isHeldDown: true) }
        #expect(inbox.waiting.count == 8, "a key held down denies nothing")
        await stage.key(.delete, command: true)
        #expect(inbox.waiting.count == 7)
        await stage.key(.letter("z"), command: true)
        #expect(inbox.waiting.count == 8, "command z brings it back")
        await stage.key(.delete, command: true)
        await stage.click("Say why")
        await stage.key(.letter("1"))
        await stage.key(.escape)
        #expect(inbox.writing == nil && inbox.waiting.count == 7, "escape leaves the note, and the no stands")
        #expect(inbox.outcome?.card.note.isEmpty == true)
        await stage.key(.letter("z"), command: true)
        #expect(inbox.waiting.count == 8, "after a note the keys work again")
        await stage.key(.escape)
        #expect(inbox.showsList, "escape goes back to the list")
        await stage.key(.delete, command: true)
        #expect(inbox.waiting.count == 8 && inbox.outcomes.isEmpty, "in the list no key denies")
        await stage.key(.escape)
        #expect(stage.hasClosed)
    }

    /// While he writes a note for the agent in an open request, its keys answer nothing.
    @Test func writingANoteAnswersNothing() async throws {
        let stage = await stage([fixtures.partialReadRequest])
        defer { stage.close() }
        await scrollToEnd(stage)
        await stage.click("Add a note")
        await stage.until { stage.inbox.isTyping }
        #expect(stage.inbox.isTyping)
        // It has come in below the last line, and the page went there.
        let field = try #require(stage.place("Note for the agent")), no = try #require(stage.place("Deny"))
        #expect(field.minY >= no.maxY, "\(field) \(no)")
        await stage.key(.letter("1"))
        await stage.key(.delete, command: true)
        #expect(stage.inbox.waiting.count == 1 && stage.decision(fixtures.partialReadRequest).confirmed == [0, 2, 4])
    }

    // MARK: Opening the panel

    /// With one that waits there is nothing to pick. But what has to be known first is in the list.
    @Test func whatIsSeenFirst() {
        func first(_ session: FixtureSession) -> Inbox {
            let inbox = Inbox(session: session, admin: nil)
            inbox.willOpen()
            return inbox
        }
        #expect(first(FixtureSession(fixtures, pending: [fixtures.wordRequest])).current?.id == fixtures.wordRequest.id)
        #expect(first(FixtureSession(fixtures, pending: [fixtures.wordRequest, fixtures.jobRequest])).showsList)
        for problem in [HubProblem.hubMachineSilent, .deviceRevoked] {
            let session = FixtureSession.offline(problem, fixtures)
            #expect(!session.pending.requests.isEmpty && first(session).showsList)
        }
        let new = FixtureSession(fixtures, pending: [fixtures.wordRequest])
        new.fixtureRoster.notices = [fixtures.newDeviceNotice]
        #expect(first(new).showsList)
    }

    // MARK: Every request

    @Test func everyRequest() async throws { try await answersStandStill() }
    @Test func everyRequestLarger() async throws { try await answersStandStill(scale: 1.2) }
    @Test func everyRequestLargest() async throws { try await answersStandStill(scale: 1.4) }
    @Test func everyRequestOnASmallScreenWithoutMotion() async throws { try await answersStandStill(room: 420, isStill: true) }

    /// Where the answers stand, and that there is no yes before all of it was in view.
    private func answersStandStill(scale: CGFloat = 1, room: CGFloat = 780, isStill: Bool = false) async throws {
        let requests = fixtures.allRequests.map(\.request).filter { $0.decidability == .onThisDevice && $0.lastRefusal == nil }
        let stage = await stage(requests, scale: scale, room: room)
        defer { stage.close() }
        let inbox = stage.inbox
        if isStill { stage.holdStill() }
        // From the list the page slides in; from then on nothing below the words moves.
        inbox.show(requests[0].id)
        await stage.rest(0.5)
        var noes = Set<String>(), yeses = Set<String>(), long = 0
        for request in requests {
            inbox.show(request.id)
            await stage.rest()
            let no = try #require(stage.place("Deny"), "\(request.id)")
            noes.insert("\(no)")
            #expect(no.height >= 40)
            guard request.canApprove else {
                #expect(!["Approve", "Read on", "Tick first"].contains(where: stage.shows))
                continue
            }
            let isUnread = inbox.isRead == false
            let names = ["Read on", "Tick first", "One more tick", "Tick 2", "Tick 3", "Pick how long", "Approve"]
            let yes = try #require(names.lazy.compactMap(stage.place).first, "\(request.id): \(stage.spoken)")
            yeses.insert("\(yes)")
            #expect(yes.height >= 40 && yes.minX - no.maxX >= 24)
            #expect(inbox.isRead != nil, "\(request.id) \(inbox.current?.id ?? "-") ")
            guard isUnread else { continue }
            long += 1
            // Everything is ticked and picked: only reading is missing.
            let card = try #require(inbox.current), decision = stage.decision(request)
            decision.waitsForPresence = true
            for position in request.tickable.sorted() where !decision.confirmed.contains(position) { inbox.tick(position, of: card) }
            if card.drawn?.scope == nil, let scope = request.scopes?.choices.first { inbox.pick(scope, of: card) }
            await stage.rest()
            await stage.click("Read on")
            await stage.until { inbox.isRead == true }
            #expect(card.motion == .resting && decision.phase == .open, "the first click only shows the end")
            #expect(inbox.isRead == true, "\(request.id)")
            await stage.click(at: CGPoint(x: yes.midX, y: yes.midY))
            #expect(card.motion == .asking, "\(request.id): \(stage.spoken)")
            inbox.cancel()
            await stage.rest()
        }
        #expect(noes.count == 1 && yeses.count == 1, "both in one place for all: \(noes) \(yeses)")
        if room < 500 || scale > 1.3 { #expect(long > 3) }
    }

    /// A closed line is cylinder's or this app's, and every one that is dangerous has the sign.
    @Test func whatAClosedLineSays() throws {
        for (name, request) in fixtures.allRequests {
            let drawn = Drawn(request, nil), line = Words.line(drawn).what
            if request.canApprove {
                #expect(try #require(request.content).capabilities.contains { $0.text == line }, "\(name)")
            } else if let content = request.content {
                for agents in [content.explanation.what.description, content.requester.claimedJob?.description ?? "-"] {
                    #expect(!line.contains(agents), "\(name)")
                }
            }
            if request.isDangerous || !request.canApprove && request.canDeny { #expect(Words.asksForLook(drawn), "\(name)") }
        }
        #expect(!Words.asksForLook(Drawn(fixtures.wordRequest, nil)))
        // The gravest first, whatever the order of the request.
        #expect(Words.line(Drawn(fixtures.partialReadRequest, nil)).more == 2)
    }
}
#endif
