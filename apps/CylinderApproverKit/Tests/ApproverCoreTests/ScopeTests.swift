import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    /// The scope of what a running job asks for (contract 1.9).
    @MainActor
    @Suite struct ScopeTests {
        private func constraints(_ rig: Rig) async -> [String: Any]? {
            await rig.decisions.last?.fields["constraints"] as? [String: Any]
        }

        private func receipt(_ flow: DecisionFlow) -> DecisionReceipt? {
            if case .decidedHere(let receipt) = flow.phase { receipt } else { nil }
        }

        @Test func onceIsPreselectedAndSigned() async throws {
            let rig = try await Rig.live(.jobAsks)
            let request = rig.request(.jobPush)
            let flow = try await rig.open(request)
            let shown = try #require(flow.request)
            #expect(
                shown.scopes
                    == ScopeOffer(choices: [.once, .job], onceLimit: .seconds(3600), jobLimit: .seconds(5 * 3600)))
            #expect(shown.content?.command?.text == "git push origin fix-empty-input")
            #expect(flow.scope == .once && shown.lifetimes(for: .once).isEmpty)
            flow.tickAll()
            // One run has no shorter lifetime.
            await flow.approve(shown, ApprovalOptions(lifetime: .seconds(300), scope: .once))
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
            try await flow.tickAndApprove()
            #expect(await constraints(rig) as? [String: String] == ["scope": "once"])
            #expect(rig.prompts.reasons == ["approve “github-worker on acme/lib” on devbox for only this run"])
            #expect(receipt(flow)?.scope == .once)
            let id = request.subject?.grant
            await until("the grant is there") { rig.session.grants.grants.contains { $0.id.id == id } }
            let grant = rig.session.grants.grants.first { $0.id.id == id }
            #expect(grant?.scope == .once && grant?.command?.text == "git push origin fix-empty-input")
            #expect(grant?.maxExpiresAt.map { $0 <= rig.clock.now.addingTimeInterval(3600) } == true)
            #expect(rig.session.grants.grants.contains { $0.scope == nil && $0.command == nil })
        }

        @Test func anotherPickWaitsAgainAndOnlyThePickOnScreenIsSigned() async throws {
            let rig = try await Rig.live(.jobAsks)
            let flow = try await rig.open(rig.request(.jobAnyRun))
            let shown = try #require(flow.request)
            #expect(shown.content?.command == nil)
            flow.tickAll()
            flow.pick(.once, of: shown)
            #expect(flow.readiness == .ready)
            flow.pick(GrantScope(rawValue: "week"), of: shown)
            #expect(flow.scope == .once && flow.readiness == .ready)
            flow.pick(.job, of: shown)
            #expect(flow.scope == .job && flow.readiness == .settling)
            #expect(flow.confirmed == shown.capabilitiesToConfirm)
            await flow.approve(shown, ApprovalOptions(scope: .job))
            #expect(await rig.decisions.isEmpty)
            await until("the second is over") { flow.readiness == .ready }
            // The options say something else than the screen.
            await flow.approve(shown, ApprovalOptions())
            await flow.approve(shown, ApprovalOptions(scope: .once))
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
            await flow.approve(shown, ApprovalOptions(lifetime: .seconds(3600), scope: .job))
            let sent = await constraints(rig)
            #expect(sent?["scope"] as? String == "job" && sent?["max_ttl_ms"] as? Int == 3_600_000)
            #expect(receipt(flow)?.scope == .job)
        }

        @Test func aChangedRequestForgetsThePick() async throws {
            let rig = try await Rig.live(.jobAsks)
            let request = rig.request(.jobPush)
            let flow = try await rig.open(request)
            let shown = try #require(flow.request)
            flow.pick(.job, of: shown)
            #expect(flow.scope == .job)
            _ = try await rig.hub.addRequest(rig.request(.trickyCommand, id: request.id))
            await until("the new one is on screen") { flow.revision == 1 }
            #expect(flow.scope == .once && flow.notice == .changed)
            flow.pick(.job, of: shown)
            #expect(flow.scope == .once)
        }

        @Test func theWideScopeAloneHasToBePicked() async throws {
            let rig = try await Rig.live(.jobAsks)
            let flow = try await rig.open(rig.request(.jobOnly))
            let shown = try #require(flow.request)
            #expect(shown.scopes?.choices == [.job] && flow.scope == nil && shown.lifetimes(for: nil).isEmpty)
            flow.tickAll()
            #expect(flow.readiness == .noScopePicked)
            flow.pick(.once, of: shown)
            for scope in [nil, GrantScope.once, .job] { await flow.approve(shown, ApprovalOptions(scope: scope)) }
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty && flow.scope == nil)
            flow.pick(.job, of: shown)
            #expect(flow.readiness == .settling)
            await until("the second is over") { flow.readiness == .ready }
            await flow.approve(shown, ApprovalOptions())
            #expect(await rig.decisions.isEmpty)
            await flow.approve(shown, ApprovalOptions(scope: .job))
            #expect(await constraints(rig)?["scope"] as? String == "job")
        }

        @Test func noOfferNoPickAndNothingInTheDecision() async throws {
            let rig = try await Rig.live(.quiet)
            // It comes from a job, but its box is older than scopes.
            let flow = try await rig.open(rig.request(.parserFix))
            let shown = try #require(flow.request)
            #expect(shown.scopes == nil && flow.scope == nil && shown.lifetimes(for: nil) == shown.shorterLifetimes)
            flow.pick(.once, of: shown)
            #expect(flow.scope == nil)
            flow.tickAll()
            await flow.approve(shown, ApprovalOptions(scope: .once))
            #expect(await rig.decisions.isEmpty)
            await flow.approve(shown, ApprovalOptions())
            #expect(await rig.decisions.count == 1)
            #expect(await constraints(rig) == nil && receipt(flow)?.scope == nil && receipt(flow) != nil)
        }

        @Test func anOldHubGetsNoScopeAndTheBoxTakesOneRun() async throws {
            let rig = try await Rig.live(.jobAsksOldHub)
            let request = rig.request(.jobPush)
            let flow = try await rig.open(request)
            let shown = try #require(flow.request)
            #expect(shown.scopes?.choices == [.once] && shown.scopes?.isSent == false)
            flow.pick(.job, of: shown)
            #expect(flow.scope == .once)
            try await flow.tickAndApprove(ApprovalOptions(scope: .once))
            #expect(await rig.decisions.count == 1)
            #expect(await constraints(rig) == nil && receipt(flow)?.scope == .once)
        }

        @Test func aHubThatBecameOlderIsNoticed() async throws {
            let rig = try await Rig.live(.jobAsks)
            let request = rig.request(.jobPush)
            let flow = try await rig.open(request)
            #expect(flow.request?.scopes?.isSent == true)
            await rig.hub.enter(.jobAsksOldHub)
            _ = try await rig.hub.addRequest(request)
            await flow.reload()
            flow.tickAll()
            await until("it can be approved") { flow.readiness == .ready }
            // The hub says that it started again just while it is asked what it can do.
            rig.wire.handle { (request, _) async throws(TransportError) in
                if request.path.hasSuffix("/info") { await flow.forgetOrder() }
                return nil
            }
            await flow.approve(try #require(flow.request), ApprovalOptions(scope: .once))
            guard case .refused = flow.notice else { return #expect(Bool(false), "\(String(describing: flow.notice))") }
            #expect(flow.phase == .open && flow.request?.scopes?.isSent == false)
            flow.tickAll()
            await until("it can be approved again") { flow.readiness == .ready }
            await flow.approve(try #require(flow.request), ApprovalOptions(scope: .once))
            #expect(receipt(flow)?.scope == .once)
        }

        @Test func onlyKnownScopesAreOffered() throws {
            func offer(_ names: [String], hub: Bool = true) -> ScopeOffer? {
                ScopeOffer(
                    GrantSubject(
                        grant: "g_1", profile: nil, repos: [], mode: "user", idleTtlMs: 1, maxTtlMs: 600_000,
                        scopes: names.map(GrantScope.init(rawValue:)), onceTtlMs: 3_600_000), hubTakesScope: hub)
            }
            #expect(offer(["job", "week", "once"])?.choices == [.once, .job])
            // The job ends sooner than one run may take.
            #expect(offer(["once"])?.onceLimit == .seconds(600))
            let later = try #require(offer(["week"]))
            #expect(later.choices == [.once] && !later.isSent)
            #expect(offer(["job"])?.choices == [.job] && offer(["job"])?.preselected == nil)
            #expect(offer(["job"], hub: false)?.preselected == .once)
        }
    }
}
