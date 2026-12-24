// Reads the bodies of signed objects, with the limits the box's code sets (`request.rs`,
// `roster.rs`, `decision.rs`, `command.rs`). Nothing here checks a signature.
import Foundation

/// A body that is signed as a whole.
protocol SignedBody {
    static var domain: SigningDomain { get }
    /// Refuses a kind this version does not know, before anything else is read.
    static func checkKind(_ fields: JSONFields) throws(Refusal)
    /// `fields` has `v` 1, a known kind and only plain text.
    init(strict fields: JSONFields) throws(Refusal)
}

extension SignedBody {
    static func checkKind(_ fields: JSONFields) throws(Refusal) {}

    static func parse(_ body: Data) throws(Refusal) -> Self {
        let fields = try JSONFields(try JSONValue.parse(body), "body")
        try checkVersion(fields)
        try checkKind(fields)
        try fields.requirePlainText()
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

/// The words of a capability that an installed plugin stands behind are the plugin's, and the text says so
/// itself (contract 1.13), so that every screen that shows the text shows whose words they are.
private func checkWords(_ capability: JSONFields) throws(Refusal) {
    guard capability.optional("plugin") != nil else { return }
    let plugin = try capability.fields("plugin")
    let name = try plugin.string("name")
    let version = try plugin.string("version")
    let text = try capability.string("text").utf8
    let mark = "Plugin \(name): ".utf8
    guard !name.isBlank, !version.isBlank, text.starts(with: mark),
        !String(decoding: text.dropFirst(mark.count), as: UTF8.self).isBlank
    else { throw .malformed("a capability's `text` does not say that it is its `plugin`'s") }
}

extension ApprovalRequest: SignedBody {
    static var domain: SigningDomain { .request }

    static func checkKind(_ fields: JSONFields) throws(Refusal) {
        let kind = try fields.string("kind")
        guard kind.isExactly(RequestKind.grant.rawValue) else { throw .unsupportedKind(kind) }
    }

    init(strict fields: JSONFields) throws(Refusal) {
        try self.init(fields, isKnown: true)
    }

    /// The common fields of a request with a newer kind or version, to show it and deny it. Its
    /// codes may be new too. The text rules and limits hold as for any other, except in `subject`,
    /// which nothing shows: a later kind may allow line breaks there, for example in a diff.
    static func parseNewer(_ body: Data) throws(Refusal) -> ApprovalRequest {
        let fields = try JSONFields(try JSONValue.parse(body), "body")
        try fields.requirePlainText(except: "subject")
        return try ApprovalRequest(fields, isKnown: false)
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
            let known = GrantSubject(
                grant: try grant.string("grant"), profile: try grant.optionalString("profile"),
                repos: try grant.strings("repos"), mode: try grant.string("mode"),
                idleTtlMs: try grant.integer("idle_ttl_ms"), maxTtlMs: try grant.integer("max_ttl_ms"),
                command: grant.optional("command") == nil ? nil : try grant.strings("command"),
                scopes: grant.optional("scopes") == nil
                    ? nil : try grant.strings("scopes").map(GrantScope.init(rawValue:)),
                onceTtlMs: grant.optional("once_ttl_ms") == nil ? nil : try grant.integer("once_ttl_ms"),
                partial: grant.optional("partial") == nil
                    ? nil : PartialOffer(required: try grant.fields("partial").strings("required")))
            try known.check(isFromJob: requester.parentGrant != nil)
            subject = known
        } else {
            subject = nil
        }

        let shown = try fields.fields("prompt")
        var capabilities: [RequestedCapability] = []
        for one in try shown.objects("capabilities") {
            if isKnown { try checkWords(one) }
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
        holdMs = fields.optional("hold_ms") == nil ? nil : try fields.integer("hold_ms")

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
        guard holdMs.map(Self.holdRange.contains) ?? true else { throw .malformed("`hold_ms` is not 1000 to 30000") }
        guard subject?.partial?.fits(capabilities.map(\.capability)) ?? true else {
            throw .malformed("`partial.required` does not fit the capabilities")
        }
    }
}

extension GrantSubject {
    static let mostArguments = 32
    static let longestCommand = 2000

    /// The limits of contract 1.9. That every argument is one plain line is checked before, for all
    /// texts of the body.
    fileprivate func check(isFromJob: Bool) throws(Refusal) {
        if let command {
            guard let program = command.first, !program.isBlank else { throw .malformed("`command` names no program") }
            guard command.count <= Self.mostArguments,
                command.reduce(0, { $0 + $1.unicodeScalars.count }) <= Self.longestCommand
            else { throw .malformed("`command` is too long") }
        }
        guard (scopes == nil) == (onceTtlMs == nil) else {
            throw .malformed("`scopes` and `once_ttl_ms` go together")
        }
        guard onceTtlMs.map({ $0 > 0 }) ?? true else { throw .malformed("`once_ttl_ms` is not positive") }
        guard scopes == nil || isFromJob else { throw .malformed("`scopes` without a `parent_grant`") }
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
            try limits.refuseUnknown(besides: ["max_ttl_ms", "scope", "capabilities"])
            constraints = DecisionConstraints(
                maxTtlMs: limits.optional("max_ttl_ms") == nil ? nil : try limits.integer("max_ttl_ms"),
                scope: limits.optional("scope") == nil ? nil : try limits.code("scope", [.once, .job]),
                capabilities: limits.optional("capabilities") == nil ? nil : try limits.strings("capabilities"))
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

    static func checkKind(_ fields: JSONFields) throws(Refusal) {
        let command = try fields.string("command")
        guard [endsGrant, takesBack, holdsLonger].contains(where: command.isExactly) else {
            throw .unsupportedKind(command)
        }
    }

    init(strict fields: JSONFields) throws(Refusal) {
        try fields.refuseUnknown(besides: [
            "v", "id", "command", "box", "grant", "request", "decision", "hold_ms", "device", "issued_at",
            "expires_at",
        ])
        self.init(
            v: 1, id: try fields.string("id"), command: try fields.string("command"), box: try fields.string("box"),
            grant: try fields.optionalString("grant"), request: try fields.optionalString("request"),
            decision: try fields.optionalString("decision"),
            holdMs: fields.optional("hold_ms") == nil ? nil : try fields.integer("hold_ms"),
            device: try fields.string("device"), issuedAt: try fields.time("issued_at"),
            expiresAt: try fields.time("expires_at"))
        guard id.isID("cm_") else { throw .malformed("`id` is not a command id") }
        let isAboutADecision = !command.isExactly(Self.endsGrant)
        guard (grant == nil) == isAboutADecision, (request != nil) == isAboutADecision,
            (decision != nil) == isAboutADecision, (holdMs != nil) == command.isExactly(Self.holdsLonger)
        else { throw .malformed("a field is missing or belongs to another command") }
        guard request?.isID("ar_") ?? true else { throw .malformed("`request` is not a request id") }
        guard decision?.isDigest ?? true else { throw .malformed("`decision` is not a digest") }
        guard holdMs.map(Self.holdRange.contains) ?? true else { throw .malformed("`hold_ms` is not 1000 to 120000") }
        guard issuedAt.rawValue >= 0, expiresAt > issuedAt,
            expiresAt.rawValue - issuedAt.rawValue <= Self.longestLifeMs
        else { throw .time }
    }
}
