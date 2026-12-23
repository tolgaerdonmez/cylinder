import ApprovalProtocol
import CryptoKit
import Foundation
import LocalAuthentication
import Synchronization
import Testing

@testable import ApprovalKeys

/// What a call threw, `nil` when it did not.
func keyError<T>(_ call: () async throws -> T) async -> KeyError? {
    do {
        _ = try await call()
        return nil
    } catch {
        return error as? KeyError ?? .other("not a KeyError: \(error)")
    }
}

func trust(
    for keys: any DeviceKeys, owner: PublicKey = PublicKey("ed25519:owner"), version: Int = 7,
    roster: String = "cm9zdGVy", hubs: [String] = ["https://mac.example-tailnet.ts.net:8443"]
) -> PairingTrust {
    PairingTrust(
        deviceID: keys.publicKeys.auth.deviceID ?? "", deviceName: "phone", ownerKey: owner,
        roster: SignedObject(bodyB64: roster, sig: "c2ln", key: owner), rosterVersion: version, hubURLs: hubs)
}

/// Counts the prompts and answers them.
final class Prompts: Sendable {
    private let shown = Mutex<[String]>([])
    private let answer: KeyError?
    init(answer: KeyError? = nil) { self.answer = answer }

    var reasons: [String] { shown.withLock { $0 } }
    func step(_ prompt: PresencePrompt) throws(KeyError) {
        shown.withLock { $0.append(prompt.reason) }
        if let answer { throw answer }
    }
}

/// Plays the enclave with software keys: a blob works only on the chip that made it, and a decide
/// key only in a session.
final class FakeHardware: EnclaveHardware {
    struct State {
        var facts = PresenceFacts(hasEnclave: true, hasBiometry: true, hasPasscode: true)
        var biometry: Data? = Data("one finger".utf8)
        /// What a session's signature fails with.
        var failure: (any Error)?
        /// The prompt stays up until it is cancelled.
        var ownerIsAway = false
        var rules: [KeyRule] = []
        var prompts: [String] = []
        var keys: [Data: Data] = [:]
        /// The system no longer takes the presence of earlier.
        var refusesKept = false
        var openSessions = 0
    }

    let platform: DevicePlatform
    var canRemember: Bool { platform == .ios }
    let state = Mutex(State())
    init(platform: DevicePlatform = .ios) { self.platform = platform }

    func set(_ change: (inout State) -> Void) { state.withLock { change(&$0) } }
    var prompts: [String] { state.withLock { $0.prompts } }

    func presenceFacts() -> PresenceFacts { state.withLock { $0.facts } }
    func biometryState() -> Data? { state.withLock { $0.biometry } }

    func makeSigningKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        let key = P256.Signing.PrivateKey()
        return (keep(key.rawRepresentation, rule), PublicKey(key.publicKey))
    }

    func makeAgreementKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        let key = P256.KeyAgreement.PrivateKey()
        return (keep(key.rawRepresentation, rule), PublicKey(key.publicKey))
    }

    func publicKey(ofSilent blob: Data) throws -> PublicKey { PublicKey(try key(blob).publicKey) }
    func signSilently(_ message: Data, blob: Data) throws -> Data {
        try key(blob).signature(for: message).rawRepresentation
    }

    func openSession(reason: String, presence: DevicePresence) -> any PresenceSession {
        set {
            $0.prompts.append(reason)
            $0.openSessions += 1
        }
        return Session(hardware: self)
    }

    private func keep(_ raw: Data, _ rule: KeyRule) -> Data {
        let blob = Data("blob-\(UUID().uuidString)".utf8)
        set {
            $0.keys[blob] = raw
            $0.rules.append(rule)
        }
        return blob
    }

    private func key(_ blob: Data) throws -> P256.Signing.PrivateKey {
        guard let raw = state.withLock({ $0.keys[blob] }) else { throw NSError(domain: "CryptoTokenKit", code: -3) }
        return try P256.Signing.PrivateKey(rawRepresentation: raw)
    }

    private final class Session: PresenceSession {
        let hardware: FakeHardware
        let cancelled = DispatchSemaphore(value: 0)
        private let over = Mutex(false)
        private let isKept = Mutex(false)
        init(hardware: FakeHardware) { self.hardware = hardware }

        func sign(_ message: Data, blob: Data, expected: PublicKey) throws -> Data {
            if over.withLock({ $0 }) { throw LAError(.invalidContext) }
            if isKept.withLock({ $0 }), hardware.state.withLock({ $0.refusesKept }) { throw LAError(.notInteractive) }
            let (failure, ownerIsAway) = hardware.state.withLock { ($0.failure, $0.ownerIsAway) }
            if ownerIsAway {
                // The timeout only ends a broken test.
                guard cancelled.wait(timeout: .now() + 20) == .success else { throw KeyError.other("never cancelled") }
                throw LAError(.appCancel)
            }
            if let failure { throw failure }
            return try hardware.signSilently(message, blob: blob)
        }
        func cancel() {
            cancelled.signal()
            let isFirst = over.withLock { over in
                defer { over = true }
                return !over
            }
            if isFirst { hardware.set { $0.openSessions -= 1 } }
        }
        func keep() -> Bool {
            guard hardware.platform == .ios else { return false }
            isKept.withLock { $0 = true }
            return true
        }
    }
}
