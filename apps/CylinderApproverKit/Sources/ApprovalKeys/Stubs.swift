// Placeholders behind API.swift. Step 3 (ApprovalKeys) replaces them with the real backends in
// their own files and deletes this file.
import ApprovalProtocol

enum KeyStoresImplementation {
    static func forThisBuild(_ configuration: KeyStoreConfiguration) throws(KeyError) -> any KeyStore {
        UnbuiltKeyStore()
    }

    #if DEBUG
    static func inMemory(
        onPresence: @escaping @Sendable (PresencePrompt) async throws(KeyError) -> Void
    ) -> any KeyStore {
        UnbuiltKeyStore()
    }
    #endif
}

/// Never paired, and cannot pair.
private struct UnbuiltKeyStore: KeyStore {
    let kind = KeyStoreKind.software
    func presenceAvailability() async -> PresenceAvailability { .unavailable }
    func makeKeys(presence: DevicePresence) async throws(KeyError) -> any DeviceKeys {
        throw .other("not built yet: key storage")
    }
    func load() async throws(KeyError) -> StoredPairing? { nil }
    func save(_ keys: any DeviceKeys, trust: PairingTrust) async throws(KeyError) {
        throw .other("not built yet: key storage")
    }
    func updateTrust(_ trust: PairingTrust) async throws(KeyError) { throw .itemMissing }
    func wipe() async throws(KeyError) {}
}
