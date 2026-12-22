import Testing

@testable import ApprovalKeys

@Suite struct InterfaceTests {
    @Test func aStoreWithoutAPairingLoadsNothing() async throws {
        #expect(try await KeyStores.inMemory().load() == nil)
    }
}
