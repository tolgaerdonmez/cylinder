import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Testing

@testable import ApproverCore

extension CoreTests {
    @MainActor
    @Suite struct RosterTests {
        @Test func newDeviceNotice() async throws {
            let rig = try await Rig.live(.newDevice)
            await rig.advance(by: .seconds(11))
            await until("it is announced") { rig.session.roster.notices.count == 1 }
            let notice = try #require(rig.session.roster.notices.first)
            #expect(notice.change == .added && notice.deviceName == "kitchen tablet")
            await until("and notified once") { rig.notifier.posts.count == 1 }
            #expect(rig.notifier.posts[0].title == "New approver device")

            // It stays until dismissed, also over a restart.
            rig.session.save()
            rig.session = rig.newSession()
            await rig.session.start()
            #expect(rig.session.roster.notices == [notice])
            await rig.goLive()
            rig.session.roster.dismiss(notice)
            #expect(rig.session.roster.notices.isEmpty)
            await until("its notification goes") { rig.notifier.shown.isEmpty }
            #expect(rig.notifier.posts.count == 1)

            let id = try #require(rig.session.roster.devices.first { $0.name == "kitchen tablet" }?.id)
            try await rig.hub.removeDevice(id)
            await until("the removal is announced") { rig.session.roster.notices.first?.change == .removed }
        }

        @Test func anOlderOrForeignRosterChangesNothing() async throws {
            let rig = try await Rig.live(.quiet)
            let old = try #require(rig.session.link.roster)
            try await rig.hub.confirmPairing(try await claimAnother(rig), tiers: [.word])
            await until("the newer one is held") { rig.session.link.roster != old }
            let held = try #require(rig.session.link.pairing?.trust)
            #expect(held.rosterVersion > old.roster.version)
            #expect(try await rig.keys.load()?.trust == held)
            rig.wire.handle { (call, _) async throws(TransportError) in
                call.path == "/v1/roster" ? .json(RosterAnswer(roster: old.signed, boxes: [])) : nil
            }
            await rig.session.roster.refresh()
            #expect(rig.session.link.pairing?.trust == held)
        }

        /// The owner's own signature is enough: nobody has to ask.
        @Test func anOwnerSignedRosterWithoutThisDeviceEndsThePairing() async throws {
            let rig = try await Rig.live(.quiet)
            let tablet = try await Rig.helper(on: rig.hub)
            rig.wire.handle { (call, _) async throws(TransportError) in
                call.path == "/v1/roster" ? try await tablet.passOn(call) : nil
            }
            try await rig.hub.removeDevice(try #require(rig.session.link.deviceID))
            await rig.session.roster.refresh()
            await until("the pairing ended") { rig.session.phase == .unpaired(.removedByOwner) }
            #expect(try await rig.keys.load() == nil)
        }

        private func claimAnother(_ rig: Rig) async throws -> String {
            let keys = try await KeyStores.inMemory().makeKeys(presence: .biometry)
            let offer = await rig.hub.openPairing(hub: "https://new.example-tailnet.ts.net")
            let claim = try await PairingClaim.make(
                offer: offer, name: "tablet", platform: .ios, model: "", kem: nil, presence: .biometry, auth: keys.auth,
                decide: keys.decide(prompt: PresencePrompt(reason: "")))
            _ = try await rig.hub.transport.send(
                TransportRequest(
                    method: "POST", path: "/v1/pair/\(offer.id)/claim", body: ContractJSON.encoder().encode(claim)))
            return offer.id
        }

        /// The fake's roster puts the address of the newest device first.
        @Test func rosterNamesANewAddress() async throws {
            let rig = try await Rig.live(.quiet)
            let new = Wire(rig.hub.transport)
            rig.others["https://new.example-tailnet.ts.net"] = new
            try await rig.hub.confirmPairing(try await claimAnother(rig), tiers: [.word])
            await until("the app moved") { rig.session.connection == .live && new.calls.contains("GET /v1/events") }
            rig.wire.forget()
            await rig.session.pending.refresh()
            #expect(rig.wire.calls.isEmpty)
            guard case .paired(let me) = rig.session.phase else { return #expect(Bool(false)) }
            #expect(me.hubAddress == "https://new.example-tailnet.ts.net")
            #expect(try await rig.keys.load()?.trust.hubURLs.first == "https://new.example-tailnet.ts.net")
        }

        @Test func theMacKeepsTheAddressItPairedWith() throws {
            func addresses(_ paired: [String], _ urls: [String], _ platform: DevicePlatform) -> [String] {
                let roster = Roster(
                    version: 1, issuedAt: 0, ownerKey: PublicKey(""), hub: .init(urls: urls), boxes: [], devices: [])
                return HubLink.addresses(paired: paired, roster: roster, platform: platform)
            }
            let local = "unix:/tmp/hub.sock"
            #expect(addresses([local], ["https://a.ts.net"], .macos) == [local, "https://a.ts.net"])
            #expect(
                addresses([local, "https://a.ts.net"], ["https://b.ts.net"], .macos) == [local, "https://b.ts.net"])
            #expect(addresses(["https://a.ts.net"], ["https://b.ts.net"], .ios) == ["https://b.ts.net"])
            // Nothing this platform can use: stay where we are.
            #expect(addresses(["https://a.ts.net"], ["http://127.0.0.1:1", "x"], .ios) == ["https://a.ts.net"])
        }

        /// Another address in an unsigned answer is no reason to go there.
        @Test func unsignedHint() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.handle { (_, _) async throws(TransportError) in
                TransportResponse(
                    status: 307, headers: ["Location": "https://evil.example-tailnet.ts.net"],
                    body: Data(#"{"hub":{"urls":["https://evil.example-tailnet.ts.net"]}}"#.utf8))
            }
            let evil = Wire(rig.hub.transport)
            rig.others["https://evil.example-tailnet.ts.net"] = evil
            await rig.session.roster.refresh()
            await rig.session.reconnect()
            #expect(evil.calls.isEmpty)
            #expect(rig.session.link.pairing?.trust.hubURLs == [Rig.tailnet])
        }

        @Test func staleBox() async throws {
            let rig = try await Rig.live(.quiet)
            let harbor = try #require(rig.session.roster.boxes.first { $0.id == "harbor" })
            #expect(!harbor.isFresh && harbor.isEnforced && harbor.lastSeenAt != nil && harbor.activeGrants == 1)
            let mac = try #require(rig.session.roster.boxes.first { $0.id == "mac" })
            #expect(mac.isFresh && !mac.isEnforced && mac.keyFingerprint.count == 16)
        }

        /// The hub reports a box and a device that the owner never signed for.
        @Test func reportsAddNoBoxAndNoDevice() async throws {
            let rig = try await Rig.live(.quiet)
            let (boxes, devices) = (rig.session.roster.boxes, rig.session.roster.devices)
            rig.wire.handle { (call, hub) async throws(TransportError) in
                guard call.path == "/v1/roster", let answer = try? (try await hub.send(call)).decoded(RosterAnswer.self)
                else {
                    return nil
                }
                let fakes = answer.boxes.map {
                    BoxStatus(
                        name: $0.name, kind: "x", enforced: !$0.enforced, keyFingerprint: "0",
                        lastSeenAt: $0.lastSeenAt,
                        pending: $0.pending, activeGrants: $0.activeGrants, fresh: $0.fresh)
                }
                let extra = BoxStatus(
                    name: "evil", kind: "linux", enforced: true, keyFingerprint: "0", lastSeenAt: nil, pending: 0,
                    activeGrants: 0, fresh: true)
                return .json(RosterAnswer(roster: answer.roster, boxes: fakes + [extra]))
            }
            await rig.session.roster.refresh()
            #expect(rig.session.roster.boxes.map(\.id) == boxes.map(\.id))
            #expect(rig.session.roster.boxes.map(\.isEnforced) == boxes.map(\.isEnforced))
            #expect(rig.session.roster.devices.map(\.id) == devices.map(\.id))
        }
    }
}

extension CoreTests {
    @MainActor
    @Suite struct DevicesModelTests {
        @Test func thisDeviceIsMarked() async throws {
            let rig = try await Rig.live(.quiet)
            let devices = rig.session.roster.devices
            #expect(devices.count == 2 && devices.filter(\.isThisDevice).map(\.name) == ["phone"])
            #expect(devices.first { $0.name == "studio" }?.tiers == [.word, .strong])
            let flow = try await rig.open(rig.request(.readPulls))
            await flow.deny(try #require(flow.request), note: nil)
            await rig.session.roster.refresh()
            #expect(rig.session.roster.devices.first(where: \.isThisDevice)?.lastDecisionAt != nil)
        }

        /// Removing another device needs the owner's key: only the Mac has an object for it, and that
        /// one runs `cy`.
        @Test func onlyTheMacRemovesDevices() {
            #if os(macOS)
            #expect(DeviceAdmins.live() != nil)
            #else
            #expect(DeviceAdmins.live() == nil)
            #endif
        }
    }
}
