import ApprovalProtocol
import CryptoKit
import Foundation
import Testing

@testable import HubClient

/// Signed calls, against `crates/cylinder-approval/vectors/v1/api-auth.json`.
@Suite struct AuthHeaderTests {
    private static let vectorKey = PublicKey(
        "p256:BF4CI0PUp2tx5yTCArQ3lZoFLg_NfM47LCDwkuJeCE754RL5Z6u5_SnhKCRiBity9Ue-pvmwtKI8a9_LII3_Txs")

    @Test(arguments: [
        (
            "/v1/requests?state=pending&include=signed", nil as UnixMs?,
            "7ifrH7VpHsHHechP8gLFnfNAoTTTMxOwQnLxeVxx2kP2pZYJemmzkOBQOvRsqBWKtovo_4gyDDCpE92mEb_bAg"
        ),
        (
            "/v1/summary?since=10231&wait=300", 1_797_179_000_000,
            "6zEvP_4WW56jobgU-oYTC-xWspTiv5wZvTHbAaohHDUt-vmTWzTiGBTSzjfh2-GMxpHCkSWZ7GOa7QdTof5VhQ"
        ),
    ])
    func vector(path: String, validUntil: UnixMs?, signature: String) throws {
        let bytes = AuthHeaders.signedBytes(
            method: "GET", path: path, time: testTime, nonce: "BwcHBwcHBwcHBwcHBwcHBw", validUntil: validUntil,
            body: Data())
        #expect(Self.vectorKey.verifies(try #require(Base64URL.decode(signature)), over: bytes))
        #expect(Self.vectorKey.deviceID == "dv_ac3d434a58675c6b")
    }

    /// The client asks for the same targets as the vectors, character for character.
    @Test func sameTargets() async throws {
        let transport = ScriptedTransport()
        let client = makeClient(transport)
        _ = try? await client.requests(RequestQuery(includeSigned: true))
        _ = try? await client.summary(since: 10231, waitSeconds: 300)
        #expect(
            transport.requests.map(\.path) == [
                "/v1/requests?state=pending&include=signed", "/v1/summary?since=10231&wait=300",
            ])
    }

    @Test func eachCallHasItsOwnNonce() async throws {
        let transport = ScriptedTransport()
        let client = makeClient(transport)
        for _ in 0..<3 { _ = try? await client.roster() }
        let nonces = transport.requests.compactMap { $0.headers["Cy-Nonce"] }
        #expect(Set(nonces).count == 3)
        #expect(nonces.allSatisfy { Base64URL.decode($0)?.count == 16 })
    }

    @Test func backgroundSummary() async throws {
        let key = SoftwareKey()
        let client = makeClient(ScriptedTransport(), key: key)
        let request = try await client.backgroundSummaryRequest(
            since: 5, waitSeconds: 300, validUntil: UnixMs(rawValue: testTime.rawValue + 1_800_000))
        #expect(request.url?.absoluteString == "https://mac.example-tailnet.ts.net:8443/v1/summary?since=5&wait=300")
        #expect(request.httpBody == nil)
        #expect(request.timeoutInterval > 300)
        let field = { request.value(forHTTPHeaderField: $0) }
        #expect(field("Cy-Valid-Until") == String(testTime.rawValue + 1_800_000))
        let bytes = AuthHeaders.signedBytes(
            method: "GET", path: "/v1/summary?since=5&wait=300", time: testTime, nonce: field("Cy-Nonce")!,
            validUntil: UnixMs(rawValue: testTime.rawValue + 1_800_000), body: Data())
        #expect(key.publicKey.verifies(Base64URL.decode(field("Cy-Signature")!)!, over: bytes))
    }

    @Test func backgroundSummaryLimits() async throws {
        let client = makeClient(ScriptedTransport())
        let tooLong = try await client.backgroundSummaryRequest(
            since: 5, waitSeconds: 10, validUntil: UnixMs(rawValue: testTime.rawValue + 90_000_000))
        #expect(tooLong.value(forHTTPHeaderField: "Cy-Valid-Until") == String(testTime.rawValue + 3_600_000))
        let local = HubClient(
            endpoint: .unixSocket(path: "/x"), transport: ScriptedTransport(), identity: client.identity,
            now: { testTime })
        await #expect(throws: HubEndpointError.self) {
            try await local.backgroundSummaryRequest(since: 5, waitSeconds: 10, validUntil: testTime)
        }
    }

    @Test func aKeyErrorPassesThrough() async {
        let transport = ScriptedTransport()
        await #expect(throws: SigningFailed.self) { try await makeClient(transport, key: BrokenKey()).devices() }
        #expect(transport.requests.isEmpty)
    }

    @Test func notPaired() async {
        let transport = ScriptedTransport { _ in ok(Example.info) }
        let client = makeClient(transport, paired: false)
        #expect(await hubError { try await client.info() } == nil)
        #expect(await hubError { try await client.roster() }?.code == .unauthenticated)
        #expect(transport.requests.map(\.path) == ["/v1/info"])
    }
}
