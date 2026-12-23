#if os(macOS)
import ApprovalKeys
import ApprovalProtocol
import Foundation
import HubClient
import SwiftUI
import Testing

@testable import ApproverCore
@testable import ApproverUI

/// The Mac's panel in every state: that it draws, and what VoiceOver finds in it.
@MainActor
@Suite(.serialized, .onePanelAtATime) struct PanelRenderTests {
    private let fixtures = Fixtures.fixed

    private func inbox(_ session: FixtureSession, admin: FixtureDeviceAdmin? = nil) -> Inbox {
        let inbox = Inbox(session: session, admin: admin, pace: .init())
        inbox.reduceMotion = true
        inbox.opens()
        return inbox
    }

    private func screen(_ inbox: Inbox, scale: CGFloat = 1, dark: Bool = false) -> Screen {
        TextSize.shared.scale = scale
        defer { TextSize.shared.scale = 1 }
        return Screen(PanelView(inbox: inbox, openSettings: {}, quit: {}, close: {}), width: 440 * (1 + (scale - 1) * 0.6), height: 900 * scale, dark: dark)
    }

    /// One request, open.
    private func page(_ request: RequestModel, scale: CGFloat = 1, dark: Bool = false, _ change: (FixtureDecision) -> Void = { _ in }) -> Screen {
        let session = FixtureSession(fixtures, pending: [request])
        change(session.decision(for: request.id) as! FixtureDecision)
        let inbox = inbox(session)
        inbox.open(request.id)
        // As after "Read on", so that the yes says what is missing.
        if let card = inbox.current { inbox.reached(end: true, of: inbox.sight(of: card)) }
        return screen(inbox, scale: scale, dark: dark)
    }

    /// Drawing holds the main thread. Where all tests run in one process, as in CI, those of ApproverCore
    /// need it too and give up after 20 seconds.
    private func letOthersRun() async { try? await Task.sleep(for: .milliseconds(20)) }

    private func isInOrder(_ texts: [String], _ parts: [String]) -> Bool {
        var rest = texts[...]
        return parts.allSatisfy { part in
            guard let index = rest.firstIndex(where: { $0.contains(part) }) else { return false }
            rest = rest[(index + 1)...]
            return true
        }
    }

    // MARK: Everything draws

    /// And nothing reaches into the margin, also with the largest text.
    @Test func everyRequest() async {
        for (name, request) in fixtures.allRequests {
            for (scale, dark) in [(1.0, false), (1.4, true)] {
                let screen = page(request, scale: scale, dark: dark)
                #expect(screen.colours > 3, "\(name), \(scale)")
                #expect(screen.inTheMargin(12) == [], "\(name), \(scale)")
                await letOthersRun()
            }
        }
    }

    /// The last line says and offers exactly what the owner confirmed, on a request and over the list.
    @Test(arguments: BarState.all) func theLastLine(_ state: BarState) async {
        let session = FixtureSession(fixtures, pending: [state.request, fixtures.advisoryRequest])
        let inbox = Inbox(
            session: session,
            pace: .init(told: .seconds(60), rest: .seconds(60), quiet: .zero, done: .milliseconds(1), look: .milliseconds(3)))
        inbox.reduceMotion = true
        inbox.hasVoiceOver = { false }
        inbox.opens()
        inbox.open(state.request.id)
        await state.play(inbox, session.decision(for: state.request.id) as! FixtureDecision)
        #expect(inbox.current?.id == fixtures.advisoryRequest.id)
        state.check(screen(inbox).spoken)
        inbox.show(nil)
        state.check(screen(inbox, scale: 1.4).spoken)
        await letOthersRun()
    }

    @Test func eachStateSaysWhatHappened() async {
        for (name, phase) in fixtures.allDecisionPhases {
            let screen = page(fixtures.wordRequest) { $0.phase = phase }, spoken = screen.spoken
            #expect(screen.colours > 3, "\(name)")
            guard let message = Wording.outcome(phase, box: fixtures.wordRequest.box, now: fixtures.now) else { continue }
            #expect(spoken.contains { $0.contains(message.title) }, "\(name): \(spoken)")
            #expect(!spoken.contains("Approve") && !spoken.contains("Deny"), "\(name)")
            if case .notDelivered = phase { #expect(spoken.contains("Send again")) } else { #expect(spoken.contains("Done"), "\(name): \(spoken)") }
            await letOthersRun()
        }
        #expect(page(fixtures.refusedBeforeRequest).spoken.contains { $0.contains("did not take the last answer") })
        #expect(page(fixtures.wordRequest) { $0.notice = .changed }.spoken.contains { $0.contains("The request changed") })
        let other = page(fixtures.notDecidableRequest).spoken
        #expect(other.contains { $0.contains("Decide it on mac or phone") } && !other.contains("Deny") && !other.contains("Tick first"))
    }

    @Test func everyPage() async {
        let session = FixtureSession(fixtures, pending: [])
        session.fixtureGrants.grants += [fixtures.partialGrant] + fixtures.jobGrants
        let admin = FixtureDeviceAdmin(fixtures)
        let places: [Inbox.Place] = [
            .access, .grant(fixtures.partialGrant.id), .grant(fixtures.jobGrants[0].id), .grant(GrantRef(box: "x", id: "g_0")), .automatic,
            .earlier, .happened, .machines,
        ]
        for place in places {
            for scale in [1.0, 1.4] {
                let inbox = inbox(session, admin: admin)
                inbox.go(to: place)
                let screen = screen(inbox, scale: scale, dark: scale > 1)
                #expect(screen.colours > 2 && screen.inTheMargin(8) == [], "\(place)")
                #expect(screen.spoken.contains(ReportNote.text) == place.isReport, "\(place)")
                await letOthersRun()
            }
        }
        for (name, ending) in fixtures.allGrantEndings {
            let grant = session.grants.grants[0].id
            session.fixtureGrants.setEnding(ending, of: grant)
            let inbox = inbox(session)
            inbox.go(to: .access)
            let title = Wording.ending(ending, box: grant.box, now: fixtures.now).title
            #expect(screen(inbox).spoken.contains { $0.contains(title) }, "\(name)")
            await letOthersRun()
        }
    }

    @Test func everyStepOfPairing() async {
        for (name, reason) in fixtures.allUnpairedReasons {
            #expect(screen(inbox(.unpaired(reason, fixtures))).colours > 3, "\(name)")
        }
        for (name, phase) in fixtures.allPairingPhases {
            let session = FixtureSession.unpaired(.fresh, fixtures)
            session.fixturePairing.phase = phase
            #expect(screen(inbox(session)).colours > 3, "\(name)")
            await letOthersRun()
        }
        for phase in [SessionPhase.keysUnavailable(.keychain(-25_308)), .keysUnavailable(.keychain(-1)), .starting] {
            let session = FixtureSession(fixtures, pending: [fixtures.wordRequest])
            session.phase = phase
            #expect(!screen(inbox(session)).spoken.contains { $0.contains("waiting") || $0 == "Approve" })
        }
    }

    // MARK: What is read

    @Test func aStrongRequestIsReadInItsOrder() throws {
        let content = try #require(fixtures.partialRequest.content)
        let spoken = page(fixtures.partialRequest).spoken
        #expect(
            isInOrder(
                spoken,
                [
                    "Back to the list", "Strong request", "An agent says: “\(content.explanation.what)", "Tick what you allow",
                    content.capabilities[0].text, "not ticked", content.capabilities[1].text, "Always included", "For up to 7 days.",
                    "Exact permissions", "Deny", "Tick first",
                ]), "\(spoken)")
    }

    @Test func whatIsRefusedIsSaidBeforeTheYes() {
        let spoken = page(fixtures.partialRequest) { $0.confirm(0, true, of: $0.request!) }.spoken
        #expect(spoken.contains { $0.contains("Will be refused.") } && spoken.contains("Allow 1 of 2"))
        #expect(spoken.contains { $0.contains("under the name of the box's App") })
        #expect(page(fixtures.partialRequest) { $0.confirm(0, true, of: $0.request!) }.isEnabled("Allow 1 of 2") == true)
    }

    /// What speaks against a yes is in the open request, without a click.
    @Test func whatSpeaksAgainstIt() {
        let spoken = page(fixtures.advisoryRequest).spoken.joined(separator: "\n")
        #expect(spoken.contains("mac could not see who asks.") && spoken.contains("Agents on mac could do this without asking."))
        #expect(!page(fixtures.wordRequest).spoken.joined().contains("without asking"))
        #expect(page(fixtures.hostileTextRequest).spoken.joined().contains("only the agent’s word for who it is"))
    }

    /// An agent's words are always said to be an agent's, in the list too, and stand in no sentence of ours.
    @Test func onlyAnAgentSpeaksInABubble() throws {
        let request = fixtures.hostileTextRequest, content = try #require(request.content)
        let what = content.explanation.what.description, name = try #require(content.requester.claimedJob).description
        let list = inbox(FixtureSession(fixtures, pending: [request, fixtures.wordRequest]))
        #expect(list.showsList)
        for text in page(request).spoken + screen(list).spoken {
            if text.contains(what) { #expect(text.hasPrefix("An agent says: “")) }
            if text.contains(name) { #expect(text.contains("“\(name)”")) }
        }
    }

    @Test func whatDoesNotVerifySaysNothingOfItself() throws {
        for request in [fixtures.unverifiedRequest, fixtures.unreadableRequest] {
            let list = inbox(FixtureSession(fixtures, pending: [request, fixtures.wordRequest]))
            let spoken = page(request).spoken, all = spoken + screen(list).spoken
            #expect(spoken.contains { $0.contains("Not verified") } && spoken.contains("Deny") && !spoken.contains { $0.contains("Approve") })
            guard let content = request.content else { continue }
            for own in [content.title, content.explanation.what.description, "fix-123"] { #expect(!all.contains { $0.contains(own) }) }
        }
    }

    /// The list offers no answer, and a quiet day says so.
    @Test func theList() {
        let busy = screen(inbox(FixtureSession(fixtures, pending: [fixtures.strongRequest, fixtures.wordRequest]))).spoken
        #expect(isInOrder(busy, ["2 waiting", "Look closely. Change code in acme/lib and\u{A0}2\u{A0}more", "Read pull requests in acme/site", "with access", "Earlier", "Machines"]), "\(busy)")
        #expect(!busy.contains { ["Approve", "Deny"].contains($0) })
        let quiet = screen(inbox(FixtureSession(fixtures))).spoken
        #expect(isInOrder(quiet, ["Nothing is waiting", "Last asked at", "with access"]), "\(quiet)")
    }

    @Test func withoutTheHub() async {
        for (name, problem) in fixtures.allHubProblems {
            let session = FixtureSession.offline(problem, fixtures)
            session.fixturePending.requests.append(fixtures.strongRequest)
            let title = Wording.problem(problem, now: fixtures.now).title
            let spoken = screen(inbox(session)).spoken
            #expect(spoken.contains { $0.contains(title) } && spoken.contains("2 were waiting"), "\(name): \(spoken)")
            session.fixturePending.requests = []
            let empty = screen(inbox(session)).spoken
            #expect(empty.contains("Nothing was waiting") && !empty.contains("Nothing is waiting"), "\(name)")
            await letOthersRun()
        }
        let session = FixtureSession.offline(.hubMachineSilent, fixtures)
        (session.decision(for: fixtures.wordRequest.id) as! FixtureDecision).isConnected = false
        // The reason comes first, also with only one that waits. It can still be read.
        let list = inbox(session)
        #expect(list.showsList)
        list.show(fixtures.wordRequest.id)
        if let card = list.current { list.reached(end: true, of: list.sight(of: card)) }
        let open = screen(list)
        #expect(open.isEnabled("Approve") == false && open.isEnabled("Deny") == false && open.spoken.contains("Not connected, so nothing can be answered."))
    }

    /// One at a time, over the list: a device that came, a lost key, phones that cannot reach this Mac.
    @Test func whatHasToBeKnownFirst() {
        let session = FixtureSession(fixtures)
        session.phoneAccess = .unreachable(.tailnetOff)
        #expect(screen(inbox(session)).spoken.contains { $0.contains("Your phone cannot reach this Mac") })
        session.mustPairAgainToApprove = true
        #expect(screen(inbox(session)).spoken.contains { $0.contains("Pair again to approve") })
        session.fixtureRoster.notices = [fixtures.newDeviceNotice]
        let spoken = screen(inbox(session)).spoken
        #expect(spoken.contains { $0.contains("New approver device") } && !spoken.contains { $0.contains("Pair again") })
    }

    // MARK: A running job asks for more

    @Test func oneRunIsPickedAndTheWideChoiceNever() {
        let job = page(fixtures.jobRequest).spoken
        #expect(job.contains("Only this run") && job.contains { $0.contains("In this run only, for 1 hour at most.") } && !job.contains("Shorten the time"))
        #expect(job.contains { $0.contains("cylinder limits this to one run") && $0.contains("not check which command runs") })
        let wide = page(fixtures.jobRequest) { $0.pick(.job, of: $0.request!) }.spoken
        #expect(wide.contains { $0.contains("Until the job ends, for 5 hours at most.") } && !wide.contains { $0.contains("limits this") })
        let only = page(fixtures.jobOnlyRequest) { $0.confirm(0, true, of: $0.request!) }.spoken
        #expect(only.contains("Pick how long") && only.contains("Until the job ends") && !only.contains("Only this run"))
        let old = page(fixtures.jobRequestOnOldHub).spoken
        #expect(!old.contains("Until the job ends") && old.contains { $0.contains("can only pass on one run") })
        #expect(!page(fixtures.strongRequest).spoken.contains { $0.contains("Only this run") || $0.contains("which command") })
    }

    /// Whole, and named as the agent's.
    @Test func theCommandIsTheAgentsWords() throws {
        let command = try #require(fixtures.jobRequest.content?.command)
        #expect(page(fixtures.jobRequest).spoken.contains { $0.hasPrefix("An agent says: “") && $0.contains("Its command: \(command.text)") })
    }

    // MARK: Who decided

    @Test func theOrchestratorIsNotTheOwner() throws {
        let resolution = fixtures.approvedByOrchestrator, reason = try #require(resolution.orchestratorReason)
        let spoken = page(fixtures.wordRequest) { $0.phase = .decidedElsewhere(resolution, answerDropped: true) }.spoken
        #expect(spoken.contains("Your orchestrator approved this"))
        #expect(spoken.contains { $0.contains("“\(reason)”") && $0.contains("It is an agent too") })
        #expect(spoken.contains { $0.contains("did not count") } && !spoken.contains { $0.contains("Note:") })
        #expect(page(fixtures.wordRequest).spoken.contains { $0.contains("Your orchestrator may answer it too.") })
        #expect(!page(fixtures.strongRequest).spoken.contains { $0.contains("orchestrator") })
    }

    @Test func anAccessSaysWhatWasRefused() {
        let session = FixtureSession(fixtures)
        session.fixtureGrants.grants = [fixtures.partialGrant]
        let inbox = inbox(session)
        inbox.go(to: .access)
        let spoken = screen(inbox).spoken
        for thing in fixtures.partialGrant.refused { #expect(spoken.contains { $0.contains("Refused: ") && $0.contains(thing.text) }) }
    }

    /// Without verified bytes: title and result, no agent text.
    @Test func earlierRequests() throws {
        let gone = try #require(fixtures.earlierRequests.first { $0.content == nil })
        let session = FixtureSession(fixtures)
        session.fixturePending.earlier = [gone]
        let inbox = inbox(session)
        inbox.go(to: .earlier)
        let spoken = screen(inbox).spoken.joined(separator: "\n")
        #expect(spoken.contains(gone.title) && spoken.contains("Approved on mac") && !spoken.contains("“"))
    }

    // MARK: Pairing

    /// The words are on the phone alone. Both sides say that wrong ones will come.
    @Test func addingAPhone() async {
        for (name, phase) in fixtures.allDeviceAdminPhases {
            let inbox = inbox(FixtureSession(fixtures), admin: FixtureDeviceAdmin(fixtures, phase: phase))
            inbox.go(to: .addDevice)
            let screen = screen(inbox), spoken = screen.spoken.joined(separator: "\n")
            #expect(screen.colours > 3, "\(name)")
            if name.hasPrefix("claimed") {
                #expect(spoken.contains("confirm only the words you see there") && spoken.contains("wrong on purpose"))
                for word in Fixtures.words { #expect(!spoken.contains(word)) }
            }
            await letOthersRun()
        }
        let session = FixtureSession.unpaired(.fresh, fixtures)
        session.fixturePairing.phase = .keyCheck(
            words: Fixtures.words, ownerFingerprint: fixtures.offer.ownerFingerprint, expiresAt: fixtures.offer.expiresAt)
        let device = screen(inbox(session)).spoken.joined(separator: "\n")
        for word in Fixtures.words { #expect(device.contains(word)) }
        #expect(device.contains("wrong on purpose") && device.contains("up to three times"))
    }

    /// Each kind of key declares what it is. A debug build has keys without a lock, says so and can pair.
    @Test func pairingDeclaresWhatTheKeysAre() {
        let old = fixtures.offer
        func check(_ kind: PresenceAvailability, _ presence: DevicePresence?, _ button: String, warns: Bool) {
            let offer = OfferModel(
                hubAddress: old.hubAddress, ownerFingerprint: old.ownerFingerprint, expiresAt: old.expiresAt, source: old.source, presence: kind)
            let session = FixtureSession.unpaired(.fresh, fixtures)
            session.fixturePairing.phase = .offered(offer)
            #expect(offer.declaredPresence == presence)
            let screen = screen(inbox(session))
            #expect(screen.isEnabled(button) == (presence != nil))
            #expect(screen.spoken.contains { $0.contains("A test build") } == warns)
        }
        check(.biometry, .biometry, "Pair", warns: false)
        check(.passcodeOnly, .passcode, "Pair with the passcode", warns: false)
        check(.softwareOnly, .absent, "Pair", warns: true)
        check(.unavailable, nil, "Pair", warns: false)
    }
}
#endif
