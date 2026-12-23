import ApprovalProtocol
import Foundation
import Synchronization
import Testing

@testable import ApprovalKeys

/// One Face ID for the approvals of five minutes, on an iPhone and never on a Mac.
@Suite struct PresenceMemoryTests {
    let message = Data("a message".utf8)

    private func keys(_ hardware: FakeHardware, _ presence: DevicePresence = .biometry) async throws -> any DeviceKeys {
        try await PairingKeyStore(
            kind: .dataProtection, source: EnclaveKeySource(hardware: hardware), storage: MemoryStorage()
        ).makeKeys(presence: presence)
    }

    private func approve(_ keys: any DeviceKeys, _ reason: String) async throws {
        let signature = try await keys.decide(prompt: PresencePrompt(reason: reason), isRemembered: true).sign(message)
        #expect(keys.publicKeys.decide.verifies(signature, over: message))
    }

    @Test func aPhoneAsksOnce() async throws {
        let hardware = FakeHardware()
        let keys = try await keys(hardware)
        let memory = try #require(keys.presenceMemory)
        #expect(memory.remaining == nil)
        for reason in ["one", "two", "three"] { try await approve(keys, reason) }
        #expect(hardware.prompts == ["one"])
        let left = try #require(memory.remaining)
        #expect(left <= .seconds(300) && left > .seconds(290))
        #expect(hardware.state.withLock { $0.openSessions } == 1)
        memory.forget()
        #expect(memory.remaining == nil && hardware.state.withLock { $0.openSessions } == 0)
        try await approve(keys, "four")
        #expect(hardware.prompts == ["one", "four"])
    }

    /// The owner's own Mac is where programs could click. No path there keeps a fingerprint.
    @Test func aMacAsksEveryTime() async throws {
        let hardware = FakeHardware(platform: .macos)
        let keys = try await keys(hardware)
        #expect(keys.presenceMemory == nil)
        for reason in ["one", "two"] { try await approve(keys, reason) }
        #expect(hardware.prompts == ["one", "two"])
        #expect(hardware.state.withLock { $0.openSessions } == 0, "every context is invalidated")
        // The real chip says it too, decided when it was compiled.
        #if os(macOS)
        #expect(!SecureEnclaveHardware().canRemember && SecureEnclaveHardware().platform == .macos)
        let software = try await KeyStores.inMemory().makeKeys(presence: .biometry)
        #expect(software.presenceMemory == nil)
        #endif
        for presence in [DevicePresence.biometry, .passcode, .absent] {
            #expect(!PresencePolicy.remembers(presence, on: .macos))
        }
    }

    /// An iPhone app that runs on a Mac.
    @Test func aPhoneAppOnAMacAsksEveryTime() throws {
        struct OnAMac: EnclaveHardware {
            let base = FakeHardware()
            var platform: DevicePlatform { .ios }
            var canRemember: Bool { false }
            func presenceFacts() -> PresenceFacts { base.presenceFacts() }
            func biometryState() -> Data? { base.biometryState() }
            func makeSigningKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) { try base.makeSigningKey(rule) }
            func makeAgreementKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
                try base.makeAgreementKey(rule)
            }
            func publicKey(ofSilent blob: Data) throws -> PublicKey { try base.publicKey(ofSilent: blob) }
            func signSilently(_ message: Data, blob: Data) throws -> Data { try base.signSilently(message, blob: blob) }
            func openSession(reason: String, presence: DevicePresence) -> any PresenceSession {
                base.openSession(reason: reason, presence: presence)
            }
        }
        let source = EnclaveKeySource(hardware: OnAMac())
        #expect(try source.makeMemory(for: source.make(presence: .biometry)) == nil)
    }

    @Test func onlyFaceOrFingerIsRemembered() async throws {
        let hardware = FakeHardware()
        hardware.set { $0.facts.hasBiometry = false }
        let keys = try await keys(hardware, .passcode)
        #expect(keys.presenceMemory == nil)
        for reason in ["one", "two"] { try await approve(keys, reason) }
        #expect(hardware.prompts.count == 2)
    }

    @Test func fiveMinutesFromTheFaceAndNeverMore() async throws {
        let clock = Mutex(ContinuousClock.now)
        let prompts = Prompts()
        let keys = try await KeyStores.inMemory(
            platform: .ios, onPresence: { p throws(KeyError) in try prompts.step(p) }, uptime: { clock.withLock { $0 } }
        ).makeKeys(presence: .biometry)
        try await approve(keys, "one")
        #expect(keys.presenceMemory?.remaining == .seconds(300))
        for reason in ["two", "three"] {
            clock.withLock { $0 += .seconds(140) }
            try await approve(keys, reason)
        }
        #expect(keys.presenceMemory?.remaining == .seconds(20))
        clock.withLock { $0 += .seconds(20) }
        #expect(keys.presenceMemory?.remaining == nil)
        try await approve(keys, "four")
        #expect(prompts.reasons == ["one", "four"])
    }

    /// Pairing asks for itself: its Face ID starts nothing and uses nothing.
    @Test func pairingIsApart() async throws {
        let hardware = FakeHardware()
        let keys = try await keys(hardware)
        let pairing = keys.decide(prompt: PresencePrompt(reason: "pair"))
        _ = try await pairing.sign(message)
        #expect(keys.presenceMemory?.remaining == nil && hardware.state.withLock { $0.openSessions } == 0)
        try await approve(keys, "one")
        _ = try await pairing.sign(message)
        #expect(hardware.prompts == ["pair", "one", "pair"])
    }

    @Test func aFailedOrCancelledPromptStartsNothing() async throws {
        let hardware = FakeHardware()
        let keys = try await keys(hardware)
        hardware.set { $0.failure = KeyError.presenceFailed }
        #expect(await keyError { try await approve(keys, "one") } == .presenceFailed)
        #expect(keys.presenceMemory?.remaining == nil)
        hardware.set { $0.failure = nil; $0.ownerIsAway = true }
        let signing = Task { try await approve(keys, "two") }
        while hardware.prompts.count < 2 { try await Task.sleep(for: .milliseconds(5)) }
        signing.cancel()
        #expect(await keyError { try await signing.value } == .presenceCancelled)
        #expect(keys.presenceMemory?.remaining == nil && hardware.state.withLock { $0.openSessions } == 0)
    }

    /// The phone was locked, or the owner ended it, while the prompt was up.
    @Test func aPromptFromBeforeForgettingStartsNothing() async throws {
        let (gate, open) = AsyncStream.makeStream(of: Void.self)
        let isUp = Mutex(false)
        let keys = try await KeyStores.inMemory(
            platform: .ios,
            onPresence: { _ in
                isUp.withLock { $0 = true }
                for await _ in gate { break }
            }
        ).makeKeys(presence: .biometry)
        let signing = Task { try await approve(keys, "one") }
        while !isUp.withLock({ $0 }) { try await Task.sleep(for: .milliseconds(5)) }
        keys.presenceMemory?.forget()
        open.yield()
        try await signing.value
        #expect(keys.presenceMemory?.remaining == nil)
    }

    /// The system may throw the evidence away by itself. Then the owner is asked, once and openly.
    @Test func whenTheSystemRefusesTheOwnerIsAsked() async throws {
        let hardware = FakeHardware()
        let keys = try await keys(hardware)
        try await approve(keys, "one")
        hardware.set { $0.refusesKept = true }
        try await approve(keys, "two")
        #expect(hardware.prompts == ["one", "two"])
        #expect(hardware.state.withLock { $0.openSessions } == 1)
    }
}
