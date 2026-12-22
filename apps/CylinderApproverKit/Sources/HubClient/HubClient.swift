import ApprovalProtocol
import Foundation

enum HubClientsImplementation {
    static func client(
        endpoint: HubEndpoint, transport: any HubTransport, identity: HubIdentity?,
        now: @escaping @Sendable () -> UnixMs
    ) -> any HubAPI {
        HubClient(endpoint: endpoint, transport: transport, identity: identity, now: now)
    }
}

/// The calls of `cylinder-hub/1` over any transport. Keeps no state.
struct HubClient: HubAPI {
    let endpoint: HubEndpoint
    let transport: any HubTransport
    let identity: HubIdentity?
    let now: @Sendable () -> UnixMs
    var pace = StreamPace()

    /// How long an answer may take, on top of the time the hub was asked to wait.
    private static let patience = 15
    private static let longestWait = 300
    private static let longestValidity: Int64 = 3_600_000

    // MARK: Calls

    func info() async throws -> HubInfo { try await get("/v1/info", signed: false) }

    func claim(_ claim: PairingClaim, pairing id: String) async throws -> PairingStatus {
        try await answer(
            "POST", Self.path("v1", "pair", id, "claim"), body: ContractJSON.encoder().encode(claim), signed: false)
    }

    func pairingStatus(_ id: String, waitSeconds: Int) async throws -> PairingStatus {
        let wait = Self.wait(waitSeconds)
        return try await get(Self.path("v1", "pair", id) + Self.query([("wait", String(wait))]), waiting: wait)
    }

    func summary(since: Int64?, waitSeconds: Int?) async throws -> HubSummary {
        let wait = waitSeconds.map(Self.wait)
        return try await get(Self.summaryPath(since: since, wait: wait), waiting: wait ?? 0)
    }

    func backgroundSummaryRequest(since: Int64, waitSeconds: Int, validUntil: UnixMs) async throws -> URLRequest {
        guard case .https(let base) = endpoint else { throw HubEndpointError.notAllowedOnThisPlatform }
        let time = now()
        let wait = Self.wait(waitSeconds)
        // The hub refuses a longer validity.
        let until = min(validUntil, UnixMs(rawValue: time.rawValue + Self.longestValidity))
        let call = try await signed(
            TransportRequest(
                method: "GET", path: Self.summaryPath(since: since, wait: wait),
                timeout: .seconds(wait + Self.patience)),
            at: time, validUntil: until)
        guard var request = URLSessionTransport.urlRequest(call, base: base) else {
            throw HubError.unreadable("not a valid path")
        }
        request.timeoutInterval = TimeInterval(wait + Self.patience)
        return request
    }

    func requests(_ query: RequestQuery) async throws -> RequestPage {
        try await get(
            "/v1/requests"
                + Self.query([
                    ("state", query.state.rawValue), ("box", query.box),
                    ("include", query.includeSigned ? "signed" : nil), ("before", query.before.map(String.init)),
                    ("limit", query.limit.map(String.init)),
                ]))
    }

    func request(_ id: String) async throws -> HubRequest { try await get(Self.path("v1", "requests", id)) }

    func decide(_ id: String, _ decision: SignedObject) async throws -> HubRequest {
        try await answer(
            "POST", Self.path("v1", "requests", id, "decision"), body: ContractJSON.encoder().encode(decision))
    }

    func activity(_ query: ActivityQuery) async throws -> ActivityPage {
        try await get(
            "/v1/activity"
                + Self.query([
                    ("level", query.level.rawValue), ("box", query.box), ("job", query.job),
                    ("profile", query.profile), ("from", query.from.map { String($0.rawValue) }),
                    ("to", query.to.map { String($0.rawValue) }), ("before", query.before.map(String.init)),
                    ("limit", query.limit.map(String.init)),
                ]))
    }

    func activityStats(days: Int, box: String?) async throws -> ActivityStats {
        try await get("/v1/activity/stats" + Self.query([("days", String(days)), ("box", box)]))
    }

    func grants(_ query: GrantQuery) async throws -> GrantPage {
        try await get(
            "/v1/grants"
                + Self.query([
                    ("state", query.state.rawValue), ("box", query.box), ("tier", query.tier?.rawValue),
                    ("before", query.before.map(String.init)), ("limit", query.limit.map(String.init)),
                ]))
    }

    func grant(_ ref: GrantRef) async throws -> HubGrant { try await get(Self.path("v1", "grants", ref.box, ref.id)) }

    func send(command: SignedObject) async throws -> CommandStatus {
        try await answer("POST", "/v1/commands", body: ContractJSON.encoder().encode(command))
    }

    func commandStatus(_ id: String) async throws -> CommandStatus { try await get(Self.path("v1", "commands", id)) }

    func roster() async throws -> RosterAnswer { try await get("/v1/roster") }
    func devices() async throws -> DeviceList { try await get("/v1/devices") }
    func removeThisDevice() async throws { _ = try await call("DELETE", "/v1/devices/self") }

    func setPushTarget(_ target: PushTarget) async throws {
        _ = try await call("PUT", "/v1/devices/self/push", body: ContractJSON.encoder().encode(target))
    }

    func removePushTarget() async throws { _ = try await call("DELETE", "/v1/devices/self/push") }

    // MARK: One call

    private func get<T: Decodable>(_ path: String, signed: Bool = true, waiting: Int = 0) async throws -> T {
        try await answer("GET", path, signed: signed, waiting: waiting)
    }

    private func answer<T: Decodable>(
        _ method: String, _ path: String, body: Data = Data(), signed: Bool = true, waiting: Int = 0
    ) async throws -> T {
        let response = try await call(method, path, body: body, signed: signed, waiting: waiting)
        do {
            return try ContractJSON.decoder().decode(T.self, from: response.body)
        } catch {
            throw HubError.unreadable("\(method) \(path.prefix { $0 != "?" }): \(Self.describe(error))")
        }
    }

    /// Sends one call and returns a 2xx answer.
    private func call(
        _ method: String, _ path: String, body: Data = Data(), signed: Bool = true, waiting: Int = 0
    ) async throws -> TransportResponse {
        var headers = ["Accept": "application/json"]
        if !body.isEmpty { headers["Content-Type"] = "application/json" }
        var request = TransportRequest(
            method: method, path: path, headers: headers, body: body, timeout: .seconds(waiting + Self.patience))
        if signed { request = try await self.signed(request, at: now()) }
        let response: TransportResponse
        do {
            response = try await transport.send(request)
        } catch {
            throw HubError.transport(error)
        }
        guard (200...299).contains(response.status) else {
            throw await error(status: response.status, response.body, signed: signed)
        }
        return response
    }

    /// The same call with the authentication headers of this device. Each call gets a new nonce.
    func signed(
        _ request: TransportRequest, at time: UnixMs, validUntil: UnixMs? = nil
    ) async throws -> TransportRequest {
        guard let identity else {
            throw HubError.refused(
                HubRefusal(status: 401, code: .unauthenticated, message: "this device is not paired"))
        }
        let auth = try await AuthHeaders.sign(
            method: request.method, path: request.path, body: request.body, device: identity.deviceID, at: time,
            validUntil: validUntil, with: identity.auth)
        return TransportRequest(
            method: request.method, path: request.path, headers: request.headers.merging(auth.fields) { $1 },
            body: request.body, timeout: request.timeout)
    }

    // MARK: Errors

    private struct ErrorBody: Decodable {
        struct Detail: Decodable {
            let code: HubErrorCode
            let message: String?
            let retryAfterMs: Int64?
        }
        let error: Detail
        /// Left out when unreadable: the refusal itself still counts.
        let request: HubRequest?

        private enum CodingKeys: String, CodingKey { case error, request }
        init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            error = try c.decode(Detail.self, forKey: .error)
            request = try? c.decode(HubRequest.self, forKey: .request)
        }
    }

    /// What a non-2xx answer means. With `clock_skew` on a signed call it asks the
    /// hub for its time.
    func error(status: Int, _ body: Data, signed: Bool = true) async -> HubError {
        guard let answer = try? ContractJSON.decoder().decode(ErrorBody.self, from: body) else {
            // Tailscale Serve answers for a hub that is not there.
            return status == 502 || status == 504 ? .hubNotRunning : .unreadable("HTTP \(status)")
        }
        let code = answer.error.code
        return .refused(
            HubRefusal(
                status: status, code: code, message: answer.error.message ?? "",
                retryAfterMs: answer.error.retryAfterMs, request: answer.request,
                hubTime: signed && code == .clockSkew ? try? await info().timeMs : nil))
    }

    /// Names the field, never the content.
    private static func describe(_ error: any Error) -> String {
        func at(_ context: DecodingError.Context, _ last: (any CodingKey)? = nil) -> String {
            (context.codingPath + (last.map { [$0] } ?? [])).map(\.stringValue).joined(separator: ".")
        }
        switch error {
        case DecodingError.keyNotFound(let key, let context): return "\(at(context, key)) is missing"
        case DecodingError.valueNotFound(_, let context): return "\(at(context)) is null"
        case DecodingError.typeMismatch(_, let context): return "\(at(context)) has another type"
        default: return "not the expected JSON"
        }
    }

    // MARK: Paths

    private static let unreserved = CharacterSet(
        charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

    /// What is signed is what is sent, so everything outside the unreserved characters is encoded
    /// here and nothing below has a reason to change it.
    private static func encode(_ text: String) -> String {
        text.addingPercentEncoding(withAllowedCharacters: unreserved) ?? ""
    }

    /// Ids come from links and answers: one that would name another call is refused.
    private static func path(_ parts: String...) throws -> String {
        try parts.map { part in
            guard !part.isEmpty, part != ".", part != ".." else { throw HubError.unreadable("not an id") }
            return "/" + encode(part)
        }.joined()
    }

    private static func query(_ items: [(String, String?)]) -> String {
        let given = items.compactMap { name, value in value.map { "\(name)=\(encode($0))" } }
        return given.isEmpty ? "" : "?" + given.joined(separator: "&")
    }

    private static func summaryPath(since: Int64?, wait: Int?) -> String {
        "/v1/summary" + query([("since", since.map(String.init)), ("wait", wait.map(String.init))])
    }

    private static func wait(_ seconds: Int) -> Int { min(max(seconds, 0), longestWait) }
}
