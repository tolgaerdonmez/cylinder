//! plugin-runtime: code-free TOML configuration.

use std::sync::Mutex;

use cylinder_core::{BoxError, Catalog, ConfigSet, Ctx, Plugin, Runtime};
use schemars::JsonSchema;
use serde::Deserialize;

#[derive(Debug, Clone, PartialEq, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct PConfig {
    a: i64,
    b: i64,
    #[serde(default)]
    note: String,
}

static SEEN: Mutex<Vec<PConfig>> = Mutex::new(Vec::new());

struct P;
impl Plugin for P {
    const NAME: &'static str = "p";
    type Config = PConfig;
    type Deps = ();
    fn apply(
        _ctx: Ctx,
        config: PConfig,
        (): (),
    ) -> impl Future<Output = Result<(), BoxError>> + Send {
        SEEN.lock().unwrap().push(config);
        std::future::ready(Ok(()))
    }
}

fn catalog() -> Catalog {
    let mut c = Catalog::new();
    c.register::<P>();
    c
}

fn seen_note(note: &str) -> Option<PConfig> {
    SEEN.lock()
        .unwrap()
        .iter()
        .find(|c| c.note == note)
        .cloned()
}

#[tokio::test]
async fn later_layer_overrides() {
    let set = ConfigSet::from_sources(&[
        (
            "builtin",
            "[plugins.p.config]\na = 1\nb = 1\nnote = \"override\"\n",
        ),
        ("owner.toml", "[plugins.p.config]\nb = 2\n"),
    ])
    .unwrap();
    let rt = Runtime::new();
    let handles = catalog().load(&rt.ctx(), &set).await.unwrap();
    handles[0].ready().unwrap();
    let seen = seen_note("override").unwrap();
    assert_eq!((seen.a, seen.b), (1, 2));
}

#[tokio::test]
async fn values_are_literal() {
    let note = "${HOME} $(touch /tmp/cy-pwned) !!js process.exit()";
    let text = format!("[plugins.p.config]\na = 1\nb = 1\nnote = {note:?}\n");
    let set = ConfigSet::from_sources(&[("owner.toml", text.as_str())]).unwrap();
    let rt = Runtime::new();
    catalog().load(&rt.ctx(), &set).await.unwrap()[0]
        .ready()
        .unwrap();
    assert_eq!(seen_note(note).unwrap().note, note);
    assert!(!std::path::Path::new("/tmp/cy-pwned").exists());
}

#[tokio::test]
async fn invalid_config_is_located() {
    let owner = "# owner\n\n[plugins.p]\nenabled = true\n\n[plugins.p.config]\nb = \"two\"\n";
    let set = ConfigSet::from_sources(&[
        ("builtin", "[plugins.p.config]\na = 1\nb = 1\n"),
        ("/home/u/.config/cylinder/cylinder.toml", owner),
    ])
    .unwrap();
    let rt = Runtime::new();
    let err = catalog().load(&rt.ctx(), &set).await.unwrap_err();
    assert_eq!(
        err.file.as_deref(),
        Some("/home/u/.config/cylinder/cylinder.toml")
    );
    assert_eq!(err.line, Some(7));
    assert_eq!(err.path, "plugins.p.config.b");
    assert!(
        err.to_string()
            .starts_with("/home/u/.config/cylinder/cylinder.toml:7: `plugins.p.config.b`"),
        "{err}"
    );
    assert!(
        rt.diagnostics().fiber("p").is_none(),
        "plugin must not start"
    );
}

#[tokio::test]
async fn missing_field_points_at_the_plugin_table() {
    let set = ConfigSet::from_sources(&[("owner.toml", "[plugins.p.config]\na = 1\n")]).unwrap();
    let err = catalog()
        .load(&Runtime::new().ctx(), &set)
        .await
        .unwrap_err();
    assert_eq!(err.file.as_deref(), Some("owner.toml"));
    assert!(err.message.contains("missing field `b`"), "{err}");
}

#[tokio::test]
async fn unknown_field_is_refused() {
    let set = ConfigSet::from_sources(&[(
        "owner.toml",
        "[plugins.p.config]\na = 1\nb = 1\nrun = \"rm -rf /\"\n",
    )])
    .unwrap();
    let err = catalog()
        .load(&Runtime::new().ctx(), &set)
        .await
        .unwrap_err();
    assert!(err.message.contains("unknown field `run`"), "{err}");
}

#[tokio::test]
async fn unknown_plugin_is_refused() {
    let set =
        ConfigSet::from_sources(&[("project.toml", "[plugins.evil]\nenabled = true\n")]).unwrap();
    let err = catalog()
        .load(&Runtime::new().ctx(), &set)
        .await
        .unwrap_err();
    assert_eq!(err.file.as_deref(), Some("project.toml"));
    assert!(err.message.contains("unknown plugin `evil`"), "{err}");
}

#[tokio::test]
async fn disabled_plugin_does_not_start() {
    let set = ConfigSet::from_sources(&[("owner.toml", "[plugins.p]\nenabled = false\n")]).unwrap();
    let rt = Runtime::new();
    assert!(catalog().load(&rt.ctx(), &set).await.unwrap().is_empty());
}

#[test]
fn syntax_error_has_file_and_line() {
    let err = ConfigSet::from_sources(&[("owner.toml", "[kernel]\nok = true\nbroken = = 1\n")])
        .unwrap_err();
    assert_eq!(err.file.as_deref(), Some("owner.toml"));
    assert_eq!(err.line, Some(3));
}

#[test]
fn json_schema_is_available() {
    let schema = catalog().schema("p").unwrap().clone();
    let props = &schema["properties"];
    assert!(
        props.get("a").is_some() && props.get("b").is_some(),
        "{schema}"
    );
}

#[test]
fn sections_are_read_typed_and_located() {
    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    struct Kernel {
        allow_policy_replacement: bool,
    }
    let set = ConfigSet::from_sources(&[
        ("builtin", "[kernel]\nallow_policy_replacement = false\n"),
        (
            "owner.toml",
            "\n[kernel]\nallow_policy_replacement = \"yes\"\n",
        ),
    ])
    .unwrap();
    let err = set.get::<Kernel>("kernel").unwrap_err();
    assert_eq!(
        (err.file.as_deref(), err.line),
        (Some("owner.toml"), Some(3))
    );
}
