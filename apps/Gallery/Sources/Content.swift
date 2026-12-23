// The invented content of the pictures: the boxes `atlas` (a Mac) and `harbor`, repositories of `acme`.
import ApprovalProtocol
import ApproverCore
import Foundation
import HubClient

@MainActor
struct Content {
    /// 9:41 on a day in December, in the time zone of the machine.
    nonisolated static let now: Date = {
        var parts = DateComponents(year: 2026, month: 12, day: 22, hour: 9, minute: 41)
        parts.timeZone = .current
        return Calendar(identifier: .gregorian).date(from: parts)!
    }()
    static let fixtures = Fixtures(now: now)
    static func ago(_ minutes: Double) -> Date { now.addingTimeInterval(-minutes * 60) }

    static func capability(_ text: String, _ string: String, _ verdict: Tier, _ access: Access, _ labels: [String] = [])
        -> RequestedCapability
    {
        RequestedCapability(
            capability: string, text: text, verdict: verdict, labels: labels, access: access,
            severity: verdict == .strong ? .high : access == .read ? .normal : .elevated)
    }

    private static func request(
        id: String, box: String, enforced: Bool, tier: Tier, severity: Severity, title: String, job: String,
        parent: String?, observed: ObservedRequester?, what: String, why: String,
        capabilities: [RequestedCapability], risks: [(RiskLevel, String)], repos: [String], idleHours: Int64,
        maxHours: Int64, minutesLeft: Double
    ) -> RequestModel {
        RequestModel(
            id: id, box: box, boxIsEnforced: enforced,
            content: RequestContent(
                title: title, kind: .grant, tier: tier, severity: severity,
                requester: RequesterModel(
                    role: .job, observed: observed, claimedJob: AgentText(job), claimedHarness: AgentText("claude-code"),
                    parentGrant: parent),
                explanation: AgentExplanation(Explanation(what: what, why: why)), capabilities: capabilities,
                risks: risks.enumerated().map { RiskModel(id: $0, level: $1.0, text: $1.1) },
                grant: GrantSubject(
                    grant: "g_91ab", profile: "github-worker", repos: repos, mode: "user",
                    idleTtlMs: idleHours * 3_600_000, maxTtlMs: maxHours * 3_600_000),
                createdAt: ago(60 - minutesLeft), expiresAt: now.addingTimeInterval(minutesLeft * 60)),
            failure: nil, isSupported: true, decidability: .onThisDevice,
            shorterLifetimes: [.seconds(3600), .seconds(4 * 3600), .seconds(24 * 3600)].filter {
                $0 < .seconds(maxHours * 3600)
            }, lastRefusal: nil, rawJSON: fixtures.strongRequest.rawJSON, digest: fixtures.strongRequest.digest,
            boxKeyFingerprint: "41c07a2e51f39b1d", undoTime: .seconds(6))
    }

    static let normal = request(
        id: "ar_8c2f", box: "atlas", enforced: false, tier: .word, severity: .elevated,
        title: "github-worker on acme/webshop", job: "fix-login-redirect", parent: nil, observed: nil,
        what: "Push the login redirect fix to a branch and open a pull request.",
        why: "The redirect loop comes from the session middleware in acme/webshop. I have a fix with passing tests, but "
            + "this job can only read the repository, so I cannot push the branch or open the pull request for review.",
        capabilities: [
            capability("Change code in acme/webshop", "github:acme/webshop#contents=write", .word, .write),
            capability("Open and change pull requests in acme/webshop", "github:acme/webshop#pull-requests=write", .word, .write),
            capability("Comment on and change issues in acme/webshop", "github:acme/webshop#issues=write", .auto, .write),
            capability("Read repository details of acme/webshop", "github:acme/webshop#metadata=read", .auto, .read),
        ], risks: [(.warn, "write access: contents, pull-requests, issues")], repos: ["acme/webshop"], idleHours: 24,
        maxHours: 168, minutesLeft: 52)

    private static let infrastructure = "acme/platform-infrastructure"
    static let strong = request(
        id: "ar_5h2k", box: "harbor", enforced: true, tier: .strong, severity: .high,
        title: "github-admin on \(infrastructure)", job: "bump-deps", parent: "g_7c1e",
        observed: ObservedRequester(uid: 1001, user: "worker", via: "lease"),
        what: "Lower the review rule on main to one review, merge the dependency update, then set it back.",
        why: "The weekly dependency update is ready, but main needs two reviews and the second reviewer is away until "
            + "Monday. Two of the updates fix security problems, so I do not want to wait. I also have to replace the "
            + "deploy token in the repository secrets: the old one runs out tonight and the nightly deploy would fail "
            + "without it. I will set the rule back to two reviews as soon as the merge is done.",
        capabilities: [
            capability("Change settings and branch rules of \(infrastructure)", "github:\(infrastructure)#administration=write", .strong, .admin, ["prod"]),
            capability("Change the secrets of \(infrastructure)", "github:\(infrastructure)#secrets=write", .strong, .admin, ["prod"]),
            capability("Change code in \(infrastructure)", "github:\(infrastructure)#contents=write", .word, .write, ["prod"]),
        ],
        risks: [
            (.danger, "admin access: administration, secrets"), (.danger, "labelled prod: \(infrastructure)"),
            (.warn, "write access: contents"),
        ], repos: [infrastructure], idleHours: 1, maxHours: 8, minutesLeft: 9)

    private static func grant(
        _ id: String, box: String, tier: Tier, title: String, job: String, capabilities: [RequestedCapability],
        minutesOld: Double, minutesLeft: Double, explanation: AgentExplanation? = nil, device: String = "phone"
    ) -> GrantModel {
        GrantModel(
            id: GrantRef(box: box, id: id), state: .active, tier: tier, title: title, summary: "",
            explanation: explanation, claimedJob: AgentText(job), claimedHarness: AgentText("claude-code"),
            requester: .job, profile: "github-worker", repos: [], mode: "user", capabilities: capabilities,
            decidedBy: .device, deviceName: device, parent: nil, children: [], createdAt: ago(minutesOld + 4),
            lastUsedAt: ago(3), idleExpiresAt: now.addingTimeInterval(minutesLeft * 60),
            maxExpiresAt: now.addingTimeInterval(minutesLeft * 60 + 7 * 3600), ending: nil, reportedAt: now,
            startedAt: ago(minutesOld))
    }

    static let grantWithLongNames = grant(
        "g_10ng", box: "integration-runner-eu-central", tier: .strong, title: "k8s-operator on staging",
        job: "rotate-the-build-runner-second-attempt", capabilities: strong.content!.capabilities, minutesOld: 96,
        minutesLeft: 41, device: "the phone in the kitchen drawer")

    static func session(waiting: Bool) -> FixtureSession {
        let session = FixtureSession(fixtures, pending: waiting ? [strong, normal] : [])
        session.fixtureRoster.boxes = [
            BoxModel(
                id: "atlas", kind: "macos", isEnforced: false, keyFingerprint: "0718293a4b5c6d7e", lastSeenAt: now,
                isFresh: true, pending: waiting ? 1 : 0, activeGrants: 18),
            BoxModel(
                id: "harbor", kind: "linux", isEnforced: true, keyFingerprint: "41c07a2e51f39b1d", lastSeenAt: now,
                isFresh: true, pending: waiting ? 1 : 0, activeGrants: 15),
        ]
        session.fixtureGrants.grants =
            [
                grant(
                    "g_12cc", box: "harbor", tier: .strong, title: "k8s-operator on staging", job: "rotate-runner",
                    capabilities: [
                        capability("Operate the staging cluster", "k8s:staging#edit", .strong, .write, ["staging"])
                    ], minutesOld: 96, minutesLeft: 41,
                    explanation: AgentExplanation(
                        Explanation(
                            what: "Replace the build runner in staging.",
                            why: "The old runner has no disk space left, and every build fails since last night."))),
                grant(
                    "g_44de", box: "atlas", tier: .word, title: "github-worker on acme/webshop", job: "fix-login-redirect",
                    capabilities: Array(normal.content!.capabilities.prefix(2)), minutesOld: 29, minutesLeft: 23 * 60 + 30,
                    explanation: normal.content!.explanation),
            ] + fixtures.grants.filter { $0.tier == .auto }
        func earlier(_ content: RequestContent, _ box: String, _ state: RequestState, _ minutes: Double, _ note: String?)
            -> EarlierRequestModel
        {
            EarlierRequestModel(
                id: "ar_over\(Int(minutes))", box: box, title: content.title, content: content,
                resolution: ResolutionModel(
                    state: state, decision: state == .approved ? .approve : .deny, decidedBy: .device,
                    deviceName: "phone", at: ago(minutes), note: note))
        }
        let notes = request(
            id: "ar_1", box: "atlas", enforced: false, tier: .word, severity: .elevated, title: "docs-writer",
            job: "release-notes", parent: nil, observed: nil,
            what: "Publish the release notes to the documentation site.", why: "The release is out.", capabilities: [],
            risks: [], repos: [], idleHours: 1, maxHours: 2, minutesLeft: 1)
        session.fixturePending.earlier = [
            earlier(normal.content!, "atlas", .approved, 29, nil),
            earlier(notes.content!, "atlas", .denied, 1021, "use the docs-writer profile"),
        ]
        session.fixturePending.lastAskedAt = ago(1021)
        session.fixtureActivity.days = [
            DayStats(
                day: "2026-12-22", box: "harbor", auto: 214, word: 1, strong: 1, denied: 1, asked: 2, endedByOwner: 0)
        ]
        return session
    }
}
