import ApprovalProtocol
import Foundation
import Testing

@testable import ApprovalKeys

/// The rules every backend shares, with software keys and an item in memory.
@Suite struct KeyStoreTests {
    let message = Data("a message".utf8)
    let prompt = PresencePrompt(reason: "Approve github-worker on devbox")

    // approver-kit: "Approve asks for presence"
    @Test func approveAsksForPresenceOncePerSignature() async throws {
        let prompts = Prompts()
        let keys = try await KeyStores.inMemory(onPresence: { p throws(KeyError) in try prompts.step(p) })
            .makeKeys(presence: .biometry)
        let decide = keys.decide(prompt: prompt)
        #expect(prompts.reasons.isEmpty)

        let first = try await decide.sign(message)
        #expect(prompts.reasons == [prompt.reason])
        _ = try await decide.sign(message)
        #expect(prompts.reasons.count == 2)
        #expect(keys.publicKeys.decide.verifies(first, over: message))
        #expect(!keys.publicKeys.auth.verifies(first, over: message))
    }

    // approver-kit: "Deny needs no presence"
    @Test func denyAndCommandsShowNoPrompt() async throws {
        let prompts = Prompts()
        let keys = try await KeyStores.inMemory(onPresence: { p throws(KeyError) in try prompts.step(p) })
            .makeKeys(presence: .biometry)
        let signature = try await keys.auth.sign(message)
        #expect(keys.publicKeys.auth.verifies(signature, over: message))
        #expect(prompts.reasons.isEmpty)
    }

    @Test func aDismissedPromptSignsNothing() async throws {
        let prompts = Prompts(answer: .presenceCancelled)
        let keys = try await KeyStores.inMemory(onPresence: { p throws(KeyError) in try prompts.step(p) })
            .makeKeys(presence: .biometry)
        #expect(await keyError { try await keys.decide(prompt: prompt).sign(message) } == .presenceCancelled)
    }

    @Test func aCancelledTaskSignsNothing() async throws {
        let keys = try await KeyStores.inMemory(onPresence: { _ throws(KeyError) in
            // The finger comes, but too late.
            try? await Task.sleep(for: .seconds(60))
        }).makeKeys(presence: .biometry)
        let signing = Task { try await keys.decide(prompt: prompt).sign(message) }
        signing.cancel()
        #expect(await keyError { try await signing.value } == .presenceCancelled)
    }

    @Test func theThreeKeysDiffer() async throws {
        let keys = try await KeyStores.inMemory().makeKeys(presence: .absent).publicKeys
        #expect(Set([keys.auth, keys.decide, try #require(keys.kem)]).count == 3)
    }

    @Test func nothingIsStoredBeforeSave() async throws {
        let store = KeyStores.inMemory()
        _ = try await store.makeKeys(presence: .absent)
        #expect(try await store.load() == nil)
        #expect(await keyError { try await store.wipe() } == nil)
    }

    @Test func aSavedPairingComesBack() async throws {
        let store = KeyStores.inMemory()
        let keys = try await store.makeKeys(presence: .biometry)
        let trust = trust(for: keys)
        try await store.save(keys, trust: trust)

        let loaded = try #require(try await store.load())
        #expect(loaded.trust == trust)
        #expect(loaded.keys.publicKeys == keys.publicKeys)
        #expect(loaded.keys.presence == .biometry)
        let signature = try await loaded.keys.decide(prompt: prompt).sign(message)
        #expect(keys.publicKeys.decide.verifies(signature, over: message))

        try await store.wipe()
        #expect(try await store.load() == nil)
    }

    @Test func pairingAgainReplacesTheOldKeys() async throws {
        let store = KeyStores.inMemory()
        for _ in 0..<2 {
            let keys = try await store.makeKeys(presence: .absent)
            try await store.save(keys, trust: trust(for: keys))
            #expect(try await store.load()?.keys.publicKeys == keys.publicKeys)
        }
    }

    @Test func aNewerRosterKeepsTheKeys() async throws {
        let store = KeyStores.inMemory()
        let keys = try await store.makeKeys(presence: .absent)
        try await store.save(keys, trust: trust(for: keys))
        let newer = trust(for: keys, version: 8, roster: "bmV3ZXI", hubs: ["https://other.example"])
        try await store.updateTrust(newer)
        let loaded = try #require(try await store.load())
        #expect(loaded.trust == newer)
        #expect(loaded.keys.publicKeys == keys.publicKeys)
    }

    @Test func trustNeverGoesBack() async throws {
        let store = KeyStores.inMemory()
        let keys = try await store.makeKeys(presence: .absent)
        let held = trust(for: keys)
        #expect(await keyError { try await store.updateTrust(held) } == .itemMissing)
        try await store.save(keys, trust: held)
        for refused in [
            trust(for: keys, version: 6),
            trust(for: keys, owner: PublicKey("ed25519:another"), version: 8),
            // The same version with other content.
            trust(for: keys, version: 7, roster: "b3RoZXI"),
        ] {
            #expect(await keyError { try await store.updateTrust(refused) } == .trustRollback)
        }
        #expect(try await store.load()?.trust == held)
        // Another hub address for the roster that is held.
        try await store.updateTrust(trust(for: keys, hubs: ["https://other.example"]))
    }

    @Test func aDeviceIdThatIsNotTheAuthKeysIsRefused() async throws {
        let store = KeyStores.inMemory()
        let keys = try await store.makeKeys(presence: .absent)
        let other = try await store.makeKeys(presence: .absent)
        #expect(await keyError { try await store.save(keys, trust: trust(for: other)) } != nil)
        #expect(try await store.load() == nil)
    }

    @Test func keysOfAnotherKindAreNotStored() async throws {
        let enclave = PairingKeyStore(
            kind: .dataProtection, source: EnclaveKeySource(hardware: FakeHardware()), storage: MemoryStorage())
        let software = KeyStores.inMemory()
        let keys = try await software.makeKeys(presence: .biometry)
        #expect(await keyError { try await enclave.save(keys, trust: trust(for: keys)) } != nil)
        let enclaveKeys = try await enclave.makeKeys(presence: .biometry)
        #expect(await keyError { try await software.save(enclaveKeys, trust: trust(for: enclaveKeys)) } != nil)
    }

    @Test func keysPrintAsNothing() async throws {
        let source = SoftwareKeySource(presences: [.absent], onPresence: { _ in })
        let material = try source.make(presence: .absent)
        let keys = try SourcedDeviceKeys(material, from: source)
        var dumped = ""
        dump(keys, to: &dumped)
        let texts = [
            dumped, String(describing: keys), String(reflecting: keys), String(describing: keys.auth),
            String(reflecting: keys.decide(prompt: prompt)),
        ]
        for blob in [material.blobs.auth, material.blobs.decide, material.blobs.kem] {
            let bytes = "\(blob[blob.startIndex]), \(blob[blob.startIndex + 1]), \(blob[blob.startIndex + 2])"
            for text in texts {
                #expect(!text.contains(blob.base64EncodedString()))
                #expect(!text.contains(Hex.encode(blob)))
                #expect(!text.contains(bytes))
            }
        }
    }
}

@Suite struct PairingRecordTests {
    private func record() throws -> Data {
        let source = SoftwareKeySource(presences: [.absent], onPresence: { _ in })
        let keys = try source.make(presence: .absent)
        return try PairingRecord(
            keys: keys, trust: trust(for: SourcedDeviceKeys(keys, from: source))
        ).encoded()
    }

    private func edited(_ change: (inout [String: Any]) -> Void) throws -> Data {
        var fields = try #require(try JSONSerialization.jsonObject(with: record()) as? [String: Any])
        change(&fields)
        return try JSONSerialization.data(withJSONObject: fields)
    }

    @Test func anUnknownVersionIsNotPaired() async throws {
        let storage = MemoryStorage()
        try storage.replace(with: Data(#"{"v": 2, "anything": true}"#.utf8))
        let store = PairingKeyStore(
            kind: .software, source: SoftwareKeySource(presences: [.absent], onPresence: { _ in }), storage: storage)
        #expect(try await store.load() == nil)
    }

    @Test func aDamagedRecordIsNeverTakenUpInPart() throws {
        let whole = try record()
        #expect(try PairingRecord.decode(whole, origin: .software) != nil)
        var damaged = [Data(), Data("not json".utf8), whole.dropLast(20), Data(#"{"v": "1"}"#.utf8)]
        for field in ["auth_blob", "decide_key", "presence", "owner_key", "roster", "roster_version", "device_id"] {
            damaged.append(try edited { $0[field] = nil })
        }
        // An auth key that does not belong to the device id.
        damaged.append(try edited { $0["device_id"] = "dv_0000000000000000" })
        for data in damaged {
            #expect(throws: KeyError.itemUnreadable) { try PairingRecord.decode(data, origin: .software) }
        }
    }

    @Test func softwareKeysAreNotTakenForEnclaveKeys() throws {
        let data = try record()
        #expect(throws: KeyError.itemUnreadable) { try PairingRecord.decode(data, origin: .enclave) }
    }

    @Test func aSwappedAuthKeyDoesNotLoad() async throws {
        let other = Data(repeating: 7, count: 32).base64EncodedString()
        for blob in [other, Data("short".utf8).base64EncodedString()] {
            let storage = MemoryStorage()
            try storage.replace(with: edited { $0["auth_blob"] = blob })
            let store = PairingKeyStore(
                kind: .software, source: SoftwareKeySource(presences: [.absent], onPresence: { _ in }),
                storage: storage)
            #expect(await keyError { try await store.load() } == .itemUnreadable)
        }
    }
}
