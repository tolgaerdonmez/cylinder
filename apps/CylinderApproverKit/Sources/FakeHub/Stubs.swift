// Placeholders behind API.swift. Step 5 (FakeHub) replaces them with the real fake in its own
// files and deletes this file.
import ApprovalProtocol
import Foundation
import HubClient

enum FakeHubsImplementation {
    static func make(scene: FakeScene, now: UnixMs) -> any FakeHubControlling { UnbuiltFakeHub() }
    static func serve(
        _ hub: any FakeHubControlling, port: UInt16, onReady: @Sendable (UInt16) async -> Void
    ) async throws { throw NotBuiltYet("the fake hub server") }
}

private struct UnbuiltFakeHub: FakeHubControlling, HubTransport {
    var transport: any HubTransport { self }
    var ownerKey: PublicKey { PublicKey("ed25519:") }
    func enter(_ scene: FakeScene) async {}
    func openPairing(hub: String) async -> PairingOffer {
        PairingOffer(id: "pr_unbuilt", secret: Data(), ownerFingerprint: "", expiresAt: 0, hub: hub)
    }
    func confirmPairing(_ id: String, tiers: [Tier]) async throws { throw NotBuiltYet("the fake hub") }
    func rejectPairing(_ id: String) async throws { throw NotBuiltYet("the fake hub") }
    func removeDevice(_ id: String) async throws { throw NotBuiltYet("the fake hub") }
    func addRequest(_ request: ApprovalRequest) async throws -> HubRequest { throw NotBuiltYet("the fake hub") }
    func resolve(_ requestID: String, as state: RequestState) async throws { throw NotBuiltYet("the fake hub") }
    func advance(by duration: Duration) async {}
    func failNextCalls(_ count: Int, with error: TransportError, afterHandling: Bool) async {}
    var receivedDecisions: [SignedObject] { [] }
    var receivedCommands: [SignedObject] { [] }
    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse {
        throw .other("not built yet: the fake hub")
    }
    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream {
        throw .other("not built yet: the fake hub")
    }
}
