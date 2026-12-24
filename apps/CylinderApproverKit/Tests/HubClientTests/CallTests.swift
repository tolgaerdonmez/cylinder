import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

/// Each call of the contract: method, target, body, signature and the answer it reads.
@Suite struct CallTests {
    private static let object = SignedObject(bodyB64: "e30", sig: "AA", key: PublicKey("p256:AA"))

    struct Case: Sendable, CustomTestStringConvertible {
        let method: String
        let path: String
        let answer: String
        var signed = true
        /// Seconds the hub was asked to wait.
        var wait = 0
        /// The body as JSON, `nil` for none.
        var body: String?
        let run: @Sendable (HubClient) async throws -> Bool
        var testDescription: String { "\(method) \(path)" }
    }

    private static let status = #"{ "state": "claimed", "device_id": "dv_1" }"#
    private static let cases = [
        Case(method: "GET", path: "/v1/info", answer: Example.info, signed: false) {
            try await $0.info().hubId == "hub_1"
        },
        Case(method: "GET", path: "/v1/pair/pr_1?wait=25", answer: status, wait: 25) {
            try await $0.pairingStatus("pr_1", waitSeconds: 25).state == .claimed
        },
        Case(method: "GET", path: "/v1/summary", answer: Example.summary) {
            try await $0.summary(since: nil, waitSeconds: nil).seq == 10231
        },
        Case(method: "GET", path: "/v1/summary?since=0&wait=300", answer: Example.summary, wait: 300) {
            try await $0.summary(since: 0, waitSeconds: 9999).activeGrants == TierCounts()
        },
        Case(
            method: "GET", path: "/v1/requests?state=all&box=dev%20box%26x%3D1&before=9&limit=2",
            answer: "{ \"requests\": [\(Example.request)], \"next_before\": 7 }"
        ) {
            let page = try await $0.requests(RequestQuery(state: .all, box: "dev box&x=1", before: 9, limit: 2))
            return page.requests.count == 1 && page.nextBefore == 7
        },
        Case(method: "GET", path: "/v1/requests/ar_1", answer: Example.request) {
            try await $0.request("ar_1").signed?.bodyB64 == "e30"
        },
        Case(
            method: "POST", path: "/v1/requests/ar_1/decision", answer: Example.request,
            body: #"{"body_b64":"e30","key":"p256:AA","sig":"AA"}"#
        ) { try await $0.decide("ar_1", object).state == .approved },
        Case(
            method: "GET", path: "/v1/activity?level=routine&box=mac&job=j&profile=p&from=1&to=2&before=3&limit=4",
            answer: #"{ "items": [], "next_before": null }"#
        ) {
            try await $0.activity(
                ActivityQuery(
                    level: .routine, box: "mac", job: "j", profile: "p", from: 1, to: 2, before: 3, limit: 4)
            ).items.isEmpty
        },
        Case(method: "GET", path: "/v1/activity/stats?days=14&box=mac", answer: #"{ "days": [] }"#) {
            try await $0.activityStats(days: 14, box: "mac").days.isEmpty
        },
        Case(
            method: "GET", path: "/v1/grants?state=active&tier=strong",
            answer: "{ \"grants\": [\(Example.grant)], \"counts\": { \"auto\": 1 }, \"next_before\": null }"
        ) { try await $0.grants(GrantQuery(tier: .strong)).counts.auto == 1 },
        Case(method: "GET", path: "/v1/grants/devbox/g_91ab", answer: Example.grant) {
            try await $0.grant(GrantRef(box: "devbox", id: "g_91ab")).id == "g_91ab"
        },
        Case(
            method: "POST", path: "/v1/commands", answer: Example.command,
            body: #"{"body_b64":"e30","key":"p256:AA","sig":"AA"}"#
        ) { try await $0.send(command: object).state == .queued },
        Case(method: "GET", path: "/v1/commands/cm_1", answer: Example.command) {
            try await $0.commandStatus("cm_1").id == "cm_1"
        },
        Case(method: "GET", path: "/v1/roster", answer: "{ \"roster\": \(Example.signed), \"boxes\": [] }") {
            try await $0.roster().roster.bodyB64 == "e30"
        },
        Case(method: "GET", path: "/v1/devices", answer: #"{ "devices": [] }"#) {
            try await $0.devices().devices.isEmpty
        },
        Case(method: "DELETE", path: "/v1/devices/self", answer: "") {
            try await $0.removeThisDevice()
            return true
        },
        Case(
            method: "PUT", path: "/v1/devices/self/push", answer: "",
            body: #"{"environment":"sandbox","kind":"apns","token":"00ff","topic":"t"}"#
        ) {
            try await $0.setPushTarget(PushTarget(token: "00ff", topic: "t", environment: "sandbox"))
            return true
        },
        Case(method: "DELETE", path: "/v1/devices/self/push", answer: "") {
            try await $0.removePushTarget()
            return true
        },
    ]

    @Test(arguments: cases) func call(_ test: Case) async throws {
        let transport = ScriptedTransport { _ in answer(test.answer.isEmpty ? 204 : 200, test.answer) }
        let key = SoftwareKey()
        #expect(try await test.run(makeClient(transport, key: key)))
        let sent = try #require(transport.requests.first)
        #expect(transport.requests.count == 1)
        #expect(sent.method == test.method)
        #expect(sent.path == test.path)
        #expect(String(decoding: sent.body, as: UTF8.self) == test.body ?? "")
        #expect(sent.headers["Content-Type"] == (test.body == nil ? nil : "application/json"))
        #expect(sent.timeout == .seconds(15 + test.wait))
        guard test.signed else {
            #expect(!sent.headers.keys.contains { $0.hasPrefix("Cy-") })
            return
        }
        #expect(sent.headers["Cy-Device"] == key.publicKey.deviceID)
        #expect(sent.headers["Cy-Time"] == String(testTime.rawValue))
        #expect(sent.headers["Cy-Valid-Until"] == nil)
        let bytes = AuthHeaders.signedBytes(
            method: sent.method, path: sent.path, time: testTime, nonce: try #require(sent.headers["Cy-Nonce"]),
            validUntil: nil, body: sent.body)
        let signature = try #require(Base64URL.decode(sent.headers["Cy-Signature"] ?? ""))
        #expect(key.publicKey.verifies(signature, over: bytes))
    }

    @Test func claimIsUnsigned() async throws {
        let offer = PairingOffer(
            id: "pr_1", secret: Data(repeating: 1, count: 32), ownerFingerprint: "00", expiresAt: 1, hub: "")
        let claim = try await PairingClaim.make(
            offer: offer, name: "phone", platform: .ios, model: "x", kem: nil, presence: .absent,
            auth: SoftwareKey(), decide: SoftwareKey())
        let transport = ScriptedTransport { _ in ok(Self.status) }
        let status = try await makeClient(transport, paired: false).claim(claim, pairing: "pr_1")
        #expect(status.deviceId == "dv_1")
        let sent = transport.requests[0]
        #expect(sent.path == "/v1/pair/pr_1/claim")
        #expect(sent.headers["Cy-Signature"] == nil)
        let decoded = try ContractJSON.decoder().decode(PairingClaim.self, from: sent.body)
        #expect(decoded.isValid(forPairing: "pr_1", secret: offer.secret))
    }

    /// Ids come from links and from the hub: none may turn into another call.
    @Test func idsCannotNameAnotherCall() async throws {
        let transport = ScriptedTransport { _ in ok(Example.request) }
        let client = makeClient(transport)
        for id in ["", ".", ".."] {
            #expect(await hubError { try await client.request(id) } == .unreadable("not an id"))
        }
        #expect(transport.requests.isEmpty)
        for id in ["../devices/self", "ar_1?state=all", "ar_1#x", "a b\r\nX: 1", "ä%2F"] {
            _ = try await client.request(id)
        }
        #expect(
            transport.requests.map(\.path) == [
                "/v1/requests/..%2Fdevices%2Fself", "/v1/requests/ar_1%3Fstate%3Dall", "/v1/requests/ar_1%23x",
                "/v1/requests/a%20b%0D%0AX%3A%201", "/v1/requests/%C3%A4%252F",
            ])
    }

    /// A hub of before contract 1.14 does not name it, so nobody offers it there.
    @Test func anOlderHubHasNoUndo() async throws {
        func features(_ more: String) async throws -> HubInfo.Features {
            let info = Example.info.replacingOccurrences(of: #""push": false"#, with: #""push": false"# + more)
            return try await makeClient(ScriptedTransport { _ in ok(info) }).info().features
        }
        #expect(try await !features("").undo)
        #expect(try await !features(#", "scope": true, "partial": true"#).undo)
        #expect(try await features(#", "undo": true"#).undo)
    }

    @Test func aHeldAnswerSaysHowLongItIsHeld() async throws {
        func held(_ field: String) async throws -> Resolution.Held? {
            let request = Example.request.replacingOccurrences(
                of: #""at": 1797175400000"#, with: #""at": 1797175400000"# + field)
            return try await makeClient(ScriptedTransport { _ in ok(request) }).request("ar_1").resolution?.held
        }
        #expect(try await held(#", "held": { "left_ms": 5200 }"#) == Resolution.Held(leftMs: 5200))
        #expect(try await held(#", "held": null"#) == nil)
        #expect(try await held("") == nil)
    }

    @Test func aRetriedDecisionSendsTheSameBody() async throws {
        let transport = ScriptedTransport { _ in ok(Example.request) }
        let client = makeClient(transport)
        for _ in 0..<2 { _ = try await client.decide("ar_1", Self.object) }
        #expect(transport.requests[0].body == transport.requests[1].body)
        #expect(transport.requests[0].headers["Cy-Nonce"] != transport.requests[1].headers["Cy-Nonce"])
    }
}
