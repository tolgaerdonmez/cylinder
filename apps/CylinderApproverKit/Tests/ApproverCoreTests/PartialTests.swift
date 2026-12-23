import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    /// Allowing only a part of a request (contract 1.11).
    @MainActor
    @Suite struct PartialTests {
        private func list(_ rig: Rig) async -> [String]? {
            (await rig.decisions.last?.fields["constraints"] as? [String: Any])?["capabilities"] as? [String]
        }

        private func receipt(_ flow: DecisionFlow) -> DecisionReceipt? {
            if case .decidedHere(let receipt) = flow.phase { receipt } else { nil }
        }

        @Test func aHarmlessOneStartsWithEverythingAndSendsNoList() async throws {
            let rig = try await Rig.live(.inPart)
            let flow = try await rig.open(rig.request(.partialRead))
            let shown = try #require(flow.request)
            #expect(!shown.isDangerous && shown.tickable == [0, 2, 4] && shown.partial?.included == [1, 3])
            #expect(flow.confirmed == [0, 2, 4] && flow.readiness == .ready)
            #expect(flow.answer.refused.isEmpty && flow.answer.ticked == 3 && !flow.answer.worksAsApp)
            await flow.approve(shown, ApprovalOptions())
            #expect(await rig.decisions.count == 1)
            #expect(await rig.decisions.last?.fields["constraints"] == nil)
            #expect(receipt(flow)?.allowed.count == 5 && receipt(flow)?.refused.isEmpty == true)
            #expect(rig.prompts.reasons == ["approve “github-reader on acme/app and 1 more” on devbox"])
        }

        @Test func whatIsShownAsRefusedIsWhatIsSigned() async throws {
            let rig = try await Rig.live(.inPart)
            let request = rig.request(.partialRead)
            let flow = try await rig.open(request)
            let shown = try #require(flow.request)
            // The whole second repository: what comes along goes with it.
            flow.confirm(2, false, of: shown)
            #expect(flow.answer.refused == [2, 3] && flow.answer.allowed == [0, 1, 4])
            #expect(flow.answer.ticked == 2 && flow.answer.tickable == 3 && flow.answer.worksAsApp)
            // What comes along has no tick of its own.
            flow.confirm(3, true, of: shown)
            #expect(flow.answer.refused == [2, 3])
            // A screen that does not say what is refused, or something else, gets no signature.
            for refused in [[], [2], [3], [0, 1], [0, 1, 2, 3, 4]] as [Set<Int>] {
                await flow.approve(shown, ApprovalOptions(refused: refused))
            }
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty && flow.phase == .open)
            await flow.approve(shown, ApprovalOptions(lifetime: .seconds(3600), refused: [2, 3]))
            #expect(
                await list(rig) == [
                    "github:acme/app#contents=read", "github:acme/app#metadata=read",
                    "secret:acme/ops/agent/registry-token#read",
                ])
            #expect(
                rig.prompts.reasons == ["approve 2 of 3 things of “github-reader on acme/app and 1 more” on devbox"])
            #expect(receipt(flow)?.refused.map(\.capability).first == "github:acme/site#contents=read")
            #expect(receipt(flow)?.refused.count == 2 && receipt(flow)?.allowed.count == 3)

            let id = request.subject?.grant
            await until("the grant is there") { rig.session.grants.grants.contains { $0.id.id == id } }
            let grant = try #require(rig.session.grants.grants.first { $0.id.id == id })
            #expect(grant.capabilities.count == 3 && grant.refused.count == 2)
            #expect(grant.mode == "app-bot" && grant.repos == ["acme/app"] && grant.decidedAt != nil)
        }

        @Test func aStrongOneStartsWithWhatIsAutomatic() async throws {
            let rig = try await Rig.live(.inPart)
            let flow = try await rig.open(rig.request(.partialFix))
            let shown = try #require(flow.request)
            #expect(shown.isDangerous && shown.tickable == [0, 1, 3] && shown.capabilitiesToConfirm.isEmpty)
            // Only what his rules allow anyway: a yes would give nothing.
            #expect(flow.confirmed == [3] && flow.readiness == .nothingAllowed)
            await flow.approve(shown, ApprovalOptions(refused: flow.answer.refused))
            #expect(await rig.decisions.isEmpty)
            flow.confirm(1, true, of: shown)
            #expect(flow.readiness == .ready && flow.answer.refused == [0] && flow.answer.worksAsApp)
            flow.confirm(3, false, of: shown)
            #expect(flow.answer.refused == [0, 3] && flow.readiness == .ready)
            await flow.approve(shown, ApprovalOptions(refused: [0, 3]))
            #expect(
                await list(rig) == ["github:acme/lib#pull-requests=write", "github:acme/lib#metadata=read"])
        }

        @Test func aSecretLeftOutKeepsTheOwnersName() async throws {
            let rig = try await Rig.live(.inPart)
            let flow = try await rig.open(rig.request(.partialRead))
            let shown = try #require(flow.request)
            flow.confirm(4, false, of: shown)
            #expect(flow.answer.refused == [4] && !flow.answer.worksAsApp)
            // Only the secret: no GitHub work is left that could appear under any name.
            flow.confirm(4, true, of: shown)
            flow.confirm(0, false, of: shown)
            flow.confirm(2, false, of: shown)
            #expect(flow.answer.allowed == [4] && !flow.answer.worksAsApp && flow.readiness == .ready)
            flow.confirm(4, false, of: shown)
            #expect(flow.answer.allowed.isEmpty && flow.readiness == .nothingAllowed)
        }

        @Test func aChangedRequestStartsAgain() async throws {
            let rig = try await Rig.live(.inPart)
            let request = rig.request(.partialRead)
            let flow = try await rig.open(request)
            let shown = try #require(flow.request)
            flow.confirm(0, false, of: shown)
            _ = try await rig.hub.addRequest(rig.request(.partialFix, id: request.id))
            await until("the new one is on screen") { flow.revision == 1 }
            #expect(flow.confirmed == [3] && flow.notice == .changed)
            // A tick and a yes that were meant for the old one.
            flow.confirm(0, true, of: shown)
            await flow.approve(shown, ApprovalOptions(refused: [0, 1]))
            #expect(flow.confirmed == [3])
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)

            // And into one that takes only everything.
            _ = try await rig.hub.addRequest(rig.request(.parserFix, id: request.id))
            await until("the third one is on screen") { flow.revision == 2 }
            #expect(flow.request?.partial == nil && flow.confirmed.isEmpty && flow.readiness == .unconfirmed([0, 1]))
        }

        @Test func withoutAnOfferItIsAllOrNothing() async throws {
            let rig = try await Rig.live(.inPart)
            let flow = try await rig.open(rig.request(.parserFix))
            let shown = try #require(flow.request)
            #expect(shown.partial == nil && shown.tickable == [0, 1])
            flow.confirm(0, true, of: shown)
            #expect(flow.readiness == .unconfirmed([1]) && flow.answer.refused.isEmpty)
            await flow.approve(shown, ApprovalOptions(refused: [1]))
            #expect(await rig.decisions.isEmpty)
            flow.confirm(1, true, of: shown)
            await flow.approve(shown, ApprovalOptions(refused: [2]))
            #expect(await rig.decisions.isEmpty)
            await flow.approve(shown, ApprovalOptions())
            #expect(await rig.decisions.count == 1)
            #expect(await rig.decisions.last?.fields["constraints"] == nil)
        }

        @Test func anOldHubGetsNoList() async throws {
            let rig = try await Rig.live(.jobAsksOldHub)
            let flow = try await rig.open(rig.request(.partialFix))
            let shown = try #require(flow.request)
            // The box offers it, but the hub would refuse the answer.
            #expect(shown.partial == nil && shown.tickable == [0, 1] && flow.confirmed.isEmpty)
            try await flow.tickAndApprove()
            #expect(await rig.decisions.count == 1)
            #expect(await list(rig) == nil && receipt(flow)?.refused.isEmpty == true)
        }

        @Test func theSameThingListedTwiceIsOneThing() throws {
            func one(_ name: String) -> RequestedCapability {
                RequestedCapability(
                    capability: name, text: name, verdict: .word, labels: [], access: .read, severity: .normal)
            }
            let names = ["deploy:a#run", "github:x/y#contents=read", "deploy:a#run", "github:x/y#metadata=read"]
            let request = ApprovalRequest(
                id: "ar_1", box: "devbox", tier: .word, title: "t",
                requester: Requester(role: .job, job: nil, harness: nil, parentGrant: nil),
                subject: GrantSubject(
                    grant: "g_1", profile: nil, repos: [], mode: "user", idleTtlMs: 1, maxTtlMs: 1,
                    partial: PartialOffer(required: ["github:x/y#metadata=read"])),
                prompt: RequestPrompt(
                    severity: .normal, capabilities: names.map(one), risk: [], explanation: Explanation(what: "a", why: "b")),
                createdAt: 0, expiresAt: 1, nonce: "", rosterVersion: 1)
            let choice = try #require(request.partialChoice)
            #expect(choice.pickable == [0, 1, 2] && choice.same(as: 0) == [0, 2])
            #expect(choice.allowed(by: [2]) == [0, 2] && choice.list(for: [2]) == ["deploy:a#run"])
            #expect(choice.list(for: [0, 1, 2]) == nil && choice.refused(by: [1]) == [0, 2])
        }

        /// A hub's list row and an unverified body offer nothing.
        @Test func onlyVerifiedBytesCount() async throws {
            let rig = try await Rig.live(.forgedRequest)
            for request in rig.session.pending.requests where request.failure != nil {
                #expect(!request.canApprove)
                let flow = try await rig.open(request.id)
                for tick in request.tickable { flow.confirm(tick, true, of: request) }
                await flow.approve(request, ApprovalOptions(refused: flow.answer.refused))
            }
            #expect(await rig.decisions.isEmpty)
        }

        @Test func grantsSayWhenTheyWereApproved() async throws {
            let rig = try await Rig.live(.quiet)
            let grants = rig.session.grants.grants
            // `harbor` is older than contract 1.11 and says neither.
            #expect(grants.filter { $0.id.box == "harbor" }.allSatisfy { $0.decidedAt == nil && $0.refused.isEmpty })
            #expect(grants.contains { $0.id.box == "harbor" })
            #expect(grants.filter { $0.id.box != "harbor" }.allSatisfy { $0.decidedAt != nil })
        }
    }
}
