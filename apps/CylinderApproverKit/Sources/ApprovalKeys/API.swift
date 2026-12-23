// The frozen interface of ApprovalKeys: the device's three keys and the one Keychain item that
// holds them with the trust state. ApproverCore talks to `KeyStore` and never learns which backend
// answers. Ask the owner of the scaffold step before you change a declaration.
import ApprovalProtocol
import Foundation

/// What a key is for. Roles, not names, so an owner role can be added later.
public enum KeyRole: String, Sendable, CaseIterable {
    /// API calls, deny, commands. No prompt, usable after the first unlock.
    case auth
    /// Approve. Each approval is its own signature, and each needs presence: a prompt, or on an
    /// iPhone the Face ID of the last five minutes (`PresenceMemory`).
    case decide
    /// Key agreement for a later relay. Registered at pairing, unused in milestone 1.
    case kem
}

/// What the system's Face ID, Touch ID or passcode prompt says.
public struct PresencePrompt: Hashable, Sendable {
    /// Names the request's title and box, or the pairing.
    public let reason: String
    public init(reason: String) { self.reason = reason }
}

/// The presence a new decide key can be made with on this device now.
public enum PresenceAvailability: Hashable, Sendable {
    /// Face ID or Touch ID is enrolled: the default.
    case biometry
    /// No biometry enrolled. The owner may choose the passcode, stated as weaker.
    case passcodeOnly
    /// Neither: this device cannot pair.
    case unavailable
    /// A debug build with software keys: the claim declares `none`.
    case softwareOnly
}

/// The three keys of one pairing, still in their store. Private halves never leave it.
public protocol DeviceKeys: Sendable {
    var publicKeys: DevicePublicKeys { get }
    /// What the decide key needs, as declared in the pairing claim.
    var presence: DevicePresence { get }
    /// Signs without a prompt.
    var auth: any MessageSigner { get }
    /// Signs with the decide key. Every `sign` shows `prompt` once; cancelling the task takes the
    /// prompt down and throws `KeyError.presenceCancelled`. Use it only while the request screen
    /// or the pairing screen is in the foreground.
    ///
    /// `isRemembered`: a Face ID that `presenceMemory` holds is used instead of the prompt, and the
    /// one of this prompt starts it. Without a memory it changes nothing.
    func decide(prompt: PresencePrompt, isRemembered: Bool) -> any MessageSigner
    /// `nil`: every signature asks. So it is on every Mac, for a key without Face ID or Touch ID, and
    /// for an iPhone app that runs on a Mac.
    var presenceMemory: PresenceMemory? { get }
}

extension DeviceKeys {
    /// Always asks, and nothing is remembered.
    public func decide(prompt: PresencePrompt) -> any MessageSigner { decide(prompt: prompt, isRemembered: false) }
}

/// Everything that decides whom this device trusts. It is stored only in the Keychain item, next
/// to the keys, and never in a file, a preference or a shared container.
public struct PairingTrust: Hashable, Sendable {
    public let deviceID: String
    /// The name this device paired under. Pairing again under it replaces the old device.
    public let deviceName: String
    /// Pinned at pairing. Never changes without pairing again.
    public let ownerKey: PublicKey
    /// The newest accepted roster, still signed. Check it again with `Verifier.roster` on load.
    public let roster: SignedObject
    /// The highest roster version accepted so far.
    public let rosterVersion: Int
    /// Hub addresses, the one to try first in front. From the pairing link, later from the roster.
    public let hubURLs: [String]
    public init(
        deviceID: String, deviceName: String, ownerKey: PublicKey, roster: SignedObject, rosterVersion: Int,
        hubURLs: [String]
    ) {
        self.deviceID = deviceID
        self.deviceName = deviceName
        self.ownerKey = ownerKey
        self.roster = roster
        self.rosterVersion = rosterVersion
        self.hubURLs = hubURLs
    }
}

/// A pairing as loaded: the keys and the trust state they belong to.
public struct StoredPairing: Sendable {
    public let keys: any DeviceKeys
    public let trust: PairingTrust
    public init(keys: any DeviceKeys, trust: PairingTrust) {
        self.keys = keys
        self.trust = trust
    }
}

public enum KeyStoreKind: Hashable, Sendable {
    /// Debug builds and tests. Presence is `none`.
    case software
    /// The data protection keychain with the team's access group.
    case dataProtection
    /// Ad hoc Mac build: a Keychain item whose access list names only this build.
    case buildTrusted
}

/// Makes, stores and forgets the keys of one app install.
public protocol KeyStore: Sendable {
    var kind: KeyStoreKind { get }
    func presenceAvailability() async -> PresenceAvailability

    /// New keys in memory. Nothing is stored until `save`, so a pairing that fails leaves no
    /// trace. Shows no prompt.
    func makeKeys(presence: DevicePresence) async throws(KeyError) -> any DeviceKeys

    /// The stored pairing, `nil` when there is none or its record version is unknown. Throws
    /// `itemUnreadable` when there is one that this build may not read. Shows no prompt.
    func load() async throws(KeyError) -> StoredPairing?

    /// Stores keys and trust as the one item, replacing any other.
    func save(_ keys: any DeviceKeys, trust: PairingTrust) async throws(KeyError)

    /// Replaces the trust state and keeps the keys: a newer roster, new hub addresses. Refuses a
    /// lower roster version or another owner key with `trustRollback`.
    func updateTrust(_ trust: PairingTrust) async throws(KeyError)

    /// Deletes the item and the keys. Succeeds when there is nothing.
    func wipe() async throws(KeyError)
}

public enum KeyError: Error, Hashable, Sendable {
    /// The owner dismissed the prompt. Nothing was signed.
    case presenceCancelled
    /// The prompt failed: too many tries, locked out.
    case presenceFailed
    /// The device has no presence of the asked kind.
    case presenceUnavailable
    /// The decide key is gone because the enrolled biometry changed. The auth key still works:
    /// reading goes on, approving needs a new pairing.
    case biometryChanged
    case itemMissing
    /// The item belongs to another build or signing team: pair again.
    case itemUnreadable
    case trustRollback
    /// This build may not make keys of this kind, for example enclave keys in a debug build.
    case notAllowedInThisBuild
    /// Any other `OSStatus`.
    case keychain(Int32)
    case other(String)
}

/// Where the item lives. The apps fill it from their Info.plist (`apps/README.md`).
public struct KeyStoreConfiguration: Hashable, Sendable {
    /// The Keychain service: `<bundle prefix>.approver`.
    public let service: String
    /// The access group shared with the widget and the notification extension, as the build
    /// settings name it. Every build has the value; whether it may be used is read from the
    /// signature of the running program, never from here.
    public let accessGroup: String
    public init(service: String, accessGroup: String) {
        self.service = service
        self.accessGroup = accessGroup
    }
}

/// The entry point: picks the backend from what this build's signature allows, at run time.
public enum KeyStores {
    /// Debug build: software keys. Access group in the signature: data protection keychain.
    /// Otherwise: an item that trusts only this build.
    public static func forThisBuild(_ configuration: KeyStoreConfiguration) throws(KeyError) -> any KeyStore {
        try KeyStoresImplementation.forThisBuild(configuration)
    }

    #if DEBUG
    /// Software keys in memory, for tests, previews and the fake hub. Not in release builds.
    /// `onPresence` runs once per prompt; throw from it to play a cancel. With `platform` `ios` the
    /// keys remember a Face ID as an iPhone does, by the clock `uptime`.
    public static func inMemory(
        platform: DevicePlatform = .current,
        onPresence: @escaping @Sendable (PresencePrompt) async throws(KeyError) -> Void = { _ in },
        uptime: @escaping @Sendable () -> ContinuousClock.Instant = { .now }
    ) -> any KeyStore {
        KeyStoresImplementation.inMemory(platform: platform, uptime: uptime, onPresence: onPresence)
    }
    #endif
}
