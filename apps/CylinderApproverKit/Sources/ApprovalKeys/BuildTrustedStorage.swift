#if os(macOS)
import Foundation
import Security

/// The item of an ad hoc build: in the owner's keychain, with an access list that names only this
/// very build. Other programs cannot read it. They can delete it, or put another item in its
/// place; then this device is not paired, or paired with keys no box knows, and nothing is forged.
///
/// macOS has no other access list than the one of these deprecated calls.
struct BuildTrustedStorage: ItemStorage {
    let service: String
    /// `nil`: the default keychain, normally the login keychain. Tests name a throwaway file.
    var keychain: @Sendable () throws(KeyError) -> SecKeychain = Self.defaultKeychain

    func read() throws(KeyError) -> Data? {
        let keychain = try quietly()
        var found: CFTypeRef?
        let status = SecItemCopyMatching(query(keychain, with: [kSecReturnData: true]), &found)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess else { throw failure(status, keychain) }
        guard let data = found as? Data else { throw .itemUnreadable }
        return data
    }

    /// Always a new item. Writing into the one that is there would hand the keys to whoever put it
    /// there with an access list of their own. When the second step fails, this device is no
    /// longer paired.
    func replace(with data: Data) throws(KeyError) {
        let keychain = try quietly()
        let access = try Self.onlyThisBuild()
        try delete()
        let status = SecItemAdd(
            [
                kSecClass: kSecClassGenericPassword,
                kSecUseKeychain: keychain,
                kSecAttrService: service,
                kSecAttrAccount: ItemName.account,
                kSecAttrLabel: ItemName.label,
                kSecAttrAccess: access,
                kSecValueData: data,
            ] as CFDictionary, nil)
        guard status == errSecSuccess else { throw failure(status, keychain) }
    }

    func delete() throws(KeyError) {
        let keychain = try quietly()
        let status = SecItemDelete(query(keychain))
        guard status == errSecSuccess || status == errSecItemNotFound else { throw failure(status, keychain) }
    }

    /// Looks in this one keychain only, never along the search list.
    private func query(_ keychain: SecKeychain, with more: [CFString: Any] = [:]) -> CFDictionary {
        let item: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecMatchSearchList: [keychain],
            kSecAttrService: service,
            kSecAttrAccount: ItemName.account,
        ]
        return item.merging(more) { $1 } as CFDictionary
    }

    /// Without this a read by a newer build would ask for the keychain password, and a typed
    /// password would let the next program have the keys as well.
    private func quietly() throws(KeyError) -> SecKeychain {
        let status = SecKeychainSetUserInteractionAllowed(false)
        guard status == errSecSuccess else { throw .keychain(status) }
        return try keychain()
    }

    private func failure(_ status: OSStatus, _ keychain: SecKeychain) -> KeyError {
        var state = SecKeychainStatus()
        let known = SecKeychainGetStatus(keychain, &state) == errSecSuccess
        return ErrorMapping.keychain(status, isLocked: !known || state & kSecUnlockStateStatus == 0)
    }

    static let defaultKeychain: @Sendable () throws(KeyError) -> SecKeychain = { () throws(KeyError) in
        var keychain: SecKeychain?
        let status = SecKeychainCopyDefault(&keychain)
        guard status == errSecSuccess, let keychain else { throw .keychain(status) }
        return keychain
    }

    /// An access list with one program: the calling one, by the hash of its code.
    static func onlyThisBuild() throws(KeyError) -> SecAccess {
        var program: SecTrustedApplication?
        var status = SecTrustedApplicationCreateFromPath(nil, &program)
        guard status == errSecSuccess, let program else { throw .keychain(status) }
        var access: SecAccess?
        status = SecAccessCreate(ItemName.label as CFString, [program] as CFArray, &access)
        guard status == errSecSuccess, let access else { throw .keychain(status) }
        return access
    }
}
#endif
