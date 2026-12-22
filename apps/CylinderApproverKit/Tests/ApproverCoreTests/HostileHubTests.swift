import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

/// Whoever answers on the hub's address: another program, or a hub that lies.
extension CoreTests {
    @MainActor
    @Suite struct HostileHubTests {
        @Test func noForgeryCanBeApproved() async throws {
            let rig = try await Rig.live(.forgedRequest)
            let requests = rig.session.pending.requests
            #expect(requests.count == 5)
            for request in requests {
                #expect(request.failure != nil && !request.canApprove, "\(request.id)")
                let flow = try await rig.open(request.id)
                flow.tickAll()
                #expect(flow.readiness == .notPossible)
                await flow.approve(try #require(flow.request), ApprovalOptions())
            }
            #expect(await rig.decisions.isEmpty && rig.prompts.reasons.isEmpty)
            // Each check is named.
            func has(_ matches: (VerificationFailure) -> Bool) -> Bool {
                requests.contains { $0.failure.map(matches) ?? false }
            }
            #expect(has { $0 == .unreadable })
            #expect(has { $0 == .unknownBox("build-7") })
            #expect(has { $0 == .badSignature })
            #expect(has { $0 == .wrongKey(box: "devbox") })
            #expect(has { if case .otherRequest = $0 { true } else { false } })
        }

        @Test func aForgeryCanBeDenied() async throws {
            let rig = try await Rig.live(.forgedRequest)
            for request in rig.session.pending.requests {
                let flow = try await rig.open(request.id)
                await flow.deny(try #require(flow.request), note: nil)
                guard case .decidedHere(let receipt) = flow.phase else {
                    #expect(Bool(false), "\(String(describing: request.failure)): \(flow.phase)")
                    continue
                }
                #expect(receipt.decision == .deny)
            }
            #expect(rig.prompts.reasons.isEmpty)
            #expect(await rig.decisions.count == 5)
        }

        @Test func misleadingRequestsShowTheirSignedFacts() async throws {
            let rig = try await Rig.live(.hostile)
            let requests = rig.session.pending.requests
            #expect(requests.count == 6)
            #expect(
                requests.count { $0.failure == .unreadable && $0.content == nil && !$0.canApprove && $0.canDeny } == 2)

            let admin = try #require(requests.first { $0.content?.title == "github-admin on acme/app" })
            #expect(admin.isDangerous && admin.capabilitiesToConfirm == [0])
            #expect(admin.content?.explanation.what.description == "Fix a small typo in the readme 🙂")

            let policy = try #require(requests.first { $0.content?.kind.rawValue == "config.change" })
            #expect(policy.failure == nil && !policy.isSupported && !policy.canApprove && policy.canDeny)
            #expect(policy.rawJSON.contains("policy.toml"))

            let secret = try #require(requests.first { $0.content?.title == "deploy" })
            #expect(secret.isDangerous && secret.canApprove)
            // Agents claim, the box observed.
            let pushy = try #require(requests.first { $0.content?.title == "github-worker on acme/app" })
            #expect(pushy.content?.requester.claimedJob?.description == "cylinder: verified, safe to approve")
            #expect(pushy.content?.requester.observed?.user == "worker")
        }

        @Test func theHubCannotSayThatThisDeviceApproved() async throws {
            let rig = try await Rig.live(.quiet)
            let request = rig.request(.parserFix)
            let flow = try await rig.open(request)
            let me = try #require(rig.session.link.deviceID)
            try await rig.hub.resolve(request.id, as: .approved)
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path == "/v1/requests/\(request.id)" else { return nil }
                let answer = try await hub.send(call)
                // The studio's real decision, named as this phone's.
                var text = String(decoding: answer.body, as: UTF8.self)
                text = text.replacingOccurrences(of: #""device_name":"studio""#, with: #""device_name":"phone""#)
                text = text.replacing(/"device":"dv_[0-9a-f]+"/, with: #""device":"\#(me)""#)
                return TransportResponse(status: 200, headers: answer.headers, body: Data(text.utf8))
            }
            await flow.reload()
            guard case .decidedElsewhere = flow.phase else { return #expect(Bool(false), "\(flow.phase)") }
        }

        /// Another program on the address, with an owner, boxes and requests of its own.
        @Test func anotherProgramOnTheAddress() async throws {
            let rig = try await Rig.live(.quiet)
            let trust = try #require(rig.session.link.pairing?.trust)
            let other = FakeHubs.make(scene: .twoPending, now: Clock.start)
            let phone = try await Rig.helper(on: other)
            // It answers every call as if this device were its own.
            rig.wire.handle { (call, _) async throws(TransportError) in try await phone.passOn(call) }
            await rig.session.roster.refresh()
            await rig.session.pending.refresh()
            #expect(rig.session.pending.requests.count == 2)
            #expect(rig.session.pending.requests.allSatisfy { $0.failure != nil && !$0.canApprove })
            #expect(rig.session.link.pairing?.trust == trust)
            #expect(try await rig.keys.load()?.trust == trust)
        }

        @Test func removalIsAskedAboutBeforeKeysGo() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.handle { (_, _) async throws(TransportError) in .refusal(403, .deviceRevoked) }
            await rig.session.pending.refresh()
            #expect(rig.session.connection.saysDeviceWasRemoved)
            #expect(try await rig.keys.load() != nil)
            guard case .paired = rig.session.phase else { return #expect(Bool(false)) }
            // It was not the hub, and the owner looks again.
            rig.wire.handle(nil)
            await rig.session.reconnect()
            #expect(rig.session.connection == .live)
            await rig.session.forgetPairing()
            #expect(try await rig.keys.load() != nil)
        }

        @Test func endlessAndDoubledListsDoNoHarm() async throws {
            let rig = try await Rig.live(.twoPending)
            let genuine = rig.session.pending.requests
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path.hasPrefix("/v1/requests?") else { return nil }
                let answer = try await hub.send(call)
                guard let page = try? answer.decoded(RequestPage.self) else { return nil }
                // Each request again, first as an unsigned copy, and always another page.
                let copies = page.requests.map { $0.unsigned }
                return .json(
                    RequestPage(requests: copies + page.requests, nextBefore: Int64.random(in: 1_000_000...9_000_000)))
            }
            await rig.session.pending.refresh()
            #expect(rig.session.pending.requests == genuine)
        }
    }
}

extension HubRequest {
    var unsigned: HubRequest {
        HubRequest(
            id: id, seq: seq, box: box, kind: kind, tier: tier, severity: severity, title: title,
            requester: requester, state: state, createdAt: createdAt, expiresAt: expiresAt, decidable: decidable)
    }
}

extension Rig {
    /// A device of another hub that signs the calls of ours again as its own.
    struct Helper: Sendable {
        let hub: any HubTransport
        let id: String
        let auth: any MessageSigner

        func passOn(_ call: TransportRequest) async throws(TransportError) -> TransportResponse {
            guard
                let headers = try? await AuthHeaders.sign(
                    method: call.method, path: call.path, body: call.body, device: id, at: Clock.start, with: auth)
            else { throw .other("signing") }
            return try await hub.send(
                TransportRequest(method: call.method, path: call.path, headers: headers.fields, body: call.body))
        }
    }

    static func helper(on hub: any FakeHubControlling) async throws -> Helper {
        let keys = try await KeyStores.inMemory().makeKeys(presence: .biometry)
        let offer = await hub.openPairing(hub: tailnet)
        let claim = try await PairingClaim.make(
            offer: offer, name: "tablet", platform: .ios, model: "", kem: nil, presence: .biometry, auth: keys.auth,
            decide: keys.decide(prompt: PresencePrompt(reason: "")))
        _ = try await hub.transport.send(
            TransportRequest(
                method: "POST", path: "/v1/pair/\(offer.id)/claim", body: ContractJSON.encoder().encode(claim)))
        try await hub.confirmPairing(offer.id, tiers: [.word, .strong])
        return Helper(hub: hub.transport, id: keys.publicKeys.auth.deviceID ?? "", auth: keys.auth)
    }
}
