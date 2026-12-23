import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient
import Testing

@testable import ApproverUI

/// What holds for a request on every screen of both apps.
@MainActor
@Suite struct RequestModelTests {
    private let fixtures = Fixtures.fixed

    @Test func contentIsShownOnlyWhenItVerifies() {
        for (name, request) in fixtures.allRequests {
            #expect((request.verifiedContent == nil) == (request.failure != nil), "\(name)")
        }
        #expect(fixtures.unverifiedRequest.content != nil)
    }

    /// Each strong request that can be approved has something to tick, and approve is off until all of it is.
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
            #expect(!request.tickable.isEmpty && Drawn(request, nil).hasTicks)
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

    /// What has one name is one thing to pick, and what only comes along is none.
    @Test func eachThingIsPickedOnce() {
        #expect(Drawn(fixtures.partialReadRequest, nil).own == [0, 2, 4])
        #expect(Drawn(fixtures.strongRequest, nil).own == [0, 1, 2])
        #expect(Drawn(fixtures.unverifiedRequest, nil).own.isEmpty)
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

    /// The level that an orchestrator may decide too is not called the owner's.
    @Test func theLabelSaysWhoMayDecide() {
        #expect(Wording.tier(.word) == "you or orchestrator")
        for by in [DecidedBy.device, .ownerKey, .orchestrator, .quote, .policy] {
            #expect(Wording.decided("Approved", by: by, device: "phone")?.contains("your word") == false)
        }
        #expect(!Wording.unchecked(.once, isEnforced: false).contains("limits"))
        #expect(!Wording.unchecked(.once, isEnforced: nil).contains("limits"))
    }

    // MARK: Grants

    /// From the signed request where that is at hand, and never from bytes that do not verify, from another
    /// box, or from a request that was denied.
    @Test func aGrantSaysWhyItExists() throws {
        let grant = try #require(fixtures.grants.first { $0.id == GrantRef(box: "devbox", id: "g_91ab") })
        let signed = try #require(fixtures.earlierRequests.first { $0.content?.grant?.grant == "g_91ab" })
        func earlier(_ box: String, _ content: RequestContent?, _ state: RequestState) -> EarlierRequestModel {
            EarlierRequestModel(
                id: signed.id, box: box, title: signed.title, content: content,
                resolution: ResolutionModel(
                    state: state, decision: nil, decidedBy: .device, deviceName: nil, at: fixtures.now, note: nil))
        }
        #expect(GrantReason(grant, [signed])?.isSigned == true)
        #expect(GrantReason(grant, [signed])?.explanation == signed.content?.explanation)
        for other in [
            earlier("devbox", nil, .approved), earlier("harbor", signed.content, .approved),
            earlier("devbox", signed.content, .denied),
        ] { #expect(GrantReason(grant, [other])?.isSigned == false) }
    }

    /// A job's further grants stand under its first one. None vanishes, whatever a hub says.
    @Test func whatAJobGotStandsUnderItsGrant() {
        func made(_ id: String, from parent: String) -> GrantModel {
            let base = fixtures.grants[0]
            return GrantModel(
                id: GrantRef(box: base.id.box, id: id), state: base.state, tier: base.tier, title: base.title,
                summary: "", explanation: nil, claimedJob: nil, claimedHarness: nil, requester: .job, profile: nil,
                repos: [], mode: "user", capabilities: [], decidedBy: .device, deviceName: nil,
                parent: GrantRef(box: base.id.box, id: parent), children: [], createdAt: fixtures.now, lastUsedAt: nil,
                idleExpiresAt: nil, maxExpiresAt: nil, ending: nil, reportedAt: fixtures.now, startedAt: nil)
        }
        let parent = fixtures.grants[0], other = fixtures.grants[1], jobs = fixtures.jobGrants
        let rows = GrantModel.underTheirParents([jobs[0], other, parent, jobs[1]])
        #expect(rows.map(\.grant.id.id) == [other, parent, jobs[0], jobs[1]].map(\.id.id))
        #expect(rows.map(\.isUnder) == [false, false, true, true])
        let circle = [made("a", from: "b"), made("b", from: "a"), made("c", from: "c")]
        #expect(Set(GrantModel.underTheirParents(circle + [jobs[0]]).map(\.grant.id.id)) == ["a", "b", "c", jobs[0].id.id])
    }
}
