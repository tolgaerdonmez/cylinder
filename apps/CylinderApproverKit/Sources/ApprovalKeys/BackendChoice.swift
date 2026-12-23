import ApprovalProtocol
import Foundation
import Security

/// What the running program may do, read from its own signature. Nothing a file, a preference or
/// an Info.plist says can change it.
struct BuildFacts: Hashable, Sendable {
    var isDebug: Bool
    var platform: DevicePlatform
    /// The keychain access groups in the signature. Not readable on iOS, where they do not matter:
    /// there is only one keychain, and it refuses a group that is not in the signature.
    var accessGroups: [String]
    /// macOS: the hardened runtime is on and no entitlement opens it again. Without it any program
    /// of the same user can load code into this one and use its keys.
    var isHardened: Bool
}

/// Picks the backend. Every doubt refuses instead of taking the weaker one.
enum BackendChoice {
    static func kind(
        for facts: BuildFacts, configuration: KeyStoreConfiguration
    ) throws(KeyError) -> KeyStoreKind {
        if facts.isDebug { return .software }
        // A build setting that was not filled in.
        guard isName(configuration.service), isName(configuration.accessGroup) else { throw .notAllowedInThisBuild }
        guard facts.platform == .macos else { return .dataProtection }
        guard facts.isHardened else { throw .notAllowedInThisBuild }
        if facts.accessGroups.contains(configuration.accessGroup) { return .dataProtection }
        // Signed by a team, but for another group: a wrong build, not an ad hoc one.
        guard facts.accessGroups.isEmpty else { throw .notAllowedInThisBuild }
        return .buildTrusted
    }

    private static func isName(_ text: String) -> Bool { !text.isEmpty && !text.contains("$(") }

    /// Entitlements that let other code into a hardened program.
    static let openings = [
        "com.apple.security.get-task-allow",
        "com.apple.security.cs.allow-dyld-environment-variables",
        "com.apple.security.cs.disable-library-validation",
        "com.apple.security.cs.disable-executable-page-protection",
        "com.apple.security.cs.allow-unsigned-executable-memory",
        "com.apple.security.cs.allow-jit",
    ]

    static func thisBuild() -> BuildFacts {
        #if DEBUG
        let isDebug = true
        #else
        let isDebug = false
        #endif
        #if os(macOS)
        let (flags, entitlements) = signature()
        // An opening counts when it is there, whatever its value is.
        let isHardened = flags.contains(.runtime) && !openings.contains { entitlements[$0] != nil }
        return BuildFacts(
            isDebug: isDebug, platform: .current,
            accessGroups: entitlements["keychain-access-groups"] as? [String] ?? [], isHardened: isHardened)
        #else
        return BuildFacts(isDebug: isDebug, platform: .current, accessGroups: [], isHardened: true)
        #endif
    }

    #if os(macOS)
    /// Of the running program. Empty for one without a valid signature.
    private static func signature() -> (flags: SecCodeSignatureFlags, entitlements: [String: Any]) {
        var code: SecCode?
        var file: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
            SecCodeCheckValidity(code, [], nil) == errSecSuccess,
            SecCodeCopyStaticCode(code, [], &file) == errSecSuccess, let file,
            SecCodeCopySigningInformation(file, SecCSFlags(rawValue: kSecCSSigningInformation), &info)
                == errSecSuccess,
            let info = info as? [String: Any]
        else { return ([], [:]) }
        let flags = (info[kSecCodeInfoFlags as String] as? NSNumber)?.uint32Value ?? 0
        return (
            SecCodeSignatureFlags(rawValue: flags),
            info[kSecCodeInfoEntitlementsDict as String] as? [String: Any] ?? [:]
        )
    }
    #endif
}

enum KeyStoresImplementation {
    static func forThisBuild(_ configuration: KeyStoreConfiguration) throws(KeyError) -> any KeyStore {
        try store(BackendChoice.kind(for: BackendChoice.thisBuild(), configuration: configuration), configuration)
    }

    static func store(
        _ kind: KeyStoreKind, _ configuration: KeyStoreConfiguration
    ) throws(KeyError) -> any KeyStore {
        switch kind {
        case .software:
            #if DEBUG
            return PairingKeyStore(
                kind: kind, source: SoftwareKeySource(presences: [.absent], onPresence: { _ in }),
                storage: debugItem)
            #else
            throw .notAllowedInThisBuild
            #endif
        case .dataProtection:
            return PairingKeyStore(
                kind: kind, source: EnclaveKeySource(hardware: SecureEnclaveHardware()),
                storage: DataProtectionStorage(configuration: configuration))
        case .buildTrusted:
            #if os(macOS)
            return PairingKeyStore(
                kind: kind, source: EnclaveKeySource(hardware: SecureEnclaveHardware()),
                storage: BuildTrustedStorage(service: configuration.service))
            #else
            throw .notAllowedInThisBuild
            #endif
        }
    }

    #if DEBUG
    /// One item per program, as the Keychain has: a second store of a debug build finds it too.
    private static let debugItem = MemoryStorage()

    /// The keys may declare any presence, so tests can play a phone with Face ID: `onPresence` is
    /// then the face. An app's debug build does not come here and declares `none`.
    static func inMemory(
        platform: DevicePlatform, uptime: @escaping @Sendable () -> ContinuousClock.Instant,
        onPresence: @escaping @Sendable (PresencePrompt) async throws(KeyError) -> Void
    ) -> any KeyStore {
        PairingKeyStore(
            kind: .software,
            source: SoftwareKeySource(
                presences: [.absent, .biometry, .passcode], onPresence: onPresence, platform: platform,
                uptime: uptime),
            storage: MemoryStorage())
    }
    #endif
}
