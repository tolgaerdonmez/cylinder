import ApprovalProtocol
import Foundation

/// Where the one item is. Each call is one step of the Keychain and shows no prompt.
protocol ItemStorage: Sendable {
    /// `nil` when there is no item, `itemUnreadable` when this build may not read the one there is.
    func read() throws(KeyError) -> Data?
    /// Puts `data` in place of whatever is there.
    func replace(with data: Data) throws(KeyError)
    /// Succeeds when there is nothing, and also deletes an item this build may not read.
    func delete() throws(KeyError)
}

/// The `KeyStore` of every backend: a source of keys and a place for the record.
actor PairingKeyStore: KeyStore {
    nonisolated let kind: KeyStoreKind
    private let source: any KeySource
    private let storage: any ItemStorage

    init(kind: KeyStoreKind, source: any KeySource, storage: any ItemStorage) {
        self.kind = kind
        self.source = source
        self.storage = storage
    }

    func presenceAvailability() -> PresenceAvailability { source.availability() }

    func makeKeys(presence: DevicePresence) throws(KeyError) -> any DeviceKeys {
        try SourcedDeviceKeys(source.make(presence: presence), from: source)
    }

    func load() throws(KeyError) -> StoredPairing? {
        guard let record = try record() else { return nil }
        return StoredPairing(keys: try SourcedDeviceKeys(record.keys, from: source), trust: record.trust)
    }

    func save(_ keys: any DeviceKeys, trust: PairingTrust) throws(KeyError) {
        guard let keys = keys as? SourcedDeviceKeys, keys.material.origin == source.origin else {
            throw .other("these keys are from another store")
        }
        try write(PairingRecord(keys: keys.material, trust: trust))
    }

    func updateTrust(_ trust: PairingTrust) throws(KeyError) {
        guard let held = try record() else { throw .itemMissing }
        guard trust.ownerKey == held.trust.ownerKey, trust.rosterVersion >= held.trust.rosterVersion,
            // Two rosters of one version: at most one of them is the owner's newest.
            trust.rosterVersion > held.trust.rosterVersion || trust.roster.bodyB64 == held.trust.roster.bodyB64
        else { throw .trustRollback }
        try write(PairingRecord(keys: held.keys, trust: trust))
    }

    func wipe() throws(KeyError) { try storage.delete() }

    private func record() throws(KeyError) -> PairingRecord? {
        guard let data = try storage.read() else { return nil }
        return try PairingRecord.decode(data, origin: source.origin)
    }

    private func write(_ record: PairingRecord) throws(KeyError) {
        // Contract 3: the id is the auth key's. A record that says otherwise would not load.
        guard record.trust.deviceID == record.keys.publicKeys.auth.deviceID else {
            throw .other("the device id is not the one of the auth key")
        }
        try storage.replace(with: record.encoded())
    }
}

#if DEBUG
import Synchronization

/// The item of a debug build: memory, so it is gone when the program ends. Never a file, and never
/// the owner's Keychain.
final class MemoryStorage: ItemStorage {
    private let item = Mutex<Data?>(nil)

    func read() throws(KeyError) -> Data? { item.withLock { $0 } }
    func replace(with data: Data) throws(KeyError) { item.withLock { $0 = data } }
    func delete() throws(KeyError) { item.withLock { $0 = nil } }
}
#endif
