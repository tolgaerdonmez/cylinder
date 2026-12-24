import ApprovalProtocol
import CryptoKit
import FakeHub
import Foundation
import HubClient
import Testing

/// A software P-256 key.
struct SoftKey: MessageSigner {
    let key = P256.Signing.PrivateKey()
    var publicKey: PublicKey { PublicKey(key.publicKey) }
    func sign(_ message: Data) async throws -> Data { try key.signature(for: message).rawRepresentation }
}

/// A decision body as a device writes it. Tests bend its fields.
struct DecisionBody: Encodable {
    var v = 1
    var request: String
    var requestDigest: String
    var box: String
    var decision = "approve"
    var device: String
    var decidedAt: UnixMs
    var constraints: [String: Int64]?
    var note: String?
    var extra: String?
}

struct CommandBody: Encodable {
    var v = 1
    var id = FakeID.make("cm_")
    var command = "grant.end"
    var box: String
    var grant: String?
    var request: String?
    var decision: String?
    var holdMs: Int64?
    var device: String
    var issuedAt: UnixMs
    var expiresAt: UnixMs
}

struct ErrorAnswer: Decodable {
    struct Inner: Decodable {
        let code: HubErrorCode
        let message: String
    }
    let error: Inner
    let request: HubRequest?
}

/// A device with software keys that writes every call by hand, so these tests need no hub client.
struct Phone {
    let transport: any HubTransport
    var name = "phone"
    let auth = SoftKey()
    let decide = SoftKey()
    var id: String { auth.publicKey.deviceID! }
    let now: UnixMs

    static let start: UnixMs = 1_797_175_400_000

    /// A hub in `scene` with one paired phone. Its boxes apply a decision at once, unless told to hold it.
    static func paired(
        _ scene: FakeScene, tiers: [Tier] = [.word, .strong], holdMs: Int64 = 0
    ) async throws -> (any FakeHubControlling, Phone) {
        let hub = FakeHubs.make(scene: scene, now: start, holdMs: holdMs)
        let phone = Phone(transport: hub.transport, now: start)
        try await phone.pair(with: hub, tiers: tiers)
        return (hub, phone)
    }

    func claim(_ offer: PairingOffer) async throws -> TransportResponse {
        let claim = try await PairingClaim.make(
            offer: offer, name: name, platform: .ios, model: "test", kem: nil, presence: .biometry, auth: auth,
            decide: decide)
        return try await transport.send(
            TransportRequest(
                method: "POST", path: "/v1/pair/\(offer.id)/claim", body: ContractJSON.encoder().encode(claim)))
    }

    func pair(with hub: any FakeHubControlling, tiers: [Tier] = [.word, .strong]) async throws {
        let offer = await hub.openPairing(hub: "http://127.0.0.1:7727")
        #expect(try await claim(offer).status == 200)
        try await hub.confirmPairing(offer.id, tiers: tiers)
    }

    /// A signed call.
    func call(
        _ method: String, _ path: String, body: Data = Data(), at time: UnixMs? = nil, validUntil: UnixMs? = nil,
        extra: [String: String] = [:]
    ) async throws -> TransportRequest {
        let headers = try await AuthHeaders.sign(
            method: method, path: path, body: body, device: id, at: time ?? now, validUntil: validUntil, with: auth)
        return TransportRequest(
            method: method, path: path, headers: headers.fields.merging(extra) { $1 }, body: body)
    }

    func get<T: Decodable>(_ path: String, as type: T.Type = T.self, at time: UnixMs? = nil) async throws -> T {
        let response = try await transport.send(call("GET", path, at: time))
        try #require(response.status == 200, "\(path): \(String(decoding: response.body, as: UTF8.self))")
        return try ContractJSON.decoder().decode(T.self, from: response.body)
    }

    func post(_ path: String, _ object: SignedObject, at time: UnixMs? = nil) async throws -> TransportResponse {
        try await transport.send(call("POST", path, body: ContractJSON.encoder().encode(object), at: time))
    }

    func pending() async throws -> [HubRequest] {
        try await get("/v1/requests?include=signed", as: RequestPage.self).requests
    }

    func decision(on request: HubRequest, _ change: (inout DecisionBody) -> Void = { _ in }) throws -> DecisionBody {
        let digest = RequestDigest(ofBody: try #require(request.signed?.body))
        var body = DecisionBody(
            request: request.id, requestDigest: digest.description, box: request.box, device: id, decidedAt: now)
        change(&body)
        return body
    }

    func send(_ body: DecisionBody, with key: SoftKey? = nil) async throws -> TransportResponse {
        let signed = try await SignedObject.sign(
            ContractJSON.encoder().encode(body), as: .decision, with: key ?? decide)
        return try await post("/v1/requests/\(body.request)/decision", signed)
    }

    func decide(
        _ request: HubRequest, _ verdict: String = "approve", with key: SoftKey? = nil
    ) async throws -> TransportResponse {
        try await send(decision(on: request) { $0.decision = verdict }, with: key)
    }
}

extension TransportResponse {
    func decoded<T: Decodable>(_ type: T.Type = T.self) throws -> T {
        try ContractJSON.decoder().decode(T.self, from: body)
    }

    /// `404 not_found`.
    var refusal: String {
        guard let answer = try? decoded(ErrorAnswer.self) else { return "\(status)" }
        return "\(status) \(answer.error.code)"
    }
}
