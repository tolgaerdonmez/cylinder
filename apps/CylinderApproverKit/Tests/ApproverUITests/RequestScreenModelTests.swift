import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient
import Testing

@testable import ApproverUI

/// What a request screen shows, in which order, and what can be done there.
@MainActor
@Suite struct RequestScreenModelTests {
    private let fixtures = Fixtures.fixed
    private typealias Plan = RequestPlan

    @Test func aDangerousRequestComesInItsOrder() {
        let plan = Plan(fixtures.strongRequest, .open)
        #expect(plan.parts == [.danger, .requester, .words, .risks, .capabilities, .terms, .note])
        #expect(plan.firstFact == .risks)
        #expect(plan.actions == .dangerous)
        let columns = plan.columns
        #expect(columns.top == [.danger] && columns.agent == [.requester, .words])
        #expect(columns.facts == [.risks, .capabilities, .terms])
    }

    @Test func aHarmlessRequestComesInItsOrder() {
        let plan = Plan(fixtures.advisoryRequest, .open)
        #expect(plan.parts == [.requester, .summary, .words, .capabilities, .risks, .terms, .note])
        #expect(plan.firstFact == .capabilities)
        #expect(plan.actions == .normal)
        #expect(plan.columns.top.isEmpty)
        // Word tier with severity `elevated` is still harmless.
        #expect(fixtures.advisoryRequest.content?.severity == .elevated)
    }

    /// Nothing on the plan is lost in the two columns, except the line that only sums up what stands
    /// right there, and the note, which is next to the buttons.
    @Test func theColumnsHoldEveryPart() {
        for (name, request) in fixtures.allRequests {
            for (_, phase) in fixtures.allDecisionPhases {
                let plan = Plan(request, phase)
                let columns = plan.columns
                let shown = Set(columns.top + columns.agent + columns.facts)
                #expect(shown == Set(plan.parts).subtracting([.summary, .note]), "\(name)")
            }
        }
    }

    /// The agent's words are never without cylinder's facts, and only from bytes that verify.
    @Test func agentWordsOnlyWithFactsAndASignature() {
        for (name, request) in fixtures.allRequests {
            for (phaseName, phase) in fixtures.allDecisionPhases {
                let parts = Plan(request, phase).parts
                if parts.contains(.words) || parts.contains(.requester) {
                    #expect(request.failure == nil, "\(name), \(phaseName)")
                    #expect(parts.contains(.capabilities) || parts.contains(.risks), "\(name), \(phaseName)")
                }
                if request.failure != nil, phase != .loading { #expect(parts.contains(.notVerified)) }
            }
        }
    }

    @Test func contentIsShownOnlyWhenItVerifies() {
        for (name, request) in fixtures.allRequests {
            #expect((request.verifiedContent == nil) == (request.failure != nil), "\(name)")
        }
        #expect(fixtures.unverifiedRequest.content != nil)
    }

    /// The headline is the agent's claim, so cylinder's facts have to be gone through: each strong
    /// request that can be approved has something to tick, and approve is off until all of it is.
    @Test func noStrongRequestIsApprovedWithoutTicks() throws {
        func strong(_ capabilities: [RequestedCapability]) throws -> RequestModel {
            let old = fixtures.strongRequest
            let content = try #require(old.content)
            return RequestModel(
                id: old.id, box: old.box, boxIsEnforced: old.boxIsEnforced,
                content: RequestContent(
                    title: content.title, kind: content.kind, tier: .strong, severity: content.severity,
                    requester: content.requester, explanation: content.explanation, capabilities: capabilities,
                    risks: content.risks, grant: content.grant, createdAt: content.createdAt, expiresAt: content.expiresAt),
                failure: nil, isSupported: true, decidability: .onThisDevice, shorterLifetimes: [], lastRefusal: nil,
                rawJSON: old.rawJSON, digest: old.digest, boxKeyFingerprint: old.boxKeyFingerprint)
        }
        let automatic = RequestedCapability(
            capability: "github:acme/lib#metadata=read", text: "Read repository details of acme/lib", verdict: .auto,
            labels: [], access: .read, severity: .normal)
        let onlyAutomatic = try strong([automatic, automatic])
        #expect(onlyAutomatic.canApprove && onlyAutomatic.capabilitiesToConfirm == [0, 1])
        #expect(try !strong([]).canApprove)

        for request in fixtures.allRequests.map(\.request) + [onlyAutomatic] where request.isDangerous && request.canApprove {
            #expect(!request.tickable.isEmpty)
            let parts = Plan(request, .open).parts
            let words = try #require(parts.firstIndex(of: .words)), facts = try #require(parts.firstIndex(of: .capabilities))
            #expect(words < facts)
            // The risk lines are passed on the way to the ticks.
            if let risks = parts.firstIndex(of: .risks) { #expect(words < risks && risks < facts) }
            let decision = FixtureDecision(fixtures, request: request)
            // What needs him by itself is never ticked for him.
            let needsHim = request.partial == nil
                ? request.capabilitiesToConfirm : request.tickable.subtracting(request.startingTicks)
            #expect(!needsHim.isEmpty && decision.readiness != .ready)
            for index in needsHim.sorted() {
                if request.partial == nil { #expect(decision.readiness != .ready) }
                decision.confirm(index, true, of: request)
            }
            if let offer = request.scopes, offer.preselected == nil {
                #expect(decision.readiness == .noScopePicked)
                decision.pick(offer.choices[0], of: request)
            }
            #expect(decision.readiness == .ready)
        }
    }

    @Test func approveIsOfferedOnlyWhereItIsPossible() {
        for (name, request) in fixtures.allRequests {
            for (phaseName, phase) in fixtures.allDecisionPhases {
                let actions = Plan(request, phase).actions
                let offers = actions == .normal || actions == .dangerous
                let isOpen = phase == .open || phase == .working(.approve) || phase == .working(.deny)
                #expect(offers == (isOpen && request.canApprove), "\(name), \(phaseName)")
                if offers { #expect((actions == .dangerous) == request.isDangerous, "\(name)") }
            }
        }
        #expect(Plan(fixtures.unverifiedRequest, .open).actions == .denyOnly)
        #expect(Plan(fixtures.unreadableRequest, .open).actions == .denyOnly)
        #expect(Plan(fixtures.unknownKindRequest, .open).actions == .denyOnly)
        #expect(Plan(fixtures.notDecidableRequest, .open).actions == .none)
        #expect(Plan(fixtures.strongRequest, .expired).actions == .close)
        #expect(Plan(fixtures.strongRequest, .notDelivered(.approve, .tailnetOff)).actions == .sendAgain)
        #expect(Plan(nil, .notFound) == Plan(nil, .unavailable(.tailnetOff)))
        #expect(Plan(nil, .open).actions == .none)
    }

    @Test func theDangerBandSaysWhat() throws {
        #expect(Wording.danger(try #require(fixtures.strongRequest.content)) == "write access · labelled release")
        #expect(
            Wording.danger(try #require(fixtures.longRequest.content))
                == "admin access · labelled staging · labelled touches payments, ask first")
        // Nothing it could name: cylinder's title.
        #expect(Wording.danger(try #require(fixtures.unknownKindRequest.content)) == "change of the policy on devbox")
    }

    /// An access word this app does not know counts as the widest.
    @Test func unknownAccessIsNotHidden() throws {
        let content = try #require(fixtures.strongRequest.content)
        let odd = RequestedCapability(
            capability: "x", text: "x", verdict: .word, labels: [], access: Access(rawValue: "own"), severity: .normal)
        let changed = RequestContent(
            title: content.title, kind: content.kind, tier: content.tier, severity: content.severity,
            requester: content.requester, explanation: content.explanation, capabilities: content.capabilities + [odd],
            risks: [], grant: content.grant, createdAt: content.createdAt, expiresAt: content.expiresAt)
        #expect(changed.highestAccess == Access(rawValue: "own"))
    }

    @Test func theNoteStaysOneLineOf200() {
        #expect(NoteText.clean("use the reader profile") == "use the reader profile")
        #expect(NoteText.clean("one\ntwo\u{202E}three") == "one two three")
        #expect(NoteText.clean(String(repeating: "a", count: 300)).count == 200)
        // Counted in Unicode scalars, as the box does.
        #expect(NoteText.clean(String(repeating: "👩‍👩‍👧‍👦", count: 60)).unicodeScalars.count <= 200)
        #expect(NoteText.toSend("  ") == nil && NoteText.toSend(" ok ") == "ok")
        #expect(DecisionNote.isAllowed(NoteText.clean("\u{0007}\u{2028}" + String(repeating: "é", count: 999))))
    }

    @Test func linksLeadToTheirPlace() {
        let navigation = ApproverNavigation()
        navigation.showsSettings = true
        navigation.follow(.request(id: "ar_1"))
        #expect(navigation.place == .requests && navigation.openRequest == "ar_1" && !navigation.showsSettings)
        navigation.open(.grant(GrantRef(box: "devbox", id: "g_1")))
        #expect(navigation.place == .access && navigation.openRequest == nil)
        navigation.follow(.pending)
        #expect(navigation.place == .requests && navigation[path: .requests].isEmpty)
        navigation.follow(.alreadyPaired)
        #expect(navigation.showsAlreadyPaired)
    }
}
