import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct LaunchRouteTests {
        private func url(_ text: String) throws -> URL { try #require(URL(string: text)) }

        @Test func requestAndPending() async throws {
            let rig = try await Rig.live(.quiet)
            #expect(try await rig.session.open(url("cylinder-approver://request/ar_1")) == .request(id: "ar_1"))
            #expect(try await rig.session.open(url("cylinder-approver://pending")) == .pending)
            for other in [
                "cylinder-approver://request/g_1", "cylinder-approver://request/ar_1/decision",
                "cylinder-approver://request/ar_..%2Fdevices", "cylinder-approver://approve/ar_1", "https://pending",
            ] {
                #expect(try await rig.session.open(url(other)) == nil, "\(other)")
            }
        }

        @Test func pairLinkWhilePaired() async throws {
            let rig = try await Rig.live(.quiet)
            let trust = try #require(rig.session.link.pairing?.trust)
            let other = FakeHubs.make(scene: .quiet, now: Clock.start)
            let offer = await other.openPairing(hub: "https://other.example-tailnet.ts.net")
            let strange = Wire(other.transport)
            rig.others["https://other.example-tailnet.ts.net"] = strange
            #expect(try await rig.session.open(url(offer.link)) == .alreadyPaired)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            #expect(rig.session.pairing.phase == .paired)
            #expect(strange.calls.isEmpty && rig.session.link.pairing?.trust == trust)
        }

        @Test func pairLinkFromAnotherProgramOnlyProposes() async throws {
            let rig = Rig()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            // The link may be what starts the app.
            #expect(try await rig.session.open(url(offer.link)) == .pairing)
            guard case .offered(let model) = rig.session.pairing.phase else { return #expect(Bool(false)) }
            #expect(model.source == .openedByAnotherProgram && rig.wire.calls.isEmpty)
        }

        @Test func notificationOpensRequestOnly() async throws {
            let rig = try await Rig.live(.twoPending)
            await until("they are posted") { rig.notifier.posts.count == 2 }
            for post in rig.notifier.posts {
                let link = try #require(post.link)
                #expect(await rig.session.open(link) == .request(id: post.id))
                _ = rig.session.decision(for: post.id)
            }
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
        }
    }
}
