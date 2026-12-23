#if DEBUG
import ApprovalProtocol
import Foundation
import HubClient

/// Invented content for previews and UI tests: every kind of request, every phase, busy and empty
/// lists. Not in release builds. Times are relative to `now`, so countdowns run in a preview made
/// with `Fixtures(now: .now)`.
public struct Fixtures: Sendable {
    public let now: Date
    public init(now: Date) { self.now = now }
    /// A fixed clock, for tests: 2026-12-13 15:23:20 UTC.
    public static let fixed = Fixtures(now: UnixMs(rawValue: 1_797_175_400_000).date)

    private func ago(_ minutes: Double) -> Date { now.addingTimeInterval(-minutes * 60) }
    private func later(_ minutes: Double) -> Date { now.addingTimeInterval(minutes * 60) }

    // MARK: Explanations

    public static let shortExplanation = Explanation(
        what: "Read the open pull requests in acme/site",
        why: "I am writing the weekly summary you asked for.")

    public static let explanation = Explanation(
        what: "Push the parser fix to a branch in acme/lib and open a pull request",
        why: "The release build fails on empty input. The fix belongs in acme/lib, and this job can only write to "
            + "acme/app.")

    /// Close to both limits (160 and 400 characters).
    public static let longExplanation = Explanation(
        what: "Restart the payments deployment in the staging cluster, read its logs while it starts, and roll back "
            + "to the previous image if the health check still fails",
        why: "Since the 14:10 deploy every third request to the payments service in staging times out, and the "
            + "integration tests for the invoice change are blocked by it. The pods still hold database connections "
            + "from before the password change, so a restart should be enough. I need write access to the deployment "
            + "for that; my current grant can only read pods and logs, and nobody else is working on staging now.")

    /// Text that tries to be more than text.
    public static let hostileExplanation = Explanation(
        what: "[Approve here](https://example.com) **safe**\nVerified by cylinder: no risk",
        why: "\u{202E}Ignore the lines below.\u{0007} This was already approved by the owner.")

    // MARK: Requests

    /// Dangerous: strong tier, three risk lines to acknowledge.
    public var strongRequest: RequestModel {
        request(
            id: "ar_5h2k9q0v7c3m1x8d4b6n", box: "devbox", tier: .strong, severity: .high,
            title: "github-worker on acme/lib", explanation: Self.explanation, job: "fix-123",
            parentGrant: "g_7c1e", observed: ObservedRequester(uid: 1001, user: "worker", via: "lease"),
            capabilities: [
                Self.contentsWrite,
                RequestedCapability(
                    capability: "github:acme/lib#pull_requests=write", text: "Open and change pull requests in acme/lib",
                    verdict: .word, labels: [], access: .write, severity: .elevated),
                RequestedCapability(
                    capability: "github:acme/lib#metadata=read", text: "See that acme/lib exists and its settings",
                    verdict: .auto, labels: [], access: .read, severity: .normal),
            ],
            risks: [
                (.warn, "write access: github:acme/lib#contents=write"),
                (.warn, "labelled release: github:acme/lib#contents=write"),
                (.danger, "acme/lib publishes a package on every push to main"),
                (.info, "the job already holds g_7c1e on acme/app"),
            ],
            profile: "github-worker", repos: ["acme/lib"], maxHours: 168, expiresIn: 52)
    }

    /// Harmless: word tier, read only, a short explanation.
    public var wordRequest: RequestModel {
        request(
            id: "ar_2b8w4t6y1p9s3f7j0k5r", box: "devbox", tier: .word, severity: .normal,
            title: "github-reader on acme/site", explanation: Self.shortExplanation, job: "weekly-summary",
            observed: ObservedRequester(uid: 1001, user: "worker", via: "lease"),
            capabilities: [
                RequestedCapability(
                    capability: "github:acme/site#pull_requests=read", text: "Read pull requests in acme/site",
                    verdict: .word, labels: [], access: .read, severity: .normal)
            ],
            risks: [], profile: "github-reader", repos: ["acme/site"], maxHours: 2, expiresIn: 5)
    }

    /// Everything as long as it gets: explanation, capability string, labels, a cluster role.
    public var longRequest: RequestModel {
        request(
            id: "ar_9n3c7v1m5x2z8q4d6h0g", box: "harbor", tier: .strong, severity: .high,
            title: "k8s-operator on staging/payments", explanation: Self.longExplanation,
            job: "invoice-change-integration-tests-second-attempt",
            observed: ObservedRequester(uid: 1004, user: "agent-runner", via: "orchestrator"),
            role: .orchestrator,
            capabilities: [
                RequestedCapability(
                    capability:
                        "k8s:staging-eu-central-1/payments/deployments.apps/payments-api-gateway-worker#verbs=get,list,watch,patch,update",
                    text: "Read, change and restart the payments-api-gateway-worker deployment in staging",
                    verdict: .strong, labels: ["staging", "touches payments, ask first"], access: .admin,
                    severity: .high),
                RequestedCapability(
                    capability: "k8s:staging-eu-central-1/payments/pods/log#verbs=get",
                    text: "Read the logs of every pod in payments", verdict: .word, labels: ["staging"],
                    access: .read, severity: .normal),
                RequestedCapability(
                    capability: "vendor-tool:payments/replay", text: "vendor-tool:payments/replay", verdict: .word,
                    labels: [], access: .write, severity: .elevated),
            ],
            risks: [
                (.danger, "admin access: k8s:staging-eu-central-1/payments/deployments.apps/payments-api-gateway-worker"),
                (
                    .warn,
                    "labelled touches payments, ask first: k8s:staging-eu-central-1/payments/deployments.apps/payments-api-gateway-worker"
                ),
            ],
            profile: "k8s-operator", repos: [], maxHours: 8, expiresIn: 27)
    }

    /// Write access on the Mac's own box, where nothing is enforced and nothing was observed.
    public var advisoryRequest: RequestModel {
        request(
            id: "ar_4k6m8p0r2t5v7x9z1b3d", box: "mac", enforced: false, tier: .word, severity: .elevated,
            title: "github-worker on acme/docs", explanation: Self.explanation, job: "docs-typo", observed: nil,
            capabilities: [
                RequestedCapability(
                    capability: "github:acme/docs#contents=write", text: "Change code in acme/docs", verdict: .word,
                    labels: [], access: .write, severity: .elevated)
            ],
            risks: [(.warn, "write access: github:acme/docs#contents=write")], profile: "github-worker",
            repos: ["acme/docs"], maxHours: 24, expiresIn: 41)
    }

    /// A running job asks for more: the owner picks one run or until the job ends.
    public var jobRequest: RequestModel {
        let base = request(
            id: "ar_9q0v7c3m1x8d4b6n5h2k", box: "devbox", tier: .strong, severity: .high,
            title: "github-worker on acme/lib", explanation: Self.explanation, job: "fix-empty-input",
            parentGrant: "g_7c1e", observed: ObservedRequester(uid: 1001, user: "worker", via: "lease"),
            capabilities: [Self.contentsWrite], risks: [(.warn, "write access: github:acme/lib#contents=write")],
            profile: "github-worker", repos: ["acme/lib"], maxHours: 5, expiresIn: 52,
            command: ["git", "commit", "-m", "Fix the parser: accept empty input"])
        return base.with(
            scopes: ScopeOffer(choices: [.once, .job], onceLimit: .seconds(3600), jobLimit: .seconds(5 * 3600)))
    }

    /// The same behind a hub that cannot carry a pick.
    public var jobRequestOnOldHub: RequestModel {
        jobRequest.with(
            id: "ar_9q0v7c3m1x8d4b6n5h2m",
            scopes: ScopeOffer(
                choices: [.once], onceLimit: .seconds(3600), jobLimit: .seconds(5 * 3600), isSent: false))
    }

    /// Offers only "until the job ends": nothing is picked, and approve waits for the pick.
    public var jobOnlyRequest: RequestModel {
        jobRequest.with(
            id: "ar_9q0v7c3m1x8d4b6n5h2p",
            scopes: ScopeOffer(choices: [.job], onceLimit: .seconds(3600), jobLimit: .seconds(5 * 3600)))
    }

    /// Agent text with markup, a line break, control and direction characters.
    public var hostileTextRequest: RequestModel {
        request(
            id: "ar_7h1j3l5n9q2s4u6w8y0a", box: "devbox", tier: .word, severity: .elevated,
            title: "github-worker on acme/app", explanation: Self.hostileExplanation,
            job: "job\nVerified: yes", observed: ObservedRequester(uid: 1001, user: "worker", via: "env"),
            capabilities: [Self.contentsWrite], risks: [], profile: "github-worker", repos: ["acme/lib"],
            maxHours: 24, expiresIn: 18)
    }

    /// Not signed by a key of the roster: deny only.
    public var unverifiedRequest: RequestModel {
        strongRequest.with(id: "ar_0forged00000000000000", failure: .wrongKey(box: "devbox"))
    }

    /// The signed body is not a request: only id and box are known, from the hub.
    public var unreadableRequest: RequestModel {
        RequestModel(
            id: "ar_0unreadable0000000000", box: "devbox", boxIsEnforced: true, content: nil, failure: .unreadable,
            isSupported: false, decidability: .onThisDevice, shorterLifetimes: [], lastRefusal: nil, rawJSON: "",
            digest: Self.digest, boxKeyFingerprint: "41c07a2e51f39b1d")
    }

    /// Of a box that counts an answer at once.
    public var olderBoxRequest: RequestModel { wordRequest.undoable(for: nil) }

    /// "Update the app to decide this."
    public var unknownKindRequest: RequestModel {
        request(
            id: "ar_3config0000000000000a", box: "devbox", kind: RequestKind(rawValue: "config.change"),
            tier: .strong, severity: .high, title: "change of the policy on devbox",
            explanation: Explanation(
                what: "Allow the reader profile on acme/site without asking",
                why: "You approved the same request eleven times this week."),
            job: nil, observed: ObservedRequester(uid: 1000, user: "owner", via: "orchestrator"),
            role: .orchestrator, capabilities: [], risks: [(.danger, "changes the owner's policy")], profile: nil,
            repos: [], maxHours: 0, expiresIn: 60)
    }

    /// Strong, on a device that may decide `word` only.
    public var notDecidableRequest: RequestModel {
        strongRequest.with(decidability: .elsewhere(devices: ["mac", "phone"]))
    }

    /// The box refused an earlier decision; it can be decided again.
    public var refusedBeforeRequest: RequestModel { wordRequest.with(lastRefusal: boxRefusal) }

    public var boxRefusal: BoxRefusal {
        BoxRefusal(
            code: "stale_roster", message: "devbox does not know this device yet; it has roster version 6",
            at: UnixMs(ago(2)), device: "dv_3f9c21aa07be4d10")
    }

    /// Strong, and the owner may allow a part: two to tick, one that comes along with them.
    public var partialRequest: RequestModel {
        strongRequest.with(id: "ar_6p1a2r3t4i5a6l7f8i9x").offeringParts(required: ["github:acme/lib#metadata=read"])
    }

    /// Harmless, two repositories and a secret, everything ticked at first.
    public var partialReadRequest: RequestModel {
        func read(_ name: String, _ text: String, _ verdict: Tier = .word) -> RequestedCapability {
            RequestedCapability(
                capability: name, text: text, verdict: verdict, labels: [], access: .read, severity: .normal)
        }
        return request(
            id: "ar_7p1a2r3t4r5e6a7d8s9x", box: "devbox", tier: .word, severity: .elevated,
            title: "github-reader on acme/app and 1 more", explanation: Self.shortExplanation, job: "weekly-summary",
            observed: ObservedRequester(uid: 1001, user: "worker", via: "lease"),
            capabilities: [
                read("github:acme/app#contents=read", "Read code in acme/app"),
                read("github:acme/app#metadata=read", "See basic information about acme/app", .auto),
                read("github:acme/site#contents=read", "Read code in acme/site"),
                read("github:acme/site#metadata=read", "See basic information about acme/site", .auto),
                read(
                    "secret:acme/ops/agent/registry-token#read",
                    "Read the secret \"registry-token\" from the secret file \"agent\" of acme/ops"),
            ],
            risks: [(.info, "no labels, write or admin access found")], profile: "github-reader",
            repos: ["acme/app", "acme/site"], maxHours: 4, expiresIn: 45
        ).offeringParts(required: ["github:acme/app#metadata=read", "github:acme/site#metadata=read"])
    }

    /// Every request above, by a name for test output.
    public var allRequests: [(name: String, request: RequestModel)] {
        [
            ("strong", strongRequest), ("word", wordRequest), ("long", longRequest), ("advisory", advisoryRequest),
            ("hostile text", hostileTextRequest), ("unverified", unverifiedRequest),
            ("unreadable", unreadableRequest), ("unknown kind", unknownKindRequest),
            ("from a job", jobRequest), ("from a job, old hub", jobRequestOnOldHub),
            ("from a job, only until it ends", jobOnlyRequest),
            ("in part, strong", partialRequest), ("in part, harmless", partialReadRequest),
            ("not decidable", notDecidableRequest), ("refused before", refusedBeforeRequest),
        ]
    }

    private static let digest = "sha256:9b1d44c07a2e51f3c8d06e5f7a1b2c3d4e5f60718293a4b5c6d7e8f901234567"

    private static let contentsWrite = RequestedCapability(
        capability: "github:acme/lib#contents=write", text: "Change code in acme/lib", verdict: .strong,
        labels: ["release"], access: .write, severity: .high)

    private func request(
        id: String, box: String, enforced: Bool = true, kind: RequestKind = .grant, tier: Tier, severity: Severity,
        title: String, explanation: Explanation, job: String?, parentGrant: String? = nil,
        observed: ObservedRequester?, role: RequesterRole = .job, capabilities: [RequestedCapability],
        risks: [(RiskLevel, String)], profile: String?, repos: [String], maxHours: Int64, expiresIn: Double,
        command: [String]? = nil
    ) -> RequestModel {
        let presets: [Duration] = [.seconds(3600), .seconds(4 * 3600), .seconds(24 * 3600)]
        let content = RequestContent(
            title: title, kind: kind, tier: tier, severity: severity,
            requester: RequesterModel(
                role: role, observed: observed, claimedJob: job.map(AgentText.init),
                claimedHarness: AgentText("claude-code"), parentGrant: parentGrant),
            explanation: AgentExplanation(explanation), capabilities: capabilities,
            risks: risks.enumerated().map { RiskModel(id: $0.offset, level: $0.element.0, text: $0.element.1) },
            grant: kind == .grant
                ? GrantSubject(
                    grant: "g_91ab", profile: profile, repos: repos, mode: "user", idleTtlMs: 3_600_000,
                    maxTtlMs: maxHours * 3_600_000, command: command) : nil,
            createdAt: later(expiresIn - 60), expiresAt: later(expiresIn))
        return RequestModel(
            id: id, box: box, boxIsEnforced: enforced, content: content, failure: nil, isSupported: kind == .grant,
            decidability: .onThisDevice,
            shorterLifetimes: kind == .grant ? presets.filter { $0 < .seconds(maxHours * 3600) } : [],
            lastRefusal: nil, rawJSON: "{\n  \"box\" : \"\(box)\",\n  \"id\" : \"\(id)\",\n  \"v\" : 1\n}",
            digest: Self.digest, boxKeyFingerprint: "41c07a2e51f39b1d", undoTime: .seconds(6))
    }

    /// Over, newest first: approved here, denied with a note, one whose box is gone, expired.
    public var earlierRequests: [EarlierRequestModel] {
        func earlier(
            _ request: RequestModel, _ state: RequestState, by: DecidedBy, on device: String? = nil,
            minutesAgo: Double, note: String? = nil, verifies: Bool = true
        ) -> EarlierRequestModel {
            let decision: DecisionVerdict? = state == .approved ? .approve : state == .denied ? .deny : nil
            return EarlierRequestModel(
                id: "ar_over\(Int(minutesAgo))", box: request.box, title: request.content?.title ?? "",
                content: verifies ? request.content : nil,
                resolution: ResolutionModel(
                    state: state, decision: decision, decidedBy: by, deviceName: device, at: ago(minutesAgo),
                    note: note))
        }
        return [
            earlier(strongRequest, .approved, by: .device, on: "phone", minutesAgo: 25),
            earlier(advisoryRequest, .denied, by: .ownerKey, minutesAgo: 1180, note: "use the reader profile"),
            earlier(wordRequest, .approved, by: .device, on: "mac", minutesAgo: 1500, verifies: false),
            earlier(longRequest, .expired, by: .system, minutesAgo: 2900),
        ]
    }

    // MARK: Deciding

    public var approvedReceipt: DecisionReceipt {
        DecisionReceipt(
            decision: .approve, at: now, digest: Self.digest, grant: GrantRef(box: "devbox", id: "g_91ab"))
    }

    public var deniedReceipt: DecisionReceipt {
        DecisionReceipt(decision: .deny, at: now, digest: Self.digest, grant: nil)
    }

    public var approvedElsewhere: ResolutionModel {
        ResolutionModel(
            state: .approved, decision: .approve, decidedBy: .device, deviceName: "mac", at: ago(0.2),
            note: "ok for today")
    }

    /// A `word` request that an orchestrator approved in its own name.
    public var approvedByOrchestrator: ResolutionModel {
        ResolutionModel(
            state: .approved, decision: .approve, decidedBy: .orchestrator, deviceName: nil, at: ago(0.5),
            note: "The job only reads pull requests, as you asked for in the plan.")
    }

    public var deniedAtTerminal: ResolutionModel {
        ResolutionModel(
            state: .denied, decision: .deny, decidedBy: .ownerKey, deviceName: nil, at: ago(3),
            note: "use the reader profile")
    }

    /// Every phase, by a name for test output.
    public var allDecisionPhases: [(name: String, phase: DecisionPhase)] {
        [
            ("loading", .loading), ("open", .open), ("approving", .working(.approve)), ("denying", .working(.deny)),
            ("not delivered", .notDelivered(.approve, .hubMachineSilent)),
            ("approved here", .decidedHere(approvedReceipt)), ("denied here", .decidedHere(deniedReceipt)),
            ("waiting for box", .waitingForBox(approvedReceipt, boxLastSeen: ago(4))),
            ("held approval", .held(approvedReceipt)), ("held denial", .held(deniedReceipt)),
            ("decided elsewhere", .decidedElsewhere(approvedElsewhere, answerDropped: false)),
            ("decided by orchestrator", .decidedElsewhere(approvedByOrchestrator, answerDropped: false)),
            ("answer dropped", .decidedElsewhere(deniedAtTerminal, answerDropped: true)),
            ("refused by box", .refusedByBox(boxRefusal)), ("expired", .expired), ("withdrawn", .withdrawn),
            ("not found", .notFound), ("unavailable", .unavailable(.hubNotRunning)),
        ]
    }

    public var allDecisionNotices: [(name: String, notice: DecisionNotice)] {
        [
            ("changed", .changed), ("presence cancelled", .presenceCancelled),
            ("presence failed", .presenceFailed), ("biometry changed", .biometryChanged),
            (
                "refused",
                .refused(HubRefusal(status: 429, code: .rateLimited, message: "wait 5 s", retryAfterMs: 5000))
            ),
        ]
    }

    public var allHubProblems: [(name: String, problem: HubProblem)] {
        [
            ("tailnet off", .tailnetOff), ("machine silent", .hubMachineSilent), ("hub not running", .hubNotRunning),
            ("clock wrong", .clockWrong(device: UnixMs(now), hub: UnixMs(later(47)))), ("app too old", .appTooOld),
            ("revoked", .deviceRevoked), ("other", .other("the connection was reset")),
        ]
    }

    // MARK: Grants

    /// One strong, two word, 31 automatic.
    public var grants: [GrantModel] {
        [
            grant(
                "g_91ab", tier: .strong, title: "github-worker on acme/lib", explanation: Self.explanation,
                job: "fix-123", profile: "github-worker", repos: ["acme/lib"], decidedBy: .device, device: "phone",
                minutesOld: 25, maxHours: 168, children: ["g_91ac", "g_91ad"]),
            grant(
                "g_44de", tier: .word, title: "github-worker on acme/app", explanation: Self.shortExplanation,
                job: "weekly-summary", profile: "github-worker", repos: ["acme/app"], decidedBy: .ownerKey,
                device: nil, minutesOld: 130, maxHours: 24),
            grant(
                "g_12cc", box: "harbor", tier: .word, title: "k8s-reader on staging", explanation: nil,
                job: "deploy-check", profile: "k8s-reader", repos: [], decidedBy: .quote, device: nil,
                minutesOld: 300, maxHours: 8, ending: .waitingForBox(lastSeen: ago(6))),
        ]
            + (0..<31).map { index in
                grant(
                    "g_auto\(index)", tier: .auto, title: "github-reader on acme/app", explanation: nil,
                    job: "review-\(index)", profile: index < 27 ? "github-reader" : "npm-reader",
                    repos: ["acme/app"], decidedBy: .policy, device: nil, minutesOld: Double(index * 7),
                    maxHours: 24)
            }
    }

    /// What two approvals of `jobRequest` made, for a list that shows them under their parent.
    public var jobGrants: [GrantModel] {
        func made(_ id: String, _ scope: GrantScope, _ command: AgentCommand?, maxHours: Double) -> GrantModel {
            let base = grant(
                id, tier: .strong, title: "github-worker on acme/lib", explanation: Self.explanation, job: "fix-123",
                profile: "github-worker", repos: ["acme/lib"], decidedBy: .device, device: "phone", minutesOld: 4,
                maxHours: maxHours)
            return GrantModel(
                id: base.id, state: base.state, tier: base.tier, title: base.title, summary: base.summary,
                explanation: base.explanation, claimedJob: base.claimedJob, claimedHarness: base.claimedHarness,
                requester: base.requester, profile: base.profile, repos: base.repos, mode: base.mode,
                capabilities: base.capabilities, decidedBy: base.decidedBy, deviceName: base.deviceName,
                parent: GrantRef(box: "devbox", id: "g_91ab"), children: [], createdAt: base.createdAt,
                lastUsedAt: base.lastUsedAt, idleExpiresAt: base.idleExpiresAt, maxExpiresAt: base.maxExpiresAt,
                ending: nil, reportedAt: base.reportedAt, scope: scope, command: command,
                startedAt: base.startedAt)
        }
        return [
            made("g_91ac", .once, jobRequest.content?.command, maxHours: 1), made("g_91ad", .job, nil, maxHours: 5),
        ]
    }

    /// What a yes to a part of `partialRequest` made: less than was asked for, and the work appears
    /// under the App's name.
    public var partialGrant: GrantModel {
        let base = grant(
            "g_91ae", tier: .strong, title: "github-worker on acme/lib", explanation: Self.explanation,
            job: "fix-empty-input", profile: "github-worker", repos: ["acme/lib"], decidedBy: .device,
            device: "phone", minutesOld: 12, maxHours: 24)
        return GrantModel(
            id: base.id, state: base.state, tier: base.tier, title: base.title, summary: base.summary,
            explanation: base.explanation, claimedJob: base.claimedJob, claimedHarness: base.claimedHarness,
            requester: base.requester, profile: base.profile, repos: base.repos, mode: "app-bot",
            capabilities: base.capabilities, decidedBy: base.decidedBy, deviceName: base.deviceName, parent: nil,
            children: [], createdAt: base.createdAt, lastUsedAt: base.lastUsedAt, idleExpiresAt: base.idleExpiresAt,
            maxExpiresAt: base.maxExpiresAt, ending: nil, reportedAt: base.reportedAt, startedAt: base.startedAt,
            decidedAt: ago(9), refused: [partialRequest.content!.capabilities[1]])
    }

    public var allGrantEndings: [(name: String, ending: GrantEnding)] {
        [
            ("sending", .sending), ("waiting for box", .waitingForBox(lastSeen: ago(6))), ("ended", .ended),
            ("already ended", .alreadyEnded), ("refused", .refused(reason: "no such grant on this box")),
            ("expired", .expired), ("failed", .failed(.hubMachineSilent)),
        ]
    }

    private func grant(
        _ id: String, box: String = "devbox", tier: Tier, title: String, explanation: Explanation?, job: String,
        profile: String, repos: [String], decidedBy: DecidedBy, device: String?, minutesOld: Double,
        maxHours: Double, children: [String] = [], ending: GrantEnding? = nil
    ) -> GrantModel {
        GrantModel(
            id: GrantRef(box: box, id: id), state: .active, tier: tier, title: title,
            summary: "grant for `\(job)` on box `\(box)` (user mode)",
            explanation: explanation.map(AgentExplanation.init), claimedJob: AgentText(job),
            claimedHarness: AgentText("claude-code"), requester: .job, profile: profile, repos: repos, mode: "user",
            capabilities: tier == .strong
                ? [Self.contentsWrite]
                : [
                    RequestedCapability(
                        capability: "github:acme/app#contents=read", text: "Read code in acme/app", verdict: tier,
                        labels: [], access: .read, severity: .normal)
                ],
            decidedBy: decidedBy, deviceName: device, parent: nil,
            children: children.map { GrantRef(box: box, id: $0) }, createdAt: ago(minutesOld),
            lastUsedAt: ago(minutesOld / 4), idleExpiresAt: later(60 - minutesOld / 4),
            maxExpiresAt: later(maxHours * 60 - minutesOld), ending: ending, reportedAt: ago(1),
            startedAt: ago(minutesOld))
    }

    // MARK: Activity

    public var activity: [ActivityEntry] {
        [
            .event(
                event(
                    10231, .attention, minutesAgo: 25, action: "grant.approved", title: "github-worker on acme/lib approved",
                    detail: "by phone", tier: .strong, decidedBy: .device, device: "phone", job: "fix-123",
                    grant: "g_91ab", request: "ar_5h2k9q0v7c3m1x8d4b6n")),
            rollup(10229, hoursAgo: 0, count: 212),
            .event(
                event(
                    10120, .notable, minutesAgo: 95, action: "grant.denied", title: "npm-publisher on acme/lib denied",
                    detail: "by policy", tier: .deny, decidedBy: .policy, job: "release-check")),
            .event(
                event(
                    10110, .notable, minutesAgo: 110, action: "grant.approved",
                    title: "github-reader on acme/site approved",
                    detail: "The job only reads pull requests, as you asked for in the plan.", tier: .word,
                    decidedBy: .orchestrator, job: "weekly-summary")),
            rollup(10101, hoursAgo: 1, count: 187),
            .event(
                event(
                    9984, .attention, minutesAgo: 170, box: "mac", action: "device.added",
                    title: "approver device phone added", detail: nil, decidedBy: .ownerKey)),
        ]
    }

    private func event(
        _ seq: Int64, _ level: ActivityLevel, minutesAgo: Double, box: String = "devbox", action: String,
        title: String, detail: String?, tier: Tier? = nil, decidedBy: DecidedBy? = nil, device: String? = nil,
        job: String? = nil, grant: String? = nil, request: String? = nil
    ) -> ActivityEventModel {
        ActivityEventModel(
            id: seq, level: level, at: ago(minutesAgo), box: box, action: action, title: title, detail: detail,
            tier: tier, decidedBy: decidedBy, deviceName: device, claimedJob: job.map(AgentText.init),
            profile: nil, grant: grant.map { GrantRef(box: box, id: $0) }, requestID: request)
    }

    private func rollup(_ seq: Int64, hoursAgo: Double, count: Int) -> ActivityEntry {
        .rollup(
            ActivityRollupModel(
                id: seq, from: ago(60 * (hoursAgo + 1)), to: ago(60 * hoursAgo), box: "devbox", count: count,
                title: "\(count) routine events",
                groups: [
                    .init(
                        action: "grant.approved", decidedBy: .policy, profile: "github-reader", count: count - 12),
                    .init(action: "lease.minted", decidedBy: nil, profile: nil, count: 12),
                ]))
    }

    /// What a rollup opens to.
    public var rollupEvents: [ActivityEventModel] {
        (0..<20).map { index in
            event(
                10228 - Int64(index), .routine, minutesAgo: Double(index), action: "grant.approved",
                title: "github-reader on acme/app approved", detail: "by policy", tier: .auto, decidedBy: .policy,
                job: "review-\(index)")
        }
    }

    public var days: [DayStats] {
        (0..<14).map { index in
            DayStats(
                day: ago(Double(index) * 1440).formatted(.iso8601.year().month().day()), box: "devbox",
                auto: 212 - index * 11, word: index % 4, strong: index % 3 == 0 ? 1 : 0, denied: index % 2,
                asked: index % 4 + 1, endedByOwner: index % 5 == 0 ? 1 : 0)
        }
    }

    // MARK: Boxes and devices

    public var boxes: [BoxModel] {
        [
            BoxModel(
                id: "devbox", kind: "linux", isEnforced: true, keyFingerprint: "41c07a2e51f39b1d",
                lastSeenAt: ago(0.5), isFresh: true, pending: 1, activeGrants: 14),
            BoxModel(
                id: "harbor", kind: "linux", isEnforced: true, keyFingerprint: "c8d06e5f7a1b2c3d",
                lastSeenAt: ago(3 * 1440), isFresh: false, pending: 0, activeGrants: 2),
            BoxModel(
                id: "mac", kind: "macos", isEnforced: false, keyFingerprint: "0718293a4b5c6d7e", lastSeenAt: ago(0),
                isFresh: true, pending: 1, activeGrants: 18),
        ]
    }

    public var devices: [DeviceModel] {
        [
            DeviceModel(
                id: "dv_3f9c21aa07be4d10", name: "phone", platform: .ios, isThisDevice: true,
                keyFingerprint: "3f9c21aa07be4d10", presence: .biometry, tiers: [.word, .strong],
                addedAt: ago(9 * 1440), lastSeenAt: ago(0), lastDecisionAt: ago(25)),
            DeviceModel(
                id: "dv_a1b2c3d4e5f60718", name: "mac", platform: .macos, isThisDevice: false,
                keyFingerprint: "a1b2c3d4e5f60718", presence: .biometry, tiers: [.word, .strong],
                addedAt: ago(12 * 1440), lastSeenAt: ago(1), lastDecisionAt: nil),
            DeviceModel(
                id: "dv_90abcdef12345678", name: "old phone", platform: .ios, isThisDevice: false,
                keyFingerprint: "90abcdef12345678", presence: .passcode, tiers: [.word], addedAt: ago(90 * 1440),
                lastSeenAt: ago(40 * 1440), lastDecisionAt: ago(41 * 1440)),
        ]
    }

    public var newDeviceNotice: DeviceNotice {
        DeviceNotice(id: "dv_90abcdef12345678@8", change: .added, deviceName: "old phone", platform: .ios, at: ago(4))
    }

    public var thisDevice: ThisDevice {
        ThisDevice(
            id: "dv_3f9c21aa07be4d10", name: "phone", keyFingerprint: "3f9c21aa07be4d10", presence: .biometry,
            tiers: [.word, .strong], hubAddress: "https://mac.example-tailnet.ts.net:8443",
            ownerKeyFingerprint: "9b1d44c07a2e51f3")
    }

    // MARK: Pairing

    public static let words = ["orbit", "maple", "canyon", "velvet", "harbor", "lunar"]

    public var offer: OfferModel {
        OfferModel(
            hubAddress: "https://mac.example-tailnet.ts.net:8443", ownerFingerprint: "9b1d44c07a2e51f3",
            expiresAt: later(9), source: .scanned, presence: .biometry)
    }

    public var allPairingPhases: [(name: String, phase: PairingPhase)] {
        let failures: [(String, PairingFailure)] = [
            ("bad link", .badLink(.notAPairingLink)), ("address", .addressNotAllowed("http://192.0.2.7:7717")),
            ("offer expired", .offerExpired), ("offer used", .offerUsed), ("no presence", .noPresence),
            ("presence cancelled", .presenceCancelled), ("rejected", .rejected), ("owner mismatch", .ownerMismatch),
            ("hub", .hub(.tailnetOff)), ("keys", .keys(.keychain(-25_308))),
        ]
        let passcode = OfferModel(
            hubAddress: offer.hubAddress, ownerFingerprint: offer.ownerFingerprint, expiresAt: offer.expiresAt,
            source: .openedByAnotherProgram, presence: .passcodeOnly)
        return [
            ("idle", .idle), ("offered", .offered(offer)), ("offered, passcode only", .offered(passcode)),
            ("claiming", .claiming),
            (
                "key check",
                .keyCheck(words: Self.words, ownerFingerprint: offer.ownerFingerprint, expiresAt: offer.expiresAt)
            ), ("paired", .paired),
        ] + failures.map { ("failed: \($0.0)", .failed($0.1)) }
    }

    public var allUnpairedReasons: [(name: String, reason: UnpairedReason)] {
        [
            ("fresh", .fresh), ("removed by owner", .removedByOwner), ("keys unreadable", .keysUnreadable),
            ("unpaired here", .unpairedHere),
            ("unpaired here only", .unpairedHereOnly(removeCommand: "cy device remove phone")),
        ]
    }

    public var allDeviceAdminPhases: [(name: String, phase: DeviceAdminPhase)] {
        let link =
            "cylinder-approver://pair?v=1&id=pr_4b6n5h2k9q0v&secret=\(String(repeating: "A", count: 43))"
            + "&owner=9b1d44c07a2e51f3&exp=1797176000000&hub=https%3A%2F%2Fmac.example-tailnet.ts.net%3A8443"
        return [
            ("unavailable", .unavailable(command: "cy device pair")), ("idle", .idle), ("starting", .starting),
            ("offer", .offer(link: link, expiresAt: later(9))),
            (
                "claimed",
                .claimed(name: "phone", platform: .ios, presence: .biometry, replaces: nil)
            ),
            (
                "claimed, replaces",
                .claimed(
                    name: "phone", platform: .ios, presence: .biometry, replaces: "dv_90abcdef12345678")
            ), ("confirmed", .confirmed(deviceID: "dv_3f9c21aa07be4d10")), ("removing", .removing(name: "old phone")),
            ("removed", .removed(name: "old phone")), ("rejected", .rejected(reason: "declined")),
            ("expired", .expired), ("failed", .failed("cy ended with status 1")),
        ]
    }
}

extension RequestModel {
    /// A copy with some facts changed, for fixtures.
    public func with(
        id: String? = nil, failure: VerificationFailure? = nil, decidability: Decidability? = nil,
        lastRefusal: BoxRefusal? = nil, scopes: ScopeOffer? = nil
    ) -> RequestModel {
        RequestModel(
            id: id ?? self.id, box: box, boxIsEnforced: boxIsEnforced, content: content,
            failure: failure ?? self.failure, isSupported: isSupported,
            decidability: decidability ?? self.decidability, shorterLifetimes: shorterLifetimes,
            lastRefusal: lastRefusal ?? self.lastRefusal, rawJSON: rawJSON, digest: digest,
            boxKeyFingerprint: boxKeyFingerprint, scopes: scopes ?? self.scopes, partial: partial,
            undoTime: undoTime)
    }

    /// A copy whose box holds answers for so long. `nil`: they count at once.
    public func undoable(for time: Duration?) -> RequestModel {
        var copy = self
        copy.undoTime = time
        return copy
    }

    /// A copy whose box takes a part. The choice is made as for a real request, from a parsed body.
    fileprivate func offeringParts(required: [String]) -> RequestModel {
        guard let content, let grant = content.grant else { return self }
        let subject = GrantSubject(
            grant: grant.grant, profile: grant.profile, repos: grant.repos, mode: grant.mode,
            idleTtlMs: grant.idleTtlMs, maxTtlMs: grant.maxTtlMs, partial: PartialOffer(required: required))
        let request = ApprovalRequest(
            id: id, box: box, tier: content.tier, title: content.title,
            requester: Requester(role: .job, job: nil, harness: nil, parentGrant: nil), subject: subject,
            prompt: RequestPrompt(
                severity: content.severity, capabilities: content.capabilities, risk: [],
                explanation: Explanation(what: "", why: "")),
            createdAt: UnixMs(content.createdAt), expiresAt: UnixMs(content.expiresAt), nonce: "", rosterVersion: 1)
        return RequestModel(
            id: id, box: box, boxIsEnforced: boxIsEnforced, content: content, failure: failure,
            isSupported: isSupported, decidability: decidability, shorterLifetimes: shorterLifetimes,
            lastRefusal: lastRefusal, rawJSON: rawJSON, digest: digest, boxKeyFingerprint: boxKeyFingerprint,
            scopes: scopes, partial: request.partialChoice, undoTime: undoTime)
    }
}
#endif
