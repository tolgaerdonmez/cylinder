import Foundation
import Security

/// The item in the data protection keychain, under the access group of the build's signature. The
/// system keeps every program without that group away from it: it can be neither read nor replaced
/// nor deleted.
struct DataProtectionStorage: ItemStorage {
    let configuration: KeyStoreConfiguration
    var calls = SecItemCalls.system

    /// Names the item. The group is always in it, so nothing outside it is ever found or written.
    var query: [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword,
            kSecUseDataProtectionKeychain: true,
            kSecAttrAccessGroup: configuration.accessGroup,
            kSecAttrService: configuration.service,
            kSecAttrAccount: ItemName.account,
            kSecAttrSynchronizable: false,
        ]
    }

    /// Readable by a background refresh after the first unlock, on this device only.
    func content(_ data: Data) -> [CFString: Any] {
        [
            kSecValueData: data,
            kSecAttrLabel: ItemName.label,
            kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
    }

    func read() throws(KeyError) -> Data? {
        let (status, data) = calls.copy(query.merging([kSecReturnData: true]) { $1 })
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw failure(status) }
        guard let data else { throw .itemUnreadable }
        return data
    }

    /// One step when there is an item, so a failure leaves the old one whole.
    func replace(with data: Data) throws(KeyError) {
        var status = calls.update(query, content(data))
        if status == errSecItemNotFound { status = calls.add(query.merging(content(data)) { $1 }) }
        guard status == errSecSuccess else { throw failure(status) }
    }

    func delete() throws(KeyError) {
        let status = calls.delete(query)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw failure(status) }
    }

    /// The group decides who reads, so "no interaction" can only mean that the device is locked.
    private func failure(_ status: OSStatus) -> KeyError { ErrorMapping.keychain(status, isLocked: true) }
}

enum ItemName {
    static let account = "pairing"
    static let label = "Cylinder Approver pairing"
}

/// The four Keychain calls, so tests can answer them.
struct SecItemCalls: Sendable {
    var copy: @Sendable ([CFString: Any]) -> (OSStatus, Data?)
    var add: @Sendable ([CFString: Any]) -> OSStatus
    var update: @Sendable ([CFString: Any], [CFString: Any]) -> OSStatus
    var delete: @Sendable ([CFString: Any]) -> OSStatus

    static let system = SecItemCalls(
        copy: { query in
            var found: CFTypeRef?
            let status = SecItemCopyMatching(query as CFDictionary, &found)
            return (status, found as? Data)
        },
        add: { SecItemAdd($0 as CFDictionary, nil) },
        update: { SecItemUpdate($0 as CFDictionary, $1 as CFDictionary) },
        delete: { SecItemDelete($0 as CFDictionary) })
}
