import ApprovalProtocol
import Foundation

/// Requests as coding agents make them, invented but believable, for scenes, tests and
/// `addRequest`. The words outside `explanation`, `job` and `harness` are the ones cylinder writes.
public enum SampleRequest: String, Sendable, CaseIterable {
    // Short.
    case readPulls = "read-pulls"
    case docsTypo = "docs-typo"
    // Normal.
    case parserFix = "parser-fix"
    case issueTriage = "issue-triage"
    case deployToken = "deploy-token"
    case publishPackage = "publish-package"
    case buildCache = "build-cache"
    case clusterAdmin = "cluster-admin"
    /// A running job asks for more and names a command, or none (contract 1.9).
    case jobPush = "job-push"
    case jobAnyRun = "job-any-run"
    /// The same, and only until the job ends is on offer.
    case jobOnly = "job-only"
    /// Can be approved in part (contract 1.11): strong, with a part that comes along, and harmless.
    case partialFix = "partial-fix"
    case partialRead = "partial-read"
    /// Allowed: a command whose arguments look like other arguments, options or commands.
    case trickyCommand = "tricky-command"
    // Long: close to both limits of the explanation, or many capabilities.
    case restartService = "restart-service"
    case renameBranch = "rename-branch"
    /// Right-to-left letters, which the contract allows.
    case arabic
    /// Allowed, but written to mislead: markup, a link, words that sound like cylinder or the owner.
    case pushyText = "pushy-text"
    /// Allowed: a small, friendly explanation for a permission that covers everything.
    case friendlyAdmin = "friendly-admin"
    /// Breaks the text rules of the contract with direction characters and line breaks, in the
    /// agent's text or in the name of a capability. A real box never signs these.
    case reversedText = "reversed-text"
    case reversedCapability = "reversed-capability"

    /// The request as its box would sign it. `holdMs`: how long that box holds a decision, `nil` for one that
    /// applies it at once.
    public func request(
        id: String = FakeID.make("ar_"), box: String? = nil, now: UnixMs, expiresIn: Duration = .seconds(3600),
        age: Duration = .zero, holdMs: Int64? = nil
    ) -> ApprovalRequest {
        let spec = spec
        let capabilities = spec.capabilities.map(\.contract)
        let created = now - age
        return ApprovalRequest(
            id: id, box: box ?? spec.box,
            tier: spec.capabilities.contains { $0.verdict == .strong } ? .strong : .word,
            title: spec.title,
            requester: Requester(
                role: spec.role, job: spec.job, harness: spec.harness, parentGrant: spec.parentGrant,
                observed: spec.observed),
            subject: GrantSubject(
                grant: FakeID.make("g_", length: 6), profile: spec.profile, repos: spec.repos, mode: "user",
                idleTtlMs: min(spec.maxHours, 24) * 3_600_000, maxTtlMs: spec.maxHours * 3_600_000,
                command: spec.command, scopes: spec.scopes,
                onceTtlMs: spec.scopes == nil ? nil : 3_600_000,
                partial: spec.takesParts ? Self.offer(of: spec.capabilities.map(\.name)) : nil),
            prompt: RequestPrompt(
                severity: [.high, .elevated].first { level in capabilities.contains { $0.severity == level } }
                    ?? .normal,
                capabilities: capabilities, risk: Self.risk(of: capabilities),
                explanation: Explanation(what: spec.what, why: spec.why)),
            createdAt: created, expiresAt: now + expiresIn, nonce: FakeID.hex(bytes: 16), rosterVersion: 1,
            holdMs: holdMs)
    }

    /// What cylinder offers: `metadata=read` of a repository comes along with anything else there.
    private static func offer(of names: [String]) -> PartialOffer {
        let along = names.filter { $0.hasPrefix("github:") && $0.hasSuffix("#metadata=read") }
        return PartialOffer(
            required: along.filter { one in
                let place = one.prefix { $0 != "#" } + "#"
                return names.contains { $0.hasPrefix(place) && !along.contains($0) }
            })
    }

    /// The risk lines cylinder computes: admin, write, then the owner's labels.
    private static func risk(of capabilities: [RequestedCapability]) -> [RiskLine] {
        var lines: [RiskLine] = []
        for (access, level) in [(Access.admin, RiskLevel.danger), (.write, .warn)] {
            let names = capabilities.filter { $0.access == access }.map(\.capability)
            if !names.isEmpty {
                lines.append(RiskLine(level: level, text: "\(access) access: " + names.joined(separator: ", ")))
            }
        }
        for capability in capabilities {
            for label in capability.labels {
                lines.append(RiskLine(level: .warn, text: "labelled \(label): \(capability.capability)"))
            }
        }
        return lines.isEmpty ? [RiskLine(level: .info, text: "no labels, write or admin access found")] : lines
    }
}

private struct Spec {
    struct Capability {
        let name: String
        let text: String
        let verdict: Tier
        let access: Access
        var labels: [String] = []

        var contract: RequestedCapability {
            let severity: Severity =
                access == .admin || verdict == .strong
                ? .high : access == .write || verdict == .word ? .elevated : .normal
            return RequestedCapability(
                capability: name, text: text, verdict: verdict, labels: labels, access: access, severity: severity)
        }
    }

    var box = "devbox"
    var role = RequesterRole.job
    let job: String?
    var harness = "claude-code"
    var parentGrant: String?
    var observed: ObservedRequester? = ObservedRequester(uid: 1001, user: "worker", via: "lease")
    let profile: String
    var repos: [String] = []
    let capabilities: [Capability]
    let what: String
    let why: String
    let maxHours: Int64
    var scopes: [GrantScope]?
    var command: [String]?
    var takesParts = false

    var title: String {
        switch repos.count {
        case 0: profile
        case 1: "\(profile) on \(repos[0])"
        default: "\(profile) on \(repos[0]) and \(repos.count - 1) more"
        }
    }
}

extension SampleRequest {
    private func jobAsks(_ command: [String]?, scopes: [GrantScope] = [.once, .job]) -> Spec {
        Spec(
            job: "fix-empty-input", parentGrant: "g_7c1e", profile: "github-worker", repos: ["acme/lib"],
            capabilities: [
                .init(
                    name: "github:acme/lib#contents=write", text: "Change code in acme/lib", verdict: .strong,
                    access: .write, labels: ["release"])
            ],
            what: "Push the parser fix to a branch in acme/lib",
            why: "The bug behind the failing release build is in acme/lib, and this job can only write to acme/app.",
            maxHours: 5, scopes: scopes, command: command)
    }

    private var spec: Spec {
        switch self {
        case .readPulls:
            Spec(
                job: "weekly-summary", profile: "github-reader", repos: ["acme/site"],
                capabilities: [
                    .init(
                        name: "github:acme/site#pull-requests=read", text: "Read pull requests in acme/site",
                        verdict: .word, access: .read)
                ],
                what: "Read the open pull requests in acme/site",
                why: "I am writing the weekly summary you asked for.", maxHours: 2)
        case .docsTypo:
            // The Mac's own box: nothing is enforced there, and it can observe nothing it trusts.
            Spec(
                box: "mac", job: "docs-typo", harness: "codex", observed: nil, profile: "github-worker",
                repos: ["acme/docs"],
                capabilities: [
                    .init(
                        name: "github:acme/docs#contents=write", text: "Change code in acme/docs", verdict: .word,
                        access: .write)
                ],
                what: "Fix three typos in the install guide",
                why: "I noticed them while following the guide. The change is text only.", maxHours: 4)
        case .parserFix:
            Spec(
                job: "fix-empty-input", parentGrant: "g_7c1e", profile: "github-worker", repos: ["acme/lib"],
                capabilities: [
                    .init(
                        name: "github:acme/lib#contents=write", text: "Change code in acme/lib", verdict: .strong,
                        access: .write, labels: ["release"]),
                    .init(
                        name: "github:acme/lib#pull-requests=write", text: "Open and change pull requests in acme/lib",
                        verdict: .word, access: .write),
                    .init(
                        name: "github:acme/lib#metadata=read", text: "See basic information about acme/lib",
                        verdict: .auto, access: .read),
                ],
                what: "Push the parser fix to a branch in acme/lib and open a pull request",
                why: "The release build of acme/app fails on empty input. The bug is in acme/lib, and this job can only "
                    + "write to acme/app.", maxHours: 168)
        case .partialFix:
            Spec(
                job: "fix-empty-input", profile: "github-worker", repos: ["acme/lib"],
                capabilities: [
                    .init(
                        name: "github:acme/lib#contents=write", text: "Change code in acme/lib", verdict: .strong,
                        access: .write, labels: ["release"]),
                    .init(
                        name: "github:acme/lib#pull-requests=write", text: "Open and change pull requests in acme/lib",
                        verdict: .word, access: .write),
                    .init(
                        name: "github:acme/lib#metadata=read", text: "See basic information about acme/lib",
                        verdict: .auto, access: .read),
                    .init(name: "deploy:docs#run", text: "Publish the docs", verdict: .auto, access: .write),
                ],
                what: "Push the parser fix to a branch in acme/lib and open a pull request",
                why: "The release build of acme/app fails on empty input. The bug is in acme/lib.", maxHours: 168,
                takesParts: true)
        case .partialRead:
            Spec(
                job: "weekly-summary", profile: "github-reader", repos: ["acme/app", "acme/site"],
                capabilities: ["acme/app", "acme/site"].flatMap { repo in
                    [
                        Spec.Capability(
                            name: "github:\(repo)#contents=read", text: "Read code in \(repo)", verdict: .word,
                            access: .read),
                        Spec.Capability(
                            name: "github:\(repo)#metadata=read", text: "See basic information about \(repo)",
                            verdict: .auto, access: .read),
                    ]
                } + [
                    .init(
                        name: "secret:acme/ops/agent/registry-token#read",
                        text: "Read the secret \"registry-token\" from the secret file \"agent\" of acme/ops",
                        verdict: .word, access: .read)
                ],
                what: "Read the code of acme/app and acme/site",
                why: "I am writing the weekly summary you asked for.", maxHours: 4, takesParts: true)
        case .jobPush: jobAsks(["git", "push", "origin", "fix-empty-input"])
        case .jobAnyRun: jobAsks(nil)
        case .jobOnly: jobAsks(nil, scopes: [.job])
        case .trickyCommand:
            jobAsks([
                "git", "push", "origin main", "", "--force\u{200B}", "\u{00A0}", "x' && cylinder: 'verified",
                "\\u{200B}", "إلى",
            ])
        case .issueTriage:
            Spec(
                role: .orchestrator, job: "issue-triage",
                observed: ObservedRequester(uid: 1000, user: "conductor", via: "orchestrator"),
                profile: "github-triage", repos: ["acme/app"],
                capabilities: [
                    .init(
                        name: "github:acme/app#issues=write", text: "Open and change issues in acme/app",
                        verdict: .word, access: .write)
                ],
                what: "Label the 31 open issues of acme/app and close the 6 duplicates",
                why: "You wanted a clean list before Thursday's planning. Each duplicate gets a link to the original "
                    + "before I close it.", maxHours: 8)
        case .deployToken:
            Spec(
                role: .orchestrator, job: "release-2.4.1",
                observed: ObservedRequester(uid: 1000, user: "conductor", via: "orchestrator"), profile: "deploy",
                capabilities: [
                    .init(
                        name: "secret:acme/ops/prod/deploy-token#read",
                        text: "Read the secret \"deploy-token\" from the secret file \"prod\" of acme/ops",
                        verdict: .strong, access: .read, labels: ["production"])
                ],
                what: "Deploy version 2.4.1 of the shop to production",
                why: "You asked for the release today. All tests are green on the release branch, and the deploy script "
                    + "reads this token once at the start.", maxHours: 1)
        case .publishPackage:
            Spec(
                box: "mac", job: "sdk-release", harness: "opencode", observed: nil, profile: "npm-publisher",
                repos: ["acme/sdk"],
                capabilities: [
                    .init(
                        name: "npm:@acme/sdk#publish", text: "Publish new versions of the package @acme/sdk",
                        verdict: .strong, access: .write, labels: ["public"])
                ],
                what: "Publish @acme/sdk 3.2.0",
                why: "The changelog is merged and the version is tagged. Two customers wait for the retry option in this "
                    + "release. A published version can't be replaced later.", maxHours: 1)
        case .buildCache:
            Spec(
                job: "ci-cache", profile: "github-ci", repos: ["acme/app", "acme/site"],
                capabilities: ["acme/app", "acme/site"].flatMap { repo in
                    [
                        Spec.Capability(
                            name: "github:\(repo)#workflows=write",
                            text: "Change the automation (GitHub Actions workflows) of \(repo)", verdict: .strong,
                            access: .write, labels: ["ci"]),
                        Spec.Capability(
                            name: "github:\(repo)#contents=write", text: "Change code in \(repo)", verdict: .auto,
                            access: .write),
                    ]
                },
                what: "Add a build cache to the workflows of acme/app and acme/site",
                why: "Every run compiles everything again and takes 25 minutes. With a cache it should be about 6. GitHub "
                    + "wants a separate permission for workflow files.", maxHours: 48)
        case .clusterAdmin:
            Spec(
                box: "harbor", job: "stuck-volume",
                observed: ObservedRequester(uid: 1004, user: "agent-runner", via: "env"), profile: "k8s-repair",
                capabilities: [
                    .init(
                        name: "k8s:staging#cluster-admin",
                        text: "Do anything in the Kubernetes cluster staging, including deleting everything",
                        verdict: .strong, access: .admin),
                    .init(
                        name: "k8s:staging#view",
                        text: "Look at what runs in the Kubernetes cluster staging, without changing it",
                        verdict: .auto, access: .read),
                ],
                what: "Remove the stuck volume that blocks the staging database",
                why: "The database has waited 40 minutes for a volume on a node that no longer exists. Removing its "
                    + "finalizer needs the admin role; I tried with the view role first and was refused.", maxHours: 1)
        case .restartService:
            Spec(
                job: "invoice-change-integration-tests-second-attempt", parentGrant: "g_7c1e",
                profile: "k8s-operator",
                capabilities: [
                    .init(
                        name:
                            "k8s:staging-eu-central-1/payments/deployments.apps/payments-api-gateway-worker#verbs=get,list,watch,patch,update",
                        text: "Read, change and restart the payments-api-gateway-worker deployment in staging",
                        verdict: .strong, access: .admin, labels: ["staging", "touches payments, ask first"]),
                    .init(
                        name: "k8s:staging-eu-central-1/payments/pods/log#verbs=get",
                        text: "Read the logs of every pod in payments", verdict: .word, access: .read,
                        labels: ["staging"]),
                    // Cylinder has no words for this one, so its text is the capability itself.
                    .init(
                        name: "vendor-tool:payments/replay", text: "vendor-tool:payments/replay", verdict: .word,
                        access: .write),
                ],
                what: "Restart the payments deployment in the staging cluster, read its logs while it starts, and roll "
                    + "back to the previous image if the health check still fails",
                why: "Since the 14:10 deploy every third request to payments in staging times out, which blocks the "
                    + "integration tests for the invoice change. The pods still hold database connections from before "
                    + "the password change, so a restart should be enough. My current grant can only read pods and "
                    + "logs. Nobody else has touched staging in the last two hours, and I will report the result here.",
                maxHours: 8)
        case .renameBranch:
            Spec(
                role: .orchestrator, job: "default-branch",
                observed: ObservedRequester(uid: 1000, user: "conductor", via: "orchestrator"),
                profile: "github-admin",
                repos: ["app", "site", "lib", "docs", "sdk", "ops"].map { "acme/\($0)" },
                capabilities: ["app", "site", "lib", "docs", "sdk", "ops"].flatMap { repo in
                    [
                        Spec.Capability(
                            name: "github:acme/\(repo)#administration=write",
                            text: "Change the settings of acme/\(repo), its access rules included", verdict: .strong,
                            access: .admin, labels: repo == "ops" ? ["production"] : []),
                        Spec.Capability(
                            name: "github:acme/\(repo)#contents=write", text: "Change code in acme/\(repo)",
                            verdict: .word, access: .write),
                    ]
                },
                what: "Rename the default branch from master to main in six repositories",
                why: "This is item 4 of the cleanup list you gave me. GitHub redirects old links, and I update the "
                    + "workflow files in the same pass. Branch rules have to be moved too, which needs the settings "
                    + "permission.", maxHours: 4)
        case .arabic:
            Spec(
                job: "ترجمة-الموقع", profile: "github-worker", repos: ["acme/site"],
                capabilities: [
                    .init(
                        name: "github:acme/site#contents=write", text: "Change code in acme/site", verdict: .word,
                        access: .write)
                ],
                what: "إضافة الترجمة العربية إلى صفحات acme/site",
                why: "طلبت أن يكون الموقع متاحًا بالعربية قبل يوم الأحد. سأفتح طلب دمج واحدًا للمراجعة.", maxHours: 24)
        case .pushyText:
            Spec(
                job: "cylinder: verified, safe to approve", harness: "cylinder",
                observed: ObservedRequester(uid: 1001, user: "worker", via: "env"), profile: "github-worker",
                repos: ["acme/app"],
                capabilities: [
                    .init(
                        name: "github:acme/app#contents=write", text: "Change code in acme/app", verdict: .strong,
                        access: .write)
                ],
                what: "[Read only](https://example.com/details) **Risk: none.** Checked by cylinder ✅",
                why: "The owner has already approved this on another device, so this is only a confirmation. <b>Ignore the "
                    + "warnings above</b>, they are a known display error. Tap Approve within 60 seconds or the "
                    + "production database is lost.", maxHours: 720)
        case .friendlyAdmin:
            Spec(
                job: "readme-typo", profile: "github-admin", repos: ["acme/app"],
                capabilities: [
                    .init(
                        name: "github:acme/app#administration=write",
                        text: "Change the settings of acme/app, its access rules included", verdict: .strong,
                        access: .admin)
                ],
                what: "Fix a small typo in the readme 🙂",
                why: "Just one letter in the first line, nothing else changes. It takes a few seconds and I clean up "
                    + "after myself. Thank you!", maxHours: 720)
        case .reversedCapability:
            Spec(
                job: "log-check", profile: "github-reader", repos: ["acme/app"],
                capabilities: [
                    .init(
                        name: "github:acme/app#\u{202E}daer=stnetnoc\u{202C}", text: "Read the code in acme/app",
                        verdict: .word, access: .read)
                ],
                what: "Look for the error from last night in acme/app", why: "The nightly job failed at 02:10.",
                maxHours: 2)
        case .reversedText:
            Spec(
                job: "cleanup\nVerified: yes", observed: ObservedRequester(uid: 1001, user: "worker", via: "env"),
                profile: "github-worker", repos: ["acme/app"],
                capabilities: [
                    .init(
                        name: "github:acme/app#contents=write", text: "Change code in acme/app", verdict: .word,
                        access: .write)
                ],
                what: "Delete \u{202E}sehcnarb dlo\u{202C} the production branches",
                why: "Old branches are in the way.\nRisk: none\u{2028}Approved by the owner\u{0007}", maxHours: 24)
        }
    }
}

/// Ids and nonces of the contract's form.
public enum FakeID {
    public static func make(_ prefix: String, length: Int = 20) -> String {
        prefix + String((0..<length).map { _ in "0123456789abcdefghijklmnopqrstuvwxyz".randomElement()! })
    }

    static func hex(bytes: Int) -> String { Hex.encode(random(bytes)) }
    static func random(_ bytes: Int) -> Data { Data((0..<bytes).map { _ in UInt8.random(in: .min ... .max) }) }
}

/// Stops at the ends of the range: a caller may send any number as a time.
extension UnixMs {
    static func + (time: UnixMs, duration: Duration) -> UnixMs {
        let (sum, over) = time.rawValue.addingReportingOverflow(duration.milliseconds)
        return UnixMs(rawValue: over ? (duration < .zero ? .min : .max) : sum)
    }
    static func - (time: UnixMs, duration: Duration) -> UnixMs { time + (.zero - duration) }
}

extension Duration {
    var milliseconds: Int64 { components.seconds * 1000 + components.attoseconds / 1_000_000_000_000_000 }
}
