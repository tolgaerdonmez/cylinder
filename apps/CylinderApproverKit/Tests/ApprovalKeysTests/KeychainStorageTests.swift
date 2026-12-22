import ApprovalProtocol
import Foundation
import Security
import Synchronization
import Testing

@testable import ApprovalKeys

/// The parts of a query that matter.
private struct Seen: Sendable {
    let isDataProtection, isSynchronized: Bool?
    let names: [String?]
    let data: Data?
    let accessible: String?

    init(_ query: [CFString: Any]) {
        isDataProtection = query[kSecUseDataProtectionKeychain] as? Bool
        isSynchronized = query[kSecAttrSynchronizable] as? Bool
        names = [kSecAttrAccessGroup, kSecAttrService, kSecAttrAccount].map { query[$0] as? String }
        data = query[kSecValueData] as? Data
        accessible = query[kSecAttrAccessible] as? String
    }
}

/// The data protection keychain needs a signed app, so its calls are answered here.
@Suite struct DataProtectionStorageTests {
    private let configuration = KeyStoreConfiguration(service: "com.example.approver", accessGroup: "TEAM.group")

    private func storage(_ status: OSStatus, data: Data? = nil) -> DataProtectionStorage {
        DataProtectionStorage(
            configuration: configuration,
            calls: SecItemCalls(
                copy: { _ in (status, data) }, add: { _ in status }, update: { _, _ in status }, delete: { _ in status }))
    }

    @Test func everyCallNamesTheGroupAndTheItem() throws {
        let queries = Mutex<[Seen]>([])
        let record: @Sendable ([CFString: Any]) -> Void = { query in
            let seen = Seen(query)
            queries.withLock { $0.append(seen) }
        }
        let storage = DataProtectionStorage(
            configuration: configuration,
            calls: SecItemCalls(
                copy: { record($0); return (errSecItemNotFound, nil) },
                add: { record($0); return errSecSuccess },
                update: { query, _ in record(query); return errSecItemNotFound },
                delete: { record($0); return errSecItemNotFound }))
        #expect(try storage.read() == nil)
        try storage.replace(with: Data("record".utf8))
        try storage.delete()

        let seen = queries.withLock { $0 }
        #expect(seen.count == 4)
        for query in seen {
            #expect(query.isDataProtection == true)
            #expect(query.names == ["TEAM.group", "com.example.approver", "pairing"])
            #expect(query.isSynchronized == false)
        }
        #expect(seen[2].data == Data("record".utf8))
        #expect(seen[2].accessible == kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly as String)
    }

    @Test func failuresKeepTheirMeaning() {
        // Before the first unlock: not a reason to pair again.
        #expect(throws: KeyError.keychain(errSecInteractionNotAllowed)) {
            try storage(errSecInteractionNotAllowed).read()
        }
        #expect(throws: KeyError.notAllowedInThisBuild) { try storage(errSecMissingEntitlement).read() }
        #expect(throws: KeyError.notAllowedInThisBuild) {
            try storage(errSecMissingEntitlement).replace(with: Data())
        }
        #expect(throws: KeyError.keychain(errSecIO)) { try storage(errSecIO).delete() }
        #expect(throws: KeyError.itemUnreadable) { try storage(errSecSuccess).read() }
    }
}

#if os(macOS)
/// The file-based keychain for real, in a throwaway file that never joins the search list.
@Suite(.serialized) struct BuildTrustedStorageTests {
    private static let service = "dev.cylinder.test.approver"

    @Test func itemRoundTrip() async throws {
        let keychain = try Throwaway()
        let store = PairingKeyStore(
            kind: .buildTrusted, source: EnclaveKeySource(hardware: FakeHardware(platform: .macos)),
            storage: keychain.storage(Self.service))
        #expect(try await store.load() == nil)
        try await store.wipe()

        for version in 1...2 {
            let keys = try await store.makeKeys(presence: .biometry)
            try await store.save(keys, trust: trust(for: keys, version: version))
            let loaded = try #require(try await store.load())
            #expect(loaded.trust.rosterVersion == version)
            #expect(loaded.keys.publicKeys == keys.publicKeys)
            try await store.updateTrust(trust(for: keys, version: 9))
            #expect(try await store.load()?.trust.rosterVersion == 9)
        }
        try await store.wipe()
        #expect(try await store.load() == nil)
    }

    @Test func theAccessListNamesOnlyThisProgram() throws {
        let keychain = try Throwaway()
        let storage = keychain.storage(Self.service)
        try storage.replace(with: Data("record".utf8))
        #expect(try keychain.programsThatMayRead(Self.service) == [1])
    }

    /// What a newer ad hoc build meets: an item whose access list does not name it.
    @Test func anotherBuildsItemIsUnreadableAndReplaceable() async throws {
        let keychain = try Throwaway()
        let storage = keychain.storage(Self.service)
        try keychain.plantUnreadable(Self.service)
        #expect(throws: KeyError.itemUnreadable) { try storage.read() }
        // Pairing again puts a new item in its place, never new keys into the old one.
        try storage.replace(with: Data("mine".utf8))
        #expect(try storage.read() == Data("mine".utf8))
        #expect(try keychain.programsThatMayRead(Self.service) == [1])

        try keychain.plantUnreadable(Self.service)
        try storage.delete()
        #expect(try storage.read() == nil)
    }

    @Test func aLockedKeychainIsNotAnUnreadableItem() throws {
        let keychain = try Throwaway()
        let storage = keychain.storage(Self.service)
        try storage.replace(with: Data("record".utf8))
        #expect(SecKeychainLock(keychain.keychain) == errSecSuccess)
        #expect(throws: KeyError.keychain(errSecInteractionNotAllowed)) { try storage.read() }
    }

    @Test func theOwnersKeychainsAreNotTouched() throws {
        let before = try Self.searchList()
        let keychain = try Throwaway()
        #expect(try Self.searchList() == before)
        try keychain.storage(Self.service).replace(with: Data("record".utf8))
        #expect(!before.contains { $0.hasSuffix(keychain.path) })
        // The item is in no keychain a plain search finds. Attributes only: no prompt can come.
        let found = SecItemCopyMatching(
            [kSecClass: kSecClassGenericPassword, kSecAttrService: Self.service] as CFDictionary, nil)
        #expect(found == errSecItemNotFound)
        #expect(try Self.searchList() == before)
    }

    private static func searchList() throws -> [String] {
        var list: CFArray?
        try #require(SecKeychainCopySearchList(&list) == errSecSuccess)
        return try #require(list as? [SecKeychain]).map(Throwaway.path)
    }
}

/// A keychain file in a temporary folder, deleted with this object.
private final class Throwaway {
    let keychain: SecKeychain
    let path: String
    private let folder: URL

    init() throws {
        // Process-wide, and before anything else: no test may raise a dialog.
        try #require(SecKeychainSetUserInteractionAllowed(false) == errSecSuccess)
        folder = FileManager.default.temporaryDirectory.appending(path: "approval-keys-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        path = folder.appending(path: "test.keychain-db").path
        // Creating a keychain adds it to the search list of its home. That is this folder here.
        for arguments in [["create-keychain", "-p", "test-only", path], ["set-keychain-settings", path]] {
            let security = Process()
            security.executableURL = URL(filePath: "/usr/bin/security")
            security.arguments = arguments
            security.environment = ["HOME": folder.path, "CFFIXED_USER_HOME": folder.path]
            security.standardInput = FileHandle.nullDevice
            security.standardOutput = FileHandle.nullDevice
            security.standardError = FileHandle.nullDevice
            try security.run()
            security.waitUntilExit()
            try #require(security.terminationStatus == 0)
        }
        var opened: SecKeychain?
        try #require(SecKeychainOpen(path, &opened) == errSecSuccess)
        keychain = try #require(opened)
        try #require(SecKeychainUnlock(keychain, 9, "test-only", true) == errSecSuccess)
    }

    deinit { try? FileManager.default.removeItem(at: folder) }

    func storage(_ service: String) -> BuildTrustedStorage {
        nonisolated(unsafe) let keychain = keychain
        return BuildTrustedStorage(service: service, keychain: { () throws(KeyError) in keychain })
    }

    /// An item whose access list names nobody, so not this program either.
    func plantUnreadable(_ service: String) throws {
        var access: SecAccess?
        try #require(SecAccessCreate("another build" as CFString, [] as CFArray, &access) == errSecSuccess)
        _ = SecItemDelete(query(service) as CFDictionary)
        let status = SecItemAdd(
            [
                kSecClass: kSecClassGenericPassword, kSecUseKeychain: keychain, kSecAttrService: service,
                kSecAttrAccount: "pairing", kSecAttrAccess: try #require(access),
                kSecValueData: Data("theirs".utf8),
            ] as CFDictionary, nil)
        try #require(status == errSecSuccess)
    }

    /// For each rule that allows reading: how many programs it names. -1: every program.
    func programsThatMayRead(_ service: String) throws -> [Int] {
        var found: CFTypeRef?
        let query = query(service).merging([kSecReturnRef: true]) { $1 }
        try #require(SecItemCopyMatching(query as CFDictionary, &found) == errSecSuccess)
        var access: SecAccess?
        try #require(SecKeychainItemCopyAccess(found as! SecKeychainItem, &access) == errSecSuccess)
        let rules = SecAccessCopyMatchingACLList(try #require(access), kSecACLAuthorizationDecrypt) as? [SecACL]
        return try #require(rules).map { rule in
            var programs: CFArray?
            var label: CFString?
            var selector = SecKeychainPromptSelector()
            #expect(SecACLCopyContents(rule, &programs, &label, &selector) == errSecSuccess)
            return (programs as? [SecTrustedApplication])?.count ?? -1
        }
    }

    private func query(_ service: String) -> [CFString: Any] {
        [
            kSecClass: kSecClassGenericPassword, kSecMatchSearchList: [keychain], kSecAttrService: service,
            kSecAttrAccount: "pairing",
        ]
    }

    static func path(_ keychain: SecKeychain) -> String {
        var length = UInt32(PATH_MAX)
        var buffer = [CChar](repeating: 0, count: Int(length))
        guard SecKeychainGetPath(keychain, &length, &buffer) == errSecSuccess else { return "?" }
        return String(decoding: buffer.prefix(Int(length)).map { UInt8(bitPattern: $0) }, as: UTF8.self)
    }
}
#endif
