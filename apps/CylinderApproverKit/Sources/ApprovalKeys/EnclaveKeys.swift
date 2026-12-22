import ApprovalProtocol
import Foundation
import Security

/// One prompt. It ends with its signature, its failure or `cancel`. Only one that says yes to `keep` may
/// sign again.
protocol PresenceSession: PresenceEvidence {
    /// Blocks until the owner has answered.
    func sign(_ message: Data, blob: Data, expected: PublicKey) throws -> Data
    /// Takes the prompt down. `sign` then fails, also when it starts later.
    func cancel()
    /// After a signature: whether the presence it got counts for further ones. From then on `sign`
    /// never shows a prompt; it fails when the system wants one.
    func keep() -> Bool
}

/// The few calls that only a real chip and a real finger can answer: `SecureEnclaveHardware`. The
/// rules around them are in `EnclaveKeySource`, where tests can reach them.
protocol EnclaveHardware: Sendable {
    var platform: DevicePlatform { get }
    /// Whether a Face ID may count for several signatures here. Never on a Mac.
    var canRemember: Bool { get }
    func presenceFacts() -> PresenceFacts
    /// `nil` when nothing is enrolled.
    func biometryState() -> Data?
    func makeSigningKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey)
    func makeAgreementKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey)
    /// The public half of a key that needs no presence. Fails for a blob of another device.
    func publicKey(ofSilent blob: Data) throws -> PublicKey
    func signSilently(_ message: Data, blob: Data) throws -> Data
    func openSession(reason: String, presence: DevicePresence) -> any PresenceSession
}

/// Keys in the Secure Enclave.
struct EnclaveKeySource: KeySource {
    let origin = KeyOrigin.enclave
    let hardware: any EnclaveHardware

    func availability() -> PresenceAvailability {
        PresencePolicy.availability(hardware.presenceFacts(), on: hardware.platform)
    }

    func make(presence: DevicePresence) throws(KeyError) -> KeyMaterial {
        guard PresencePolicy.allows(presence, on: hardware.platform),
            PresencePolicy.canMake(presence, with: availability()), let rule = KeyRule.decide(presence)
        else { throw .presenceUnavailable }
        do {
            // Read before the key is made: a finger added in between must count as a change.
            let state = hardware.biometryState()
            let auth = try hardware.makeSigningKey(.silent)
            let decide = try hardware.makeSigningKey(rule)
            let kem = try hardware.makeAgreementKey(.silent)
            return KeyMaterial(
                origin: origin, blobs: KeyBlobs(auth: auth.blob, decide: decide.blob, kem: kem.blob),
                publicKeys: DevicePublicKeys(auth: auth.publicKey, decide: decide.publicKey, kem: kem.publicKey),
                presence: presence, biometryState: presence == .biometry ? state : nil)
        } catch {
            throw ErrorMapping.enclave(error)
        }
    }

    func authSigner(for material: KeyMaterial) throws(KeyError) -> any MessageSigner {
        guard PresencePolicy.allows(material.presence, on: hardware.platform) else { throw .itemUnreadable }
        let found: PublicKey
        do {
            found = try hardware.publicKey(ofSilent: material.blobs.auth)
        } catch {
            let error = ErrorMapping.enclave(error)
            switch error {
            // Not about this key: the device is still locked, or this is a debug build.
            case .notAllowedInThisBuild, .keychain(errSecInteractionNotAllowed): throw error
            // Keys copied from another device, for example by a restored backup.
            default: throw .itemUnreadable
            }
        }
        guard found == material.publicKeys.auth else { throw .itemUnreadable }
        return SilentSigner(publicKey: found, blob: material.blobs.auth, hardware: hardware)
    }

    func decideSigner(
        for material: KeyMaterial, prompt: PresencePrompt, memory: PresenceMemory?
    ) -> any MessageSigner {
        PresenceSigner(material: material, prompt: prompt, hardware: hardware, memory: memory)
    }

    func makeMemory(for material: KeyMaterial) -> PresenceMemory? {
        guard PresencePolicy.remembers(material.presence, on: hardware.platform), hardware.canRemember else { return nil }
        return PresenceMemory()
    }
}

private struct SilentSigner: MessageSigner {
    let publicKey: PublicKey
    let blob: Data
    let hardware: any EnclaveHardware

    func sign(_ message: Data) async throws -> Data {
        do {
            return try hardware.signSilently(message, blob: blob)
        } catch {
            throw ErrorMapping.enclave(error)
        }
    }
}

private struct PresenceSigner: MessageSigner {
    let material: KeyMaterial
    let prompt: PresencePrompt
    let hardware: any EnclaveHardware
    let memory: PresenceMemory?

    var publicKey: PublicKey { material.publicKeys.decide }

    func sign(_ message: Data) async throws -> Data {
        // The reason names a title, which a program chose: one plain line, and never an empty one.
        let reason = AgentText(prompt.reason).description.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !reason.isEmpty else { throw KeyError.other("a presence prompt without a reason") }
        try stopIfCancelled()
        if let session = memory?.evidence as? any PresenceSession {
            do {
                return try await sign(message, in: session)
            } catch {
                // It is not good any more, for whatever reason. Then the owner is asked as always.
                memory?.forget()
                try stopIfCancelled()
            }
        }
        let generation = memory?.generation
        let session = hardware.openSession(reason: reason, presence: material.presence)
        do {
            let signature = try await sign(message, in: session)
            if let memory, let generation, session.keep() {
                memory.keep(session, since: generation)
            } else {
                session.cancel()
            }
            return signature
        } catch {
            session.cancel()
            try stopIfCancelled()
            throw ErrorMapping.decide(error, biometryChanged: biometryChanged)
        }
    }

    private func sign(_ message: Data, in session: any PresenceSession) async throws -> Data {
        let blob = material.blobs.decide
        let signature = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (answer: CheckedContinuation<Data, any Error>) in
                // It waits for the owner, so it must not hold a thread of the task pool.
                DispatchQueue.global(qos: .userInitiated).async {
                    answer.resume(with: Result { try session.sign(message, blob: blob, expected: publicKey) })
                }
            }
        } onCancel: {
            session.cancel()
        }
        try stopIfCancelled()
        return signature
    }

    private var biometryChanged: Bool {
        guard material.presence == .biometry, let then = material.biometryState else { return false }
        return hardware.biometryState() != then
    }
}
