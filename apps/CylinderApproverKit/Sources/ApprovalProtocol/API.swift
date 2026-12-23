// The frozen interface of ApprovalProtocol: the signed objects of `cylinder-approval/1` as the
// contract (version 1.3, change `remote-approval`) defines them. Other modules compile against
// this file: ask the owner of the scaffold step before you change a declaration.
//
// Bodies that only call `…Implementation` are filled in by step 2, in its own files. The short
// ones (encodings, digest, signing bytes) are real already, because the hub client and the fake
// hub need them at the same time.
import CryptoKit
import Foundation

// MARK: - Encodings

/// base64url without padding, the only byte encoding on the wire.
public enum Base64URL {
    public static func encode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    /// `nil` for anything that is not base64url without padding.
    public static func decode(_ text: String) -> Data? {
        guard !text.contains(where: { "+/=".contains($0) }) else { return nil }
        let standard = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        // Foundation ignores spare bits. Encoding again makes sure that each byte string has one text.
        guard let data = Data(base64Encoded: standard + String(repeating: "=", count: (4 - standard.count % 4) % 4)),
            encode(data).utf8.elementsEqual(text.utf8)
        else { return nil }
        return data
    }
}

/// The JSON coders for every contract type. The Swift property `maxTtlMs` is `max_ttl_ms` on the
/// wire; a plain `JSONDecoder` does not decode these types.
///
/// A body that gets signed is encoded once, and those bytes are signed and sent (contract 3).
public enum ContractJSON {
    public static func decoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return decoder
    }

    /// Sorted keys, no escaped slashes, `nil` left out.
    public static func encoder() -> JSONEncoder {
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return encoder
    }
}

/// Unix milliseconds, the contract's only time format.
public struct UnixMs: RawRepresentable, Codable, Hashable, Comparable, Sendable, ExpressibleByIntegerLiteral {
    public let rawValue: Int64
    public init(rawValue: Int64) { self.rawValue = rawValue }
    public init(integerLiteral value: Int64) { rawValue = value }
    public init(_ date: Date) { rawValue = Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    public var date: Date { Date(timeIntervalSince1970: Double(rawValue) / 1000) }
    public static func < (a: UnixMs, b: UnixMs) -> Bool { a.rawValue < b.rawValue }
}

/// A string code that may grow: an unknown value decodes and stays visible instead of failing the
/// whole answer. `switch` over it needs a `default`, and that branch must be the safe one.
public protocol OpenCode: RawRepresentable, Codable, Hashable, Sendable, CustomStringConvertible
where RawValue == String {
    init(rawValue: String)
}

extension OpenCode {
    public var description: String { rawValue }
}

// MARK: - Codes

public struct Tier: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let auto = Tier(rawValue: "auto")
    public static let word = Tier(rawValue: "word")
    public static let strong = Tier(rawValue: "strong")
    public static let deny = Tier(rawValue: "deny")
}

/// What an approval of a job's request covers (contract 1.9).
public struct GrantScope: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    /// One run: the grant ends with it.
    public static let once = GrantScope(rawValue: "once")
    /// Until the job's own grant ends.
    public static let job = GrantScope(rawValue: "job")
}

public struct RequestKind: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    /// The only kind of milestone 1. Every other kind: "update the app to decide this", deny only.
    public static let grant = RequestKind(rawValue: "grant")
}

public struct Severity: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let normal = Severity(rawValue: "normal")
    public static let elevated = Severity(rawValue: "elevated")
    public static let high = Severity(rawValue: "high")
}

public struct Access: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let read = Access(rawValue: "read")
    public static let write = Access(rawValue: "write")
    public static let admin = Access(rawValue: "admin")
}

public struct RiskLevel: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let info = RiskLevel(rawValue: "info")
    public static let warn = RiskLevel(rawValue: "warn")
    public static let danger = RiskLevel(rawValue: "danger")
}

public struct RequesterRole: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let orchestrator = RequesterRole(rawValue: "orchestrator")
    public static let job = RequesterRole(rawValue: "job")
}

/// What a device declares its decide key needs.
public struct DevicePresence: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let biometry = DevicePresence(rawValue: "biometry")
    public static let passcode = DevicePresence(rawValue: "passcode")
    /// `none` on the wire: software keys of a debug build only. Not called `none`, which would mean
    /// `nil` wherever the value is optional.
    public static let absent = DevicePresence(rawValue: "none")
}

public struct DevicePlatform: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let ios = DevicePlatform(rawValue: "ios")
    public static let macos = DevicePlatform(rawValue: "macos")

    public static var current: DevicePlatform {
        #if os(macOS)
        .macos
        #else
        .ios
        #endif
    }
}

public struct DecisionVerdict: OpenCode {
    public let rawValue: String
    public init(rawValue: String) { self.rawValue = rawValue }
    public static let approve = DecisionVerdict(rawValue: "approve")
    public static let deny = DecisionVerdict(rawValue: "deny")
}

/// Grant ids are unique per box only, so a grant is always named with its box.
public struct GrantRef: Codable, Hashable, Sendable {
    public let box: String
    public let id: String
    public init(box: String, id: String) {
        self.box = box
        self.id = id
    }
}

// MARK: - Keys and signatures

/// A public key string: `p256:<X9.63 point>` or `ed25519:<32 bytes>`, base64url.
///
/// Holds the string as it came. A malformed key decodes, and then verifies nothing.
public struct PublicKey: Codable, Hashable, Sendable, CustomStringConvertible {
    public enum Algorithm: String, Sendable { case p256, ed25519 }

    public let description: String
    public init(_ text: String) { description = text }
    public init(_ key: P256.Signing.PublicKey) { self.init(.p256, key.x963Representation) }
    public init(_ key: P256.KeyAgreement.PublicKey) { self.init(.p256, key.x963Representation) }
    public init(_ key: Curve25519.Signing.PublicKey) { self.init(.ed25519, key.rawRepresentation) }

    private init(_ algorithm: Algorithm, _ raw: Data) {
        description = "\(algorithm.rawValue):\(Base64URL.encode(raw))"
    }

    public init(from decoder: any Decoder) throws {
        description = try decoder.singleValueContainer().decode(String.self)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(description)
    }

    public var algorithm: Algorithm? {
        description.split(separator: ":", maxSplits: 1).first.flatMap { Algorithm(rawValue: String($0)) }
    }

    /// The raw key bytes, `nil` when the string is malformed or has the wrong length.
    public var rawBytes: Data? {
        let parts = description.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        guard let algorithm, parts.count == 2, let raw = Base64URL.decode(String(parts[1])),
            raw.count == (algorithm == .p256 ? 65 : 32)
        else { return nil }
        return raw
    }

    /// The first 16 hex characters of SHA-256 of the raw key, as in links and hub answers.
    public var fingerprint: String? {
        rawBytes.map { String(Hex.encode(Data(SHA256.hash(data: $0))).prefix(16)) }
    }

    /// `dv_…` when this is a device's auth key.
    public var deviceID: String? { fingerprint.map { "dv_" + $0 } }

    /// Whether `signature` over `message` verifies under this key. P-256: raw `r || s`, both
    /// forms of `s` accepted.
    public func verifies(_ signature: Data, over message: Data) -> Bool {
        strictlyVerifies(signature, over: message)
    }
}

public enum Hex {
    public static func encode(_ data: Data) -> String { data.map { String(format: "%02x", $0) }.joined() }
}

/// A fingerprint as people read it: groups of four.
public enum Fingerprint {
    public static func grouped(_ fingerprint: String) -> String {
        stride(from: 0, to: fingerprint.count, by: 4).map { start in
            String(fingerprint.dropFirst(start).prefix(4))
        }.joined(separator: " ")
    }
}

/// Something that signs: a Secure Enclave key, a software key, a test owner or box key.
///
/// `sign` gets the complete message (domain included) and returns the raw 64 bytes. A decide key
/// shows its presence prompt inside `sign`, once per call.
public protocol MessageSigner: Sendable {
    var publicKey: PublicKey { get }
    func sign(_ message: Data) async throws -> Data
}

/// The signature domains of contract section 3.
public enum SigningDomain: String, Sendable, CaseIterable {
    case request = "cylinder-approval-request/1"
    case decision = "cylinder-approval-decision/1"
    case command = "cylinder-approval-command/1"
    case roster = "cylinder-roster/1"
    case pairingClaim = "cylinder-pair/1"
    case apiCall = "cylinder-hub-auth/1"
    /// Reserved in the contract, not sent in milestone 1.
    case boxSummary = "cylinder-approval-summary/1"

    /// `UTF8(domain) || 0x0A || body`.
    public func message(for body: Data) -> Data { Data(rawValue.utf8) + [0x0A] + body }
}

/// A signed object exactly as it travels. The fields stay text, so one malformed object in a list
/// is one unverified object, not an unreadable list.
public struct SignedObject: Codable, Hashable, Sendable {
    public let bodyB64: String
    public let sig: String
    /// Who claims to have signed. Compare it with the key you expect; it proves nothing alone.
    public let key: PublicKey

    public init(bodyB64: String, sig: String, key: PublicKey) {
        self.bodyB64 = bodyB64
        self.sig = sig
        self.key = key
    }

    /// Signs `body` as it is. The same bytes go on the wire.
    public static func sign(_ body: Data, as domain: SigningDomain, with signer: any MessageSigner) async throws
        -> SignedObject
    {
        let signature = try await signer.sign(domain.message(for: body))
        return SignedObject(bodyB64: Base64URL.encode(body), sig: Base64URL.encode(signature), key: signer.publicKey)
    }

    /// The exact signed bytes: what gets parsed, shown and digested.
    public var body: Data? { Base64URL.decode(bodyB64) }

    /// True when `key` is `expected` and the signature verifies under it.
    public func isSigned(by expected: PublicKey, as domain: SigningDomain) -> Bool {
        guard key == expected, let body, let signature = Base64URL.decode(sig) else { return false }
        return expected.verifies(signature, over: domain.message(for: body))
    }
}

/// `sha256:<64 hex>` over the decoded request body, without a domain prefix.
public struct RequestDigest: Codable, Hashable, Sendable, CustomStringConvertible {
    public let description: String
    public init(ofBody body: Data) { description = "sha256:" + Hex.encode(Data(SHA256.hash(data: body))) }

    public init(from decoder: any Decoder) throws {
        description = try decoder.singleValueContainer().decode(String.self)
    }

    public func encode(to encoder: any Encoder) throws {
        var container = encoder.singleValueContainer()
        try container.encode(description)
    }
}

// MARK: - Request (contract 4.1)

/// Text an agent wrote: one line, plain, inert. Show it with `Text(verbatim:)`, marked as the
/// agent's words, and never styled like cylinder's own text.
public struct AgentText: Hashable, Sendable, CustomStringConvertible {
    /// Safe to display: line breaks, control and direction characters are spaces or gone.
    public let description: String
    public init(_ raw: String) { description = AgentTextImplementation.display(raw) }
}

/// The agent's own words on what it wants to do and why it needs this access. In every request.
public struct Explanation: Codable, Hashable, Sendable {
    /// At most 160 characters.
    public let what: String
    /// At most 400 characters.
    public let why: String
    public init(what: String, why: String) {
        self.what = what
        self.why = why
    }
}

/// What the box itself saw of the caller. Written by the box, not by the agent.
public struct ObservedRequester: Codable, Hashable, Sendable {
    public let uid: Int?
    public let user: String?
    /// `lease`, `orchestrator` or `env` (only claimed by the caller).
    public let via: String?
    public init(uid: Int?, user: String?, via: String?) {
        self.uid = uid
        self.user = user
        self.via = via
    }
}

public struct Requester: Codable, Hashable, Sendable {
    public let role: RequesterRole
    /// Claimed by the agent.
    public let job: String?
    /// Claimed by the agent.
    public let harness: String?
    /// Set when a job asks for more than it has.
    public let parentGrant: String?
    /// Present in the signed body only; the hub's list rows do not carry it.
    public let observed: ObservedRequester?
    public init(
        role: RequesterRole, job: String?, harness: String?, parentGrant: String?, observed: ObservedRequester? = nil
    ) {
        self.role = role
        self.job = job
        self.harness = harness
        self.parentGrant = parentGrant
        self.observed = observed
    }
}

/// `subject` of a request of kind `grant`.
public struct GrantSubject: Codable, Hashable, Sendable {
    public let grant: String
    public let profile: String?
    public let repos: [String]
    public let mode: String
    public let idleTtlMs: Int64
    /// For a job's request already cut to what is left of its own grant.
    public let maxTtlMs: Int64
    /// The program and arguments a job says it needs the access for. The agent's words, which nobody
    /// checks: show them through `AgentCommand`.
    public let command: [String]?
    /// The scopes a decision may pick, only on a job's request. Ignore those you do not know.
    public let scopes: [GrantScope]?
    /// The longest life of the grant with the scope `once`. Present with `scopes`.
    public let onceTtlMs: Int64?
    /// Set when a decision may allow only some of the capabilities (contract 1.11). Ask
    /// `ApprovalRequest.partialChoice` what can be picked.
    public let partial: PartialOffer?
    public init(
        grant: String, profile: String?, repos: [String], mode: String, idleTtlMs: Int64, maxTtlMs: Int64,
        command: [String]? = nil, scopes: [GrantScope]? = nil, onceTtlMs: Int64? = nil,
        partial: PartialOffer? = nil
    ) {
        self.grant = grant
        self.profile = profile
        self.repos = repos
        self.mode = mode
        self.idleTtlMs = idleTtlMs
        self.maxTtlMs = maxTtlMs
        self.command = command
        self.scopes = scopes
        self.onceTtlMs = onceTtlMs
        self.partial = partial
    }

    /// Whether a decision may name `scope`.
    public func offers(_ scope: GrantScope) -> Bool {
        scopes?.contains { $0.rawValue.isExactly(scope.rawValue) } ?? false
    }
}

/// One capability, in requests and in grants.
public struct RequestedCapability: Codable, Hashable, Sendable {
    /// The canonical string, for example `github:acme/lib#contents=write`.
    public let capability: String
    /// The same in plain words, written by cylinder. The capability string itself when cylinder
    /// has no words for it. For a capability of an installed plugin the plugin's words, behind
    /// `Plugin <name>: `, which cylinder writes and a request is refused without.
    public let text: String
    public let verdict: Tier
    /// The owner's own words. Show them, do not interpret them.
    public let labels: [String]
    public let access: Access
    public let severity: Severity
    public init(
        capability: String, text: String, verdict: Tier, labels: [String], access: Access, severity: Severity
    ) {
        self.capability = capability
        self.text = text
        self.verdict = verdict
        self.labels = labels
        self.access = access
        self.severity = severity
    }
}

public struct RiskLine: Codable, Hashable, Sendable {
    public let level: RiskLevel
    public let text: String
    public init(level: RiskLevel, text: String) {
        self.level = level
        self.text = text
    }
}

public struct RequestPrompt: Codable, Hashable, Sendable {
    public let severity: Severity
    public let capabilities: [RequestedCapability]
    public let risk: [RiskLine]
    public let explanation: Explanation
    public init(
        severity: Severity, capabilities: [RequestedCapability], risk: [RiskLine], explanation: Explanation
    ) {
        self.severity = severity
        self.capabilities = capabilities
        self.risk = risk
        self.explanation = explanation
    }
}

/// The parsed body of a request. For display use `CheckedRequest`, which keeps the bytes and says
/// whether they verified.
public struct ApprovalRequest: Codable, Hashable, Sendable {
    public static let version = 1

    public let v: Int
    public let id: String
    public let kind: RequestKind
    public let box: String
    public let tier: Tier
    /// Written by cylinder.
    public let title: String
    public let requester: Requester
    /// `nil` for a kind this app does not know; the raw body still has it.
    public let subject: GrantSubject?
    public let prompt: RequestPrompt
    public let createdAt: UnixMs
    public let expiresAt: UnixMs
    public let nonce: String
    public let rosterVersion: Int
    /// How long the box holds a device's decision before it counts (contract 1.14). `nil`: the box
    /// applies it at once.
    public let holdMs: Int64?

    public init(
        id: String, box: String, tier: Tier, title: String, requester: Requester, subject: GrantSubject,
        prompt: RequestPrompt, createdAt: UnixMs, expiresAt: UnixMs, nonce: String, rosterVersion: Int,
        holdMs: Int64? = nil
    ) {
        v = Self.version
        kind = .grant
        self.id = id
        self.box = box
        self.tier = tier
        self.title = title
        self.requester = requester
        self.subject = subject
        self.prompt = prompt
        self.createdAt = createdAt
        self.expiresAt = expiresAt
        self.nonce = nonce
        self.rosterVersion = rosterVersion
        self.holdMs = holdMs
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        v = try c.decode(Int.self, forKey: .v)
        id = try c.decode(String.self, forKey: .id)
        kind = try c.decode(RequestKind.self, forKey: .kind)
        box = try c.decode(String.self, forKey: .box)
        tier = try c.decode(Tier.self, forKey: .tier)
        title = try c.decode(String.self, forKey: .title)
        requester = try c.decode(Requester.self, forKey: .requester)
        // Each kind has its own subject. Only `grant` has a layout here.
        subject = kind == .grant ? try c.decode(GrantSubject.self, forKey: .subject) : nil
        prompt = try c.decode(RequestPrompt.self, forKey: .prompt)
        createdAt = try c.decode(UnixMs.self, forKey: .createdAt)
        expiresAt = try c.decode(UnixMs.self, forKey: .expiresAt)
        nonce = try c.decode(String.self, forKey: .nonce)
        rosterVersion = try c.decode(Int.self, forKey: .rosterVersion)
        holdMs = try c.decodeIfPresent(Int64.self, forKey: .holdMs)
    }

    /// What `holdMs` may be.
    public static let holdRange: ClosedRange<Int64> = 1000...30_000

    /// The only rule for "dangerous", from signed fields (spec `approver-requests`).
    public var isDangerous: Bool { tier == .strong || prompt.severity == .high }
}

// MARK: - Roster (contract 4.4)

public struct RosterBox: Codable, Hashable, Sendable {
    public let name: String
    public let key: PublicKey
    /// `macos` or `linux`.
    public let kind: String
    /// `false`: agents on that box could act without an approval. Show it as advisory.
    public let enforced: Bool
    public init(name: String, key: PublicKey, kind: String, enforced: Bool) {
        self.name = name
        self.key = key
        self.kind = kind
        self.enforced = enforced
    }
}

public struct RosterDevice: Codable, Hashable, Sendable {
    public let id: String
    public let name: String
    public let platform: DevicePlatform
    public let authKey: PublicKey
    public let decideKey: PublicKey
    public let kemKey: PublicKey?
    public let presence: DevicePresence
    public let tiers: [Tier]
    public let addedAt: UnixMs
    public init(
        id: String, name: String, platform: DevicePlatform, authKey: PublicKey, decideKey: PublicKey,
        kemKey: PublicKey?, presence: DevicePresence, tiers: [Tier], addedAt: UnixMs
    ) {
        self.id = id
        self.name = name
        self.platform = platform
        self.authKey = authKey
        self.decideKey = decideKey
        self.kemKey = kemKey
        self.presence = presence
        self.tiers = tiers
        self.addedAt = addedAt
    }
}

public struct Roster: Codable, Hashable, Sendable {
    public struct Hub: Codable, Hashable, Sendable {
        public let urls: [String]
        public init(urls: [String]) { self.urls = urls }
    }

    public static let supportedVersion = 1

    public let v: Int
    public let version: Int
    public let issuedAt: UnixMs
    public let ownerKey: PublicKey
    public let hub: Hub
    public let boxes: [RosterBox]
    public let devices: [RosterDevice]
    public init(
        version: Int, issuedAt: UnixMs, ownerKey: PublicKey, hub: Hub, boxes: [RosterBox], devices: [RosterDevice]
    ) {
        v = Self.supportedVersion
        self.version = version
        self.issuedAt = issuedAt
        self.ownerKey = ownerKey
        self.hub = hub
        self.boxes = boxes
        self.devices = devices
    }

    public func box(named name: String) -> RosterBox? { boxes.first { $0.name == name } }
    public func device(id: String) -> RosterDevice? { devices.first { $0.id == id } }
}

// MARK: - Verification

/// A roster whose signature verified under the pinned owner key. Only `Verifier` makes one, so
/// code that takes a `VerifiedRoster` cannot be handed an unchecked one.
public struct VerifiedRoster: Hashable, Sendable {
    public let signed: SignedObject
    public let roster: Roster
    init(signed: SignedObject, roster: Roster) {
        self.signed = signed
        self.roster = roster
    }
}

public enum RosterRefusal: Error, Hashable, Sendable {
    /// Not signed by the pinned owner key.
    case notTheOwner
    /// Correctly signed, but not newer than the one held. Keep the held one.
    case notNewer(held: Int, offered: Int)
    case unknownVersion(Int)
    case unreadable
}

/// Which check a request failed. The screen names it.
public enum VerificationFailure: Hashable, Sendable {
    /// The body is not base64url or not a request this app can parse.
    case unreadable
    /// The roster lists no box of that name.
    case unknownBox(String)
    /// Signed with another key than the roster lists for the box.
    case wrongKey(box: String)
    case badSignature
    /// The signed body is another request than the one that was asked for.
    case otherRequest(expected: String, signed: String)
}

public enum RequestTrust: Hashable, Sendable {
    /// Signed by the key the roster lists for its box.
    case verified(box: RosterBox)
    case unverified(VerificationFailure)
}

/// A request after the checks: what a decision screen is built from. Only `Verifier` makes one.
public struct CheckedRequest: Hashable, Sendable {
    public let signed: SignedObject
    /// The exact signed bytes, for the raw view. Empty when they could not be decoded.
    public let body: Data
    /// Computed here from `body`, never taken from the hub.
    public let digest: RequestDigest
    /// `nil` when the body could not be parsed.
    public let request: ApprovalRequest?
    public let trust: RequestTrust

    init(signed: SignedObject, body: Data, request: ApprovalRequest?, trust: RequestTrust) {
        self.signed = signed
        self.body = body
        digest = RequestDigest(ofBody: body)
        self.request = request
        self.trust = trust
    }

    /// `false` for an unknown `kind` or `v`: "update the app to decide this", deny only.
    public var isSupported: Bool {
        guard let request else { return false }
        return request.v == ApprovalRequest.version && request.kind == .grant
            && (request.tier == .word || request.tier == .strong)
    }

    /// Whether this app may offer approve at all. The device's tiers are a separate question.
    public var isApprovable: Bool {
        if case .verified = trust { isSupported } else { false }
    }
}

/// The checks of contract section 2, rule 2.
public enum Verifier {
    /// Accepts a roster signed by `owner` with a version above `heldVersion`. Pass `nil` at
    /// pairing and when loading the stored roster again.
    public static func roster(
        _ signed: SignedObject, pinnedOwner owner: PublicKey, heldVersion: Int?
    ) throws(RosterRefusal) -> VerifiedRoster {
        try VerifierImplementation.roster(signed, owner: owner, heldVersion: heldVersion)
    }

    /// Never throws: a request that fails a check comes back unverified, so it can be shown as
    /// such and denied. `expectedID` is the id the caller asked the hub for.
    public static func request(
        _ signed: SignedObject, expectedID: String, roster: VerifiedRoster
    ) -> CheckedRequest {
        VerifierImplementation.request(signed, expectedID: expectedID, roster: roster)
    }
}

// MARK: - Decision and command (contract 4.2, 4.3)

public struct DecisionConstraints: Codable, Hashable, Sendable {
    public static let shortestMaxTtlMs: Int64 = 300_000
    public let maxTtlMs: Int64?
    /// One of the scopes the request offers. A decision without one on such a request counts as
    /// `once`.
    public let scope: GrantScope?
    /// The capabilities that are allowed, exact strings of the request; the others are refused.
    /// `nil`: all of them.
    public let capabilities: [String]?
    public init(maxTtlMs: Int64? = nil, scope: GrantScope? = nil, capabilities: [String]? = nil) {
        self.maxTtlMs = maxTtlMs
        self.scope = scope
        self.capabilities = capabilities
    }
}

public enum DecisionRefusal: Error, Hashable, Sendable {
    /// Unverified, or a kind or version this app does not know.
    case notApprovable
    /// Outside 300000 ms to the request's own maximum.
    case maxTtlOutOfRange
    /// The signed request does not offer this scope.
    case scopeNotOffered
    /// The signed request does not take this list of capabilities.
    case capabilitiesNotOffered
    /// Longer than 200 characters or more than one line.
    case badNote
}

/// The body of a decision. `approve` can only be built from a checked request.
public struct Decision: Codable, Hashable, Sendable {
    public static let longestNote = 200

    public let v: Int
    public let request: String
    public let requestDigest: RequestDigest
    public let box: String
    public let decision: DecisionVerdict
    /// A device id, or `owner` for a decision signed by the owner key.
    public let device: String
    public let decidedAt: UnixMs
    public let constraints: DecisionConstraints?
    public let note: String?

    init(
        request: String, requestDigest: RequestDigest, box: String, decision: DecisionVerdict, device: String,
        decidedAt: UnixMs, constraints: DecisionConstraints?, note: String?
    ) {
        v = 1
        self.request = request
        self.requestDigest = requestDigest
        self.box = box
        self.decision = decision
        self.device = device
        self.decidedAt = decidedAt
        self.constraints = constraints
        self.note = note
    }

    public static func approve(
        _ checked: CheckedRequest, device: String, at time: UnixMs, constraints: DecisionConstraints? = nil,
        note: String? = nil
    ) throws(DecisionRefusal) -> Decision {
        try DecisionImplementation.approve(checked, device: device, at: time, constraints: constraints, note: note)
    }

    /// `requestID` and `box` are used only when the body could not be parsed.
    public static func deny(
        _ checked: CheckedRequest, requestID: String, box: String, device: String, at time: UnixMs,
        note: String? = nil
    ) throws(DecisionRefusal) -> Decision {
        try DecisionImplementation.deny(
            checked, requestID: requestID, box: box, device: device, at: time, note: note)
    }

    /// Encodes once and signs. `approve` needs the decide key, `deny` takes the auth key. Keep the
    /// result: a retry sends the same object.
    public func signed(with signer: any MessageSigner) async throws -> SignedObject {
        try await SignedObject.sign(ContractJSON.encoder().encode(self), as: .decision, with: signer)
    }
}

/// One decision among all: the request it answers and the digest of its signed body. A command that
/// names it can never hit an answer that was given after it.
public struct DecisionRef: Hashable, Sendable {
    public let box: String
    public let request: String
    /// `sha256:` and the hex of the SHA-256 of the decision's body bytes.
    public let digest: String
    public init(box: String, request: String, digest: String) {
        self.box = box
        self.request = request
        self.digest = digest
    }

    public static func digest(ofBody body: Data) -> String { "sha256:" + Hex.encode(Data(SHA256.hash(data: body))) }
}

/// The body of a command. Which of `grant`, `request`, `decision` and `holdMs` it has depends on what
/// it does; a box refuses one too many as well as one too few.
public struct Command: Codable, Hashable, Sendable {
    public static let longestLifeMs: Int64 = 24 * 3_600_000

    /// Ends a grant and every grant made from it.
    public static let endsGrant = "grant.end"
    /// Takes a decision back that its box still holds (contract 1.14).
    public static let takesBack = "decision.undo"
    /// Keeps a held denial longer (contract 1.14).
    public static let holdsLonger = "decision.hold"

    public let v: Int
    /// `cm_…`, made by the device. A box applies a command once.
    public let id: String
    public let command: String
    public let box: String
    public let grant: String?
    public let request: String?
    public let decision: String?
    public let holdMs: Int64?
    public let device: String
    public let issuedAt: UnixMs
    public let expiresAt: UnixMs

    /// What it is about, for a command about a decision.
    public var about: DecisionRef? {
        guard let request, let decision else { return nil }
        return DecisionRef(box: box, request: request, digest: decision)
    }

    public static func endGrant(_ grant: GrantRef, device: String, at time: UnixMs, expiresAt: UnixMs) -> Command {
        Command(
            v: 1, id: newID(), command: endsGrant, box: grant.box, grant: grant.id, request: nil, decision: nil,
            holdMs: nil, device: device, issuedAt: time, expiresAt: expiresAt)
    }

    /// It lives as long as a command may. It can only hit the one decision it names, and a box that was
    /// away gets the decision and this in one call.
    public static func takeBack(_ decision: DecisionRef, device: String, at time: UnixMs) -> Command {
        Command(
            v: 1, id: newID(), command: takesBack, box: decision.box, grant: nil, request: decision.request,
            decision: decision.digest, holdMs: nil, device: device, issuedAt: time,
            expiresAt: UnixMs(rawValue: time.rawValue + longestLifeMs))
    }

    /// `duration` counts from the moment the box took the denial: 1 second to 2 minutes.
    public static func hold(_ denial: DecisionRef, for duration: Duration, device: String, at time: UnixMs) -> Command {
        let ms = duration.components.seconds * 1000 + duration.components.attoseconds / 1_000_000_000_000_000
        return Command(
            v: 1, id: newID(), command: holdsLonger, box: denial.box, grant: nil, request: denial.request,
            decision: denial.digest, holdMs: min(max(ms, holdRange.lowerBound), holdRange.upperBound), device: device,
            issuedAt: time, expiresAt: UnixMs(rawValue: time.rawValue + 600_000))
    }

    static let holdRange: ClosedRange<Int64> = 1000...120_000

    private static func newID() -> String {
        "cm_" + UUID().uuidString.lowercased().replacingOccurrences(of: "-", with: "")
    }

    /// Signed with the auth key.
    public func signed(with signer: any MessageSigner) async throws -> SignedObject {
        try await SignedObject.sign(ContractJSON.encoder().encode(self), as: .command, with: signer)
    }
}

// MARK: - Pairing (contract 5.3)

public enum PairingOfferError: Error, Hashable, Sendable {
    /// Not a `cylinder-approver://pair` link.
    case notAPairingLink
    case unknownVersion(String)
    /// The named parameter is missing, repeated or malformed.
    case badParameter(String)
}

/// A pairing link. It is only a proposal: any program can open one.
public struct PairingOffer: Hashable, Sendable {
    public let id: String
    public let secret: Data
    /// 16 hex characters. The owner key that comes back must have this fingerprint.
    public let ownerFingerprint: String
    public let expiresAt: UnixMs
    /// The base address as written in the link, opaque here. `HubEndpoint` parses it.
    public let hub: String

    public init(id: String, secret: Data, ownerFingerprint: String, expiresAt: UnixMs, hub: String) {
        self.id = id
        self.secret = secret
        self.ownerFingerprint = ownerFingerprint
        self.expiresAt = expiresAt
        self.hub = hub
    }

    /// Checks the form only. An expired offer parses; look at `isExpired`.
    public static func parse(_ link: String) throws(PairingOfferError) -> PairingOffer {
        try PairingOfferImplementation.parse(link)
    }

    /// The link and QR code text. The fake hub prints it.
    public var link: String {
        var allowed = CharacterSet.alphanumerics
        allowed.insert(charactersIn: "-._~")
        let hub = hub.addingPercentEncoding(withAllowedCharacters: allowed) ?? hub
        return "cylinder-approver://pair?v=1&id=\(id)&secret=\(Base64URL.encode(secret))"
            + "&owner=\(ownerFingerprint)&exp=\(expiresAt.rawValue)&hub=\(hub)"
    }

    public func isExpired(at time: UnixMs) -> Bool { time >= expiresAt }
}

/// The public halves of a device's three keys.
public struct DevicePublicKeys: Codable, Hashable, Sendable {
    public let auth: PublicKey
    public let decide: PublicKey
    /// Unused in milestone 1, registered so a later relay needs no new pairing.
    public let kem: PublicKey?
    public init(auth: PublicKey, decide: PublicKey, kem: PublicKey?) {
        self.auth = auth
        self.decide = decide
        self.kem = kem
    }
}

/// The body of `POST /v1/pair/{id}/claim`.
public struct PairingClaim: Codable, Hashable, Sendable {
    public static let longestName = 40

    public let v: Int
    public let name: String
    public let platform: DevicePlatform
    public let model: String
    public let authKey: PublicKey
    public let decideKey: PublicKey
    public let kemKey: PublicKey?
    public let presence: DevicePresence
    public let mac: String
    public let authSig: String
    public let decideSig: String

    /// Signs with the auth key and then, with one presence prompt, the decide key.
    public static func make(
        offer: PairingOffer, name: String, platform: DevicePlatform, model: String, kem: PublicKey?,
        presence: DevicePresence, auth: any MessageSigner, decide: any MessageSigner
    ) async throws -> PairingClaim {
        let keys = DevicePublicKeys(auth: auth.publicKey, decide: decide.publicKey, kem: kem)
        try checkForm(pairing: offer.id, name: name, model: model, keys: keys)
        let bytes = claimBytes(id: offer.id, keys: keys, presence: presence, platform: platform, name: name)
        let message = SigningDomain.pairingClaim.message(for: bytes)
        let mac = HMAC<SHA256>.authenticationCode(for: bytes, using: SymmetricKey(data: offer.secret))
        return PairingClaim(
            v: 1, name: name, platform: platform, model: model, authKey: auth.publicKey,
            decideKey: decide.publicKey, kemKey: kem, presence: presence, mac: Base64URL.encode(Data(mac)),
            authSig: Base64URL.encode(try await auth.sign(message)),
            decideSig: Base64URL.encode(try await decide.sign(message)))
    }

    /// The bytes the MAC and both signatures cover.
    public static func claimBytes(
        id: String, keys: DevicePublicKeys, presence: DevicePresence, platform: DevicePlatform, name: String
    ) -> Data {
        Data(
            [
                id, keys.auth.description, keys.decide.description, keys.kem?.description ?? "",
                presence.rawValue, platform.rawValue, name,
            ].joined(separator: "\n").utf8)
    }

    /// The hub's side of the check, for the fake hub: the MAC and both signatures.
    public func isValid(forPairing id: String, secret: Data) -> Bool {
        let bytes = Self.claimBytes(
            id: id, keys: DevicePublicKeys(auth: authKey, decide: decideKey, kem: kemKey), presence: presence,
            platform: platform, name: name)
        let message = SigningDomain.pairingClaim.message(for: bytes)
        guard let mac = Base64URL.decode(mac), let auth = Base64URL.decode(authSig),
            let decide = Base64URL.decode(decideSig)
        else { return false }
        return HMAC<SHA256>.isValidAuthenticationCode(
            mac, authenticating: bytes, using: SymmetricKey(data: secret))
            && authKey.verifies(auth, over: message) && decideKey.verifies(decide, over: message)
    }
}

/// The six words both sides compare, computed from the device's own public keys.
public enum KeyCheckWords {
    public static func words(for keys: DevicePublicKeys) throws -> [String] {
        try KeyCheckWordsImplementation.words(for: keys)
    }
}

// MARK: - Signed API calls (contract 5.1)

/// The headers of a signed call.
public struct AuthHeaders: Hashable, Sendable {
    public let device: String
    public let time: UnixMs
    public let nonce: String
    /// Only for `GET /v1/summary`, at most 60 minutes after `time`.
    public let validUntil: UnixMs?
    public let signature: String
    public init(device: String, time: UnixMs, nonce: String, validUntil: UnixMs?, signature: String) {
        self.device = device
        self.time = time
        self.nonce = nonce
        self.validUntil = validUntil
        self.signature = signature
    }

    /// Header names and values as they go on the wire.
    public var fields: [String: String] {
        var fields = [
            "Cy-Device": device, "Cy-Time": String(time.rawValue), "Cy-Nonce": nonce, "Cy-Signature": signature,
        ]
        if let validUntil { fields["Cy-Valid-Until"] = String(validUntil.rawValue) }
        return fields
    }

    /// The bytes `Cy-Signature` covers. `path` is path and query exactly as sent, from `/v1`.
    public static func signedBytes(
        method: String, path: String, time: UnixMs, nonce: String, validUntil: UnixMs?, body: Data
    ) -> Data {
        SigningDomain.apiCall.message(
            for: Data(
                [
                    method, path, String(time.rawValue), nonce, validUntil.map { String($0.rawValue) } ?? "",
                    Hex.encode(Data(SHA256.hash(data: body))),
                ].joined(separator: "\n").utf8))
    }

    /// Signs one call with the auth key and a fresh nonce.
    public static func sign(
        method: String, path: String, body: Data, device: String, at time: UnixMs, validUntil: UnixMs? = nil,
        with auth: any MessageSigner
    ) async throws -> AuthHeaders {
        let nonce = Base64URL.encode(SymmetricKey(size: .bits128).withUnsafeBytes { Data($0) })
        let bytes = signedBytes(
            method: method, path: path, time: time, nonce: nonce, validUntil: validUntil, body: body)
        return AuthHeaders(
            device: device, time: time, nonce: nonce, validUntil: validUntil,
            signature: Base64URL.encode(try await auth.sign(bytes)))
    }
}

/// Thrown by the parts of a module that its step has not written yet.
public struct NotBuiltYet: Error, Hashable, Sendable, CustomStringConvertible {
    public let what: String
    public init(_ what: String) { self.what = what }
    public var description: String { "not built yet: \(what)" }
}
