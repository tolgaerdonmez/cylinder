#if DEBUG
import ApprovalProtocol
import CryptoKit
import Foundation

/// Plain P-256 keys for debug builds and tests. Not compiled into a release build.
struct SoftwareKeySource: KeySource {
    /// The tests' stand-in for the system prompt.
    typealias PresenceStep = @Sendable (PresencePrompt) async throws(KeyError) -> Void

    let origin = KeyOrigin.software
    /// What keys may declare. An app's debug build: `none` only.
    let presences: Set<DevicePresence>
    let onPresence: PresenceStep
    /// Tests play an iPhone on a Mac.
    var platform = DevicePlatform.current
    var uptime: @Sendable () -> ContinuousClock.Instant = { .now }

    func availability() -> PresenceAvailability { .softwareOnly }

    func make(presence: DevicePresence) throws(KeyError) -> KeyMaterial {
        guard presences.contains(presence) else { throw .presenceUnavailable }
        let auth = P256.Signing.PrivateKey()
        let decide = P256.Signing.PrivateKey()
        let kem = P256.KeyAgreement.PrivateKey()
        return KeyMaterial(
            origin: origin,
            blobs: KeyBlobs(
                auth: auth.rawRepresentation, decide: decide.rawRepresentation, kem: kem.rawRepresentation),
            publicKeys: DevicePublicKeys(
                auth: PublicKey(auth.publicKey), decide: PublicKey(decide.publicKey), kem: PublicKey(kem.publicKey)),
            presence: presence, biometryState: nil)
    }

    func authSigner(for material: KeyMaterial) throws(KeyError) -> any MessageSigner {
        guard let key = try? P256.Signing.PrivateKey(rawRepresentation: material.blobs.auth),
            PublicKey(key.publicKey) == material.publicKeys.auth
        else { throw .itemUnreadable }
        return SoftwareSigner(publicKey: material.publicKeys.auth, blob: material.blobs.auth, presence: nil)
    }

    func decideSigner(
        for material: KeyMaterial, prompt: PresencePrompt, memory: PresenceMemory?
    ) -> any MessageSigner {
        let onPresence = onPresence
        return SoftwareSigner(publicKey: material.publicKeys.decide, blob: material.blobs.decide) {
            () async throws(KeyError) in
            if memory?.evidence != nil { return }
            let generation = memory?.generation
            try await onPresence(prompt)
            try stopIfCancelled()
            if let memory, let generation { memory.keep(PlayedPresence(), since: generation) }
        }
    }

    func makeMemory(for material: KeyMaterial) -> PresenceMemory? {
        PresencePolicy.remembers(material.presence, on: platform) ? PresenceMemory(now: uptime) : nil
    }
}

private struct PlayedPresence: PresenceEvidence {
    func cancel() {}
}

private struct SoftwareSigner: MessageSigner {
    let publicKey: PublicKey
    let blob: Data
    let presence: (@Sendable () async throws(KeyError) -> Void)?

    func sign(_ message: Data) async throws -> Data {
        if let presence {
            try stopIfCancelled()
            try await presence()
            try stopIfCancelled()
        }
        return try P256.Signing.PrivateKey(rawRepresentation: blob).signature(for: message).rawRepresentation
    }
}
#endif
