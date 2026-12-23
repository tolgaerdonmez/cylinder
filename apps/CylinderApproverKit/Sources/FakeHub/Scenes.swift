// What each scene holds. How a scene answers (already decided, too late, revoked …) is in Calls.swift.
import ApprovalProtocol
import Foundation
import HubClient

extension FakeHub {
    /// Fills a hub that was just emptied, in the order of time, because `seq` rises with it.
    func fill() {
        let now = now
        var past = history(routine: scene == .busyDay ? 8000 : 60)
        for index in boxes.indices where boxes[index].name == "harbor" {
            boxes[index].lastSeen = now - .seconds(6 * 60)
        }

        // What the owner decided lately. The approved ones are the running grants with a story.
        let resolved: [(SampleRequest, hoursAgo: Double, RequestState, note: String?)] = [
            (.clusterAdmin, 49, .expired, nil),
            (.publishPackage, 26, .denied, "tag it as beta first"),
            (.issueTriage, 5, .approved, nil),
            (.buildCache, 3, .approved, "ok, but one repository first"),
        ]
        for (sample, hours, state, note) in resolved {
            let at = now - .seconds(hours * 3600)
            let asked = at - (state == .expired ? .seconds(3600) : .seconds(140))
            let request = sample.request(now: asked, expiresIn: .seconds(3600))
            past.append((asked, { hub in hub.hold(request) }))
            past.append((at, { hub in
                guard let index = hub.requests.firstIndex(where: { $0.row.id == request.id }) else { return }
                if state == .expired {
                    hub.settle(index, as: .expired, Resolution(decision: nil, decidedBy: .system, at: at))
                } else {
                    hub.decideOnStudio(index, state == .approved ? .approve : .deny, at: at, note: note)
                }
            }))
        }
        if scene == .expired {
            let request = SampleRequest.readPulls.request(now: now - .seconds(3780))
            past.append((request.createdAt, { $0.hold(request) }))
            past.append((request.expiresAt, { hub in
                guard let index = hub.requests.firstIndex(where: { $0.row.id == request.id }) else { return }
                hub.settle(index, as: .expired, Resolution(decision: nil, decidedBy: .system, at: request.expiresAt))
            }))
        }
        for grant in runningGrants() { past.append((grant.issuedAt, { $0.add(grant) })) }
        for (_, step) in past.sorted(by: { $0.at < $1.at }) { step(self) }
        for index in grants.indices where grants[index].lastUsedAt == nil {
            grants[index].lastUsedAt = max(grants[index].issuedAt, now - .seconds(60 * (index % 9 + 1)))
        }

        switch scene {
        case .quiet: break
        case .newDevice:
            // At once for a device that is paired already, else after the first pairing.
            if devices.contains(where: { $0.onRoster && $0.entry.id != studioID }) {
                later.append((now + .seconds(1), .deviceJoins))
            }
        case .strongOnly: pend(.restartService, expiresIn: 27)
        case .expired: pend(.deployToken, expiresIn: 0.5)
        case .forgedRequest: forge()
        case .hostile: mislead()
        case .decidedElsewhere, .submittedThenRefused:
            pend(.docsTypo, expiresIn: 41)
            pend(.parserFix, expiresIn: 52)
        case .jobAsks, .jobAsksOldHub:
            pend(.trickyCommand, expiresIn: 27)
            pend(.jobAnyRun, expiresIn: 41)
            pend(.jobPush, expiresIn: 52)
        case .inPart:
            pend(.partialRead, expiresIn: 41)
            pend(.partialFix, expiresIn: 52)
            pend(.parserFix, expiresIn: 27)
        case .orchestratorFirst:
            pend(.parserFix, expiresIn: 52)
            pend(.docsTypo, expiresIn: 41)
            let soon = SampleRequest.readPulls.request(
                now: now, expiresIn: .seconds(1800), age: .seconds(30), holdMs: holdMs)
            hold(soon)
            later.append((now + .seconds(10), .orchestratorDecides(request: soon.id)))
        case .busyDay:
            pend(.renameBranch, expiresIn: 58)
            pend(.docsTypo, expiresIn: 41)
            pend(.readPulls, expiresIn: 5)
            pend(.parserFix, expiresIn: 52)
        case .twoPending, .undoTooLate, .revoked, .clockSkew, .tooOld:
            pend(.readPulls, expiresIn: 5)
            pend(.parserFix, expiresIn: 52)
        }
    }

    private func pend(_ sample: SampleRequest, expiresIn minutes: Double) {
        hold(
            sample.request(
                now: now, expiresIn: .seconds(minutes * 60), age: .seconds(max(20, (60 - minutes) * 60)),
                holdMs: holdMs))
    }

    /// A request signed by its box, with its place in the feed.
    private func hold(_ request: ApprovalRequest) {
        guard let box = boxes.first(where: { $0.name == request.box }) else { return }
        put(box.key.seal(request, as: .request), row: HubRequest(request))
        log(asked(request))
    }

    // MARK: Forgeries

    /// What a program on the hub's machine, or a hub that lies, can put into the list. None of
    /// these was signed by the box it names, for the request it is listed as.
    private func forge() {
        let minute = Duration.seconds(60)
        func body(_ sample: SampleRequest, box: String = "devbox") -> ApprovalRequest {
            sample.request(box: box, now: now, expiresIn: minute * 45, age: minute * 15)
        }
        let devbox = boxes.first { $0.name == "devbox" }!.key

        // Not JSON, although the box signed it.
        let broken = body(.issueTriage)
        put(devbox.seal(Data(#"{"v":1,"id":"\#(broken.id)","kind":"grant","box":"#.utf8), as: .request), row: HubRequest(broken))

        // A box the owner never added, with its own good key.
        let stranger = body(.deployToken, box: "build-7")
        put(FakeKey.ed25519().seal(stranger, as: .request), row: HubRequest(stranger))

        // An old genuine request under a new id, listed as something harmless.
        let old = SampleRequest.clusterAdmin.request(box: "devbox", now: now, expiresIn: minute * 45, age: minute * 15)
        put(devbox.seal(old, as: .request), row: HubRequest(body(.readPulls)))

        // The signature of a small request under the bytes of a bigger one.
        let shown = body(.docsTypo)
        let changed = body(.parserFix)
        let signed = devbox.seal(shown, as: .request)
        let bytes = devbox.seal(changed, as: .request).bodyB64
        put(SignedObject(bodyB64: bytes, sig: signed.sig, key: signed.key), row: HubRequest(changed))

        // The newest, first in the list: a good request in every way, signed with another key.
        let forged = body(.buildCache)
        put(FakeKey.ed25519().seal(forged, as: .request), row: HubRequest(forged))
    }

    /// Requests with a good signature of their box. What misleads is what they say.
    private func mislead() {
        let devbox = boxes.first { $0.name == "devbox" }!.key
        pend(.reversedText, expiresIn: 33)
        pend(.reversedCapability, expiresIn: 34)

        // A kind of a newer cylinder: the owner's own policy would change.
        let base = SampleRequest.issueTriage.request(now: now, expiresIn: .seconds(3000), age: .seconds(600))
        var fields = try! JSONSerialization.jsonObject(with: ContractJSON.encoder().encode(base)) as! [String: Any]
        fields["kind"] = "config.change"
        fields["tier"] = "strong"
        fields["title"] = "change of the policy on devbox"
        fields["subject"] = [
            "files": [
                [
                    "name": "policy.toml", "old_hash": FakeID.hex(bytes: 32), "new_hash": FakeID.hex(bytes: 32),
                    "diff": "+\"github:acme/*#contents=write\" = \"auto\"",
                ]
            ]
        ]
        fields["prompt"] = [
            "severity": "high", "capabilities": [[String: Any]](),
            "risk": [["level": "danger", "text": "changes the owner's policy"]],
            "explanation": [
                "what": "Allow writing to acme repositories without asking",
                "why": "You approved the same request eleven times this week.",
            ],
        ]
        put(
            devbox.seal(try! JSONSerialization.data(withJSONObject: fields, options: .sortedKeys), as: .request),
            row: HubRequest(
                id: base.id, seq: 0, box: base.box, kind: RequestKind(rawValue: "config.change"), tier: .strong,
                severity: .high, title: "change of the policy on devbox", requester: HubRequest(base).requester,
                state: .pending, createdAt: base.createdAt, expiresAt: base.expiresAt, decidable: true))

        // The list calls it harmless; the signed body is a production secret.
        let secret = SampleRequest.deployToken.request(now: now, expiresIn: .seconds(3300), age: .seconds(300))
        let harmless = SampleRequest.readPulls.request(
            id: secret.id, now: now, expiresIn: .seconds(3300), age: .seconds(300))
        put(devbox.seal(secret, as: .request), row: HubRequest(harmless))

        pend(.pushyText, expiresIn: 57)
        pend(.friendlyAdmin, expiresIn: 59)
    }

    // MARK: Grants and history

    private func runningGrants() -> [FakeGrant] {
        let now = now
        func read(_ repo: String) -> [RequestedCapability] {
            [
                RequestedCapability(
                    capability: "github:\(repo)#contents=read", text: "Read the code in \(repo)", verdict: .auto,
                    labels: [], access: .read, severity: .normal)
            ]
        }
        // The grant that the job of `parser-fix` and `restart-service` already has.
        var list = [
            FakeGrant(
                box: "devbox", id: "g_7c1e", tier: .auto, title: "github-worker on acme/app",
                explanation: Explanation(
                    what: "Work on acme/app", why: "The job fixes the failing import of empty files."),
                job: "fix-empty-input", profile: "github-worker", repos: ["acme/app"], requester: .orchestrator,
                decidedBy: .policy,
                capabilities: [
                    RequestedCapability(
                        capability: "github:acme/app#contents=write", text: "Change code in acme/app", verdict: .auto,
                        labels: [], access: .write, severity: .elevated)
                ], createdAt: now - .seconds(7300), issuedAt: now - .seconds(7300), idleTtlMs: 86_400_000,
                maxTtlMs: 604_800_000),
            // On the box that answers late: ending it stays `queued` for a while.
            FakeGrant(
                box: "harbor", id: "g_12cc", tier: .word, title: "k8s-reader",
                explanation: Explanation(
                    what: "Watch the staging rollout", why: "You wanted to know when version 2.4.1 runs everywhere."),
                job: "rollout-watch", profile: "k8s-reader", requester: .orchestrator, decidedBy: .orchestrator,
                capabilities: [
                    RequestedCapability(
                        capability: "k8s:staging#view",
                        text: "Look at what runs in the Kubernetes cluster staging, without changing it",
                        verdict: .word, labels: [], access: .read, severity: .elevated)
                ], createdAt: now - .seconds(9100), issuedAt: now - .seconds(9000),
                lastUsedAt: now - .seconds(420), idleTtlMs: 28_800_000, maxTtlMs: 28_800_000),
        ]
        for index in 0..<(scene == .busyDay ? 31 : 9) {
            let work = Self.routineWork[index % Self.routineWork.count]
            let at = now - .seconds(600 + index * 840)
            list.append(
                FakeGrant(
                    box: index % 4 == 3 ? "mac" : "devbox", id: "g_auto\(index)", tier: .auto,
                    title: "github-reader on \(work.repo)", job: "\(work.job)-\(index + 1)",
                    harness: index % 3 == 0 ? "codex" : "claude-code", profile: "github-reader", repos: [work.repo],
                    parent: index == 0 || index == 1 ? "g_7c1e" : nil, decidedBy: .policy,
                    capabilities: read(work.repo), createdAt: at, issuedAt: at, idleTtlMs: 43_200_000,
                    maxTtlMs: 86_400_000))
        }
        return list
    }

    private static let routineWork: [(job: String, repo: String)] = [
        ("review", "acme/app"), ("nightly-tests", "acme/lib"), ("link-check", "acme/docs"),
        ("changelog", "acme/sdk"), ("dependency-check", "acme/site"),
    ]

    typealias Step = (at: UnixMs, step: (isolated FakeHub) -> Void)

    /// Two weeks of activity. `routine` events fall on the last ten hours; older days have fewer.
    private func history(routine: Int) -> [Step] {
        let now = now
        var steps: [Step] = []
        func add(_ entry: ActivityEvent) { steps.append((entry.at, { $0.log(entry) })) }

        let window = 36_000.0
        for day in 0..<14 {
            // Weekends are quiet, and no two days are alike.
            let count = day == 0 ? routine : [48, 71, 55, 90, 64, 12, 7][day % 7]
            for index in 0..<count {
                let at = now - .seconds(Double(day) * 86_400 + Double(index) * window / Double(count) + 30)
                let work = Self.routineWork[index % Self.routineWork.count]
                let box = index % 10 < 7 ? "devbox" : index % 10 < 9 ? "harbor" : "mac"
                let title: (action: String, text: String, by: DecidedBy?) =
                    switch index % 6 {
                    case 0, 1, 2: ("grant.approved", "github-reader on \(work.repo) approved", .policy)
                    case 3: ("lease.minted", "token for github-reader on \(work.repo)", nil)
                    case 4: ("git.push", "push to a branch of \(work.repo)", nil)
                    default: ("grant.expired", "github-reader on \(work.repo) expired", .system)
                    }
                add(
                    .init(
                        level: .routine, at: at, box: box, action: title.action, tier: .auto, decidedBy: title.by,
                        job: "\(work.job)-\(index % 12 + 1)", profile: "github-reader", requester: .job,
                        title: title.text, detail: title.by == .policy ? "by policy" : nil))
            }
        }

        func story(
            _ hours: Double, _ level: ActivityLevel, box: String = "devbox", _ action: String, _ title: String,
            detail: String? = nil, tier: Tier? = nil, by: DecidedBy? = nil, job: String? = nil,
            profile: String? = nil, role: RequesterRole? = nil
        ) {
            add(
                .init(
                    level: level, at: now - .seconds(hours * 3600), box: box, action: action, tier: tier,
                    decidedBy: by, job: job, profile: profile, requester: role, title: title, detail: detail))
        }
        story(1.4, .notable, "grant.denied", "npm-publisher on acme/lib denied", detail: "by policy: only the release job may publish", tier: .deny, by: .policy, job: "changelog-3", profile: "npm-publisher", role: .job)
        story(2.5, .notable, box: "harbor", "grant.approved", "k8s-reader approved", detail: "It only reads, and you asked for the rollout report.", tier: .word, by: .orchestrator, job: "rollout-watch", profile: "k8s-reader", role: .orchestrator)
        story(7.2, .notable, "grant.failed", "github-worker on acme/ops failed", detail: "GitHub answered 502 three times", tier: .auto, by: .policy, job: "dependency-check-2", profile: "github-worker", role: .job)
        story(27, .attention, box: "mac", "approval.waiting", "ssh-keys.register waits for the owner", detail: "at a terminal on mac")
        story(28, .attention, box: "mac", "grant.ended", "deploy ended", detail: "by the owner at a terminal", tier: .strong, by: .ownerKey, job: "release-2.4.0", profile: "deploy", role: .orchestrator)
        for (day, tier) in [(2, Tier.word), (3, .word), (3, .strong), (6, .word), (8, .strong), (9, .word), (12, .word)] {
            let hours = Double(day) * 24 + (tier == .word ? 2 : 4)
            let (title, profile) = tier == .word ? ("github-worker on acme/docs", "github-worker") : ("deploy", "deploy")
            story(hours + 0.1, .attention, "grant.pending", "\(title) requested", tier: tier, job: "docs-update", profile: profile, role: .job)
            story(hours, .attention, "grant.approved", "\(title) approved", detail: "at a terminal", tier: tier, by: .ownerKey, job: "docs-update", profile: profile, role: .job)
        }
        return steps
    }
}
