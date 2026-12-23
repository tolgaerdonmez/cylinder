// Makes the model of a request. Everything in it comes from the checked body, except the id that was
// asked for and, when the body cannot be read, the box the hub lists it under.
import ApprovalProtocol
import Foundation
import HubClient

extension RequestModel {
    @MainActor
    init(_ checked: CheckedRequest, row: HubRequest, link: HubLink) {
        let request = checked.request
        let roster = link.roster?.roster
        let box = request?.box ?? PlainLine.clean(row.box)
        let failure: VerificationFailure? = if case .unverified(let failure) = checked.trust { failure } else { nil }
        let refusal = row.lastRefusal.map {
            BoxRefusal(
                code: PlainLine.clean($0.code), message: PlainLine.clean($0.message), at: $0.at, device: $0.device)
        }
        self.init(
            id: row.id, box: box, boxIsEnforced: roster?.box(named: box)?.enforced,
            content: request.map(RequestContent.init), failure: failure, isSupported: checked.isSupported,
            decidability: Self.decidability(request?.tier, link),
            shorterLifetimes: request?.subject.map { Self.shorterLifetimes(than: $0.maxTtlMs) } ?? [],
            lastRefusal: refusal, rawJSON: ReadableJSON.text(of: checked.body), digest: checked.digest.description,
            boxKeyFingerprint: checked.signed.key.fingerprint,
            scopes: request?.subject.flatMap { ScopeOffer($0, hubTakesScope: link.hubTakesScope) },
            partial: link.hubTakesPartial ? request?.partialChoice : nil,
            undoTime: link.hubTakesUndo ? request?.holdMs.map { .milliseconds($0) } : nil)
    }

    /// Whether these options say what is on screen, and only what may be said.
    func allows(_ options: ApprovalOptions, picked: GrantScope?, ticks: Set<Int>) -> Bool {
        let scope = scopes == nil ? options.scope : options.scope ?? .once
        return scope == picked && options.lifetime.map(lifetimes(for: picked).contains) ?? true
            && options.refused == answer(with: ticks).refused && givesSomething(ticks)
    }

    /// From the owner's roster and the signed tier, never from what the hub says.
    @MainActor
    private static func decidability(_ tier: Tier?, _ link: HubLink) -> Decidability {
        // Nobody can approve what cannot be read, and every device can deny it.
        guard let tier else { return link.me == nil ? .elsewhere(devices: []) : .onThisDevice }
        if let me = link.me, me.mayDecide(tier) { return .onThisDevice }
        let others = link.roster?.roster.devices.filter { $0.id != link.deviceID && $0.mayDecide(tier) } ?? []
        return .elsewhere(devices: others.map(\.name))
    }

    /// 5 and 15 minutes, 1, 4, 8 and 24 hours, 3 and 7 days.
    private static let presetMinutes: [Int64] = [5, 15, 60, 240, 480, 1440, 4320, 10_080]

    static func shorterLifetimes(than maximum: Int64) -> [Duration] {
        presetMinutes.map { $0 * 60_000 }
            .filter { $0 >= DecisionConstraints.shortestMaxTtlMs && $0 < maximum }
            .map { Duration.milliseconds($0) }
    }

    var expiresAt: Date? { content?.expiresAt }
}

extension ScopeOffer {
    /// `nil` when the signed request offers no scopes.
    init?(_ subject: GrantSubject, hubTakesScope: Bool) {
        guard subject.scopes != nil, let onceTtlMs = subject.onceTtlMs else { return nil }
        let known = [GrantScope.once, .job].filter(subject.offers)
        let isSent = hubTakesScope && !known.isEmpty
        self.init(
            choices: isSent ? known : [.once],
            onceLimit: .milliseconds(min(onceTtlMs, subject.maxTtlMs)), jobLimit: .milliseconds(subject.maxTtlMs),
            isSent: isSent)
    }
}

extension RequestContent {
    init(_ request: ApprovalRequest) {
        self.init(
            title: request.title, kind: request.kind, tier: request.tier, severity: request.prompt.severity,
            requester: RequesterModel(
                role: request.requester.role, observed: request.requester.observed,
                claimedJob: request.requester.job.map(AgentText.init),
                claimedHarness: request.requester.harness.map(AgentText.init),
                parentGrant: request.requester.parentGrant),
            explanation: AgentExplanation(request.prompt.explanation), capabilities: request.prompt.capabilities,
            risks: request.prompt.risk.enumerated().map {
                RiskModel(id: $0.offset, level: $0.element.level, text: $0.element.text)
            },
            grant: request.subject, createdAt: request.createdAt.date, expiresAt: request.expiresAt.date)
    }
}

extension Verifier {
    /// The check of a row of the hub. A row without signed bytes is unreadable.
    @MainActor
    static func check(_ row: HubRequest, _ link: HubLink) -> CheckedRequest? {
        guard let roster = link.roster else { return nil }
        return request(
            row.signed ?? SignedObject(bodyB64: "", sig: "", key: PublicKey("")), expectedID: row.id, roster: roster)
    }
}

extension CheckedRequest {
    /// A newer roster may list the box or its new key.
    var mayNeedNewerRoster: Bool {
        switch trust {
        case .unverified(.unknownBox), .unverified(.wrongKey): true
        default: false
        }
    }
}

/// The signed bytes, only with line breaks and indents put in between. Nothing is parsed and written
/// again, so repeated fields and odd numbers stay visible. Characters that would reorder or hide
/// text are shown as their escape.
enum ReadableJSON {
    static func text(of body: Data) -> String {
        var out = ""
        var depth = 0
        var inString = false
        var escaped = false
        func newLine() { out += "\n" + String(repeating: "  ", count: min(depth, 40)) }

        for scalar in String(decoding: body, as: UTF8.self).unicodeScalars {
            if inString {
                if PlainLine.breaksRule(scalar) || scalar.properties.generalCategory == .format {
                    out += escape(scalar)
                } else {
                    out.unicodeScalars.append(scalar)
                }
                if escaped {
                    escaped = false
                } else if scalar == "\\" {
                    escaped = true
                } else if scalar == "\"" {
                    inString = false
                }
                continue
            }
            switch scalar {
            case "\"":
                inString = true
                out += "\""
            case "{", "[":
                depth += 1
                out.unicodeScalars.append(scalar)
                newLine()
            case "}", "]":
                depth = max(0, depth - 1)
                newLine()
                out.unicodeScalars.append(scalar)
            case ",":
                out += ","
                newLine()
            case ":": out += ": "
            case " ", "\t", "\n", "\r": break
            default:
                if PlainLine.breaksRule(scalar) { out += escape(scalar) } else { out.unicodeScalars.append(scalar) }
            }
        }
        return out
    }

    private static func escape(_ scalar: Unicode.Scalar) -> String {
        scalar.utf16.map { String(format: "\\u%04x", $0) }.joined()
    }
}
