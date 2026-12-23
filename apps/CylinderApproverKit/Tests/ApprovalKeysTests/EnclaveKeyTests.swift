import ApprovalProtocol
import Foundation
import LocalAuthentication
import Security
import Testing

@testable import ApprovalKeys

/// The rules around the enclave, with a stand-in for the chip.
@Suite struct EnclaveKeyTests {
    let message = Data("a message".utf8)
    let prompt = PresencePrompt(reason: "Approve github-worker on devbox")

    private func store(_ hardware: FakeHardware, _ storage: MemoryStorage = MemoryStorage()) -> any KeyStore {
        PairingKeyStore(kind: .dataProtection, source: EnclaveKeySource(hardware: hardware), storage: storage)
    }

    @Test func theDecideKeyNeedsTheEnrolledFinger() async throws {
        let hardware = FakeHardware()
        _ = try await store(hardware).makeKeys(presence: .biometry)
        let rules = hardware.state.withLock { $0.rules }
        #expect(rules == [.silent, KeyRule(flags: [.privateKeyUsage, .biometryCurrentSet], needsUnlockedDevice: true), .silent])
        #expect(KeyRule.silent.flags == [.privateKeyUsage])
        // The system takes each rule. This makes no key.
        for rule in rules { _ = try rule.accessControl() }
    }

    @Test func aMacNeverTakesThePassword() async throws {
        let hardware = FakeHardware(platform: .macos)
        let store = store(hardware)
        #expect(await store.presenceAvailability() == .biometry)
        #expect(await keyError { try await store.makeKeys(presence: .passcode) } == .presenceUnavailable)
        // Lid closed, or no finger enrolled.
        hardware.set { $0.facts.hasBiometry = false }
        #expect(await store.presenceAvailability() == .unavailable)
        for presence in [DevicePresence.passcode, .biometry, .absent, DevicePresence(rawValue: "watch")] {
            #expect(await keyError { try await store.makeKeys(presence: presence) } == .presenceUnavailable)
        }
        #expect(hardware.state.withLock { $0.rules.isEmpty })
    }

    @Test func aStoredPasswordKeyDoesNotLoadOnAMac() async throws {
        let storage = MemoryStorage()
        let phone = FakeHardware()
        phone.set { $0.facts.hasBiometry = false }
        let keys = try await store(phone, storage).makeKeys(presence: .passcode)
        try await store(phone, storage).save(keys, trust: trust(for: keys))
        let mac = FakeHardware(platform: .macos)
        mac.set { [known = phone.state.withLock { $0.keys }] in $0.keys = known }
        #expect(await keyError { try await store(mac, storage).load() } == .itemUnreadable)
    }

    @Test func aPhoneOffersThePasscodeOnlyWithoutBiometry() async throws {
        let hardware = FakeHardware()
        let store = store(hardware)
        #expect(await keyError { try await store.makeKeys(presence: .passcode) } == .presenceUnavailable)
        hardware.set { $0.facts.hasBiometry = false }
        #expect(await store.presenceAvailability() == .passcodeOnly)
        #expect(try await store.makeKeys(presence: .passcode).presence == .passcode)
        hardware.set { $0.facts.hasPasscode = false }
        #expect(await store.presenceAvailability() == .unavailable)
        hardware.set { $0.facts = PresenceFacts(hasEnclave: false, hasBiometry: true, hasPasscode: true) }
        #expect(await store.presenceAvailability() == .unavailable)
    }

    @Test func onlyADecisionShowsThePrompt() async throws {
        let hardware = FakeHardware()
        let store = store(hardware)
        let made = try await store.makeKeys(presence: .biometry)
        try await store.save(made, trust: trust(for: made))
        let keys = try #require(try await store.load()).keys
        _ = try await keys.auth.sign(message)
        #expect(hardware.prompts.isEmpty)
        let signature = try await keys.decide(prompt: prompt).sign(message)
        #expect(keys.publicKeys.decide.verifies(signature, over: message))
        #expect(hardware.prompts == [prompt.reason])
    }

    @Test func thePromptIsOnePlainLineAndNeverEmpty() async throws {
        let hardware = FakeHardware()
        let keys = try await store(hardware).makeKeys(presence: .biometry)
        _ = try await keys.decide(prompt: PresencePrompt(reason: "Approve a\n\u{202E}b")).sign(message)
        let shown = try #require(hardware.prompts.first)
        #expect(!shown.unicodeScalars.contains { $0 == "\n" || $0 == "\u{202E}" })
        #expect(await keyError { try await keys.decide(prompt: PresencePrompt(reason: " \n")).sign(message) } != nil)
        #expect(hardware.prompts.count == 1)
    }

    @Test(.timeLimit(.minutes(1))) func cancellingTheTaskTakesThePromptDown() async throws {
        let hardware = FakeHardware()
        hardware.set { $0.ownerIsAway = true }
        let keys = try await store(hardware).makeKeys(presence: .biometry)
        let signing = Task { try await keys.decide(prompt: prompt).sign(message) }
        while hardware.prompts.isEmpty { try await Task.sleep(for: .milliseconds(5)) }
        signing.cancel()
        #expect(await keyError { try await signing.value } == .presenceCancelled)
    }

    // The Mac's or phone's fingers changed: approving stops, reading goes on.
    @Test func changedBiometryEndsOnlyTheDecideKey() async throws {
        let hardware = FakeHardware()
        let store = store(hardware)
        let made = try await store.makeKeys(presence: .biometry)
        try await store.save(made, trust: trust(for: made))
        hardware.set {
            $0.biometry = Data("two fingers".utf8)
            $0.failure = NSError(domain: "CryptoTokenKit", code: -3)
        }
        let keys = try #require(try await store.load()).keys
        #expect(await keyError { try await keys.decide(prompt: prompt).sign(message) } == .biometryChanged)
        #expect(made.publicKeys.auth.verifies(try await keys.auth.sign(message), over: message))
    }

    @Test func keysOfAnotherDeviceDoNotLoad() async throws {
        let storage = MemoryStorage()
        let old = store(FakeHardware(), storage)
        let keys = try await old.makeKeys(presence: .biometry)
        try await old.save(keys, trust: trust(for: keys))
        // A restored backup: the item is there, the chip is another one. The item stays.
        let restored = store(FakeHardware(), storage)
        #expect(await keyError { try await restored.load() } == .itemUnreadable)
        #expect(try storage.read() != nil)
    }

    // approver-kit: "Debug build". These tests are one.
    @Test func aDebugBuildCannotMakeOrUseAnEnclaveKey() async throws {
        let chip = SecureEnclaveHardware()
        let source = EnclaveKeySource(hardware: chip)
        let refused = KeyError.notAllowedInThisBuild
        #expect(throws: refused) { try chip.makeSigningKey(.silent) }
        #expect(throws: refused) { try chip.makeAgreementKey(.silent) }
        #expect(throws: refused) { try chip.publicKey(ofSilent: Data()) }
        #expect(throws: refused) { try chip.signSilently(message, blob: Data()) }
        #expect(throws: refused) {
            try chip.openSession(reason: "a test", presence: .biometry)
                .sign(message, blob: Data(), expected: PublicKey("p256:"))
        }
        let made = try EnclaveKeySource(hardware: FakeHardware()).make(presence: .biometry)
        #expect(await keyError { try source.authSigner(for: made) } == refused)
        #expect(await keyError { try await source.decideSigner(for: made, prompt: prompt, memory: nil).sign(message) } == refused)
    }
}

@Suite struct ErrorMappingTests {
    @Test(arguments: [
        (LAError.userCancel, KeyError.presenceCancelled), (.systemCancel, .presenceCancelled),
        (.appCancel, .presenceCancelled), (.invalidContext, .presenceCancelled), (.userFallback, .presenceCancelled),
        (.authenticationFailed, .presenceFailed), (.biometryLockout, .presenceFailed),
        (.biometryNotAvailable, .presenceUnavailable), (.passcodeNotSet, .presenceUnavailable),
        (.notInteractive, .presenceUnavailable), (.biometryNotEnrolled, .presenceUnavailable),
    ])
    func promptErrors(code: LAError.Code, expected: KeyError) {
        let error = LAError(code)
        #expect(ErrorMapping.decide(error, biometryChanged: false) == expected)
        // As CryptoKit and Security pass it on.
        let wrapped = NSError(domain: "CryptoTokenKit", code: -3, userInfo: [NSUnderlyingErrorKey: error as NSError])
        #expect(ErrorMapping.decide(wrapped, biometryChanged: false) == expected)
    }

    @Test func aChangeNamesOnlyAnUnclearError() {
        let unclear = NSError(domain: "CryptoTokenKit", code: -3)
        #expect(ErrorMapping.decide(unclear, biometryChanged: true) == .biometryChanged)
        #expect(ErrorMapping.decide(unclear, biometryChanged: false) == .other("CryptoTokenKit -3"))
        #expect(ErrorMapping.decide(LAError(.biometryNotEnrolled), biometryChanged: true) == .biometryChanged)
        #expect(ErrorMapping.decide(LAError(.userCancel), biometryChanged: true) == .presenceCancelled)
        #expect(ErrorMapping.decide(LAError(.biometryLockout), biometryChanged: true) == .presenceFailed)
        #expect(ErrorMapping.decide(status(errSecAuthFailed), biometryChanged: true) == .biometryChanged)
    }

    @Test func statusErrors() {
        #expect(ErrorMapping.decide(status(errSecUserCanceled), biometryChanged: true) == .presenceCancelled)
        #expect(ErrorMapping.decide(status(errSecAuthFailed), biometryChanged: false) == .presenceFailed)
        #expect(ErrorMapping.decide(status(errSecInteractionNotAllowed), biometryChanged: false) == .presenceUnavailable)
        #expect(ErrorMapping.decide(status(errSecParam), biometryChanged: false) == .keychain(errSecParam))
        #expect(ErrorMapping.enclave(status(errSecParam)) == .keychain(errSecParam))
        #expect(ErrorMapping.enclave(KeyError.notAllowedInThisBuild) == .notAllowedInThisBuild)
    }

    @Test func aMessageOfTheSystemIsNotPassedOn() {
        let error = NSError(domain: "CryptoTokenKit", code: -3, userInfo: [NSLocalizedDescriptionKey: "secret"])
        #expect(!"\(ErrorMapping.enclave(error))".contains("secret"))
    }

    @Test func keychainStatuses() {
        #expect(ErrorMapping.keychain(errSecItemNotFound, isLocked: false) == .itemMissing)
        #expect(ErrorMapping.keychain(errSecAuthFailed, isLocked: false) == .itemUnreadable)
        #expect(ErrorMapping.keychain(errSecInteractionNotAllowed, isLocked: false) == .itemUnreadable)
        // A locked keychain is no reason to pair again.
        #expect(
            ErrorMapping.keychain(errSecInteractionNotAllowed, isLocked: true)
                == .keychain(errSecInteractionNotAllowed))
        #expect(ErrorMapping.keychain(errSecMissingEntitlement, isLocked: false) == .notAllowedInThisBuild)
        #expect(ErrorMapping.keychain(errSecIO, isLocked: false) == .keychain(errSecIO))
    }

    private func status(_ code: OSStatus) -> NSError { NSError(domain: NSOSStatusErrorDomain, code: Int(code)) }
}
