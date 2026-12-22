import Foundation
import LocalAuthentication
import Security

/// Turns what the enclave, the prompt and the Keychain report into the states the owner sees.
enum ErrorMapping {
    /// A failed signature with the decide key. `biometryChanged`: the enrolled fingers or faces are
    /// not the ones the key was made for. The enclave gives no error of its own for that, so the
    /// difference is used to name an error that is not clear by itself.
    static func decide(_ error: any Error, biometryChanged: Bool) -> KeyError {
        if let error = error as? KeyError { return error }
        if let code = laError(error) {
            switch code {
            case .userCancel, .systemCancel, .appCancel, .userFallback, .invalidContext: return .presenceCancelled
            case .authenticationFailed, .biometryLockout: return .presenceFailed
            case .biometryNotEnrolled: return biometryChanged ? .biometryChanged : .presenceUnavailable
            case .passcodeNotSet, .biometryNotAvailable, .notInteractive: return .presenceUnavailable
            default: break
            }
            #if os(macOS)
            if code == .biometryDisconnected || code == .biometryNotPaired { return .presenceUnavailable }
            #endif
        }
        let status = status(error)
        if status == errSecUserCanceled { return .presenceCancelled }
        if biometryChanged { return .biometryChanged }
        switch status {
        case errSecAuthFailed: return .presenceFailed
        case errSecInteractionNotAllowed: return .presenceUnavailable
        case let status?: return .keychain(status)
        case nil: return other(error)
        }
    }

    /// Any other call to the enclave. None of them shows a prompt.
    static func enclave(_ error: any Error) -> KeyError {
        if let error = error as? KeyError { return error }
        return status(error).map(KeyError.keychain) ?? other(error)
    }

    /// A Keychain call that failed. `isLocked`: the item cannot be read by anybody now, which says
    /// nothing about who may read it.
    static func keychain(_ status: OSStatus, isLocked: Bool) -> KeyError {
        switch status {
        case errSecItemNotFound: .itemMissing
        // Locked, the Keychain answers with either of the first two. Unlocked, they mean that the
        // access list names another build of the app.
        case errSecAuthFailed, errSecInteractionNotAllowed, errSecUserCanceled:
            isLocked ? .keychain(errSecInteractionNotAllowed) : .itemUnreadable
        // The signature does not carry the access group.
        case errSecMissingEntitlement: .notAllowedInThisBuild
        default: .keychain(status)
        }
    }

    private static func laError(_ error: any Error) -> LAError.Code? {
        chain(error).lazy.compactMap { $0.domain == LAErrorDomain ? LAError.Code(rawValue: $0.code) : nil }.first
    }

    private static func status(_ error: any Error) -> OSStatus? {
        chain(error).lazy.compactMap {
            $0.domain == NSOSStatusErrorDomain ? OSStatus(exactly: $0.code) : nil
        }.first
    }

    /// The error and the ones below it; a loop in them ends.
    private static func chain(_ error: any Error) -> [NSError] {
        var found = [error as NSError]
        while found.count < 8, let next = found[found.count - 1].userInfo[NSUnderlyingErrorKey] as? NSError {
            found.append(next)
        }
        return found
    }

    /// Domain and code only: a message of the system may quote what was signed.
    private static func other(_ error: any Error) -> KeyError {
        .other(chain(error).map { "\($0.domain) \($0.code)" }.joined(separator: ", "))
    }
}
