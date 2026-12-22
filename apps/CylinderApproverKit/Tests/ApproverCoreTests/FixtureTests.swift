import ApprovalProtocol
import Foundation
import HubClient
import Observation
import Testing

@testable import ApproverCore

@MainActor
@Suite struct FixtureTests {
    private let fixtures = Fixtures.fixed

    @Test func explanationsKeepTheContractLimits() {
        for explanation in [Fixtures.shortExplanation, Fixtures.explanation, Fixtures.longExplanation] {
            #expect(explanation.what.count <= 160)
            #expect(explanation.why.count <= 400)
        }
        #expect(Fixtures.longExplanation.what.count > 140)
        #expect(Fixtures.longExplanation.why.count > 360)
    }

    @Test func agentTextIsOneLineWithoutControlCharacters() {
        let text = AgentExplanation(Fixtures.hostileExplanation)
        for line in [text.what.description, text.why.description] {
            #expect(!line.contains("\n") && !line.contains("\u{202E}") && !line.contains("\u{0007}"))
        }
        #expect(text.what.description.contains("[Approve here](https://example.com)"))
    }

    @Test func whatCanBeDecided() {
        #expect(fixtures.strongRequest.isDangerous && fixtures.strongRequest.canApprove)
        #expect(fixtures.strongRequest.risksToAcknowledge == [0, 1, 2])
        #expect(!fixtures.wordRequest.isDangerous && fixtures.wordRequest.risksToAcknowledge.isEmpty)
        #expect(fixtures.advisoryRequest.risksToAcknowledge.isEmpty)
        for request in [fixtures.unverifiedRequest, fixtures.unreadableRequest, fixtures.unknownKindRequest] {
            #expect(!request.canApprove && request.canDeny)
        }
        #expect(!fixtures.notDecidableRequest.canApprove && !fixtures.notDecidableRequest.canDeny)
    }

    @Test func approveNeedsEveryAcknowledgement() async {
        let decision = FixtureDecision(request: fixtures.strongRequest)
        await decision.approve(ApprovalInput(acknowledged: [0, 1]))
        #expect(decision.phase == .open)
        await decision.approve(ApprovalInput(acknowledged: [0, 1, 2]))
        #expect(decision.phase == .decidedHere(fixtures.approvedReceipt))
    }

    /// Screens hold `any …Providing`; SwiftUI must still see the change.
    @Test func changesAreObservedThroughTheProtocols() async {
        let session: any SessionProviding = FixtureSession(fixtures, pending: [fixtures.wordRequest])
        let decision = session.decision(for: fixtures.wordRequest.id)
        await confirmation { changed in
            withObservationTracking {
                _ = decision.phase
            } onChange: {
                changed()
            }
            await decision.deny(note: "use the reader profile")
        }
        #expect(decision.phase == .decidedHere(fixtures.deniedReceipt))
        #expect(session.decision(for: fixtures.wordRequest.id) === decision)
    }

    @Test func requestIDsAreUnique() {
        let requests = fixtures.allRequests.map(\.request).filter { $0.decidability == .onThisDevice && $0.lastRefusal == nil }
        #expect(Set(requests.map(\.id)).count == requests.count)
    }

    @Test func links() throws {
        func parse(_ text: String) throws -> ApproverLink? { ApproverLink.parse(try #require(URL(string: text))) }
        #expect(try parse("cylinder-approver://request/ar_1") == .request(id: "ar_1"))
        #expect(try parse("cylinder-approver://pending") == .pending)
        let pair = "cylinder-approver://pair?v=1&id=pr_1"
        #expect(try parse(pair) == .pair(link: pair))
        for other in ["cylinder-approver://request/g_1", "cylinder-approver://request/ar_1/x", "https://pending"] {
            #expect(try parse(other) == nil)
        }
    }
}
