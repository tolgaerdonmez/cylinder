import ApprovalProtocol
import CryptoKit
import Foundation
import LocalAuthentication

/// The real chip. Tests cannot run this file, because it needs a finger or a face: keep it free of
/// decisions, and check it by hand after a change (`apps/docs/signing.md`, "Checks by hand").
///
/// A debug build can neither make nor use an enclave key: a debugger, or a library loaded into it,
/// could sign with one.
struct SecureEnclaveHardware: EnclaveHardware {
    var platform: DevicePlatform { .current }

    /// Decided by what this was compiled for. An iPhone app can also run on a Mac, so that is asked too.
    var canRemember: Bool {
        #if os(iOS) && !targetEnvironment(macCatalyst)
        !ProcessInfo.processInfo.isiOSAppOnMac
        #else
        false
        #endif
    }

    func presenceFacts() -> PresenceFacts {
        let context = LAContext()
        var error: NSError?
        let usable = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &error)
        // Locked out after too many tries is still enrolled: the passcode is not offered for it.
        let lockedOut = error?.domain == LAErrorDomain && error?.code == LAError.biometryLockout.rawValue
        return PresenceFacts(
            hasEnclave: SecureEnclave.isAvailable, hasBiometry: usable || lockedOut,
            hasPasscode: LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil))
    }

    func biometryState() -> Data? {
        let context = LAContext()
        _ = context.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: nil)
        return context.domainState.biometry.stateHash
    }

    #if DEBUG
    func makeSigningKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        throw KeyError.notAllowedInThisBuild
    }
    func makeAgreementKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        throw KeyError.notAllowedInThisBuild
    }
    func publicKey(ofSilent blob: Data) throws -> PublicKey { throw KeyError.notAllowedInThisBuild }
    func signSilently(_ message: Data, blob: Data) throws -> Data { throw KeyError.notAllowedInThisBuild }
    func openSession(reason: String, presence: DevicePresence) -> any PresenceSession { RefusedSession() }
    #else
    func makeSigningKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        let key = try SecureEnclave.P256.Signing.PrivateKey(accessControl: rule.accessControl())
        return (key.dataRepresentation, PublicKey(key.publicKey))
    }

    func makeAgreementKey(_ rule: KeyRule) throws -> (blob: Data, publicKey: PublicKey) {
        let key = try SecureEnclave.P256.KeyAgreement.PrivateKey(accessControl: rule.accessControl())
        return (key.dataRepresentation, PublicKey(key.publicKey))
    }

    func publicKey(ofSilent blob: Data) throws -> PublicKey {
        PublicKey(try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: blob).publicKey)
    }

    func signSilently(_ message: Data, blob: Data) throws -> Data {
        try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: blob).signature(for: message)
            .rawRepresentation
    }

    func openSession(reason: String, presence: DevicePresence) -> any PresenceSession {
        TouchOrFaceSession(reason: reason, presence: presence)
    }
    #endif
}

#if DEBUG
private struct RefusedSession: PresenceSession {
    func sign(_ message: Data, blob: Data, expected: PublicKey) throws -> Data {
        throw KeyError.notAllowedInThisBuild
    }
    func cancel() {}
    func keep() -> Bool { false }
}
#else
/// A new context for each prompt. On a Mac it is invalidated after its signature, so an earlier
/// fingerprint never counts for a later one. On an iPhone `PresenceMemory` may keep it: the system then
/// signs again without a prompt (`kSecUseAuthenticationContext`), until it is invalidated.
/// `LAContext` may be invalidated from any thread. Signing and `keep` follow each other.
private final class TouchOrFaceSession: PresenceSession, @unchecked Sendable {
    private let context = LAContext()

    init(reason: String, presence: DevicePresence) {
        context.localizedReason = reason
        context.touchIDAuthenticationAllowableReuseDuration = 0
        // No "Enter Password" button where the password would not do.
        if presence == .biometry { context.localizedFallbackTitle = "" }
    }

    func sign(_ message: Data, blob: Data, expected: PublicKey) throws -> Data {
        let key = try SecureEnclave.P256.Signing.PrivateKey(
            dataRepresentation: blob, authenticationContext: context)
        guard PublicKey(key.publicKey) == expected else { throw KeyError.itemUnreadable }
        return try key.signature(for: message).rawRepresentation
    }

    func cancel() { context.invalidate() }

    func keep() -> Bool {
        #if os(iOS)
        // A prompt nobody expects would be answered without looking.
        context.interactionNotAllowed = true
        return true
        #else
        context.invalidate()
        return false
        #endif
    }
}
#endif
