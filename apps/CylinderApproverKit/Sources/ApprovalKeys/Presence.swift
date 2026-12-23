import ApprovalProtocol
import Foundation
import LocalAuthentication
import Security

/// What the system says about its owner's presence now, without asking for it.
struct PresenceFacts: Hashable, Sendable {
    /// The chip that holds the keys is there.
    var hasEnclave: Bool
    /// Face ID or Touch ID is enrolled and usable by this app, also while it is locked out.
    var hasBiometry: Bool
    var hasPasscode: Bool
}

/// The rules for the decide key's presence (contract 3 and 4.4).
enum PresencePolicy {
    /// Whether a decide key with this presence may exist on `platform` at all. A Mac takes Touch
    /// ID only: its account password can be typed by a program, a fingerprint cannot.
    static func allows(_ presence: DevicePresence, on platform: DevicePlatform) -> Bool {
        switch presence {
        case .biometry: true
        case .passcode: platform == .ios
        default: false
        }
    }

    /// Whether one Face ID may count for several approvals (`PresenceMemory`). An iPhone's face or
    /// finger only: a program on a Mac could click for the owner, and a passcode can be seen and typed.
    static func remembers(_ presence: DevicePresence, on platform: DevicePlatform) -> Bool {
        platform == .ios && presence == .biometry
    }

    /// The passcode is offered only when there is no biometry.
    static func availability(_ facts: PresenceFacts, on platform: DevicePlatform) -> PresenceAvailability {
        guard facts.hasEnclave else { return .unavailable }
        if facts.hasBiometry { return .biometry }
        return facts.hasPasscode && allows(.passcode, on: platform) ? .passcodeOnly : .unavailable
    }

    static func canMake(_ presence: DevicePresence, with availability: PresenceAvailability) -> Bool {
        switch (presence, availability) {
        case (.biometry, .biometry), (.passcode, .passcodeOnly): true
        default: false
        }
    }
}

/// When the enclave lets a key be used. Fixed when the key is made; nobody can loosen it later.
struct KeyRule: Hashable, Sendable {
    let flags: SecAccessControlCreateFlags
    let needsUnlockedDevice: Bool

    static func == (a: KeyRule, b: KeyRule) -> Bool {
        a.flags.rawValue == b.flags.rawValue && a.needsUnlockedDevice == b.needsUnlockedDevice
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(flags.rawValue)
        hasher.combine(needsUnlockedDevice)
    }

    /// The auth and kem keys: no prompt, after the first unlock, for calls in the background.
    static let silent = KeyRule(flags: [.privateKeyUsage], needsUnlockedDevice: false)

    /// `nil` for a presence no enclave key can have.
    static func decide(_ presence: DevicePresence) -> KeyRule? {
        switch presence {
        // The fingers or the face enrolled now. Enrolling another one ends the key.
        case .biometry: KeyRule(flags: [.privateKeyUsage, .biometryCurrentSet], needsUnlockedDevice: true)
        case .passcode: KeyRule(flags: [.privateKeyUsage, .userPresence], needsUnlockedDevice: true)
        default: nil
        }
    }

    func accessControl() throws(KeyError) -> SecAccessControl {
        let accessible =
            needsUnlockedDevice
            ? kSecAttrAccessibleWhenUnlockedThisDeviceOnly : kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        guard let control = SecAccessControlCreateWithFlags(nil, accessible, flags, nil) else {
            throw .other("no access rule for a key")
        }
        return control
    }
}

/// `KeyError.presenceCancelled` when the running task was cancelled: a signature that nobody waits
/// for any more is not made, and one that came too late is dropped.
func stopIfCancelled() throws(KeyError) {
    if Task.isCancelled { throw .presenceCancelled }
}
