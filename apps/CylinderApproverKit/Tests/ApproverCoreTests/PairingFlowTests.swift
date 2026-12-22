import ApprovalKeys
import ApprovalProtocol
import FakeHub
import Foundation
import HubClient
import Synchronization
import Testing

@testable import ApproverCore

/// A key store on a device with another kind of presence, or one that fails.
struct OtherStore: KeyStore {
    var base: any KeyStore = KeyStores.inMemory()
    var presence = PresenceAvailability.biometry
    var loadError: KeyError?
    var saveError: KeyError?

    var kind: KeyStoreKind { .software }
    func presenceAvailability() async -> PresenceAvailability { presence }
    func makeKeys(presence: DevicePresence) async throws(KeyError) -> any DeviceKeys {
        try await base.makeKeys(presence: presence)
    }
    func load() async throws(KeyError) -> StoredPairing? {
        if let loadError { throw loadError }
        return try await base.load()
    }
    func save(_ keys: any DeviceKeys, trust: PairingTrust) async throws(KeyError) {
        if let saveError { throw saveError }
        try await base.save(keys, trust: trust)
    }
    func updateTrust(_ trust: PairingTrust) async throws(KeyError) { try await base.updateTrust(trust) }
    func wipe() async throws(KeyError) { try await base.wipe() }
}

extension CoreTests {
    @MainActor
    @Suite struct PairingFlowTests {
        // MARK: The offer

        @Test func validOffer() async throws {
            let rig = Rig()
            await rig.session.start()
            #expect(rig.session.phase == .unpaired(.fresh))
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: " \(offer.link)\n", source: .pasted)
            guard case .offered(let model) = rig.session.pairing.phase else { return #expect(Bool(false)) }
            #expect(model.hubAddress == Rig.tailnet && model.ownerFingerprint == offer.ownerFingerprint)
            #expect(model.source == .pasted)
            // Looking at an offer sends nothing and makes no key.
            #expect(rig.wire.calls.isEmpty && rig.prompts.reasons.isEmpty)
        }

        @Test func expiredOffer() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            rig.clock.advance(by: .seconds(601))
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            #expect(rig.session.pairing.phase == .failed(.offerExpired))
            #expect(rig.wire.calls.isEmpty)
        }

        @Test func offerExpiresWhileItIsShown() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            rig.clock.advance(by: .seconds(601))
            await rig.session.pairing.accept(deviceName: "phone", presence: .biometry)
            #expect(rig.session.pairing.phase == .failed(.offerExpired))
            #expect(rig.wire.calls.isEmpty && rig.prompts.reasons.isEmpty)
        }

        @Test(arguments: [DevicePlatform.ios, .macos])
        func addressesThePlatformAllows(platform: DevicePlatform) async throws {
            for address in ["http://127.0.0.1:7717", "unix:/tmp/hub.sock", "http://192.0.2.7:7717"] {
                let rig = Rig(platform: platform)
                await rig.session.start()
                let offer = await rig.hub.openPairing(hub: address)
                await rig.session.pairing.open(link: offer.link, source: .scanned)
                if platform == .macos, !address.contains("192") {
                    guard case .offered = rig.session.pairing.phase else { return #expect(Bool(false), "\(address)") }
                } else {
                    #expect(rig.session.pairing.phase == .failed(.addressNotAllowed(address)))
                }
                #expect(rig.wire.calls.isEmpty)
            }
        }

        @Test func badLinks() async throws {
            let rig = Rig()
            await rig.session.start()
            await rig.session.pairing.open(link: "https://example.com", source: .scanned)
            #expect(rig.session.pairing.phase == .failed(.badLink(.notAPairingLink)))
        }

        // MARK: Presence

        @Test func biometryCannotBeSwappedForLess() async throws {
            for (available, asked) in [
                (PresenceAvailability.biometry, DevicePresence.passcode), (.biometry, .absent),
                (.passcodeOnly, .absent),
                (.passcodeOnly, .biometry),
            ] {
                let rig = Rig(keys: OtherStore(presence: available))
                await rig.session.start()
                let offer = await rig.hub.openPairing(hub: Rig.tailnet)
                await rig.session.pairing.open(link: offer.link, source: .scanned)
                await rig.session.pairing.accept(deviceName: "phone", presence: asked)
                #expect(rig.session.pairing.phase == .failed(.noPresence), "\(available) \(asked)")
                #expect(rig.wire.calls.isEmpty)
            }
        }

        @Test func noPresenceAtAll() async throws {
            let rig = Rig(keys: OtherStore(presence: .unavailable))
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            #expect(rig.session.pairing.phase == .failed(.noPresence))
        }

        @Test func passcodeWhereNoBiometryIsEnrolled() async throws {
            let rig = Rig(keys: OtherStore(presence: .passcodeOnly))
            try await rig.pair(presence: .passcode)
            guard case .paired(let me) = rig.session.phase else { return #expect(Bool(false)) }
            #expect(me.presence == .passcode)
        }

        // MARK: The claim

        @Test func claim() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            let claims = Mutex<[PairingClaim]>([])
            rig.wire.handle { (call, _) async throws(TransportError) in
                if call.path.hasSuffix("/claim"),
                    let claim = try? ContractJSON.decoder().decode(PairingClaim.self, from: call.body)
                {
                    claims.withLock { $0.append(claim) }
                }
                return nil
            }
            let session = rig.session
            // A name no hub takes starts nothing.
            await session.pairing.accept(deviceName: "two\nlines", presence: .biometry)
            #expect(rig.prompts.reasons.isEmpty)
            let accept = Task { await session.pairing.accept(deviceName: "phone", presence: .biometry) }
            await until("the words are there") { if case .keyCheck = session.pairing.phase { true } else { false } }

            let claim = try #require(claims.withLock { $0.first })
            #expect(claim.isValid(forPairing: offer.id, secret: offer.secret))
            #expect(claim.kemKey != nil && claim.presence == .biometry && claim.model == "test1,1")
            #expect(rig.prompts.reasons == ["pair this device as an approver"])
            guard case .keyCheck(let words, let owner, _) = session.pairing.phase else { return }
            #expect(
                try words
                    == KeyCheckWords.words(
                        for: DevicePublicKeys(auth: claim.authKey, decide: claim.decideKey, kem: claim.kemKey)))
            #expect(owner == offer.ownerFingerprint)
            // Nothing is stored before the owner said yes.
            #expect(try await rig.keys.load() == nil)

            try await rig.hub.confirmPairing(offer.id, tiers: [.word, .strong])
            await accept.value
            #expect(session.pairing.phase == .paired)
            let stored = try #require(try await rig.keys.load())
            #expect(stored.trust.ownerKey == (await rig.hub.ownerKey) && stored.trust.deviceName == "phone")
            guard case .paired(let me) = session.phase else { return #expect(Bool(false)) }
            #expect(me.id == claim.authKey.deviceID && me.tiers == [.word, .strong])
            #expect(me.hubAddress == Rig.tailnet && me.ownerKeyFingerprint == offer.ownerFingerprint)
        }

        @Test func promptCancelled() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            rig.prompts.answer { () async throws(KeyError) in throw .presenceCancelled }
            await rig.session.pairing.accept(deviceName: "phone", presence: .biometry)
            #expect(rig.session.pairing.phase == .failed(.presenceCancelled))
            #expect(rig.wire.calls.isEmpty)
        }

        @Test func ownerRejects() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            let session = rig.session
            let accept = Task { await session.pairing.accept(deviceName: "phone", presence: .biometry) }
            await until("the claim is there") { if case .keyCheck = session.pairing.phase { true } else { false } }
            try await rig.hub.rejectPairing(offer.id)
            await accept.value
            #expect(session.pairing.phase == .failed(.rejected))
            #expect(try await rig.keys.load() == nil)
            #expect(session.phase == .unpaired(.fresh))
            // And again, from the start.
            try await rig.pair()
        }

        @Test func offerRunsOutUnanswered() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            let session = rig.session
            let accept = Task { await session.pairing.accept(deviceName: "phone", presence: .biometry) }
            await until("the claim is there") { if case .keyCheck = session.pairing.phase { true } else { false } }
            await rig.advance(by: .seconds(601))
            await accept.value
            #expect(session.pairing.phase == .failed(.offerExpired))
        }

        @Test func offerUsedByAnother() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            let thief = try await KeyStores.inMemory().makeKeys(presence: .biometry)
            let claim = try await PairingClaim.make(
                offer: offer, name: "other", platform: .ios, model: "", kem: nil, presence: .biometry, auth: thief.auth,
                decide: thief.decide(prompt: PresencePrompt(reason: "")))
            _ = try await rig.hub.transport.send(
                TransportRequest(
                    method: "POST", path: "/v1/pair/\(offer.id)/claim", body: ContractJSON.encoder().encode(claim)))
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            await rig.session.pairing.accept(deviceName: "phone", presence: .biometry)
            #expect(rig.session.pairing.phase == .failed(.offerUsed))
        }

        @Test func lostAnswersDoNotEndThePairing() async throws {
            let rig = Rig()
            await rig.session.start()
            let lost = Mutex(0)
            rig.wire.handle { (call, hub) async throws(TransportError) in
                // The first claim arrives and its answer does not; then two waits break.
                let count = lost.withLock { lost in
                    lost += 1
                    return lost
                }
                guard count <= 3 else { return nil }
                if count == 1 { _ = try await hub.send(call) }
                if count == 2 { return .refusal(409, .alreadyDecided) }
                throw .connectionLost
            }
            try await rig.pair()
            #expect(rig.session.pairing.phase == .paired)
        }

        @Test func hubUnreachable() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            rig.wire.cut(.other("no way"))
            await rig.session.pairing.accept(deviceName: "phone", presence: .biometry)
            #expect(rig.session.pairing.phase == .failed(.hub(.other("no way"))))
        }

        @Test func cancelStopsEverything() async throws {
            let rig = Rig()
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            let session = rig.session
            let accept = Task { await session.pairing.accept(deviceName: "phone", presence: .biometry) }
            await until("the claim is there") { if case .keyCheck = session.pairing.phase { true } else { false } }
            await session.pairing.cancel()
            try await rig.hub.confirmPairing(offer.id, tiers: [.word])
            await accept.value
            #expect(session.pairing.phase == .idle && session.phase == .unpaired(.fresh))
            #expect(try await rig.keys.load() == nil)
        }

        // MARK: Pinning

        /// The hub answers "confirmed" with somebody else's owner key, roster or device.
        @Test(arguments: ["key", "roster", "device"])
        func ownerMismatch(what: String) async throws {
            let rig = Rig()
            let other = FakeHubs.make(scene: .quiet, now: Clock.start)
            let stranger = try await Rig.helper(on: other)
            let strange = try await stranger.passOn(TransportRequest(method: "GET", path: "/v1/roster"))
                .decoded(RosterAnswer.self).roster
            let strangeKey = await other.ownerKey
            let ownKey = await rig.hub.ownerKey
            let own = try await Rig.helper(on: rig.hub).passOn(TransportRequest(method: "GET", path: "/v1/roster"))
                .decoded(RosterAnswer.self).roster
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            rig.wire.handle { (call, _) async throws(TransportError) in
                guard call.method == "GET" else { return nil }
                let status =
                    switch what {
                    case "key": PairingStatus(state: .confirmed, ownerKey: strangeKey, roster: strange)
                    case "roster": PairingStatus(state: .confirmed, ownerKey: ownKey, roster: strange)
                    // The owner's own roster, but without this device: a hub that is in a hurry.
                    default: PairingStatus(state: .confirmed, ownerKey: ownKey, roster: own)
                    }
                return .json(status)
            }
            await rig.session.pairing.accept(deviceName: "phone", presence: .biometry)
            #expect(rig.session.pairing.phase == .failed(.ownerMismatch))
            #expect(try await rig.keys.load() == nil)
            #expect(rig.session.phase == .unpaired(.fresh))
        }

        @Test func keysCannotBeStored() async throws {
            let rig = Rig(keys: OtherStore(saveError: .keychain(-25_299)))
            await rig.session.start()
            let offer = await rig.hub.openPairing(hub: Rig.tailnet)
            await rig.session.pairing.open(link: offer.link, source: .scanned)
            let session = rig.session
            let accept = Task { await session.pairing.accept(deviceName: "phone", presence: .biometry) }
            await until("the claim is there") { if case .keyCheck = session.pairing.phase { true } else { false } }
            try await rig.hub.confirmPairing(offer.id, tiers: [.word])
            await accept.value
            #expect(session.pairing.phase == .failed(.keys(.keychain(-25_299))))
            #expect(session.phase == .unpaired(.fresh))
        }

        // MARK: Starting again

        @Test func aStoredPairingIsUsedAgain() async throws {
            let rig = Rig()
            try await rig.pair()
            rig.session = rig.newSession()
            await rig.session.start()
            guard case .paired = rig.session.phase else { return #expect(Bool(false)) }
            await rig.goLive()
            #expect(rig.prompts.reasons.isEmpty)
        }

        @Test func keysThatCannotBeRead() async throws {
            for (error, phase) in [
                (KeyError.itemUnreadable, SessionPhase.unpaired(.keysUnreadable)),
                (.keychain(-25_308), .keysUnavailable(.keychain(-25_308))),
            ] {
                let rig = Rig(keys: OtherStore(loadError: error))
                await rig.session.start()
                #expect(rig.session.phase == phase)
            }
            #expect(KeyError.keychain(-25_308).isLocked && !KeyError.itemUnreadable.isLocked)
        }

        @Test func aStoredRosterOfAnotherOwnerIsNotUsed() async throws {
            let rig = Rig()
            try await rig.pair()
            let stored = try #require(try await rig.keys.load())
            let other = FakeHubs.make(scene: .quiet, now: Clock.start)
            let strange = try await Rig.helper(on: other).passOn(TransportRequest(method: "GET", path: "/v1/roster"))
                .decoded(RosterAnswer.self).roster
            let old = stored.trust
            try await rig.keys.save(
                stored.keys,
                trust: PairingTrust(
                    deviceID: old.deviceID, deviceName: old.deviceName, ownerKey: old.ownerKey, roster: strange,
                    rosterVersion: old.rosterVersion, hubURLs: old.hubURLs))
            rig.session = rig.newSession()
            await rig.session.start()
            #expect(rig.session.phase == .unpaired(.keysUnreadable))
        }

        // MARK: The end

        @Test func revoked() async throws {
            let rig = try await Rig.live(.twoPending)
            rig.session.save()
            let id = try #require(rig.session.link.deviceID)
            try await rig.hub.removeDevice(id)
            await until("the hub's word arrived") { rig.session.connection.saysDeviceWasRemoved }
            #expect(!rig.session.connection.allowsActions)
            await rig.session.forgetPairing()
            #expect(rig.session.phase == .unpaired(.removedByOwner))
            #expect(try await rig.keys.load() == nil)
            #expect(rig.session.pending.requests.isEmpty && rig.session.grants.grants.isEmpty)
            #expect(!FileManager.default.fileExists(atPath: rig.folder.appending(path: "snapshot-v1.json").path()))
            try await rig.pair()
        }

        @Test func unpair() async throws {
            let rig = try await Rig.live(.quiet)
            let flow = try await rig.open(rig.request(.readPulls))
            await rig.session.unpair()
            #expect(rig.session.phase == .unpaired(.unpairedHere))
            #expect(rig.wire.calls.contains("DELETE /v1/devices/self"))
            #expect(try await rig.keys.load() == nil)
            #expect(flow.request == nil && flow.readiness == .notPossible)
        }

        @Test func unpairWhileOffline() async throws {
            let rig = try await Rig.live(.quiet)
            rig.wire.cut(.timedOut)
            await rig.session.unpair()
            #expect(rig.session.phase == .unpaired(.unpairedHereOnly(removeCommand: "cy device remove phone")))
            #expect(try await rig.keys.load() == nil)
        }

        @Test func namesInACommandAreQuoted() {
            #expect(Session.shellWord("phone-2") == "phone-2")
            #expect(Session.shellWord("my phone") == "'my phone'")
            #expect(Session.shellWord("it's; rm -rf ~") == #"'it'\''s; rm -rf ~'"#)
            #expect(Session.shellWord("--all") == "-- '--all'")
        }

        @Test func deviceNames() {
            #expect(DeviceName.isAllowed("phone") && !DeviceName.isAllowed("") && !DeviceName.isAllowed(" "))
            #expect(!DeviceName.isAllowed(String(repeating: "a", count: 41)) && !DeviceName.isAllowed("a\u{202E}b"))
            #expect(DeviceName.suggestion(from: " Kitchen\niPad ") == "Kitchen iPad")
            #expect(DeviceName.suggestion(from: String(repeating: "é", count: 60)).count == 40)
            #expect(DeviceName.isAllowed(DeviceName.suggestion(from: "\n")))
        }
    }
}
