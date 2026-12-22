// Reads the bodies of signed objects, with the limits the box's code sets (`request.rs`,
// `roster.rs`, `decision.rs`, `command.rs`). Nothing here checks a signature.
import Foundation

/// A body that is signed as a whole.
protocol SignedBody {
    static var domain: SigningDomain { get }
    /// `fields` has `v` 1 already.
    init(strict fields: JSONFields) throws(Refusal)
}

extension SignedBody {
    static func parse(_ body: Data) throws(Refusal) -> Self {
        let fields = try JSONFields(try JSONValue.parse(body), "body")
        try checkVersion(fields)
        return try Self(strict: fields)
    }
}

private func checkVersion(_ fields: JSONFields) throws(Refusal) {
    switch try fields.required("v") {
    case .integer(1): return
    case .integer(let version): throw .unsupportedVersion(version)
    case .otherNumber: throw .unsupportedVersion(nil)
    default: throw .malformed("`body.v` is not a number")
    }
}

/// Text cylinder wrote, or a name: one plain line with something in it.
private func readable(_ text: String, _ name: String) throws(Refusal) -> String {
    guard !text.isBlank, text.isPlainLine else { throw .malformed("`\(name)` is blank or not one plain line") }
    return text
}

extension ApprovalRequest: SignedBody {
    static var domain: SigningDomain { .request }

    init(strict fields: JSONFields) throws(Refusal) {
        guard case .string(let kind) = try fields.required("kind") else { throw .malformed("`body.kind` is not text") }
        guard kind.isExactly(RequestKind.grant.rawValue) else { throw .unsupportedKind(kind) }
        try self.init(fields, isKnown: true)
    }

    /// The common fields of a request with a newer kind or version, to show it and deny it. Its
    /// codes may be new too. The text rules and limits hold as for any other.
    static func parseNewer(_ body: Data) throws(Refusal) -> ApprovalRequest {
        try ApprovalRequest(try JSONFields(try JSONValue.parse(body), "body"), isKnown: false)
    }

    private init(_ fields: JSONFields, isKnown: Bool) throws(Refusal) {
        /// The values a known request may have. A newer one may have any.
        func known<Code>(_ codes: [Code]) -> [Code]? { isKnown ? codes : nil }
        let severities = known([Severity.normal, .elevated, .high])

        v = try fields.count("v")
        id = try fields.string("id")
        kind = RequestKind(rawValue: try fields.string("kind"))
        box = try fields.string("box")
        tier = try fields.code("tier", known([.word, .strong]))
        title = try readable(try fields.string("title"), "title")

        let who = try fields.fields("requester")
        var seen: ObservedRequester?
        if who.optional("observed") != nil {
            let observed = try who.fields("observed")
            let via = try observed.string("via")
            guard !isKnown || ["lease", "orchestrator", "env"].contains(where: via.isExactly) else {
                throw .malformed("`requester.observed.via` has an unknown value")
            }
            seen = ObservedRequester(
                uid: try observed.count("uid", upTo: Int64(UInt32.max)), user: try observed.string("user"), via: via)
        }
        requester = Requester(
            role: try who.code("role", known([.orchestrator, .job])), job: try who.optionalString("job"),
            harness: try who.optionalString("harness"), parentGrant: try who.optionalString("parent_grant"),
            observed: seen)

        if isKnown {
            let grant = try fields.fields("subject")
            subject = GrantSubject(
                grant: try grant.string("grant"), profile: try grant.optionalString("profile"),
                repos: try grant.strings("repos"), mode: try grant.string("mode"),
                idleTtlMs: try grant.integer("idle_ttl_ms"), maxTtlMs: try grant.integer("max_ttl_ms"))
        } else {
            subject = nil
        }

        let shown = try fields.fields("prompt")
        var capabilities: [RequestedCapability] = []
        for one in try shown.objects("capabilities") {
            capabilities.append(
                RequestedCapability(
                    capability: try one.string("capability"), text: try readable(try one.string("text"), "text"),
                    verdict: try one.code("verdict", known([.auto, .word, .strong, .deny])),
                    labels: try one.strings("labels"), access: try one.code("access", known([.read, .write, .admin])),
                    severity: try one.code("severity", severities)))
        }
        var risk: [RiskLine] = []
        for line in try shown.objects("risk") {
            risk.append(
                RiskLine(level: try line.code("level", known([.info, .warn, .danger])), text: try line.string("text")))
        }
        let said = try shown.fields("explanation")
        let explanation = Explanation(
            what: try readable(try said.string("what"), "explanation.what"),
            why: try readable(try said.string("why"), "explanation.why"))
        prompt = RequestPrompt(
            severity: try shown.code("severity", severities), capabilities: capabilities, risk: risk,
            explanation: explanation)

        createdAt = try fields.time("created_at")
        expiresAt = try fields.time("expires_at")
        nonce = try fields.string("nonce")
        rosterVersion = try fields.count("roster_version")

        guard explanation.what.unicodeScalars.count <= 160, explanation.why.unicodeScalars.count <= 400 else {
            throw .malformed("the explanation is too long")
        }
        guard id.isID("ar_") else { throw .malformed("`id` is not a request id") }
        guard !box.isEmpty, box.isPlainLine else { throw .malformed("`box` is empty or not one plain line") }
        guard requester.job?.isPlainLine ?? true, requester.harness?.isPlainLine ?? true else {
            throw .malformed("`job` or `harness` is not one plain line")
        }
        guard nonce.isHex(32) else { throw .malformed("`nonce` is not 32 hex characters") }
        guard createdAt.rawValue >= 0, expiresAt > createdAt else {
            throw .malformed("`expires_at` is not after `created_at`")
        }
    }
}

extension Roster: SignedBody {
    static var domain: SigningDomain { .roster }

    /// Refuses every roster in which a key or a name could mean two things. Above all a decide key
    /// must not also be an auth key: `approve` could then be signed without presence.
    init(strict fields: JSONFields) throws(Refusal) {
        func name(_ fields: JSONFields) throws(Refusal) -> String {
            let name = try fields.string("name")
            guard !name.isEmpty, name.isPlainLine else { throw .malformed("a bad name in the roster") }
            return name
        }
        let version = try fields.count("version")
        guard version > 0 else { throw .malformed("roster version 0") }
        let ownerKey = try fields.key("owner_key", .ed25519)
        var keys = [ownerKey]

        var boxes: [RosterBox] = []
        for one in try fields.objects("boxes") {
            let kind = try one.string("kind")
            guard ["macos", "linux"].contains(where: kind.isExactly) else { throw .malformed("unknown box kind") }
            let box = RosterBox(
                name: try name(one), key: try one.key("key", .ed25519), kind: kind, enforced: try one.bool("enforced"))
            boxes.append(box)
            keys.append(box.key)
        }

        var devices: [RosterDevice] = []
        for one in try fields.objects("devices") {
            var tiers: [Tier] = []
            for tier in try one.strings("tiers") {
                guard let known = [Tier.word, .strong].first(where: { $0.rawValue.isExactly(tier) }) else {
                    throw .malformed("unknown tier of a device")
                }
                tiers.append(known)
            }
            let device = RosterDevice(
                id: try one.string("id"), name: try name(one), platform: try one.code("platform", [.ios, .macos]),
                authKey: try one.key("auth_key", .p256), decideKey: try one.key("decide_key", .p256),
                kemKey: try one.optionalKey("kem_key", .p256),
                presence: try one.code("presence", [.biometry, .passcode, .absent]), tiers: tiers,
                addedAt: try one.time("added_at"))
            guard device.authKey.deviceID?.isExactly(device.id) ?? false else {
                throw .malformed("a device id that is not of its auth key")
            }
            devices.append(device)
            keys += [device.authKey, device.decideKey]
        }

        // Names are compared with `==`, so that a lookup by name finds one entry in Swift as well.
        guard Set(keys).count == keys.count, Set(boxes.map(\.name)).count == boxes.count,
            Set(devices.map(\.name)).count == devices.count
        else { throw .malformed("a name or key appears twice") }

        self.init(
            version: version, issuedAt: try fields.time("issued_at"), ownerKey: ownerKey,
            hub: Hub(urls: try (try fields.fields("hub")).strings("urls")), boxes: boxes, devices: devices)
    }
}

extension Decision: SignedBody {
    static var domain: SigningDomain { .decision }

    init(strict fields: JSONFields) throws(Refusal) {
        try fields.refuseUnknown(besides: [
            "v", "request", "request_digest", "box", "decision", "device", "decided_at", "constraints", "note",
        ])
        let verdict: DecisionVerdict = try fields.code("decision", [.approve, .deny])
        var constraints: DecisionConstraints?
        let isConstrained = fields.optional("constraints") != nil
        if isConstrained {
            let limits = try fields.fields("constraints")
            try limits.refuseUnknown(besides: ["max_ttl_ms"])
            if limits.optional("max_ttl_ms") != nil {
                constraints = DecisionConstraints(maxTtlMs: try limits.integer("max_ttl_ms"))
            }
        }
        self.init(
            request: try fields.string("request"),
            requestDigest: RequestDigest(claimed: try fields.string("request_digest")), box: try fields.string("box"),
            decision: verdict, device: try fields.string("device"), decidedAt: try fields.time("decided_at"),
            constraints: constraints, note: try fields.optionalString("note"))
        guard request.isID("ar_") else { throw .malformed("`request` is not a request id") }
        guard note.map(Self.isGoodNote) ?? true else { throw .malformed("`note` is too long or not one plain line") }
        guard verdict == .approve || !isConstrained else { throw .constraints }
    }

    static func isGoodNote(_ note: String) -> Bool {
        note.unicodeScalars.count <= longestNote && note.isPlainLine
    }
}

extension RequestDigest {
    /// A digest somebody else states, to compare with one computed here.
    fileprivate init(claimed text: String) { description = text }
}

extension Command: SignedBody {
    static var domain: SigningDomain { .command }

    init(strict fields: JSONFields) throws(Refusal) {
        let command = try fields.required("command")
        if case .string(let name) = command, !name.isExactly("grant.end") { throw .unsupportedKind(name) }
        try fields.refuseUnknown(besides: [
            "v", "id", "command", "box", "grant", "device", "issued_at", "expires_at",
        ])
        self.init(
            v: 1, id: try fields.string("id"), command: try fields.string("command"), box: try fields.string("box"),
            grant: try fields.string("grant"), device: try fields.string("device"),
            issuedAt: try fields.time("issued_at"), expiresAt: try fields.time("expires_at"))
        guard id.isID("cm_") else { throw .malformed("`id` is not a command id") }
        guard issuedAt.rawValue >= 0, expiresAt > issuedAt,
            expiresAt.rawValue - issuedAt.rawValue <= Self.longestLifeMs
        else { throw .time }
    }
}
