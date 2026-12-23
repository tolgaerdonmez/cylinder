import ApprovalProtocol
import Foundation
import Testing

@testable import HubClient

@Suite struct ErrorMappingTests {
    /// The table of contract 5.2.
    private static let table: [(Int, String)] = [
        (400, "invalid"), (400, "unsupported_version"), (401, "unauthenticated"), (401, "bad_signature"),
        (401, "clock_skew"), (401, "replayed"), (403, "device_revoked"), (403, "tier_not_allowed"),
        (403, "presence_required"), (403, "vetoed"), (404, "not_found"), (409, "already_decided"),
        (409, "digest_mismatch"), (409, "not_held"), (410, "expired"), (403, "pairing_rejected"), (429, "rate_limited"),
        (501, "push_unavailable"),
    ]

    @Test func tableIsComplete() {
        #expect(Set(Self.table.map(\.1)) == Set(HubErrorCode.all.map(\.rawValue)))
    }

    @Test(arguments: table) func code(status: Int, code: String) async {
        let transport = ScriptedTransport { request in
            request.path == "/v1/info"
                ? ok(Example.info)
                : answer(status, #"{ "error": { "code": "\#(code)", "message": "why", "retry_after_ms": 1500 } }"#)
        }
        let error = await hubError { try await makeClient(transport).request("ar_1") }
        let hubTime: UnixMs? = code == "clock_skew" ? 1_797_175_999_000 : nil
        #expect(
            error
                == .refused(
                    HubRefusal(
                        status: status, code: HubErrorCode(rawValue: code), message: "why", retryAfterMs: 1500,
                        hubTime: hubTime)))
        // Nothing is sent again, above all not with the same signature.
        #expect(transport.requests.map(\.path) == ["/v1/requests/ar_1"] + (hubTime == nil ? [] : ["/v1/info"]))
    }

    @Test func alreadyDecidedAndNotHeldCarryTheRequest() async throws {
        let object = SignedObject(bodyB64: "", sig: "", key: PublicKey(""))
        for code in [HubErrorCode.alreadyDecided, .notHeld] {
            let transport = ScriptedTransport { _ in
                answer(409, #"{ "error": { "code": "\#(code.rawValue)", "message": "" }, "request": \#(Example.request) }"#)
            }
            let error = await hubError {
                let client = makeClient(transport)
                if code == .notHeld { _ = try await client.send(command: object) } else { _ = try await client.decide("ar_1", object) }
            }
            guard case .refused(let refusal) = error else { return #expect(Bool(false)) }
            #expect(refusal.code == code && refusal.request?.resolution?.decidedBy == .quote)
            #expect(refusal.retryAfterMs == nil)
        }
    }

    @Test func anUnreadableRequestDoesNotHideTheRefusal() async {
        let transport = ScriptedTransport { _ in
            answer(409, #"{ "error": { "code": "already_decided", "message": null }, "request": { "id": 1 } }"#)
        }
        let error = await hubError { try await makeClient(transport).request("ar_1") }
        #expect(error == .refused(HubRefusal(status: 409, code: .alreadyDecided, message: "")))
    }

    @Test func clockSkewWithoutTheHubsTime() async {
        let transport = ScriptedTransport { _ in answer(401, #"{ "error": { "code": "clock_skew" } }"#) }
        let client = makeClient(transport)
        #expect(
            await hubError { try await client.devices() }
                == .refused(HubRefusal(status: 401, code: .clockSkew, message: "")))
        #expect(transport.requests.count == 2)
        // A hub that says this to the unsigned call too does not send us in circles.
        #expect(await hubError { try await client.info() }?.code == .clockSkew)
        #expect(transport.requests.count == 3)
    }

    @Test(arguments: [
        (502, "", HubError.hubNotRunning), (504, "<html>", .hubNotRunning), (500, "oops", .unreadable("HTTP 500")),
        (404, "not here", .unreadable("HTTP 404")), (302, "", .unreadable("HTTP 302")),
        (502, #"{ "error": { "code": "x", "message": "m" } }"#,
            .refused(HubRefusal(status: 502, code: HubErrorCode(rawValue: "x"), message: "m"))),
        (200, "<html>", .unreadable("GET /v1/summary: not the expected JSON")),
        (200, "{}", .unreadable("GET /v1/summary: seq is missing")),
        (204, "", .unreadable("GET /v1/summary: not the expected JSON")),
    ])
    func notTheContract(status: Int, body: String, expected: HubError) async {
        let client = makeClient(ScriptedTransport { _ in answer(status, body) })
        #expect(await hubError { try await client.summary(since: 1, waitSeconds: nil) } == expected)
    }

    @Test func transportErrorsPass() async {
        let client = makeClient(ScriptedTransport { _ in .failure(.timedOut) })
        #expect(await hubError { try await client.roster() } == .transport(.timedOut))
    }

    @Test func urlErrors() {
        func map(_ code: URLError.Code, _ info: [String: Any] = [:]) -> TransportError {
            TransportError(urlSession: URLError(code, userInfo: info))
        }
        #expect(map(.cannotFindHost) == .nameNotResolved)
        #expect(map(.dnsLookupFailed) == .nameNotResolved)
        #expect(map(.timedOut) == .timedOut)
        #expect(map(.networkConnectionLost) == .connectionLost)
        #expect(map(.notConnectedToInternet) == .offline)
        #expect(map(.cancelled) == .cancelled)
        let socket = { (code: Int32) in ["_kCFStreamErrorDomainKey": 1, "_kCFStreamErrorCodeKey": Int(code)] }
        #expect(map(.cannotConnectToHost, socket(ECONNREFUSED)) == .connectionRefused)
        // "No route" is silence. It must not read as "the Mac answers, the hub does not run".
        #expect(map(.cannotConnectToHost, socket(EHOSTUNREACH)) == .timedOut)
        #expect(map(.cannotConnectToHost) == .timedOut)
        if case .tls = map(.serverCertificateUntrusted) {} else { Issue.record("an untrusted certificate") }
    }
}
