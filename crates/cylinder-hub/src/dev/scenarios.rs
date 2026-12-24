//! Made-up requests and grants that read like real ones. The app screens are designed and tested
//! with these texts, so they use the words `cy` writes.

use cylinder_approval::{Access, Capability, Explanation, Risk, RiskLevel, Severity, Verdict};

/// One thing an agent might ask for.
#[derive(Debug, Clone, Copy)]
pub struct Scenario {
    /// Its name on the command line.
    pub name: &'static str,
    /// `auto`, `word` or `strong`.
    pub tier: &'static str,
    pub profile: &'static str,
    pub repos: &'static [&'static str],
    /// Whether a job asks for more than its grant has.
    pub job_asks: bool,
    pub job: &'static str,
    pub harness: &'static str,
    /// Capability, verdict, labels, words.
    pub capabilities: &'static [(
        &'static str,
        &'static str,
        &'static [&'static str],
        &'static str,
    )],
    pub what: &'static str,
    pub why: &'static str,
    pub max_ttl_h: i64,
}

pub const ALL: &[Scenario] = &[
    Scenario {
        name: "parser-fix",
        tier: "strong",
        profile: "github-worker",
        repos: &["acme/lib"],
        job_asks: true,
        job: "fix-123",
        harness: "claude-code",
        capabilities: &[
            (
                "github:acme/lib#contents=write",
                "strong",
                &["release"],
                "Change code in acme/lib",
            ),
            (
                "github:acme/lib#pull-requests=write",
                "auto",
                &[],
                "Open and change pull requests in acme/lib",
            ),
        ],
        what: "Push the parser fix to a branch in acme/lib and open a pull request",
        why: "The release build fails on empty input. The fix belongs in acme/lib, and this job can only write to acme/app.",
        max_ttl_h: 168,
    },
    Scenario {
        name: "read-lib",
        tier: "word",
        profile: "github-reader",
        repos: &["acme/lib"],
        job_asks: true,
        job: "docs-7",
        harness: "codex",
        capabilities: &[
            (
                "github:acme/lib#contents=read",
                "word",
                &[],
                "Read the code in acme/lib",
            ),
            (
                "github:acme/lib#metadata=read",
                "auto",
                &[],
                "See basic information about acme/lib",
            ),
        ],
        what: "Read how acme/lib parses dates",
        why: "The date examples in the acme/app guide are wrong, and the code that defines the format is in acme/lib.",
        max_ttl_h: 24,
    },
    Scenario {
        name: "deploy-key",
        tier: "strong",
        profile: "deploy",
        repos: &[],
        job_asks: false,
        job: "deploy-42",
        harness: "claude-code",
        capabilities: &[(
            "secret:acme/ops/prod/deploy-token#read",
            "strong",
            &["production"],
            "Read the secret \"deploy-token\" from the secret file \"prod\" of acme/ops",
        )],
        what: "Deploy version 2.4.1 of the shop to production",
        why: "You asked for the release today. The tests are green, and the deploy script reads this token once at the start.",
        max_ttl_h: 1,
    },
    Scenario {
        name: "cluster-admin",
        tier: "strong",
        profile: "k8s-repair",
        repos: &[],
        job_asks: false,
        job: "ops-9",
        harness: "claude-code",
        capabilities: &[
            (
                "k8s:staging#cluster-admin",
                "strong",
                &[],
                "Do anything in the Kubernetes cluster staging, including deleting everything",
            ),
            (
                "k8s:staging#view",
                "auto",
                &[],
                "Look at what runs in the Kubernetes cluster staging, without changing it",
            ),
        ],
        what: "Remove the stuck volume that blocks the staging database",
        why: "The database pod has been waiting for 40 minutes on a volume of a node that no longer exists. Deleting its finalizer needs the admin role; the view role only shows it.",
        max_ttl_h: 1,
    },
    Scenario {
        name: "workflow",
        tier: "strong",
        profile: "github-ci",
        repos: &["acme/app", "acme/site"],
        job_asks: false,
        job: "ci-cache",
        harness: "opencode",
        capabilities: &[
            (
                "github:acme/app#workflows=write",
                "strong",
                &["ci"],
                "Change the automation (GitHub Actions workflows) of acme/app",
            ),
            (
                "github:acme/site#workflows=write",
                "strong",
                &["ci"],
                "Change the automation (GitHub Actions workflows) of acme/site",
            ),
            (
                "github:acme/app#contents=write",
                "auto",
                &[],
                "Change code in acme/app",
            ),
            (
                "github:acme/site#contents=write",
                "auto",
                &[],
                "Change code in acme/site",
            ),
        ],
        what: "Add a build cache to the workflows of acme/app and acme/site",
        why: "Each run compiles everything again and takes 25 minutes. A cache brings it to about 6, and GitHub wants a separate permission for workflow files.",
        max_ttl_h: 48,
    },
    Scenario {
        name: "issues",
        tier: "word",
        profile: "github-triage",
        repos: &["acme/app"],
        job_asks: false,
        job: "triage",
        harness: "claude-code",
        capabilities: &[(
            "github:acme/app#issues=write",
            "word",
            &[],
            "Open and change issues in acme/app",
        )],
        what: "Label the 31 open issues of acme/app and close the duplicates",
        why: "You asked for a clean issue list before the planning on Thursday. I found 6 duplicates and link the original in each before closing it.",
        max_ttl_h: 8,
    },
    Scenario {
        name: "release",
        tier: "strong",
        profile: "release",
        repos: &["acme/app", "acme/lib"],
        job_asks: false,
        job: "release-2",
        harness: "claude-code",
        capabilities: &[
            (
                "github:acme/app#contents=write",
                "strong",
                &[],
                "Change code in acme/app",
            ),
            (
                "github:acme/app#issues=write",
                "word",
                &[],
                "Open and change issues in acme/app",
            ),
            ("github:acme/app#metadata=read", "auto", &[], "See acme/app"),
            (
                "github:acme/lib#contents=read",
                "auto",
                &[],
                "Read code in acme/lib",
            ),
            ("github:acme/lib#metadata=read", "auto", &[], "See acme/lib"),
            (
                "secret:acme/ops/prod/registry-token#read",
                "strong",
                &[],
                "Read the secret registry-token of acme/ops",
            ),
        ],
        what: "Release version 2 of acme/app and close its issues",
        why: "The release is planned for today, and the build of acme/app needs acme/lib.",
        max_ttl_h: 24,
    },
    Scenario {
        name: "app-work",
        tier: "auto",
        profile: "github-worker",
        repos: &["acme/app"],
        job_asks: false,
        job: "app-work",
        harness: "claude-code",
        capabilities: &[
            (
                "github:acme/app#contents=write",
                "auto",
                &[],
                "Change code in acme/app",
            ),
            (
                "github:acme/app#pull-requests=write",
                "auto",
                &[],
                "Open and change pull requests in acme/app",
            ),
        ],
        what: "Work on acme/app",
        why: "The job fixes the failing checkout test.",
        max_ttl_h: 168,
    },
    Scenario {
        name: "app-read",
        tier: "auto",
        profile: "github-reader",
        repos: &["acme/app"],
        job_asks: false,
        job: "review",
        harness: "codex",
        capabilities: &[(
            "github:acme/app#contents=read",
            "auto",
            &[],
            "Read the code in acme/app",
        )],
        what: "Review a pull request in acme/app",
        why: "The review needs the files around the change.",
        max_ttl_h: 24,
    },
];

pub fn find(name: &str) -> Option<&'static Scenario> {
    ALL.iter().find(|s| s.name == name)
}

impl Scenario {
    /// `github-worker on acme/lib`.
    pub fn title(&self) -> String {
        match self.repos {
            [] => self.profile.to_owned(),
            [one] => format!("{} on {one}", self.profile),
            [one, rest @ ..] => format!("{} on {one} and {} more", self.profile, rest.len()),
        }
    }

    pub fn explanation(&self) -> Explanation {
        Explanation {
            what: self.what.to_owned(),
            why: self.why.to_owned(),
        }
    }

    pub fn capabilities(&self) -> Vec<Capability> {
        self.capabilities
            .iter()
            .map(|(capability, verdict, labels, text)| {
                let access = if capability.contains("admin") {
                    Access::Admin
                } else if capability.ends_with("read") || capability.ends_with("view") {
                    Access::Read
                } else {
                    Access::Write
                };
                let verdict = match *verdict {
                    "strong" => Verdict::Strong,
                    "word" => Verdict::Word,
                    _ => Verdict::Auto,
                };
                let severity = if access == Access::Admin || verdict == Verdict::Strong {
                    Severity::High
                } else if access == Access::Write || verdict == Verdict::Word {
                    Severity::Elevated
                } else {
                    Severity::Normal
                };
                Capability {
                    capability: (*capability).to_owned(),
                    verdict,
                    labels: labels.iter().map(|l| (*l).to_owned()).collect(),
                    access,
                    severity,
                    text: (*text).to_owned(),
                    plugin: None,
                }
            })
            .collect()
    }

    pub fn risk(&self) -> Vec<Risk> {
        let capabilities = self.capabilities();
        let mut risk = Vec::new();
        for (access, level, name) in [
            (Access::Admin, RiskLevel::Danger, "admin"),
            (Access::Write, RiskLevel::Warn, "write"),
        ] {
            let of: Vec<&str> = capabilities
                .iter()
                .filter(|c| c.access == access)
                .map(|c| c.capability.as_str())
                .collect();
            if !of.is_empty() {
                risk.push(Risk {
                    level,
                    text: format!("{name} access: {}", of.join(", ")),
                });
            }
        }
        for c in &capabilities {
            for label in &c.labels {
                risk.push(Risk {
                    level: RiskLevel::Warn,
                    text: format!("labelled {label}: {}", c.capability),
                });
            }
        }
        if risk.is_empty() {
            risk.push(Risk {
                level: RiskLevel::Info,
                text: "no labels, write or admin access found".to_owned(),
            });
        }
        risk
    }
}
