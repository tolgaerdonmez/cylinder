import ApprovalProtocol
import Foundation
import Testing

@testable import ApprovalKeys

@Suite struct BackendChoiceTests {
    let configuration = KeyStoreConfiguration(service: "com.example.approver", accessGroup: "TEAM.com.example.approver")
    let adHocMac = BuildFacts(isDebug: false, platform: .macos, accessGroups: [], isHardened: true)

    private func kind(_ change: (inout BuildFacts) -> Void) throws(KeyError) -> KeyStoreKind {
        var facts = adHocMac
        change(&facts)
        return try BackendChoice.kind(for: facts, configuration: configuration)
    }

    @Test func theSignatureDecides() throws {
        #expect(try kind { _ in } == .buildTrusted)
        #expect(try kind { $0.accessGroups = [configuration.accessGroup] } == .dataProtection)
        #expect(try kind { $0.platform = .ios } == .dataProtection)
    }

    @Test func aDebugBuildAlwaysGetsSoftwareKeys() throws {
        #expect(try kind { $0.isDebug = true } == .software)
        #expect(
            try kind {
                $0.isDebug = true
                $0.accessGroups = [configuration.accessGroup]
            } == .software)
        #expect(
            try kind {
                $0.isDebug = true
                $0.platform = .ios
            } == .software)
    }

    @Test func aDoubtfulBuildGetsNoKeys() {
        let refused = KeyError.notAllowedInThisBuild
        #expect(throws: refused) { try kind { $0.isHardened = false } }
        #expect(throws: refused) {
            try kind {
                $0.isHardened = false
                $0.accessGroups = [configuration.accessGroup]
            }
        }
        // Never down to the weaker keychain because a group is the wrong one.
        #expect(throws: refused) { try kind { $0.accessGroups = ["TEAM.com.example.other"] } }
        for broken in [
            KeyStoreConfiguration(service: "", accessGroup: "g"),
            KeyStoreConfiguration(service: "s", accessGroup: ""),
            KeyStoreConfiguration(service: "$(APPROVER_KEYCHAIN_SERVICE)", accessGroup: "g"),
        ] {
            #expect(throws: refused) { try BackendChoice.kind(for: adHocMac, configuration: broken) }
        }
    }

    // approver-kit: "Debug build"
    @Test func thisBuildDeclaresNoPresence() async throws {
        #expect(BackendChoice.thisBuild().isDebug)
        #expect(BackendChoice.thisBuild().platform == .current)
        let store = try KeyStores.forThisBuild(configuration)
        #expect(store.kind == .software)
        #expect(await store.presenceAvailability() == .softwareOnly)
        #expect(await keyError { try await store.makeKeys(presence: .biometry) } == .presenceUnavailable)
        let keys = try await store.makeKeys(presence: .absent)
        #expect(keys.presence.rawValue == "none")

        // A second store of the program finds the same pairing, as with the Keychain.
        try await store.save(keys, trust: trust(for: keys))
        #expect(try await KeyStores.forThisBuild(configuration).load()?.keys.publicKeys == keys.publicKeys)
        try await store.wipe()
    }
}
