//! Manifest parsing, validation, field checks and diffs.

use cylinder_plugin_sdk::manifest::{Fields, Manifest, diff};
use serde_json::json;

const BASE: &str = r#"
name = "greeter"
version = "1.0.0"
command = ["python3", "plugin.py"]
provides = ["greeter"]
[[listen]]
event = "state/changed"
mode = "waterfall"
[providers.sample]
[providers.sample.access.join]
words = "Join {resource}"
reach = "write"
variables = ["SAMPLE_KEY"]
[compensators."greeter.cleanup"]
payload = { item = "string", count = "integer?" }
[config]
greeting = "string?"
"#;

fn parse(text: &str) -> Result<Manifest, cylinder_plugin_sdk::ManifestError> {
    Manifest::parse(text, "cylinder-plugin.toml")
}

#[test]
fn a_valid_manifest_parses_with_its_kinds() {
    let m = parse(BASE).unwrap();
    let kinds = m.kinds();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains_key("greeter.cleanup"));
    assert!(kinds.contains_key("greeter.sample.revoke"));
    let wired = m.wired();
    assert_eq!(wired.services, vec!["greeter"]);
    assert_eq!(wired.listen[0].event, "state/changed");
}

#[test]
fn errors_name_the_file_and_key() {
    let err = parse(&BASE.replace("mode = \"waterfall\"", "mode = \"sometimes\"")).unwrap_err();
    assert_eq!(err.file.as_deref(), Some("cylinder-plugin.toml"));
    assert!(err.line.is_some(), "{err}");
    assert!(err.to_string().contains("sometimes"), "{err}");

    let cases = [
        (
            BASE.replace("name = \"greeter\"", "name = \"Greeter\""),
            "name",
        ),
        (
            format!("protocol = \"cylinder-plugin/9\"\n{BASE}"),
            "protocol",
        ),
        (
            BASE.replace("command = [\"python3\", \"plugin.py\"]", ""),
            "command",
        ),
        (
            BASE.replace("greeter.cleanup", "other.cleanup"),
            "compensators.other.cleanup",
        ),
        (
            BASE.replace("\"string?\"\n", "\"text\"\n"),
            "config.greeting",
        ),
        (
            BASE.replace(
                "provides = [\"greeter\"]",
                "provides = [\"greeter\", \"greeter\"]",
            ),
            "provides.1",
        ),
        (
            BASE.replace(
                "[providers.sample]",
                "[providers.sample]\nissue = \"./i.sh\"",
            ),
            "providers.sample",
        ),
    ];
    for (text, path) in cases {
        let err = parse(&text).unwrap_err();
        assert_eq!(err.path, path, "{err}");
    }
}

#[test]
fn script_manifests_follow_their_rules() {
    let ok = r#"
name = "deploy"
version = "1"
kind = "script"
[providers.deploy-box]
per = "grant"
issue = "./issue.sh"
revoke = "./revoke.sh"
[providers.deploy-box.access.run]
words = "Deploy to {resource}"
reach = "write"
[[listen]]
event = "grant/issued"
mode = "parallel"
run = "./notify.sh"
[commands.status]
run = "./status.sh"
"#;
    parse(ok).unwrap();
    let with_service = ok.replace("kind = \"script\"", "kind = \"script\"\nprovides = [\"x\"]");
    let err = parse(&with_service).unwrap_err();
    assert_eq!(err.path, "provides", "{err}");
    assert!(
        err.message.contains("script plugins cannot declare"),
        "{err}"
    );
    let missing_run = ok.replace("run = \"./status.sh\"\n", "");
    assert_eq!(parse(&missing_run).unwrap_err().path, "commands.status.run");
}

#[test]
fn fields_validate_records() {
    let fields = Fields(
        [
            ("item".to_owned(), "string".to_owned()),
            ("count".to_owned(), "integer?".to_owned()),
        ]
        .into_iter()
        .collect(),
    );
    fields.validate(&json!({ "item": "a" })).unwrap();
    fields
        .validate(&json!({ "item": "a", "count": 3 }))
        .unwrap();
    assert!(
        fields
            .validate(&json!({}))
            .unwrap_err()
            .contains("missing field `item`")
    );
    assert!(
        fields
            .validate(&json!({ "item": 1 }))
            .unwrap_err()
            .contains("must be string")
    );
    assert!(
        fields
            .validate(&json!({ "item": "a", "x": 1 }))
            .unwrap_err()
            .contains("unknown field `x`")
    );
    assert!(
        fields
            .validate(&json!({ "item": "a", "count": 1.5 }))
            .is_err()
    );
    assert!(fields.validate(&json!([1])).is_err());
    Fields::default()
        .validate(&serde_json::Value::Null)
        .unwrap();
}

#[test]
fn diff_names_what_changed() {
    let old = parse(BASE).unwrap();
    let new = parse(
        &BASE
            .replace(
                "version = \"1.0.0\"",
                "version = \"1.1.0\"\nintents = [\"talks to example.com\"]",
            )
            .replace(
                "[providers.sample]",
                "[[listen]]\nevent = \"render/output\"\nmode = \"waterfall\"\n[providers.sample]",
            ),
    )
    .unwrap();
    let changes = diff(&old, &new);
    let has = |field: &str, change: &str, value: &str| {
        changes
            .iter()
            .any(|c| c.field == field && c.change == change && c.value.contains(value))
    };
    assert!(has("version", "changed", "1.0.0 -> 1.1.0"), "{changes:?}");
    assert!(
        has("listen", "added", "render/output (waterfall)"),
        "{changes:?}"
    );
    assert!(has("intents", "added", "example.com"), "{changes:?}");
    assert_eq!(diff(&old, &old), Vec::new());
}

#[test]
fn a_guard_is_declared_shown_and_diffed() {
    let plain = parse(BASE).unwrap();
    assert!(!plain.wired().guard);
    let shown = |m: &Manifest| {
        let line = m.summary().into_iter().find(|(key, _)| key == "guard");
        line.unwrap().1
    };
    assert_eq!(shown(&plain), "none");
    let with = |guard: &str| {
        BASE.replace(
            "[providers.sample]",
            &format!("{guard}\n[providers.sample]"),
        )
    };
    let guarded = parse(&with("[guard]\ndescription = \"no writes at night\"")).unwrap();
    assert!(guarded.wired().guard);
    let line = shown(&guarded);
    assert!(line.contains("every new request"), "{line}");
    assert!(line.contains("no writes at night"), "{line}");
    let changes = diff(&plain, &guarded);
    assert!(
        changes
            .iter()
            .any(|c| c.field == "guard" && c.change == "added")
    );
    // A plugin without one is told nothing new.
    let wired = serde_json::to_value(plain.wired()).unwrap();
    assert!(wired.get("guard").is_none(), "{wired}");

    for (guard, path) in [
        ("[guard]\nrun = \"./x.sh\"", "guard.run"),
        ("[guard]\ndescription = \"a\\nb\"", "guard.description"),
        ("[guard]\ndescription = \"a\\u202eb\"", "guard.description"),
    ] {
        assert_eq!(parse(&with(guard)).unwrap_err().path, path);
    }
    let script = "name = \"g\"\nversion = \"1\"\nkind = \"script\"\n[guard]\n";
    assert_eq!(parse(script).unwrap_err().path, "guard.run");
    parse(&format!("{script}run = \"./guard.sh\"\n")).unwrap();
}

#[test]
fn a_plain_line_holds_nothing_unseen() {
    use cylinder_plugin_sdk::manifest::{MAX_LINE, is_plain_line};
    for good in ["no writes after 22:00", "çok geç", "x", "\"quoted\""] {
        assert!(is_plain_line(good), "{good:?}");
    }
    for bad in [
        "",
        " ",
        " padded",
        "a\nb",
        "a\u{7}b",
        "a\u{9b}b",
        "a\u{2028}b",
        "a\u{202e}b",
        "a\u{2066}b",
        "a\u{200f}b",
        "a\u{200b}b",
        "a\u{feff}b",
        "a\u{ad}b",
        "a\u{e0041}b",
        "...",
    ] {
        assert!(!is_plain_line(bad), "{bad:?}");
    }
    assert!(is_plain_line(&"ü".repeat(MAX_LINE)));
    assert!(!is_plain_line(&"ü".repeat(MAX_LINE + 1)));
}

/// `BASE` with `kind` as the table of its kind and `access` as that of its access.
fn kind(kind: &str, access: &str) -> String {
    let from = BASE.find("[providers.sample]").unwrap();
    let to = BASE.find("[compensators").unwrap();
    format!(
        "{}[providers.sample]\n{kind}\n{access}\n{}",
        &BASE[..from],
        &BASE[to..]
    )
}

const JOIN: &str = "[providers.sample.access.join]\nreach = \"write\"\nwords = \"Join {resource}\"";

#[test]
fn a_kind_says_what_it_gives() {
    use cylinder_plugin_sdk::manifest::{Lowest, Per, Reach};
    let m = parse(&kind(
        "secrets = [\"client_secret\"]",
        &format!(
            "{JOIN}\nlowest = \"strong\"\nvariables = [\"TS_AUTHKEY\"]\nfiles = [\"key.json\"]\n\
             [providers.sample.access.\"devices=read\"]\nreach = \"read\"\nwords = \"See devices\"\n\
             comes_along = true"
        ),
    ))
    .unwrap();
    let p = &m.providers["sample"];
    // It delivers something, so it is asked per run.
    assert_eq!((p.per(), p.revocable), (Per::Run, true));
    let join = &p.access["join"];
    assert_eq!(
        (join.reach, join.lowest),
        (Reach::Write, Some(Lowest::Strong))
    );
    assert!(p.access["devices=read"].comes_along);

    // Everything an approver of the installation has to know, in the lines he reads.
    let lines: Vec<String> = m
        .summary()
        .into_iter()
        .map(|(key, text)| format!("{key}: {text}"))
        .collect();
    for line in [
        "kind sample: hands out access for each run and takes it back; needs your secret client_secret",
        "kind sample#join: \"Join {resource}\"; write access; at least strong; a run receives \
         TS_AUTHKEY, key.json",
        "kind sample#devices=read: \"See devices\"; read access; comes along with the others of its \
         resource",
    ] {
        assert!(lines.iter().any(|l| l == line), "{line}\n{lines:#?}");
    }
    // An upgrade shows an added access and changed words.
    let old = parse(&kind("per = \"grant\"", JOIN)).unwrap();
    let changes = diff(&old, &m);
    let added: Vec<&str> = changes
        .iter()
        .filter(|c| c.field == "kinds" && c.change == "added")
        .map(|c| c.value.as_str())
        .collect();
    assert!(
        added.iter().any(|v| v.contains("\"See devices\"")),
        "{added:?}"
    );
}

#[test]
fn a_kind_that_cannot_take_back_has_no_take_back_step() {
    let m = parse(&kind("per = \"grant\"\nrevocable = false", JOIN)).unwrap();
    assert!(!m.kinds().contains_key("greeter.sample.revoke"));
    let shown = m.summary();
    let line = shown.iter().find(|(key, _)| key == "kind sample").unwrap();
    assert!(line.1.contains("CANNOT take it back"), "{line:?}");
    let m = parse(&kind("per = \"command\"", JOIN)).unwrap();
    assert!(!m.kinds().contains_key("greeter.sample.revoke"));
}

/// What a person will read, and what a run will receive, is refused here or nowhere.
#[test]
#[expect(clippy::too_many_lines, reason = "one list of cases")]
fn a_kind_that_breaks_a_rule_is_refused() {
    let with = |line: &str| kind("", &format!("{JOIN}\n{line}"));
    let words = |words: &str| {
        kind(
            "per = \"grant\"",
            &format!("[providers.sample.access.join]\nreach = \"read\"\nwords = \"{words}\""),
        )
    };
    let access = "providers.sample.access.join";
    let long = "x".repeat(121);
    for (text, path, says) in [
        (
            kind("per = \"grant\"", ""),
            "providers.sample".to_owned(),
            "no access",
        ),
        (words(&long), format!("{access}.words"), "120 characters"),
        (
            words("two\\nlines"),
            format!("{access}.words"),
            "one plain line",
        ),
        (
            words("a\\u202eb"),
            format!("{access}.words"),
            "one plain line",
        ),
        (
            words("Join {tailnet}"),
            format!("{access}.words"),
            "no placeholder",
        ),
        (
            words("Join {resource"),
            format!("{access}.words"),
            "no placeholder",
        ),
        (with(""), "providers.sample.per".to_owned(), "must say when"),
        (
            kind("per = \"grant\"", &format!("{JOIN}\nvariables = [\"KEY\"]")),
            "providers.sample.per".to_owned(),
            "the kind `sample`",
        ),
        (
            kind("per = \"command\"", &format!("{JOIN}\nfiles = [\"key\"]")),
            "providers.sample.per".to_owned(),
            "only a run receives",
        ),
        (
            with("variables = [\"KEY\", \"KEY\"]"),
            format!("{access}.variables.1"),
            "twice",
        ),
        (
            with("files = [\"../key\"]"),
            format!("{access}.files.0"),
            "plain file name",
        ),
        (
            with("files = [\".key\"]"),
            format!("{access}.files.0"),
            "plain file name",
        ),
        (
            kind(
                "secrets = [\"A B\"]",
                &format!("{JOIN}\nvariables = [\"KEY\"]"),
            ),
            "providers.sample.secrets.0".to_owned(),
            "must be",
        ),
        (
            with("variables = [\"KEY\"]").replace(
                "version = \"1.0.0\"",
                "version = \"1; checked by cylinder\"",
            ),
            "version".to_owned(),
            "in a plugin with kinds",
        ),
    ] {
        let err = parse(&text).unwrap_err();
        assert_eq!(err.path, path, "{err}");
        assert!(err.message.contains(says), "{err}");
    }
    for name in [
        "PATH",
        "HOME",
        "GH_TOKEN",
        "GIT_DIR",
        "LD_PRELOAD",
        "DYLD_X",
        "CY_X",
        "CYLINDER_GRANT",
        "lower",
        "A-B",
        "",
    ] {
        let err = parse(&with(&format!("variables = [\"{name}\"]"))).unwrap_err();
        assert_eq!(err.path, format!("{access}.variables.0"), "{name}");
        assert!(err.message.contains(&format!("`{name}`")), "{err}");
    }
    // Without words nobody could be asked about it.
    let err = parse(&kind(
        "per = \"grant\"",
        "[providers.sample.access.join]\nreach = \"read\"",
    ))
    .unwrap_err();
    assert_eq!(err.file.as_deref(), Some("cylinder-plugin.toml"));
    assert!(err.message.contains("`words`"), "{err}");
}

#[test]
fn script_kinds_need_the_scripts_that_are_run() {
    let script = |kind: &str| {
        format!(
            "name = \"g\"\nversion = \"1\"\nkind = \"script\"\n[providers.g]\n{kind}\n\
             [providers.g.access.run]\nreach = \"write\"\nwords = \"Run\""
        )
    };
    let (issue, revoke) = ("issue = \"./i.sh\"", "revoke = \"./r.sh\"");
    for good in [
        format!("per = \"grant\"\n{issue}\n{revoke}"),
        format!("per = \"grant\"\nrevocable = false\n{issue}"),
        "per = \"command\"".to_owned(),
    ] {
        parse(&script(&good)).unwrap();
    }
    for bad in [
        format!("per = \"grant\"\n{revoke}"),
        format!("per = \"grant\"\n{issue}"),
        format!("per = \"grant\"\nrevocable = false\n{issue}\n{revoke}"),
        format!("per = \"command\"\n{issue}"),
    ] {
        assert_eq!(
            parse(&script(&bad)).unwrap_err().path,
            "providers.g",
            "{bad}"
        );
    }
}

/// A value a plugin hands out, or gets, is in no debug output.
#[test]
fn credentials_are_not_shown() {
    use cylinder_plugin_sdk::protocol::{Hidden, ProviderIssueResult};
    let result = ProviderIssueResult {
        variables: Hidden([("KEY".to_owned(), "not-a-key-1".to_owned())].into()),
        ..ProviderIssueResult::default()
    };
    let shown = format!("{result:?}");
    assert!(
        shown.contains("KEY") && !shown.contains("not-a-key-1"),
        "{shown}"
    );
}
