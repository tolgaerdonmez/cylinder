import CryptoKit
import Foundation

@testable import ApprovalProtocol

/// The JSON of a test file or body, for reading and changing.
typealias JSON = [String: Any]

func json(_ data: Data) throws -> JSON {
    guard let object = try JSONSerialization.jsonObject(with: data) as? JSON else { throw CocoaError(.coderInvalidValue) }
    return object
}

struct EdSigner: MessageSigner {
    var key = Curve25519.Signing.PrivateKey()
    var publicKey: PublicKey { PublicKey(key.publicKey) }
    func sign(_ message: Data) async throws -> Data { try key.signature(for: message) }
}

struct P256Signer: MessageSigner {
    var key = P256.Signing.PrivateKey()
    var publicKey: PublicKey { PublicKey(key.publicKey) }
    func sign(_ message: Data) async throws -> Data { try key.signature(for: message).rawRepresentation }
}

/// Counts its signatures. A decide key would show a presence prompt for each.
final class CountingSigner: MessageSigner, @unchecked Sendable {
    private let signer = P256Signer()
    private(set) var count = 0
    var publicKey: PublicKey { signer.publicKey }
    func sign(_ message: Data) async throws -> Data {
        count += 1
        return try await signer.sign(message)
    }
}

/// An owner with one box and one device, all with software keys.
struct World {
    static let time: Int64 = 1_797_175_000_000
    static let hour: Int64 = 3_600_000

    let owner = EdSigner()
    let boxKey = EdSigner()
    let auth = P256Signer()
    let decide = P256Signer()

    var deviceID: String { auth.publicKey.deviceID ?? "" }

    func rosterBody(version: Int = 7) -> JSON {
        [
            "v": 1, "version": version, "issued_at": Self.time, "owner_key": owner.publicKey.description,
            "hub": ["urls": ["https://mac.example-tailnet.ts.net:8443"]],
            "boxes": [
                ["name": "devbox", "key": boxKey.publicKey.description, "kind": "linux", "enforced": true] as JSON
            ],
            "devices": [
                [
                    "id": deviceID, "name": "phone", "platform": "ios", "auth_key": auth.publicKey.description,
                    "decide_key": decide.publicKey.description, "presence": "biometry", "tiers": ["word", "strong"],
                    "added_at": Self.time,
                ] as JSON
            ],
        ]
    }

    func signedRoster(version: Int = 7) async throws -> SignedObject {
        try await sign(rosterBody(version: version), .roster, owner)
    }

    func roster() async throws -> VerifiedRoster {
        try Verifier.roster(await signedRoster(), pinnedOwner: owner.publicKey, heldVersion: nil)
    }

    func sign(_ body: JSON, _ domain: SigningDomain, _ signer: any MessageSigner) async throws -> SignedObject {
        try await .sign(JSONSerialization.data(withJSONObject: body), as: domain, with: signer)
    }

    /// The contract's example request, signed by the box after `change`.
    func checked(
        by signer: (any MessageSigner)? = nil, expectedID: String = "ar_5h2k9q0v7c3m1x8d4b6n",
        change: (inout JSON) -> Void = { _ in }
    ) async throws -> CheckedRequest {
        var body = try json(Data(ContractExampleTests.request.utf8))
        change(&body)
        return Verifier.request(
            try await sign(body, .request, signer ?? boxKey), expectedID: expectedID, roster: try await roster())
    }

    /// The same for a body given as text.
    func checked(text: String) async throws -> CheckedRequest {
        Verifier.request(
            try await .sign(Data(text.utf8), as: .request, with: boxKey), expectedID: "ar_5h2k9q0v7c3m1x8d4b6n",
            roster: try await roster())
    }
}

/// The error of `body`, or `nil`.
func refusal(_ body: () throws -> Void) -> Refusal? {
    do { try body() } catch { return error as? Refusal }
    return nil
}
