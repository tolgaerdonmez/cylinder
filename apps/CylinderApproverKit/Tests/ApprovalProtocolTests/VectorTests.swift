import CryptoKit
import Foundation
import Testing

@testable import ApprovalProtocol

/// The test vectors of the crate in this checkout. The Rust side makes and checks the same files.
struct VectorSource {
    static let current = VectorSource()
    let folder = URL(filePath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        .appending(path: "crates/cylinder-approval/vectors/v1")

    func load(_ name: String) throws -> JSON { try json(Data(contentsOf: folder.appending(path: name))) }
}

@Suite struct VectorTests {
    private static let signedFiles = [
        "request-grant.json", "request-grant-job.json", "request-grant-partial.json", "request-grant-plugin.json",
        "request-grant-hold.json", "decision-approve.json", "decision-approve-scope.json",
        "decision-approve-partial.json", "decision-deny.json", "command-grant-end.json", "command-decision-undo.json",
        "command-decision-hold.json", "roster.json", "box-pairing.json",
    ]

    @Test func everyFileIsRead() throws {
        let files = try FileManager.default.contentsOfDirectory(atPath: VectorSource.current.folder.path)
            .filter { $0.hasSuffix(".json") }
        #expect(Set(files) == Set(Self.signedFiles + ["negative.json", "pairing.json", "api-auth.json"]))
    }

    @Test(arguments: signedFiles) func positive(_ name: String) throws {
        let file = try VectorSource.current.load(name)
        let cases = try list(file["cases"])
        #expect(cases.count > 1)
        for one in cases {
            let label: Comment = "\(name) \(try text(one["name"]))"
            let object = try signed(one["signed"])
            let body = try #require(object.body)
            #expect(try body == Data(text(one["body"]).utf8), label)
            #expect(try RequestDigest(ofBody: body).description == text(one["body_sha256"]), label)
            let covered = try Data(text(one["domain"]).utf8) + [0x0A] + body
            #expect(try covered == Base64URL.decode(text(one["signed_bytes_b64"])), label)
            let signature = try #require(Base64URL.decode(object.sig))
            #expect(object.key.verifies(signature, over: covered), label)
            let key = try dictionary(dictionary(file["keys"])[text(one["signer"])])
            #expect(try object.key.description == text(key["public"]), label)
            #expect(try object.key.fingerprint == text(key["fingerprint"]), label)
            // Apps never see a box's pairing call, so the kit has no reader for it.
            if name == "box-pairing.json" { continue }
            // A file with more than one kind says of each case what it is.
            let kind = one["object"] as? String ?? String(name.split(whereSeparator: { "-.".contains($0) })[0])
            #expect(try outcome(kind, file, one) == nil, label)
        }
    }

    /// Each case is refused, and for the reason the vector names.
    @Test func negative() throws {
        let file = try VectorSource.current.load("negative.json")
        var reasons: Set<String> = []
        for one in try list(file["cases"]) {
            let object = try text(one["object"])
            if object == "box_pairing" { continue }
            let label = try text(one["name"])
            let expected = try text(one["refusal"])
            #expect(try outcome(object, file, one) == expected, "\(object) \(label)")
            reasons.insert(expected)
        }
        #expect(
            reasons == [
                "box", "constraints", "decided", "device", "digest", "expired", "malformed", "owner", "presence",
                "replayed", "request", "signature", "stale", "tier", "time", "unsupported_version",
            ])
    }

    @Test func negativeClaims() throws {
        let claims = try dictionary(try VectorSource.current.load("negative.json")["claims"])
        let offer = try PairingOffer.parse(text(claims["link"]))
        for one in try list(claims["cases"]) {
            let claim = try decode(PairingClaim.self, one["claim"])
            let label = try text(one["name"])
            let found = refusal { try Verifier.claim(claim, pairing: offer.id, secret: offer.secret) }
            #expect(try found?.code == text(one["refusal"]), "\(label)")
        }
    }

    /// The cases a signature decides. The others (clock, missing header) are rules of the hub.
    @Test func negativeCalls() throws {
        let file = try VectorSource.current.load("negative.json")
        let key = PublicKey(try text(dictionary(dictionary(file["keys"])["phone_auth"])["public"]))
        var hubRules: Set<String> = []
        for one in try list(file["calls"]) {
            guard try text(one["refusal"]) == "bad_signature" else {
                hubRules.insert(try text(one["name"]))
                continue
            }
            let label = try text(one["name"])
            let (bytes, signature) = try call(one)
            #expect(!key.verifies(signature, over: bytes), "\(label)")
        }
        #expect(
            hubRules == [
                "no_signature_header", "eleven_minutes_later", "valid_until_on_another_call",
                "valid_until_over_an_hour",
            ])
    }

    @Test func apiCalls() throws {
        let file = try VectorSource.current.load("api-auth.json")
        let key = PublicKey(try text(dictionary(dictionary(file["keys"])["phone_auth"])["public"]))
        for one in try list(file["cases"]) {
            let (bytes, signature) = try call(one)
            #expect(try bytes == Data(text(one["signed_bytes"]).utf8))
            #expect(key.verifies(signature, over: bytes))
        }
    }

    @Test func pairingLinkAndClaims() async throws {
        let file = try VectorSource.current.load("pairing.json")
        let expected = try dictionary(file["offer"])
        let offer = try PairingOffer.parse(text(expected["link"]))
        #expect(try offer.link == text(expected["link"]))
        #expect(try offer.id == text(expected["id"]))
        #expect(try offer.ownerFingerprint == text(expected["owner"]))
        #expect(try offer.hub == text(expected["hub"]))
        #expect(offer.expiresAt.rawValue == expected["expires_at"] as? Int64)
        #expect(try offer.secret == Base64URL.decode(text(expected["secret"])))

        for one in try list(file["cases"]) {
            let claim = try decode(PairingClaim.self, one["claim"])
            try Verifier.claim(claim, pairing: offer.id, secret: offer.secret)
            #expect(claim.isValid(forPairing: offer.id, secret: offer.secret))
            #expect(try claim.authKey.deviceID == text(one["device_id"]))
            let keys = DevicePublicKeys(auth: claim.authKey, decide: claim.decideKey, kem: claim.kemKey)
            let bytes = PairingClaim.claimBytes(
                id: offer.id, keys: keys, presence: claim.presence, platform: claim.platform, name: claim.name)
            #expect(try bytes == Data(text(one["claim_bytes"]).utf8))

            // The same claim made here has the same MAC, and its signatures are good.
            let made = try await PairingClaim.make(
                offer: offer, name: claim.name, platform: claim.platform, model: claim.model, kem: claim.kemKey,
                presence: claim.presence, auth: signer("phone_auth", file), decide: signer("phone_decide", file))
            #expect(made.mac == claim.mac)
            try Verifier.claim(made, pairing: offer.id, secret: offer.secret)
        }
    }

    @Test func testPairingWords() throws {
        for one in try list(try VectorSource.current.load("pairing.json")["cases"]) {
            let claim = try decode(PairingClaim.self, one["claim"])
            let keys = DevicePublicKeys(auth: claim.authKey, decide: claim.decideKey, kem: claim.kemKey)
            #expect(try KeyCheckWordsImplementation.input(for: keys) == text(one["words_input"]))
            #expect(try KeyCheckWords.words(for: keys) == one["words"] as? [String])
        }
    }

    /// The bodies this kit builds say the same as the vectors' and pass the box's checks.
    @Test func builtDecisionAndCommand() async throws {
        let file = try VectorSource.current.load("decision-approve.json")
        let (roster, checked) = try context(file, [:])
        let example = try dictionary(json(Data(text(list(file["cases"])[0]["body"]).utf8)))
        let decision = try Decision.approve(
            checked, device: text(example["device"]), at: 1_797_175_400_000,
            constraints: DecisionConstraints(maxTtlMs: 3_600_000), note: "ok for today")
        let signed = try await decision.signed(with: signer("phone_decide", file))
        #expect(try json(#require(signed.body)) as NSDictionary == example as NSDictionary)
        #expect(
            try Verifier.decision(
                signed, for: checked, box: "devbox", roster: roster, isPending: true, now: 1_797_175_400_000)
                == decision)

        let commands = try VectorSource.current.load("command-grant-end.json")
        let command = Command.endGrant(
            GrantRef(box: "devbox", id: "g_91ab"), device: decision.device, at: 1_797_175_400_000,
            expiresAt: 1_797_176_000_000)
        let sent = try await command.signed(with: signer("phone_auth", commands))
        #expect(
            try Verifier.command(
                sent, box: "devbox", roster: context(commands, [:]).0, now: 1_797_175_400_000, wasHandled: { _ in false })
                == command)
        var body = try json(#require(sent.body))
        var other = try json(Data(text(list(commands["cases"])[0]["body"]).utf8))
        body["id"] = nil
        other["id"] = nil
        #expect(body as NSDictionary == other as NSDictionary)
    }

    /// The two commands about a held decision, as the vectors have them.
    @Test func builtCommandsAboutADecision() async throws {
        for (name, make) in [
            ("command-decision-undo.json", { Command.takeBack($0, device: $1, at: 1_797_175_402_000) }),
            ("command-decision-hold.json", { Command.hold($0, for: .seconds(120), device: $1, at: 1_797_175_402_000) }),
        ] as [(String, (DecisionRef, String) -> Command)] {
            let file = try VectorSource.current.load(name)
            var example = try json(Data(text(list(file["cases"])[0]["body"]).utf8))
            let held = try signed(dictionary(file["context"])["decision"])
            let about = DecisionRef(
                box: "devbox", request: try text(example["request"]),
                digest: DecisionRef.digest(ofBody: try #require(held.body)))
            let command = make(about, try text(example["device"]))
            #expect(command.about == about)
            let sent = try await command.signed(with: signer("phone_auth", file))
            let (roster, checked) = try context(file, [:])
            let read = try Verifier.command(
                sent, box: "devbox", roster: roster, now: 1_797_175_403_000, wasHandled: { _ in false })
            #expect(read == command)
            try Verifier.command(read, about: held, for: checked, roster: roster)
            var body = try json(#require(sent.body))
            (body["id"], example["id"]) = (nil, nil)
            #expect(body as NSDictionary == example as NSDictionary)
        }
    }

    /// `check_decision_command` of the box: which decision, which request, whose.
    @Test func aCommandCountsOnlyForItsDecision() throws {
        let file = try VectorSource.current.load("command-decision-hold.json")
        let (roster, checked) = try context(file, [:])
        let cases = try list(try VectorSource.current.load("request-grant-hold.json")["cases"])
        func decision(_ name: String) throws -> SignedObject {
            try signed(#require(cases.first { $0["name"] as? String == name })["signed"])
        }
        func refused(_ command: Command, _ held: SignedObject, _ request: CheckedRequest? = nil) -> String? {
            refusal { try Verifier.command(command, about: held, for: request ?? checked, roster: roster) }?.code
        }
        let denial = try decision("deny"), approval = try decision("approve")
        let device = try #require(roster.roster.devices.first { $0.mayDecide(.strong) }).id
        func ref(_ signed: SignedObject) throws -> DecisionRef {
            DecisionRef(
                box: "devbox", request: try #require(checked.request).id,
                digest: DecisionRef.digest(ofBody: try #require(signed.body)))
        }
        #expect(refused(.takeBack(try ref(denial), device: device, at: 1), denial) == nil)
        #expect(refused(.takeBack(try ref(approval), device: device, at: 1), approval) == nil)
        #expect(refused(.takeBack(try ref(denial), device: device, at: 1), approval) == "digest")
        #expect(refused(.hold(try ref(denial), for: .seconds(30), device: device, at: 1), denial) == nil)
        #expect(refused(.hold(try ref(approval), for: .seconds(30), device: device, at: 1), approval) == "hold")
        #expect(refused(.takeBack(try ref(denial), device: "dv_unknown", at: 1), denial) == "tier")
        let other = DecisionRef(box: "devbox", request: "ar_1", digest: try ref(denial).digest)
        #expect(refused(.takeBack(other, device: device, at: 1), denial) == "request")
        let elsewhere = DecisionRef(box: "mac", request: try ref(denial).request, digest: try ref(denial).digest)
        #expect(refused(.takeBack(elsewhere, device: device, at: 1), denial) == "box")
        let end = Command.endGrant(GrantRef(box: "devbox", id: "g_1"), device: device, at: 1, expiresAt: 2)
        #expect(refused(end, denial) == "malformed")
    }

    // MARK: Running a case

    /// The refusal code of a case, `nil` when it passes.
    private func outcome(_ object: String, _ file: JSON, _ one: JSON) throws -> String? {
        let object_ = try signed(one["signed"])
        let changes = one["context"] as? JSON ?? [:]
        let values = (file["context"] as? JSON ?? [:]).merging(changes) { $1 }
        if object == "roster" {
            let owner = PublicKey(try text(values["owner_key"]))
            let held = values["held_roster_version"] as? Int
            let found = refusal { _ = try VerifierImplementation.acceptRoster(object_, owner: owner, heldVersion: held) }
            // The interface the apps use agrees.
            let accepted = (try? Verifier.roster(object_, pinnedOwner: owner, heldVersion: held)) != nil
            #expect(accepted == (found == nil))
            return found?.code
        }
        let now = UnixMs(rawValue: try #require(values["now"] as? Int64))
        let box = try text(values["box"])
        switch object {
        case "request":
            let owner = PublicKey(try text(values["owner_key"]))
            let roster = try Verifier.roster(signed(values["roster"]), pinnedOwner: owner, heldVersion: nil)
            let id = (try? json(object_.body ?? Data()))?["id"] as? String
            return code(Verifier.request(object_, expectedID: id ?? "", roster: roster))
        case "decision":
            let (roster, checked) = try context(file, changes)
            let pending = try #require(values["pending"] as? Bool)
            return refusal {
                _ = try Verifier.decision(
                    object_, for: checked, box: box, roster: roster, isPending: pending, now: now)
            }?.code
        case "command":
            let owner = PublicKey(try text(values["owner_key"]))
            let roster = try Verifier.roster(signed(values["roster"]), pinnedOwner: owner, heldVersion: nil)
            let handled = try #require(values["handled"] as? Bool)
            return refusal {
                let command = try Verifier.command(
                    object_, box: box, roster: roster, now: now, wasHandled: { _ in handled })
                // As the box: then the request and the decision it is about.
                guard command.about != nil else { return }
                try Verifier.command(
                    command, about: signed(values["decision"]), for: context(file, changes).1, roster: roster)
            }?.code
        default:
            throw CocoaError(.featureUnsupported)
        }
    }

    /// What an app makes of a request, as the vectors' code. Everything but `nil` is deny only.
    private func code(_ checked: CheckedRequest) -> String? {
        let code: String? =
            switch checked.trust {
            case .verified: checked.isSupported ? nil : "unsupported_version"
            case .unverified(.badSignature): "signature"
            case .unverified(.unknownBox), .unverified(.wrongKey): "box"
            case .unverified(.unreadable): "malformed"
            case .unverified(.otherRequest): "request"
            }
        #expect(checked.isApprovable == (code == nil))
        return code
    }

    private func context(_ file: JSON, _ changes: JSON) throws -> (VerifiedRoster, CheckedRequest) {
        let values = (file["context"] as? JSON ?? [:]).merging(changes) { $1 }
        let roster = try Verifier.roster(
            signed(values["roster"]), pinnedOwner: PublicKey(text(values["owner_key"])), heldVersion: nil)
        guard values["request"] != nil else { return (roster, Verifier.request(roster.signed, expectedID: "", roster: roster)) }
        let request = try signed(values["request"])
        let id = try text(json(#require(request.body))["id"])
        let checked = Verifier.request(request, expectedID: id, roster: roster)
        #expect(checked.isApprovable)
        return (roster, checked)
    }

    private func call(_ one: JSON) throws -> (bytes: Data, signature: Data) {
        let headers = try dictionary(one["headers"])
        let bytes = AuthHeaders.signedBytes(
            method: try text(one["method"]), path: try text(one["target"]),
            time: UnixMs(rawValue: try #require(Int64(text(headers["Cy-Time"])))), nonce: try text(headers["Cy-Nonce"]),
            validUntil: (headers["Cy-Valid-Until"] as? String).flatMap { Int64($0) }.map(UnixMs.init(rawValue:)),
            body: Data(try text(one["body"]).utf8))
        return (bytes, try #require(Base64URL.decode(text(headers["Cy-Signature"]))))
    }

    private func signer(_ name: String, _ file: JSON) throws -> P256Signer {
        let secret = try text(dictionary(dictionary(file["keys"])[name])["private_b64"])
        return P256Signer(key: try P256.Signing.PrivateKey(rawRepresentation: #require(Base64URL.decode(secret))))
    }

    private func text(_ value: Any?) throws -> String { try #require(value as? String) }
    private func dictionary(_ value: Any?) throws -> JSON { try #require(value as? JSON) }
    private func list(_ value: Any?) throws -> [JSON] { try #require(value as? [JSON]) }
    private func signed(_ value: Any?) throws -> SignedObject { try decode(SignedObject.self, value) }

    private func decode<T: Decodable>(_ type: T.Type, _ value: Any?) throws -> T {
        try ContractJSON.decoder().decode(type, from: JSONSerialization.data(withJSONObject: dictionary(value)))
    }
}
