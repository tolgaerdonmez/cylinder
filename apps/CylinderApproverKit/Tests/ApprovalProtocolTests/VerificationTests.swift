import CryptoKit
import Foundation
import Testing

@testable import ApprovalProtocol

@Suite struct VerificationTests {
    let world = World()

    // MARK: Requests

    @Test func validRequest() async throws {
        let checked = try await world.checked()
        #expect(checked.isApprovable)
        #expect(checked.request?.title == "github-worker on acme/lib")
        #expect(checked.digest == RequestDigest(ofBody: checked.body))
    }

    @Test func requestSignedByAnotherKey() async throws {
        let checked = try await world.checked(by: EdSigner())
        #expect(checked.trust == .unverified(.wrongKey(box: "devbox")))
        #expect(checked.request != nil)
        #expect(!checked.isApprovable)
        #expect(throws: DecisionRefusal.notApprovable) { try Decision.approve(checked, device: "dv_1", at: 0) }
    }

    @Test func requestThatOnlyClaimsTheBoxKey() async throws {
        let forged = try await world.sign(json(Data(ContractExampleTests.request.utf8)), .request, EdSigner())
        let claimed = SignedObject(bodyB64: forged.bodyB64, sig: forged.sig, key: world.boxKey.publicKey)
        let checked = Verifier.request(
            claimed, expectedID: "ar_5h2k9q0v7c3m1x8d4b6n", roster: try await world.roster())
        #expect(checked.trust == .unverified(.badSignature))
    }

    @Test func unknownBoxAndOtherRequest() async throws {
        let unknown = try await world.checked { $0["box"] = "elsewhere" }
        #expect(unknown.trust == .unverified(.unknownBox("elsewhere")))
        let other = try await world.checked(expectedID: "ar_1")
        #expect(other.trust == .unverified(.otherRequest(expected: "ar_1", signed: "ar_5h2k9q0v7c3m1x8d4b6n")))
        #expect(!other.isApprovable)
    }

    /// Swift's `==` calls these names equal; the box does not.
    @Test func boxNamesAreComparedByteForByte() async throws {
        var body = world.rosterBody()
        body["boxes"] = [
            ["name": "Kiosk", "key": world.boxKey.publicKey.description, "kind": "linux", "enforced": true] as JSON
        ]
        let roster = try Verifier.roster(
            await world.sign(body, .roster, world.owner), pinnedOwner: world.owner.publicKey, heldVersion: nil)
        var request = try json(Data(ContractExampleTests.request.utf8))
        request["box"] = "\u{212A}iosk"
        let checked = Verifier.request(
            try await world.sign(request, .request, world.boxKey), expectedID: "ar_5h2k9q0v7c3m1x8d4b6n",
            roster: roster)
        #expect("\u{212A}iosk" == "Kiosk")
        #expect(!checked.isApprovable)
    }

    @Test func testUnknownKind() async throws {
        let kind = try await world.checked {
            $0["kind"] = "config.change"
            $0["subject"] = ["files": []]
        }
        let version = try await world.checked { $0["v"] = 2 }
        for checked in [kind, version] {
            #expect(checked.request?.title == "github-worker on acme/lib")
            guard case .verified = checked.trust else {
                Issue.record("not verified")
                return
            }
            #expect(!checked.isSupported)
            #expect(!checked.isApprovable)
            #expect(throws: DecisionRefusal.notApprovable) { try Decision.approve(checked, device: "dv_1", at: 0) }
            let denial = try Decision.deny(checked, requestID: "x", box: "y", device: "dv_1", at: 0)
            #expect(denial.request == "ar_5h2k9q0v7c3m1x8d4b6n")
            #expect(denial.requestDigest == checked.digest)
        }
        // A diff has line breaks. The app cannot show it, and still says that it is a newer kind.
        let diff = try await world.checked {
            $0["kind"] = "config.change"
            $0["subject"] = ["files": [["diff": "-a\n+b"]]]
        }
        #expect(diff.request?.kind.rawValue == "config.change")
        #expect(!diff.isApprovable)
        // A new kind is no way around the text rules.
        let hostile = try await world.checked {
            $0["kind"] = "config.change"
            $0["title"] = "a\u{202E}b"
        }
        #expect(hostile.trust == .unverified(.unreadable))
    }

    @Test func unknownFieldsStayInTheRawBody() async throws {
        let checked = try await world.checked { $0["later"] = ["a": 1] }
        #expect(checked.isApprovable)
        #expect(String(decoding: checked.body, as: UTF8.self).contains("later"))
    }

    /// Text that Foundation reads as a good request and the box's code refuses.
    @Test(arguments: [
        (#""created_at": 1797175000000"#, #""created_at": 1797175000000.0"#),
        (#""created_at": 1797175000000"#, #""created_at": 1797175e6"#),
        (#""created_at": 1797175000000"#, #""createdAt": 1797175000000"#),
        (#""created_at": 1797175000000"#, #""created_at": "1797175000000""#),
        (#""tier": "strong""#, #""tier": "word", "tier": "strong""#),
        (#""tier": "strong""#, #""tier": "word", "\u0074ier": "strong""#),
        (#""tier": "strong""#, #""tier": "auto""#),
        (#""tier": "strong""#, #""tier": {"strong": null}"#),
        (#""tier": "strong""#, #""tier": "Strong""#),
        (#""verdict": "strong""#, #""verdict": "maybe""#),
        (#""access": "write""#, #""access": "root""#),
        (#""level": "warn""#, #""level": "none""#),
        (#""role": "job""#, #""role": "owner""#),
        (#""via": "lease""#, #""via": "trust me""#),
        (#""uid": 1001"#, #""uid": -1"#),
        (#""uid": 1001"#, #""uid": 4294967296"#),
        (#""max_ttl_ms": 604800000"#, #""max_ttl_ms": 1e30"#),
        (#""repos": ["acme/lib"]"#, #""repos": "acme/lib""#),
        (#""labels": ["release"]"#, #""labels": null"#),
        (#""roster_version": 7"#, #""roster_version": 7,"#),
        (#""roster_version": 7"#, #""roster_version": 07"#),
        (#""nonce": "5f"#, #""nonce": "5F"#),
        (#""id": "ar_5h"#, #""id": "ar_5H"#),
        (#""v": 1"#, #""v": "1""#),
        (#""title": "github"#, #""title": "\ud800github"#),
    ])
    func whatFoundationWouldAccept(_ good: String, _ bad: String) async throws {
        let text = ContractExampleTests.request.replacingOccurrences(of: good, with: bad)
        #expect(text != ContractExampleTests.request)
        let checked = try await world.checked(text: text)
        #expect(checked.trust == .unverified(.unreadable))
        #expect(checked.request == nil)
    }

    /// In every field, known or not, and in field names, written as they are or escaped.
    @Test func textThatIsNotOnePlainLine() async throws {
        let places = [
            (#""text": "write"#, #""text": "@write"#), (#""capability": "github"#, #""capability": "@github"#),
            (#"["release"]"#, #"["@release"]"#), (#""repos": ["#, #""repos": ["@", "#),
            (#""profile": ""#, #""profile": "@"#), (#""mode": ""#, #""mode": "@"#), (#""user": ""#, #""user": "@"#),
            (#""v": 1"#, #""v": 1, "later": [{"a": "@"}]"#), (#""v": 1"#, #""v": 1, "la@ter": 1"#),
        ]
        for (good, bad) in places {
            for character in ["\u{202E}", "\u{2066}", "\u{200F}", "\u{61C}", "\u{2028}", "\u{85}", "\\u202e", "\\n", "\\u0000"] {
                let place = bad.replacingOccurrences(of: "@", with: character)
                let text = ContractExampleTests.request.replacingOccurrences(of: good, with: place)
                #expect(text != ContractExampleTests.request)
                #expect(try await world.checked(text: text).trust == .unverified(.unreadable), "\(good)")
                let newer = text.replacingOccurrences(of: #""kind": "grant""#, with: #""kind": "config.change""#)
                // Nothing shows the `subject` of a kind this app does not know.
                if !["repos", "profile", "mode"].contains(where: good.contains) {
                    #expect(try await world.checked(text: newer).trust == .unverified(.unreadable), "\(good)")
                }
            }
            let rightToLeft = bad.replacingOccurrences(of: "@", with: "שלום")
            let text = ContractExampleTests.request.replacingOccurrences(of: good, with: rightToLeft)
            #expect(try await world.checked(text: text).isApprovable, "\(good)")
        }
        var roster = world.rosterBody()
        roster["hub"] = ["urls": ["https://a\u{202E}b"]]
        let signed = try await world.sign(roster, .roster, world.owner)
        #expect(throws: RosterRefusal.unreadable) {
            try Verifier.roster(signed, pinnedOwner: world.owner.publicKey, heldVersion: nil)
        }
    }

    @Test func versionThatIsNoIntegerIsNotApprovable() async throws {
        for version in ["1.0", "1e0", "-0", "99999999999999999999"] {
            let text = ContractExampleTests.request.replacingOccurrences(of: #""v": 1"#, with: #""v": \#(version)"#)
            #expect(try await !world.checked(text: text).isApprovable)
        }
    }

    @Test func jsonThatIsNotOneObject() async throws {
        let good = ContractExampleTests.request
        for text in ["", " ", "null", "[]", "[\(good)]", good + "{}", good + "\0", "\u{FEFF}" + good, "{", "{\"v\"}"] {
            #expect(try await world.checked(text: text).trust == .unverified(.unreadable), "\(text.prefix(5))")
        }
        let deep = String(repeating: "[", count: 100_000)
        #expect(try await world.checked(text: "{\"v\":1,\"a\":" + deep).trust == .unverified(.unreadable))
        #expect(throws: Refusal.self) { try JSONValue.parse(Data([0x22, 0xFF, 0x22])) }
    }

    @Test func bodyWithASecondSpelling() async throws {
        let signed = try await world.sign(json(Data(ContractExampleTests.request.utf8)), .request, world.boxKey)
        for body in [signed.bodyB64 + "=", signed.bodyB64 + "\n", "", "%"] {
            let checked = Verifier.request(
                SignedObject(bodyB64: body, sig: signed.sig, key: signed.key),
                expectedID: "ar_5h2k9q0v7c3m1x8d4b6n", roster: try await world.roster())
            #expect(checked.trust == .unverified(.unreadable))
        }
    }

    // MARK: Roster

    @Test func rosterRollback() async throws {
        let signed = try await world.signedRoster(version: 7)
        let owner = world.owner.publicKey
        #expect(try Verifier.roster(signed, pinnedOwner: owner, heldVersion: 6).roster.version == 7)
        #expect(throws: RosterRefusal.notNewer(held: 7, offered: 7)) {
            try Verifier.roster(signed, pinnedOwner: owner, heldVersion: 7)
        }
        #expect(throws: RosterRefusal.notNewer(held: 9, offered: 7)) {
            try Verifier.roster(signed, pinnedOwner: owner, heldVersion: 9)
        }
    }

    @Test func rosterFromAnotherOwner() async throws {
        let foreign = World()
        let signed = try await foreign.signedRoster(version: 99)
        #expect(throws: RosterRefusal.notTheOwner) {
            try Verifier.roster(signed, pinnedOwner: world.owner.publicKey, heldVersion: 7)
        }
        // Signed by a stranger who writes the pinned key next to it.
        let claimed = SignedObject(bodyB64: signed.bodyB64, sig: signed.sig, key: world.owner.publicKey)
        #expect(throws: RosterRefusal.notTheOwner) {
            try Verifier.roster(claimed, pinnedOwner: world.owner.publicKey, heldVersion: 7)
        }
    }

    @Test func rosterOfAnotherVersionOrForm() async throws {
        func outcome(_ change: (inout JSON) -> Void) async throws -> RosterRefusal? {
            var body = world.rosterBody()
            change(&body)
            let signed = try await world.sign(body, .roster, world.owner)
            do {
                _ = try Verifier.roster(signed, pinnedOwner: world.owner.publicKey, heldVersion: nil)
                return nil
            } catch { return error }
        }
        #expect(try await outcome { _ in } == nil)
        #expect(try await outcome { $0["v"] = 2 } == .unknownVersion(2))
        #expect(try await outcome { $0["version"] = 0 } == .unreadable)
        #expect(try await outcome { $0["hub"] = nil } == .unreadable)

        func changing(_ list: String, _ field: String, _ value: Any?) -> (inout JSON) -> Void {
            { body in
                var items = body[list] as? [JSON] ?? []
                items[0][field] = value
                body[list] = items
            }
        }
        let decideAsAuth = changing("devices", "decide_key", world.auth.publicKey.description)
        #expect(try await outcome(decideAsAuth) == .unreadable)
        #expect(try await outcome(changing("devices", "auth_key", "p256:AA")) == .unreadable)
        #expect(try await outcome(changing("devices", "tiers", ["auto"])) == .unreadable)
        #expect(try await outcome(changing("devices", "presence", "retina")) == .unreadable)
        #expect(try await outcome(changing("boxes", "enforced", 1)) == .unreadable)
        #expect(try await outcome(changing("boxes", "enforced", nil)) == .unreadable)
        #expect(try await outcome(changing("boxes", "key", world.owner.publicKey.description)) == .unreadable)
        #expect(try await outcome(changing("boxes", "key", weakKey.description)) == .unreadable)
    }

    // MARK: Keys

    /// The identity point. With a lax check one signature is good for every message.
    private var weakKey: PublicKey { PublicKey("ed25519:" + Base64URL.encode(Data([1] + [UInt8](repeating: 0, count: 31)))) }

    @Test func weakKeyVerifiesNothing() throws {
        let raw = try #require(weakKey.rawBytes)
        let forgery = raw + Data(count: 32)
        let message = Data("anything".utf8)
        let lax = try Curve25519.Signing.PublicKey(rawRepresentation: raw)
        #expect(lax.isValidSignature(forgery, for: message))  // why the check exists
        #expect(!weakKey.verifies(forgery, over: message))
        #expect(!weakKey.isWellFormed)
        for signature in [Data(), Data(count: 63), Data(count: 64), Data(repeating: 0xFF, count: 64), Data(count: 65)] {
            #expect(!world.boxKey.publicKey.verifies(signature, over: message))
            #expect(!world.auth.publicKey.verifies(signature, over: message))
        }
    }

    /// Which small `y` belong to a point was computed apart from this code.
    @Test func keysThatAreNoPoint() async throws {
        let onCurve = (2..<30).filter { CurvePoint.isOnCurve(Data([UInt8($0)] + [UInt8](repeating: 0, count: 31))) }
        #expect(onCurve == [3, 4, 5, 6, 9, 10, 14, 15, 16, 18, 19, 21, 23, 24, 25, 26, 27, 28, 29])
        for _ in 0..<50 { #expect(EdSigner().publicKey.isWellFormed) }
        #expect(!CurvePoint.isOnCurve(Data()))
        #expect(!PublicKey("ed25519:" + Base64URL.encode(Data([2] + [UInt8](repeating: 0, count: 31)))).isWellFormed)
    }

    @Test func hostileKeyStrings() {
        let good = world.auth.publicKey
        #expect(good.isWellFormed)
        let raw = good.rawBytes ?? Data()
        var offCurve = raw
        offCurve[64] ^= 1
        var hybrid = raw
        hybrid[0] = 6 + raw[64] & 1
        let texts = [
            "", ":\(good)", "\(good)=", good.description.replacingOccurrences(of: "p256:", with: "P256:"),
            good.description.replacingOccurrences(of: "p256:", with: "ed25519:"),
            "p256:" + Base64URL.encode(offCurve), "p256:" + Base64URL.encode(hybrid),
            "p256:" + Base64URL.encode(raw.prefix(33)),
        ]
        for text in texts { #expect(!PublicKey(text).isWellFormed, "\(text)") }
    }
}

@Suite struct DecidingTests {
    let world = World()

    @Test func approveNamesTheShownBytes() async throws {
        let checked = try await world.checked()
        let decision = try Decision.approve(checked, device: world.deviceID, at: 1_797_175_400_000)
        #expect(decision.requestDigest == RequestDigest(ofBody: checked.body))
        #expect(decision.constraints == nil)
        let signed = try await decision.signed(with: world.decide)
        let roster = try await world.roster()
        func check(_ signed: SignedObject, pending: Bool = true) -> Refusal? {
            refusal {
                _ = try Verifier.decision(
                    signed, for: checked, box: "devbox", roster: roster, isPending: pending, now: 1_797_175_400_000)
            }
        }
        #expect(check(signed) == nil)
        #expect(check(signed, pending: false) == .decided)
        #expect(check(try await decision.signed(with: world.auth)) == .presence)
        let denial = try Decision.deny(checked, requestID: "", box: "", device: world.deviceID, at: 1_797_175_400_000)
        #expect(check(try await denial.signed(with: world.auth)) == nil)
    }

    @Test func constraintsOnlyShorten() async throws {
        let checked = try await world.checked()
        for good in [300_000, 604_800_000] as [Int64] {
            let limit = DecisionConstraints(maxTtlMs: good)
            #expect(try Decision.approve(checked, device: "dv_1", at: 0, constraints: limit).constraints == limit)
        }
        for bad in [0, -1, 299_999, 604_800_001, .max] as [Int64] {
            #expect(throws: DecisionRefusal.maxTtlOutOfRange) {
                try Decision.approve(checked, device: "dv_1", at: 0, constraints: DecisionConstraints(maxTtlMs: bad))
            }
        }
    }

    @Test func notes() async throws {
        let checked = try await world.checked()
        func note(_ text: String?) throws -> String? {
            let approval = try Decision.approve(checked, device: "dv_1", at: 0, note: text)
            let denial = try Decision.deny(checked, requestID: "", box: "", device: "dv_1", at: 0, note: text)
            #expect(approval.note == denial.note)
            return approval.note
        }
        #expect(try note("use the reader profile") == "use the reader profile")
        #expect(try note(" ") == nil)
        #expect(try note(String(repeating: "é", count: 200)) != nil)
        // One character to a person, two scalars to a box.
        #expect(throws: DecisionRefusal.badNote) { try note(String(repeating: "e\u{301}", count: 101)) }
        for bad in ["a\nb", "a\tb", "a\u{2028}b", "a\u{202E}b", String(repeating: "a", count: 201)] {
            #expect(throws: DecisionRefusal.badNote) { try note(bad) }
        }
    }

    @Test func denyWorksForWhatCannotBeRead() async throws {
        let checked = try await world.checked(text: "not JSON")
        let denial = try Decision.deny(checked, requestID: "ar_1", box: "devbox", device: "dv_1", at: 5)
        #expect(denial.request == "ar_1")
        #expect(denial.box == "devbox")
        #expect(denial.decision == .deny)
        #expect(denial.requestDigest == RequestDigest(ofBody: Data("not JSON".utf8)))
    }
}

@Suite struct PairingTests {
    private let good =
        "cylinder-approver://pair?v=1&id=pr_4b6n&secret=\(String(repeating: "A", count: 43))"
        + "&owner=9b1d44c07a2e51f3&exp=1797176000000&hub=https%3A%2F%2Fmac.example-tailnet.ts.net%3A8443"

    @Test func links() throws {
        let offer = try PairingOffer.parse(good)
        #expect(offer.hub == "https://mac.example-tailnet.ts.net:8443")
        #expect(offer.link == good)
        #expect(try PairingOffer.parse(good + "&later=1") == offer)
        #expect(offer.isExpired(at: 1_797_176_000_000))
        #expect(!offer.isExpired(at: 1_797_175_999_999))
    }

    @Test(arguments: [
        ("cylinder-approver://pair?", "cylinder-approver://request/ar_1?", .notAPairingLink),
        ("cylinder-approver:", "https:", .notAPairingLink),
        ("cylinder-approver:", " cylinder-approver:", .notAPairingLink),
        ("v=1", "v=2", .unknownVersion("2")),
        ("v=1", "w=1", .badParameter("v")),
        ("pr_4b6n", "pr_4B6N", .badParameter("id")),
        ("pr_4b6n", "pr_4b6n%0A", .badParameter("id")),
        ("pr_4b6n", "pr_4b6n&id=pr_other", .badParameter("id")),
        ("secret=AA", "secret=A", .badParameter("secret")),
        ("AAA&", "AAB&", .badParameter("secret")),
        ("9b1d44c07a2e51f3", "9B1D44C07A2E51F3", .badParameter("owner")),
        ("9b1d44c07a2e51f3", "9b1d", .badParameter("owner")),
        ("exp=1", "exp=%2B1", .badParameter("exp")),
        ("exp=1", "exp=-1", .badParameter("exp")),
        ("exp=1", "exp=01", .badParameter("exp")),
        ("exp=1", "exp=99999999999", .badParameter("exp")),
        ("hub=https", "hub=%2", .badParameter("hub")),
        ("hub=https", "hub=%ZZ", .badParameter("hub")),
        ("hub=https", "hub=%FF", .badParameter("hub")),
        ("hub=https", "hub=%E2%80%AEhttps", .badParameter("hub")),
        ("hub=https", "hub=a&x=", .none),
    ] as [(String, String, PairingOfferError?)])
    func badLinks(_ part: String, _ other: String, _ expected: PairingOfferError?) {
        let link = good.replacingOccurrences(of: part, with: other)
        #expect(link != good)
        var found: PairingOfferError?
        do { _ = try PairingOffer.parse(link) } catch { found = error }
        #expect(found == expected)
    }

    @Test func emptyHub() {
        #expect(throws: PairingOfferError.badParameter("hub")) {
            try PairingOffer.parse(String(good.prefix(upTo: good.range(of: "https")?.lowerBound ?? good.endIndex)))
        }
    }

    /// The presence prompt never comes for a claim that a hub would refuse.
    @Test func badClaimsAreNotSigned() async throws {
        let offer = try PairingOffer.parse(good)
        let decide = CountingSigner()
        let auth = CountingSigner()
        func make(_ name: String, model: String = "m", auth: any MessageSigner) async throws -> PairingClaim {
            try await .make(
                offer: offer, name: name, platform: .ios, model: model, kem: nil, presence: .absent, auth: auth,
                decide: decide)
        }
        for name in ["", "  ", "a\nb", "a\u{202E}b", String(repeating: "a", count: 41)] {
            await #expect(throws: Refusal.self) { try await make(name, auth: auth) }
        }
        await #expect(throws: Refusal.self) { try await make("phone", model: "a\nb", auth: auth) }
        await #expect(throws: Refusal.self) { try await make("phone", auth: decide) }
        await #expect(throws: Refusal.self) { try await make("phone", auth: EdSigner()) }
        #expect(auth.count == 0 && decide.count == 0)

        let claim = try await make(String(repeating: "é", count: 40), auth: auth)
        #expect(auth.count == 1 && decide.count == 1)
        try Verifier.claim(claim, pairing: offer.id, secret: offer.secret)
    }

    @Test func wordList() throws {
        let file = try #require(Bundle.module.url(forResource: "bip39-english", withExtension: "txt"))
        var data = try Data(contentsOf: file)
        #expect(try KeyCheckWordsImplementation.read(data).count == 2048)
        data[0] ^= 1
        #expect(throws: Refusal.self) { try KeyCheckWordsImplementation.read(data) }
    }

    @Test func wordsNeedGoodKeys() {
        let key = P256Signer().publicKey
        let other = P256Signer().publicKey
        #expect(throws: Refusal.self) { try KeyCheckWords.words(for: .init(auth: key, decide: key, kem: nil)) }
        #expect(throws: Refusal.self) {
            try KeyCheckWords.words(for: .init(auth: key, decide: other, kem: PublicKey("")))
        }
        #expect((try? KeyCheckWords.words(for: .init(auth: key, decide: other, kem: nil)))?.count == 6)
    }
}
