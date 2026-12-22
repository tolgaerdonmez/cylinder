import ApprovalProtocol
import CryptoKit
import Foundation
import Synchronization

@testable import HubClient

struct SoftwareKey: MessageSigner {
    let key = P256.Signing.PrivateKey()
    var publicKey: PublicKey { PublicKey(key.publicKey) }
    func sign(_ message: Data) async throws -> Data { try key.signature(for: message).rawRepresentation }
}

struct SigningFailed: Error {}

struct BrokenKey: MessageSigner {
    let publicKey = SoftwareKey().publicKey
    func sign(_ message: Data) async throws -> Data { throw SigningFailed() }
}

/// Answers calls from a script and records them.
final class ScriptedTransport: HubTransport {
    typealias Answer = Result<TransportResponse, TransportError>
    enum Stream: Sendable {
        case failed(TransportError)
        case answer(TransportStream)
    }

    private let state = Mutex<(requests: [TransportRequest], streams: [Stream])>(([], []))
    private let respond: @Sendable (TransportRequest) -> Answer

    init(streams: [Stream] = [], _ respond: @escaping @Sendable (TransportRequest) -> Answer = { _ in .failure(.offline) }) {
        self.respond = respond
        state.withLock { $0.streams = streams }
    }

    var requests: [TransportRequest] { state.withLock { $0.requests } }

    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse {
        state.withLock { $0.requests.append(request) }
        return try respond(request).get()
    }

    /// Hands out the scripted streams in order, then one that stays silent.
    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream {
        let next = state.withLock { state in
            state.requests.append(request)
            return state.streams.isEmpty ? nil : state.streams.removeFirst()
        }
        switch next {
        case .failed(let error): throw error
        case .answer(let stream): return stream
        case nil: return .events([], thenStaysOpen: true)
        }
    }
}

extension TransportStream {
    static func events(
        _ chunks: [String], error: TransportError? = nil, thenStaysOpen: Bool = false, status: Int = 200,
        type: String = "text/event-stream"
    ) -> TransportStream {
        let (body, output) = AsyncThrowingStream<Data, any Error>.makeStream()
        for chunk in chunks { output.yield(Data(chunk.utf8)) }
        if !thenStaysOpen { output.finish(throwing: error) }
        // Keeps the open stream alive as a connection would.
        if thenStaysOpen { output.onTermination = { _ in _ = output } }
        return TransportStream(status: status, headers: ["Content-Type": type], body: body)
    }
}

let testTime: UnixMs = 1_797_175_400_000

func makeClient(
    _ transport: any HubTransport, key: any MessageSigner = SoftwareKey(), paired: Bool = true, pace: StreamPace = .fast
) -> HubClient {
    HubClient(
        endpoint: .https(URL(string: "https://mac.example-tailnet.ts.net:8443")!), transport: transport,
        identity: paired ? HubIdentity(deviceID: key.publicKey.deviceID!, auth: key) : nil, now: { testTime }, pace: pace)
}

extension StreamPace {
    static let fast = StreamPace(silence: .seconds(5), pause: { _ in .milliseconds(1) }, longestPause: .milliseconds(5))
}

func ok(_ json: String) -> ScriptedTransport.Answer { answer(200, json) }
func answer(_ status: Int, _ body: String) -> ScriptedTransport.Answer {
    .success(TransportResponse(status: status, body: Data(body.utf8)))
}

/// The error a call throws, `nil` when it throws none or another kind.
func hubError(_ call: () async throws -> some Any) async -> HubError? {
    do {
        _ = try await call()
        return nil
    } catch {
        return error as? HubError
    }
}

enum Example {
    static let signed = #"{ "body_b64": "e30", "sig": "AA", "key": "ed25519:AA" }"#
    static let info = """
        { "protocols": ["cylinder-hub/1"], "approval": ["cylinder-approval/1"], "hub_id": "hub_1",
          "owner_key_fingerprint": "9b1d44c07a2e51f3", "time_ms": 1797175999000,
          "features": { "events": true, "push": false },
          "limits": { "max_body_bytes": 65536, "max_wait_s": 300, "max_page": 200, "max_skew_ms": 600000 } }
        """
    static let summary = """
        { "seq": 10231, "pending": 0, "next_expiry_at": null, "pending_by_tier": {}, "active_grants": {},
          "roster_version": 7, "time_ms": 1797175400000 }
        """
    static let request = """
        { "id": "ar_1", "seq": 10230, "box": "devbox", "kind": "grant", "tier": "strong", "severity": "high",
          "title": "github-worker on acme/lib",
          "requester": { "role": "job", "job": "fix-123", "harness": "claude-code", "parent_grant": null },
          "state": "approved", "created_at": 1, "expires_at": 2, "decidable": true,
          "resolution": { "decision": "approve", "decided_by": "quote", "at": 1797175400000 },
          "last_refusal": null, "signed": \(signed) }
        """
    static let grant = """
        { "box": "devbox", "id": "g_91ab", "seq": 1, "state": "active", "tier": "auto", "title": "reader",
          "explanation": null, "summary": "grant", "job": null, "profile": null, "repos": [], "mode": "user",
          "harness": null, "requester": "job", "parent_grant": null, "children": [], "decided_by": "policy",
          "device": null, "capabilities": [], "created_at": 1, "issued_at": null, "last_used_at": null,
          "idle_expires_at": null, "max_expires_at": null, "ending": false, "reported_at": 1 }
        """
    static let command = #"{ "id": "cm_1", "state": "queued", "at": 1797175401000, "message": null }"#
}
