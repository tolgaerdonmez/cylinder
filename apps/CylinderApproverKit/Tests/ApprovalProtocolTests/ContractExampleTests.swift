import CryptoKit
import Foundation
import Testing

@testable import ApprovalProtocol

/// The examples of the contract (version 1.5) decode, and encode to the same fields.
@Suite struct ContractExampleTests {
    @Test func request() throws {
        let request = try roundTrip(ApprovalRequest.self, Self.request)
        #expect(request.isDangerous)
        #expect(request.subject?.maxTtlMs == 604_800_000)
        #expect(request.prompt.capabilities[0].text == "Change code in acme/lib")
        #expect(request.prompt.explanation.why.hasPrefix("The release build fails"))
        #expect(request.requester.observed?.via == "lease")
    }

    @Test func requestWithoutAnExplanationIsUnreadable() {
        let old = Self.request.replacingOccurrences(of: "\"explanation\":", with: "\"requester_says\":")
        #expect(throws: DecodingError.self) {
            try ContractJSON.decoder().decode(ApprovalRequest.self, from: Data(old.utf8))
        }
    }

    @Test func unknownKindKeepsTheCommonFields() throws {
        let other = Self.request.replacingOccurrences(of: "\"kind\": \"grant\"", with: "\"kind\": \"config.change\"")
        let request = try ContractJSON.decoder().decode(ApprovalRequest.self, from: Data(other.utf8))
        #expect(request.kind != .grant)
        #expect(request.subject == nil)
        #expect(request.title == "github-worker on acme/lib")
    }

    @Test func decision() throws {
        let decision = try roundTrip(
            Decision.self,
            """
            { "v": 1, "request": "ar_5h2k9q0v7c3m1x8d4b6n", "request_digest": "sha256:9b1d", "box": "devbox",
              "decision": "approve", "device": "dv_3f9c21aa07be4d10", "decided_at": 1797175400000,
              "constraints": { "max_ttl_ms": 3600000 }, "note": "ok for today" }
            """)
        #expect(decision.constraints?.maxTtlMs == 3_600_000)
    }

    @Test func command() throws {
        _ = try roundTrip(
            Command.self,
            """
            { "v": 1, "id": "cm_8d4b6n5h2k9q0v7c3m1x", "command": "grant.end", "box": "devbox", "grant": "g_91ab",
              "device": "dv_3f9c21aa07be4d10", "issued_at": 1797175400000, "expires_at": 1797176000000 }
            """)
    }

    @Test func roster() throws {
        let roster = try roundTrip(
            Roster.self,
            """
            { "v": 1, "version": 7, "issued_at": 1797170000000, "owner_key": "ed25519:AA",
              "hub": { "urls": ["https://mac.example-tailnet.ts.net:8443"] },
              "boxes": [ { "name": "mac", "key": "ed25519:AA", "kind": "macos", "enforced": false } ],
              "devices": [ { "id": "dv_3f9c21aa07be4d10", "name": "phone", "platform": "ios", "auth_key": "p256:AA",
                "decide_key": "p256:AA", "kem_key": "p256:AA", "presence": "biometry",
                "tiers": ["word", "strong"], "added_at": 1797170000000 } ] }
            """)
        #expect(roster.box(named: "mac")?.enforced == false)
        #expect(roster.device(id: "dv_3f9c21aa07be4d10")?.presence == .biometry)
    }

    static let request = """
        { "v": 1, "id": "ar_5h2k9q0v7c3m1x8d4b6n", "kind": "grant", "box": "devbox", "tier": "strong",
          "title": "github-worker on acme/lib",
          "requester": { "role": "job", "job": "fix-123", "harness": "claude-code", "parent_grant": "g_7c1e",
                         "observed": { "uid": 1001, "user": "worker", "via": "lease" } },
          "subject": { "grant": "g_91ab", "profile": "github-worker", "repos": ["acme/lib"], "mode": "user",
                       "idle_ttl_ms": 86400000, "max_ttl_ms": 604800000 },
          "prompt": { "severity": "high",
            "capabilities": [ { "capability": "github:acme/lib#contents=write", "verdict": "strong",
              "labels": ["release"], "access": "write", "severity": "high", "text": "Change code in acme/lib" } ],
            "risk": [ { "level": "warn", "text": "write access: github:acme/lib#contents=write" } ],
            "explanation": { "what": "Push the parser fix to a branch in acme/lib and open a pull request",
                             "why": "The release build fails on empty input." } },
          "created_at": 1797175000000, "expires_at": 1797178600000,
          "nonce": "5f1c0a9e2b7d4c61a8f03e5d7b9c1a2f", "roster_version": 7 }
        """

    private func roundTrip<T: Codable>(_ type: T.Type, _ json: String) throws -> T {
        let value = try ContractJSON.decoder().decode(type, from: Data(json.utf8))
        let again = try JSONSerialization.jsonObject(with: ContractJSON.encoder().encode(value))
        let original = try JSONSerialization.jsonObject(with: Data(json.utf8))
        #expect(again as? NSDictionary == original as? NSDictionary)
        return value
    }
}

/// The encodings other modules build on before step 2 is done.
@Suite struct EncodingTests {
    private struct SoftwareSigner: MessageSigner {
        let key = P256.Signing.PrivateKey()
        var publicKey: PublicKey { PublicKey(key.publicKey) }
        func sign(_ message: Data) async throws -> Data { try key.signature(for: message).rawRepresentation }
    }

    @Test func base64URL() {
        #expect(Base64URL.encode(Data([0xFB, 0xFF, 0xFE])) == "-__-")
        #expect(Base64URL.decode("-__-") == Data([0xFB, 0xFF, 0xFE]))
        #expect(Base64URL.decode("+//+") == nil)
        #expect(Base64URL.decode("AA==") == nil)
        #expect(Base64URL.decode("AA") == Data([0]))
        #expect(Base64URL.decode("AB") == nil)  // spare bits: a second text for the same byte
        #expect(Base64URL.decode("AAB") == nil)
        #expect(Base64URL.decode("AA\n") == nil)
        for length in 0..<5 {
            let data = Data(repeating: 7, count: length)
            #expect(Base64URL.decode(Base64URL.encode(data)) == data)
        }
    }

    @Test func malformedKeysVerifyNothing() {
        for text in ["", "p256", "p256:", "p256:AA", "ed25519:!!", "rsa:AA"] {
            let key = PublicKey(text)
            #expect(key.rawBytes == nil)
            #expect(key.fingerprint == nil)
            #expect(!key.verifies(Data(count: 64), over: Data()))
        }
    }

    @Test func signedObjectVerifiesOnlyUnderItsKeyAndDomain() async throws {
        let signer = SoftwareSigner()
        let body = Data(#"{"v":1}"#.utf8)
        let signed = try await SignedObject.sign(body, as: .command, with: signer)
        #expect(signed.body == body)
        #expect(signed.isSigned(by: signer.publicKey, as: .command))
        #expect(!signed.isSigned(by: signer.publicKey, as: .decision))
        #expect(!signed.isSigned(by: SoftwareSigner().publicKey, as: .command))
    }

    @Test func apiCallBytes() throws {
        let bytes = AuthHeaders.signedBytes(
            method: "GET", path: "/v1/summary?since=4&wait=25", time: 1_797_175_400_000, nonce: "bm9uY2U",
            validUntil: nil, body: Data())
        #expect(
            String(decoding: bytes, as: UTF8.self) == """
                cylinder-hub-auth/1
                GET
                /v1/summary?since=4&wait=25
                1797175400000
                bm9uY2U

                e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855
                """)
    }

    @Test func claimVerifiesWithTheOfferSecretOnly() async throws {
        let auth = SoftwareSigner()
        let decide = SoftwareSigner()
        let offer = PairingOffer(
            id: "pr_1", secret: Data(repeating: 1, count: 32), ownerFingerprint: "9b1d44c07a2e51f3",
            expiresAt: 1_797_176_000_000, hub: "https://mac.example-tailnet.ts.net:8443")
        let claim = try await PairingClaim.make(
            offer: offer, name: "phone", platform: .ios, model: "iPhone17,1", kem: nil, presence: .absent, auth: auth,
            decide: decide)
        #expect(claim.isValid(forPairing: "pr_1", secret: offer.secret))
        #expect(!claim.isValid(forPairing: "pr_2", secret: offer.secret))
        #expect(!claim.isValid(forPairing: "pr_1", secret: Data(repeating: 2, count: 32)))
        #expect(offer.link.hasSuffix("&hub=https%3A%2F%2Fmac.example-tailnet.ts.net%3A8443"))
    }
}
