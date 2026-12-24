// The frozen interface of HubClient: `cylinder-hub/1` for a device (contract 1.6, section 5).
// Everything here is a report by the hub: it proves nothing. What a decision screen shows comes
// from `HubRequest.signed` after `Verifier`. Ask the owner of the HubClient step before you change
// a declaration.
//
// The module and its main type share the name `HubClient`, so write other types unqualified.
import ApprovalProtocol
import Foundation

// MARK: - Address and transport

public enum HubEndpointError: Error, Hashable, Sendable {
    case malformed
    /// For example `http://` on iOS, or `http://` to a host that is not loopback.
    case notAllowedOnThisPlatform
}

/// A hub base address from a pairing link or an owner-signed roster, nowhere else.
public enum HubEndpoint: Hashable, Sendable, CustomStringConvertible {
    /// `https://host[:port]`: Tailscale Serve. The only form on iOS.
    case https(URL)
    /// `http://127.0.0.1:port`. Mac only.
    case loopback(URL)
    /// `unix:<absolute path>`. Mac only.
    case unixSocket(path: String)

    public static func parse(
        _ address: String, platform: DevicePlatform = .current
    ) throws(HubEndpointError) -> HubEndpoint {
        try HubEndpointImplementation.parse(address, platform: platform)
    }

    /// The address as it is written in links and rosters.
    public var description: String {
        switch self {
        case .https(let url), .loopback(let url): url.absoluteString
        case .unixSocket(let path): "unix:" + path
        }
    }
}

/// One HTTP call, already signed.
public struct TransportRequest: Hashable, Sendable {
    public let method: String
    /// Path and query from `/v1`, exactly as signed.
    public let path: String
    public let headers: [String: String]
    /// Empty for no body.
    public let body: Data
    /// How long to wait for the first byte. Longer than the default for `wait=` calls.
    public let timeout: Duration
    public init(
        method: String, path: String, headers: [String: String] = [:], body: Data = Data(),
        timeout: Duration = .seconds(15)
    ) {
        self.method = method
        self.path = path
        self.headers = headers
        self.body = body
        self.timeout = timeout
    }
}

public struct TransportResponse: Hashable, Sendable {
    public let status: Int
    public let headers: [String: String]
    public let body: Data
    public init(status: Int, headers: [String: String] = [:], body: Data = Data()) {
        self.status = status
        self.headers = headers
        self.body = body
    }
}

/// An answer whose body keeps arriving: the event stream.
public struct TransportStream: Sendable {
    public let status: Int
    public let headers: [String: String]
    /// Chunks as they arrive, cut anywhere. Ends by throwing `TransportError` when the connection
    /// breaks. Ending the iteration closes the connection.
    public let body: AsyncThrowingStream<Data, any Error>
    public init(status: Int, headers: [String: String] = [:], body: AsyncThrowingStream<Data, any Error>) {
        self.status = status
        self.headers = headers
        self.body = body
    }
}

public enum TransportError: Error, Hashable, Sendable {
    case nameNotResolved
    case timedOut
    case connectionRefused
    case connectionLost
    /// The device has no network at all.
    case offline
    case tls(String)
    case cancelled
    case other(String)
}

/// Carries bytes to one endpoint. Knows nothing of signatures or JSON. Implementations: URL
/// session, Unix socket, and the fake hub in process.
///
/// A non-2xx answer is a response, not an error. Redirects are not followed.
public protocol HubTransport: Sendable {
    func send(_ request: TransportRequest) async throws(TransportError) -> TransportResponse
    func stream(_ request: TransportRequest) async throws(TransportError) -> TransportStream
}

public enum HubTransports {
    public static func transport(for endpoint: HubEndpoint) -> any HubTransport {
        HubTransportsImplementation.transport(for: endpoint)
    }
}

// MARK: - Errors

/// The error codes of contract 5.2.
public struct HubErrorCode: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let invalid = HubErrorCode(rawValue: "invalid")
    public static let unsupportedVersion = HubErrorCode(rawValue: "unsupported_version")
    public static let unauthenticated = HubErrorCode(rawValue: "unauthenticated")
    public static let badSignature = HubErrorCode(rawValue: "bad_signature")
    public static let clockSkew = HubErrorCode(rawValue: "clock_skew")
    public static let replayed = HubErrorCode(rawValue: "replayed")
    public static let deviceRevoked = HubErrorCode(rawValue: "device_revoked")
    public static let tierNotAllowed = HubErrorCode(rawValue: "tier_not_allowed")
    public static let presenceRequired = HubErrorCode(rawValue: "presence_required")
    public static let vetoed = HubErrorCode(rawValue: "vetoed")
    public static let notFound = HubErrorCode(rawValue: "not_found")
    public static let alreadyDecided = HubErrorCode(rawValue: "already_decided")
    public static let digestMismatch = HubErrorCode(rawValue: "digest_mismatch")
    /// No such decision waits for its box or is held by it (contract 1.14).
    public static let notHeld = HubErrorCode(rawValue: "not_held")
    public static let expired = HubErrorCode(rawValue: "expired")
    public static let pairingRejected = HubErrorCode(rawValue: "pairing_rejected")
    public static let rateLimited = HubErrorCode(rawValue: "rate_limited")
    public static let pushUnavailable = HubErrorCode(rawValue: "push_unavailable")

    /// Every code of the table, for tests that must cover it.
    public static let all: [HubErrorCode] = [
        .invalid, .unsupportedVersion, .unauthenticated, .badSignature, .clockSkew, .replayed, .deviceRevoked,
        .tierNotAllowed, .presenceRequired, .vetoed, .notFound, .alreadyDecided, .digestMismatch, .notHeld,
        .expired, .pairingRejected, .rateLimited, .pushUnavailable,
    ]
}

/// The error body of a non-2xx answer.
public struct HubRefusal: Hashable, Sendable {
    public let status: Int
    public let code: HubErrorCode
    public let message: String
    public let retryAfterMs: Int64?
    /// With `already_decided` on a decision and `not_held` on a command: the request and its resolution.
    public let request: HubRequest?
    /// With `clock_skew`: the hub's clock, which the client reads from `GET /v1/info`.
    public let hubTime: UnixMs?
    public init(
        status: Int, code: HubErrorCode, message: String, retryAfterMs: Int64? = nil, request: HubRequest? = nil,
        hubTime: UnixMs? = nil
    ) {
        self.status = status
        self.code = code
        self.message = message
        self.retryAfterMs = retryAfterMs
        self.request = request
        self.hubTime = hubTime
    }
}

/// What a call of `HubAPI` throws. A `KeyError` from the auth key passes through unchanged.
public enum HubError: Error, Hashable, Sendable {
    /// The hub answered with an error of the contract.
    case refused(HubRefusal)
    /// No answer.
    case transport(TransportError)
    /// 502 or 504 without a contract body: the tailnet proxy answers, the hub does not run.
    case hubNotRunning
    /// An answer that is not `cylinder-hub/1`.
    case unreadable(String)

    public var code: HubErrorCode? {
        if case .refused(let refusal) = self { refusal.code } else { nil }
    }
}

// MARK: - Answers

public struct HubInfo: Codable, Hashable, Sendable {
    public struct Features: Codable, Hashable, Sendable {
        public let events: Bool
        public let push: Bool
        /// Whether the hub takes a decision that names a scope. One without this refuses the whole
        /// decision (contract 1.9).
        public let scope: Bool
        /// Whether it takes a decision that names capabilities (contract 1.11).
        public let partial: Bool
        /// Whether it passes on that an answer is taken back, or held longer (contract 1.14).
        public let undo: Bool
        public init(events: Bool, push: Bool, scope: Bool = false, partial: Bool = false, undo: Bool = false) {
            self.events = events
            self.push = push
            self.scope = scope
            self.partial = partial
            self.undo = undo
        }

        public init(from decoder: any Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            events = try c.decode(Bool.self, forKey: .events)
            push = try c.decode(Bool.self, forKey: .push)
            scope = try c.decodeIfPresent(Bool.self, forKey: .scope) ?? false
            partial = try c.decodeIfPresent(Bool.self, forKey: .partial) ?? false
            undo = try c.decodeIfPresent(Bool.self, forKey: .undo) ?? false
        }
    }

    public struct Limits: Codable, Hashable, Sendable {
        public let maxBodyBytes: Int
        public let maxWaitS: Int
        public let maxPage: Int
        public let maxSkewMs: Int64
        public init(maxBodyBytes: Int, maxWaitS: Int, maxPage: Int, maxSkewMs: Int64) {
            self.maxBodyBytes = maxBodyBytes
            self.maxWaitS = maxWaitS
            self.maxPage = maxPage
            self.maxSkewMs = maxSkewMs
        }
    }

    public let protocols: [String]
    public let approval: [String]
    public let hubId: String
    /// `nil` for a hub that has no roster yet, so nobody can be paired with it.
    public let ownerKeyFingerprint: String?
    public let timeMs: UnixMs
    public let features: Features
    public let limits: Limits
    public init(
        protocols: [String], approval: [String], hubId: String, ownerKeyFingerprint: String?, timeMs: UnixMs,
        features: Features, limits: Limits
    ) {
        self.protocols = protocols
        self.approval = approval
        self.hubId = hubId
        self.ownerKeyFingerprint = ownerKeyFingerprint
        self.timeMs = timeMs
        self.features = features
        self.limits = limits
    }
}

public struct PairingState: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    /// Waiting for the owner on the Mac.
    public static let claimed = PairingState(rawValue: "claimed")
    public static let confirmed = PairingState(rawValue: "confirmed")
    public static let rejected = PairingState(rawValue: "rejected")
    public static let expired = PairingState(rawValue: "expired")
}

/// The answer to a claim and to the wait after it.
public struct PairingStatus: Codable, Hashable, Sendable {
    public let state: PairingState
    public let deviceId: String?
    /// With `confirmed`. Compare its fingerprint with the offer's before you pin it.
    public let ownerKey: PublicKey?
    /// With `confirmed`.
    public let roster: SignedObject?
    public init(
        state: PairingState, deviceId: String? = nil, ownerKey: PublicKey? = nil, roster: SignedObject? = nil
    ) {
        self.state = state
        self.deviceId = deviceId
        self.ownerKey = ownerKey
        self.roster = roster
    }
}

/// Counts per tier. A tier the hub leaves out is 0.
public struct TierCounts: Codable, Hashable, Sendable {
    public let auto: Int
    public let word: Int
    public let strong: Int
    public init(auto: Int = 0, word: Int = 0, strong: Int = 0) {
        self.auto = auto
        self.word = word
        self.strong = strong
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        auto = try c.decodeIfPresent(Int.self, forKey: .auto) ?? 0
        word = try c.decodeIfPresent(Int.self, forKey: .word) ?? 0
        strong = try c.decodeIfPresent(Int.self, forKey: .strong) ?? 0
    }
}

public struct HubSummary: Codable, Hashable, Sendable {
    public let seq: Int64
    public let pending: Int
    public let nextExpiryAt: UnixMs?
    public let pendingByTier: TierCounts
    public let activeGrants: TierCounts
    public let rosterVersion: Int
    public let timeMs: UnixMs
    public init(
        seq: Int64, pending: Int, nextExpiryAt: UnixMs?, pendingByTier: TierCounts, activeGrants: TierCounts,
        rosterVersion: Int, timeMs: UnixMs
    ) {
        self.seq = seq
        self.pending = pending
        self.nextExpiryAt = nextExpiryAt
        self.pendingByTier = pendingByTier
        self.activeGrants = activeGrants
        self.rosterVersion = rosterVersion
        self.timeMs = timeMs
    }
}

public struct RequestState: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let pending = RequestState(rawValue: "pending")
    /// A device decided, the box has not confirmed yet.
    public static let submitted = RequestState(rawValue: "submitted")
    public static let approved = RequestState(rawValue: "approved")
    public static let denied = RequestState(rawValue: "denied")
    public static let expired = RequestState(rawValue: "expired")
    public static let withdrawn = RequestState(rawValue: "withdrawn")
}

/// Who or what decided a request, a grant or an event.
public struct DecidedBy: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let device = DecidedBy(rawValue: "device")
    /// `cy approve` or `cy deny` on the Mac, signed with the owner key.
    public static let ownerKey = DecidedBy(rawValue: "owner-key")
    public static let localPresence = DecidedBy(rawValue: "local-presence")
    public static let localPassphrase = DecidedBy(rawValue: "local-passphrase")
    /// An orchestrator in its own name, only for `word` requests (contract 1.9). Not the owner:
    /// `Resolution.note` and an event's `detail` are then the orchestrator's reason.
    public static let orchestrator = DecidedBy(rawValue: "orchestrator")
    /// The owner's word passed on by an orchestrator. Only in records from before contract 1.9.
    public static let quote = DecidedBy(rawValue: "quote")
    public static let requester = DecidedBy(rawValue: "requester")
    public static let system = DecidedBy(rawValue: "system")
    /// Policy alone, on events and grants.
    public static let policy = DecidedBy(rawValue: "policy")
}

public struct Resolution: Codable, Hashable, Sendable {
    public struct Held: Codable, Hashable, Sendable {
        /// What was left when the hub wrote this answer, by the box's own clock.
        public let leftMs: Int64
        public init(leftMs: Int64) { self.leftMs = leftMs }
    }

    /// `nil` when nobody decided (expired, withdrawn).
    public let decision: DecisionVerdict?
    public let decidedBy: DecidedBy
    public let device: String?
    public let deviceName: String?
    public let at: UnixMs
    public let note: String?
    public let confirmedByBox: Bool?
    /// The stored signed decision, for `device` and `owner-key`.
    public let signed: SignedObject?
    /// Set while the box holds the decision and it does not count yet (contract 1.14).
    public let held: Held?
    public init(
        decision: DecisionVerdict?, decidedBy: DecidedBy, device: String? = nil, deviceName: String? = nil,
        at: UnixMs, note: String? = nil, confirmedByBox: Bool? = nil, signed: SignedObject? = nil, held: Held? = nil
    ) {
        self.decision = decision
        self.decidedBy = decidedBy
        self.device = device
        self.deviceName = deviceName
        self.at = at
        self.note = note
        self.confirmedByBox = confirmedByBox
        self.signed = signed
        self.held = held
    }
}

/// Why a box refused a submitted decision.
public struct BoxRefusal: Codable, Hashable, Sendable {
    public let code: String
    public let message: String
    public let at: UnixMs
    public let device: String?
    public init(code: String, message: String, at: UnixMs, device: String?) {
        self.code = code
        self.message = message
        self.at = at
        self.device = device
    }
}

/// A request as the hub lists it. Everything but `signed` is for lists, badges and widgets only.
public struct HubRequest: Codable, Hashable, Sendable {
    public let id: String
    public let seq: Int64
    public let box: String
    public let kind: RequestKind
    public let tier: Tier
    public let severity: Severity
    public let title: String
    public let requester: Requester
    public let state: RequestState
    public let createdAt: UnixMs
    public let expiresAt: UnixMs
    /// Whether this device's tiers cover the request.
    public let decidable: Bool
    public let resolution: Resolution?
    public let lastRefusal: BoxRefusal?
    /// Always in the detail call, in a list only with `includeSigned`.
    public let signed: SignedObject?
    public init(
        id: String, seq: Int64, box: String, kind: RequestKind, tier: Tier, severity: Severity, title: String,
        requester: Requester, state: RequestState, createdAt: UnixMs, expiresAt: UnixMs, decidable: Bool,
        resolution: Resolution? = nil, lastRefusal: BoxRefusal? = nil, signed: SignedObject? = nil
    ) {
        self.id = id
        self.seq = seq
        self.box = box
        self.kind = kind
        self.tier = tier
        self.severity = severity
        self.title = title
        self.requester = requester
        self.state = state
        self.createdAt = createdAt
        self.expiresAt = expiresAt
        self.decidable = decidable
        self.resolution = resolution
        self.lastRefusal = lastRefusal
        self.signed = signed
    }
}

public struct RequestPage: Codable, Hashable, Sendable {
    public let requests: [HubRequest]
    /// Pass as `before` for the next page. `nil` at the end.
    public let nextBefore: Int64?
    public init(requests: [HubRequest], nextBefore: Int64?) {
        self.requests = requests
        self.nextBefore = nextBefore
    }
}

public struct ActivityLevel: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    /// The owner was asked, or something needs a look.
    public static let attention = ActivityLevel(rawValue: "attention")
    public static let notable = ActivityLevel(rawValue: "notable")
    public static let routine = ActivityLevel(rawValue: "routine")
}

/// One thing that happened.
public struct ActivityEvent: Codable, Hashable, Sendable {
    public let seq: Int64
    public let level: ActivityLevel
    public let at: UnixMs
    public let box: String
    /// For example `grant.approved`. A stable grouping key.
    public let action: String
    public let grant: String?
    public let request: String?
    public let tier: Tier?
    public let decidedBy: DecidedBy?
    public let device: String?
    /// Claimed by the agent.
    public let job: String?
    public let profile: String?
    public let requester: RequesterRole?
    public let title: String
    public let detail: String?
    public init(
        seq: Int64, level: ActivityLevel, at: UnixMs, box: String, action: String, grant: String? = nil,
        request: String? = nil, tier: Tier? = nil, decidedBy: DecidedBy? = nil, device: String? = nil,
        job: String? = nil, profile: String? = nil, requester: RequesterRole? = nil, title: String,
        detail: String? = nil
    ) {
        self.seq = seq
        self.level = level
        self.at = at
        self.box = box
        self.action = action
        self.grant = grant
        self.request = request
        self.tier = tier
        self.decidedBy = decidedBy
        self.device = device
        self.job = job
        self.profile = profile
        self.requester = requester
        self.title = title
        self.detail = detail
    }
}

/// The routine events of one box and one hour, counted.
public struct ActivityRollup: Codable, Hashable, Sendable {
    public struct Group: Codable, Hashable, Sendable {
        public let action: String
        public let decidedBy: DecidedBy?
        public let profile: String?
        public let count: Int
        public init(action: String, decidedBy: DecidedBy?, profile: String?, count: Int) {
            self.action = action
            self.decidedBy = decidedBy
            self.profile = profile
            self.count = count
        }
    }

    public let seq: Int64
    public let level: ActivityLevel
    public let from: UnixMs
    public let to: UnixMs
    public let box: String
    public let count: Int
    public let title: String
    public let groups: [Group]
    public init(
        seq: Int64, level: ActivityLevel = .routine, from: UnixMs, to: UnixMs, box: String, count: Int,
        title: String, groups: [Group]
    ) {
        self.seq = seq
        self.level = level
        self.from = from
        self.to = to
        self.box = box
        self.count = count
        self.title = title
        self.groups = groups
    }
}

public enum ActivityItem: Codable, Hashable, Sendable {
    case event(ActivityEvent)
    case rollup(ActivityRollup)
    /// A `type` this app does not know. Skip it in lists.
    case unknown(type: String, seq: Int64)

    private enum Keys: String, CodingKey { case type, seq }

    public var seq: Int64 {
        switch self {
        case .event(let event): event.seq
        case .rollup(let rollup): rollup.seq
        case .unknown(_, let seq): seq
        }
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        switch try c.decode(String.self, forKey: .type) {
        case "event": self = .event(try ActivityEvent(from: decoder))
        case "rollup": self = .rollup(try ActivityRollup(from: decoder))
        case let type: self = .unknown(type: type, seq: try c.decode(Int64.self, forKey: .seq))
        }
    }

    public func encode(to encoder: any Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .event(let event):
            try event.encode(to: encoder)
            try c.encode("event", forKey: .type)
        case .rollup(let rollup):
            try rollup.encode(to: encoder)
            try c.encode("rollup", forKey: .type)
        case .unknown(let type, let seq):
            try c.encode(type, forKey: .type)
            try c.encode(seq, forKey: .seq)
        }
    }
}

public struct ActivityPage: Codable, Hashable, Sendable {
    public let items: [ActivityItem]
    public let nextBefore: Int64?
    public init(items: [ActivityItem], nextBefore: Int64?) {
        self.items = items
        self.nextBefore = nextBefore
    }
}

/// What was decided on one day (the hub's local date) for one box.
public struct DayStats: Codable, Hashable, Sendable {
    /// `YYYY-MM-DD`.
    public let day: String
    public let box: String
    public let auto: Int
    public let word: Int
    public let strong: Int
    public let denied: Int
    public let asked: Int
    public let endedByOwner: Int
    public init(
        day: String, box: String, auto: Int, word: Int, strong: Int, denied: Int, asked: Int, endedByOwner: Int
    ) {
        self.day = day
        self.box = box
        self.auto = auto
        self.word = word
        self.strong = strong
        self.denied = denied
        self.asked = asked
        self.endedByOwner = endedByOwner
    }
}

public struct ActivityStats: Codable, Hashable, Sendable {
    public let days: [DayStats]
    public init(days: [DayStats]) { self.days = days }
}

public struct GrantState: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let pending = GrantState(rawValue: "pending")
    public static let approved = GrantState(rawValue: "approved")
    public static let active = GrantState(rawValue: "active")
    public static let ended = GrantState(rawValue: "ended")
    public static let expired = GrantState(rawValue: "expired")
    public static let denied = GrantState(rawValue: "denied")
    public static let failed = GrantState(rawValue: "failed")
}

public struct HubGrant: Codable, Hashable, Sendable {
    public let box: String
    public let id: String
    public let seq: Int64
    public let state: GrantState
    public let tier: Tier
    public let title: String
    /// The agent's words. `nil` is normal for an automatic grant.
    public let explanation: Explanation?
    public let summary: String
    /// Claimed by the agent.
    public let job: String?
    public let profile: String?
    public let repos: [String]
    public let mode: String
    /// Claimed by the agent.
    public let harness: String?
    public let requester: RequesterRole
    public let parentGrant: String?
    /// Ids of grants made from this one, on the same box.
    public let children: [String]
    public let decidedBy: DecidedBy?
    public let device: String?
    /// `text` is the capability string itself when the hub sends none.
    public let capabilities: [RequestedCapability]
    public let createdAt: UnixMs
    public let issuedAt: UnixMs?
    public let lastUsedAt: UnixMs?
    public let idleExpiresAt: UnixMs?
    public let maxExpiresAt: UnixMs?
    /// A `grant.end` command waits for the box.
    public let ending: Bool
    /// When the box last told the hub about this grant.
    public let reportedAt: UnixMs
    /// What the owner approved a job's request for. `nil` for any other grant.
    public let scope: GrantScope?
    /// What the job said it would run. The agent's words: show them through `AgentCommand`.
    public let command: [String]?
    /// What a partial approval left out; `capabilities`, `repos` and `mode` are then what the grant
    /// has now. Empty when nothing was, `nil` from a box of before contract 1.11.
    public let refused: [RequestedCapability]?
    /// When it was approved or denied, by a person or by policy. `nil` before that, and from a box of
    /// before contract 1.11.
    public let decidedAt: UnixMs?
    public init(
        box: String, id: String, seq: Int64, state: GrantState, tier: Tier, title: String,
        explanation: Explanation?, summary: String, job: String?, profile: String?, repos: [String], mode: String,
        harness: String?, requester: RequesterRole, parentGrant: String?, children: [String], decidedBy: DecidedBy?,
        device: String?, capabilities: [RequestedCapability], createdAt: UnixMs, issuedAt: UnixMs?,
        lastUsedAt: UnixMs?, idleExpiresAt: UnixMs?, maxExpiresAt: UnixMs?, ending: Bool, reportedAt: UnixMs,
        scope: GrantScope? = nil, command: [String]? = nil, refused: [RequestedCapability]? = nil,
        decidedAt: UnixMs? = nil
    ) {
        self.box = box
        self.id = id
        self.seq = seq
        self.state = state
        self.tier = tier
        self.title = title
        self.explanation = explanation
        self.summary = summary
        self.job = job
        self.profile = profile
        self.repos = repos
        self.mode = mode
        self.harness = harness
        self.requester = requester
        self.parentGrant = parentGrant
        self.children = children
        self.decidedBy = decidedBy
        self.device = device
        self.capabilities = capabilities
        self.createdAt = createdAt
        self.issuedAt = issuedAt
        self.lastUsedAt = lastUsedAt
        self.idleExpiresAt = idleExpiresAt
        self.maxExpiresAt = maxExpiresAt
        self.ending = ending
        self.reportedAt = reportedAt
        self.scope = scope
        self.command = command
        self.refused = refused
        self.decidedAt = decidedAt
    }

    public var ref: GrantRef { GrantRef(box: box, id: id) }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        box = try c.decode(String.self, forKey: .box)
        id = try c.decode(String.self, forKey: .id)
        seq = try c.decode(Int64.self, forKey: .seq)
        state = try c.decode(GrantState.self, forKey: .state)
        tier = try c.decode(Tier.self, forKey: .tier)
        title = try c.decode(String.self, forKey: .title)
        explanation = try c.decodeIfPresent(Explanation.self, forKey: .explanation)
        summary = try c.decode(String.self, forKey: .summary)
        job = try c.decodeIfPresent(String.self, forKey: .job)
        profile = try c.decodeIfPresent(String.self, forKey: .profile)
        repos = try c.decode([String].self, forKey: .repos)
        mode = try c.decode(String.self, forKey: .mode)
        harness = try c.decodeIfPresent(String.self, forKey: .harness)
        requester = try c.decode(RequesterRole.self, forKey: .requester)
        parentGrant = try c.decodeIfPresent(String.self, forKey: .parentGrant)
        children = try c.decode([String].self, forKey: .children)
        decidedBy = try c.decodeIfPresent(DecidedBy.self, forKey: .decidedBy)
        device = try c.decodeIfPresent(String.self, forKey: .device)
        capabilities = try c.decode([ReportedCapability].self, forKey: .capabilities).map(\.capability)
        createdAt = try c.decode(UnixMs.self, forKey: .createdAt)
        issuedAt = try c.decodeIfPresent(UnixMs.self, forKey: .issuedAt)
        lastUsedAt = try c.decodeIfPresent(UnixMs.self, forKey: .lastUsedAt)
        idleExpiresAt = try c.decodeIfPresent(UnixMs.self, forKey: .idleExpiresAt)
        maxExpiresAt = try c.decodeIfPresent(UnixMs.self, forKey: .maxExpiresAt)
        ending = try c.decode(Bool.self, forKey: .ending)
        reportedAt = try c.decode(UnixMs.self, forKey: .reportedAt)
        scope = try c.decodeIfPresent(GrantScope.self, forKey: .scope)
        command = try c.decodeIfPresent([String].self, forKey: .command)
        refused = try c.decodeIfPresent([ReportedCapability].self, forKey: .refused)?.map(\.capability)
        decidedAt = try c.decodeIfPresent(UnixMs.self, forKey: .decidedAt)
    }
}

/// A capability in a grant. A request always has `text`, a grant may leave it out (contract 1.6).
/// Then it is the capability string, as for a capability cylinder has no words for.
private struct ReportedCapability: Decodable {
    let capability: RequestedCapability

    private enum CodingKeys: String, CodingKey { case capability, text, verdict, labels, access, severity }

    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let name = try c.decode(String.self, forKey: .capability)
        capability = RequestedCapability(
            capability: name, text: try c.decodeIfPresent(String.self, forKey: .text) ?? name,
            verdict: try c.decode(Tier.self, forKey: .verdict), labels: try c.decode([String].self, forKey: .labels),
            access: try c.decode(Access.self, forKey: .access),
            severity: try c.decode(Severity.self, forKey: .severity))
    }
}

public struct GrantPage: Codable, Hashable, Sendable {
    public let grants: [HubGrant]
    /// All active grants, whatever the filter.
    public let counts: TierCounts
    public let nextBefore: Int64?
    public init(grants: [HubGrant], counts: TierCounts, nextBefore: Int64?) {
        self.grants = grants
        self.counts = counts
        self.nextBefore = nextBefore
    }
}

/// What became of a command. For one about a decision `expired` says that the decision was final before.
public struct CommandState: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let applied = CommandState(rawValue: "applied")
    public static let alreadyEnded = CommandState(rawValue: "already_ended")
    /// The box has not fetched it yet. A `command` event follows.
    public static let queued = CommandState(rawValue: "queued")
    public static let refused = CommandState(rawValue: "refused")
    public static let expired = CommandState(rawValue: "expired")
}

public struct CommandStatus: Codable, Hashable, Sendable {
    public let id: String
    public let state: CommandState
    public let at: UnixMs
    public let message: String?
    public init(id: String, state: CommandState, at: UnixMs, message: String? = nil) {
        self.id = id
        self.state = state
        self.at = at
        self.message = message
    }
}

public struct BoxStatus: Codable, Hashable, Sendable {
    public let name: String
    public let kind: String
    public let enforced: Bool
    public let keyFingerprint: String
    public let lastSeenAt: UnixMs?
    public let pending: Int
    public let activeGrants: Int
    /// The box talked to the hub in the last 3 minutes.
    public let fresh: Bool
    /// Reserved: a summary signed by the box. `nil` in milestone 1.
    public let summary: SignedObject?
    public init(
        name: String, kind: String, enforced: Bool, keyFingerprint: String, lastSeenAt: UnixMs?, pending: Int,
        activeGrants: Int, fresh: Bool, summary: SignedObject? = nil
    ) {
        self.name = name
        self.kind = kind
        self.enforced = enforced
        self.keyFingerprint = keyFingerprint
        self.lastSeenAt = lastSeenAt
        self.pending = pending
        self.activeGrants = activeGrants
        self.fresh = fresh
        self.summary = summary
    }
}

public struct RosterAnswer: Codable, Hashable, Sendable {
    /// Goes through `Verifier.roster`. `boxes` is only a report.
    public let roster: SignedObject
    public let boxes: [BoxStatus]
    public init(roster: SignedObject, boxes: [BoxStatus]) {
        self.roster = roster
        self.boxes = boxes
    }
}

public struct DeviceStatus: Codable, Hashable, Sendable {
    private enum CodingKeys: String, CodingKey {
        case id, name, platform, isSelf = "self", keyFingerprint, presence, tiers, addedAt, lastSeenAt
        case lastDecisionAt
    }

    public let id: String
    public let name: String
    public let platform: DevicePlatform
    /// `self` on the wire: the device that asks.
    public let isSelf: Bool
    public let keyFingerprint: String
    public let presence: DevicePresence
    public let tiers: [Tier]
    public let addedAt: UnixMs
    public let lastSeenAt: UnixMs?
    public let lastDecisionAt: UnixMs?
    public init(
        id: String, name: String, platform: DevicePlatform, isSelf: Bool, keyFingerprint: String,
        presence: DevicePresence, tiers: [Tier], addedAt: UnixMs, lastSeenAt: UnixMs?, lastDecisionAt: UnixMs?
    ) {
        self.id = id
        self.name = name
        self.platform = platform
        self.isSelf = isSelf
        self.keyFingerprint = keyFingerprint
        self.presence = presence
        self.tiers = tiers
        self.addedAt = addedAt
        self.lastSeenAt = lastSeenAt
        self.lastDecisionAt = lastDecisionAt
    }
}

public struct DeviceList: Codable, Hashable, Sendable {
    public let devices: [DeviceStatus]
    public init(devices: [DeviceStatus]) { self.devices = devices }
}

public struct PushTarget: Codable, Hashable, Sendable {
    /// `apns`.
    public let kind: String
    /// Hex.
    public let token: String
    /// The bundle identifier.
    public let topic: String
    /// `production` or `sandbox`.
    public let environment: String
    public init(kind: String = "apns", token: String, topic: String, environment: String) {
        self.kind = kind
        self.token = token
        self.topic = topic
        self.environment = environment
    }
}

// MARK: - Live updates

public struct HubTopic: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let request = HubTopic(rawValue: "request")
    public static let grant = HubTopic(rawValue: "grant")
    public static let activity = HubTopic(rawValue: "activity")
    public static let command = HubTopic(rawValue: "command")
    public static let roster = HubTopic(rawValue: "roster")
    public static let box = HubTopic(rawValue: "box")
}

/// A thin event: something changed, fetch it.
public struct HubChange: Codable, Hashable, Sendable {
    public let seq: Int64
    public let topic: HubTopic
    public let box: String?
    public let id: String?
    public let state: String?
    public init(seq: Int64, topic: HubTopic, box: String? = nil, id: String? = nil, state: String? = nil) {
        self.seq = seq
        self.topic = topic
        self.box = box
        self.id = id
        self.state = state
    }
}

/// What `HubAPI.updates` yields.
public enum HubUpdate: Hashable, Sendable {
    /// The stream is open, also after a reconnect.
    case connected
    /// Each change once and in order of `seq`, across reconnects.
    case change(HubChange)
    /// The hub cannot replay from where we were: reload every list.
    case reset
    /// The stream broke. `retryIn` is the pause before the next try; `nil` when trying again
    /// cannot help (revoked, too old, wrong clock), and the sequence then ends.
    case disconnected(HubError, retryIn: Duration?)
}

// MARK: - The client

public struct RequestQuery: Hashable, Sendable {
    public enum State: String, Sendable { case pending, resolved, all }
    public var state: State
    public var box: String?
    public var includeSigned: Bool
    public var before: Int64?
    public var limit: Int?
    public init(
        state: State = .pending, box: String? = nil, includeSigned: Bool = false, before: Int64? = nil,
        limit: Int? = nil
    ) {
        self.state = state
        self.box = box
        self.includeSigned = includeSigned
        self.before = before
        self.limit = limit
    }
}

public struct ActivityQuery: Hashable, Sendable {
    /// `notable` adds rollups of routine events; `routine` lists every event.
    public var level: ActivityLevel
    public var box: String?
    public var job: String?
    public var profile: String?
    public var from: UnixMs?
    public var to: UnixMs?
    public var before: Int64?
    public var limit: Int?
    public init(
        level: ActivityLevel = .notable, box: String? = nil, job: String? = nil, profile: String? = nil,
        from: UnixMs? = nil, to: UnixMs? = nil, before: Int64? = nil, limit: Int? = nil
    ) {
        self.level = level
        self.box = box
        self.job = job
        self.profile = profile
        self.from = from
        self.to = to
        self.before = before
        self.limit = limit
    }
}

public struct GrantQuery: Hashable, Sendable {
    public enum State: String, Sendable { case active, all }
    public var state: State
    public var box: String?
    public var tier: Tier?
    public var before: Int64?
    public var limit: Int?
    public init(
        state: State = .active, box: String? = nil, tier: Tier? = nil, before: Int64? = nil, limit: Int? = nil
    ) {
        self.state = state
        self.box = box
        self.tier = tier
        self.before = before
        self.limit = limit
    }
}

/// Every app-facing call of `cylinder-hub/1`. Each throws `HubError`, or `KeyError` when the auth
/// key cannot sign. Nothing is retried here except inside `updates`.
public protocol HubAPI: Sendable {
    /// Unsigned: works before pairing and with a wrong clock.
    func info() async throws -> HubInfo

    /// Unsigned. A second claim answers `already_decided`.
    func claim(_ claim: PairingClaim, pairing id: String) async throws -> PairingStatus
    /// Returns early when the state changes, else after `wait` seconds.
    func pairingStatus(_ id: String, waitSeconds: Int) async throws -> PairingStatus

    /// With `since` and `waitSeconds`: returns as soon as something is newer.
    func summary(since: Int64?, waitSeconds: Int?) async throws -> HubSummary
    /// The same long wait as a signed request for a background `URLSession`, which may send it
    /// again until `validUntil` (at most 60 minutes ahead). Needs an `https` endpoint.
    func backgroundSummaryRequest(since: Int64, waitSeconds: Int, validUntil: UnixMs) async throws -> URLRequest

    func requests(_ query: RequestQuery) async throws -> RequestPage
    func request(_ id: String) async throws -> HubRequest
    /// Sends a signed decision. Sending the same object again is safe and gives the same answer.
    func decide(_ id: String, _ decision: SignedObject) async throws -> HubRequest

    func activity(_ query: ActivityQuery) async throws -> ActivityPage
    func activityStats(days: Int, box: String?) async throws -> ActivityStats

    func grants(_ query: GrantQuery) async throws -> GrantPage
    func grant(_ ref: GrantRef) async throws -> HubGrant
    func send(command: SignedObject) async throws -> CommandStatus
    func commandStatus(_ id: String) async throws -> CommandStatus

    /// Follows the event stream until the caller stops, reconnecting with a growing pause and
    /// resuming after `seq`.
    func updates(after seq: Int64?) -> AsyncStream<HubUpdate>

    func roster() async throws -> RosterAnswer
    func devices() async throws -> DeviceList
    /// Unpairs this device on the hub.
    func removeThisDevice() async throws

    /// Only when `info().features.push` is true.
    func setPushTarget(_ target: PushTarget) async throws
    func removePushTarget() async throws
}

/// Who signs the calls.
public struct HubIdentity: Sendable {
    public let deviceID: String
    public let auth: any MessageSigner
    public init(deviceID: String, auth: any MessageSigner) {
        self.deviceID = deviceID
        self.auth = auth
    }
}

public enum HubClients {
    /// The client for one endpoint. `identity` is `nil` only for `info` and `claim`.
    /// `transport` is replaced in tests; `now` is the device clock.
    public static func client(
        endpoint: HubEndpoint, transport: (any HubTransport)? = nil, identity: HubIdentity?,
        now: @escaping @Sendable () -> UnixMs = { UnixMs(Date()) }
    ) -> any HubAPI {
        HubClientsImplementation.client(
            endpoint: endpoint, transport: transport ?? HubTransports.transport(for: endpoint), identity: identity,
            now: now)
    }
}

// MARK: - Why the hub cannot be used

/// Each way of being cut off, told apart because each has its own remedy.
public enum HubProblem: Error, Hashable, Sendable {
    /// The name does not resolve and this device has no tailnet address.
    case tailnetOff
    /// The name resolves and nothing answers: asleep, offline, or off the tailnet.
    case hubMachineSilent
    /// The machine answers, the hub does not.
    case hubNotRunning
    case clockWrong(device: UnixMs, hub: UnixMs?)
    case appTooOld
    /// Removed from the roster: keys go, pairing starts again.
    case deviceRevoked
    case other(String)
}

public enum Reachability {
    /// `hasTailnetAddress`: whether an interface of this device has one (`100.64.0.0/10` or
    /// `fd7a:115c:a1e0::/48`). `nil` for an error that says nothing about reachability, such as
    /// `already_decided`.
    public static func problem(
        for error: HubError, endpoint: HubEndpoint, hasTailnetAddress: Bool, deviceTime: UnixMs
    ) -> HubProblem? {
        ReachabilityImplementation.problem(
            for: error, endpoint: endpoint, hasTailnetAddress: hasTailnetAddress, deviceTime: deviceTime)
    }

    public static func hasTailnetAddress() -> Bool { ReachabilityImplementation.hasTailnetAddress() }
}
