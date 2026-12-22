//! Plugin sources through the `cy` binary (X-8, X-6 through sources): GitHub trees and release
//! assets, archive URLs, npm and `PyPI` without install-time code, refused sources, approval
//! records, interpreter pins, `cy plugin sync` and indexes. Every remote is a local fixture.

mod plugin_support;

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Output;

use assert_cmd::Command;
use plugin_support::fixtures::{
    Http, hostile_tar_gz, mirror, sha256_hex, sha512_integrity, tar_gz, zip_dir,
};
use plugin_support::{copy_tree, python_fixture, repo};
use serde_json::json;

/// A fake secret; it must never appear in `cy` output.
const PLANTED: &str = "ghs_PLANTEDfakeSECRET0123456789";

const ALLOW_INSTALL: &str =
    "[[rule]]\ncapability = \"cylinder:plugins/*#install\"\nverdict = \"auto\"\n";

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// The remote side every box shares: a git mirror and an HTTP server for the GitHub API, npm,
/// `PyPI` and archives.
struct Remote {
    root: tempfile::TempDir,
    http: Http,
}

impl Remote {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
            http: Http::start(),
        }
    }

    fn dir(&self, name: &str) -> PathBuf {
        let dir = self.root.path().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sources(&self) -> String {
        format!(
            "[sources]\ngithub = \"file://{}\"\ngithub_api = \"{}\"\nnpm = \"{}\"\npypi = \"{}\"\n",
            self.dir("mirror").display(),
            self.http.base,
            self.http.url("/npm"),
            self.http.base
        )
    }

    fn github(&self, owner: &str, repo: &str, tree: &Path, tag: &str) -> String {
        mirror(&self.dir("mirror"), owner, repo, tree, tag)
    }

    fn archive(&self, path: &str, bytes: Vec<u8>) -> String {
        self.http.route(path, 200, bytes);
        self.http.url(path)
    }

    /// Publishes `dir` as npm package `name` 1.0.0 with `meta` merged into its version record
    /// and its `package.json`.
    fn npm(&self, dir: &Path, name: &str, meta: &serde_json::Value) {
        let mut package = json!({ "name": name, "version": "1.0.0" });
        for (k, v) in meta.as_object().unwrap() {
            package[k] = v.clone();
        }
        let package_json = serde_json::to_vec(&package).unwrap();
        let tarball = tar_gz(dir, "package/", &[("package.json", &package_json)]);
        let tar_path = format!("/tarballs/{name}-1.0.0.tgz");
        let mut version = package.clone();
        version["dist"] = json!({
            "tarball": self.http.url(&tar_path),
            "integrity": meta.get("integrity").cloned()
                .unwrap_or_else(|| json!(sha512_integrity(&tarball))),
        });
        self.http.route(&tar_path, 200, tarball);
        let doc = json!({
            "name": name,
            "dist-tags": { "latest": "1.0.0" },
            "versions": { "1.0.0": version },
        });
        self.http.route(
            &format!("/npm/{name}"),
            200,
            serde_json::to_vec(&doc).unwrap(),
        );
    }

    /// Publishes `dir` as the pure-Python wheel of `PyPI` project `name` 1.0.0, under `module/`.
    fn pypi(&self, dir: &Path, name: &str, module: &str) {
        let wheel = zip_dir(
            dir,
            &format!("{module}/"),
            &[(
                &format!("{module}-1.0.0.dist-info/METADATA"),
                b"Metadata-Version: 2.1\nName: x\n",
            )],
        );
        let file = format!("{module}-1.0.0-py3-none-any.whl");
        let path = format!("/files/{file}");
        let doc = json!({
            "info": { "version": "1.0.0", "requires_dist": null },
            "urls": [
                { "packagetype": "sdist", "filename": format!("{module}-1.0.0.tar.gz"),
                  "url": self.http.url("/files/never.tar.gz"), "digests": { "sha256": "00" } },
                { "packagetype": "bdist_wheel", "filename": file, "url": self.http.url(&path),
                  "digests": { "sha256": sha256_hex(&wheel) } },
            ],
        });
        self.http.route(&path, 200, wheel);
        self.http.route(
            &format!("/pypi/{name}/json"),
            200,
            serde_json::to_vec(&doc).unwrap(),
        );
    }
}

/// A script plugin with a `hello` command.
fn hello_script(root: &Path, version: &str) -> PathBuf {
    let dir = root.join(format!("hello-script-{version}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("cylinder-plugin.toml"),
        format!(
            "name = \"hello-script\"\nversion = \"{version}\"\nkind = \"script\"\n\n\
             [commands.hello]\ndescription = \"Say hello\"\nrun = \"./hello.sh\"\n"
        ),
    )
    .unwrap();
    plugin_support::script(
        &dir,
        "hello.sh",
        &format!("echo \"hello from script {version}: $*\""),
    );
    dir
}

/// A copy of a repository sample.
fn sample(root: &Path, name: &str) -> PathBuf {
    let dir = root.join(name);
    if !dir.exists() {
        copy_tree(&repo().join("plugins/samples").join(name), &dir);
        plugin_support::only_called_parts(&dir);
    }
    dir
}

struct Box {
    root: tempfile::TempDir,
    path: OsString,
}

impl Box {
    fn new(remote: &Remote) -> Self {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(root.path().join("config")).unwrap();
        std::fs::write(root.path().join("config/cylinder.toml"), remote.sources()).unwrap();
        Self {
            root,
            path: std::env::var_os("PATH").unwrap_or_default(),
        }
    }

    fn path(&self) -> &Path {
        self.root.path()
    }

    fn state(&self) -> PathBuf {
        self.path().join("state")
    }

    fn config(&self) -> PathBuf {
        self.path().join("config")
    }

    fn cy(&self) -> Command {
        let mut cmd = Command::cargo_bin("cy").unwrap();
        cmd.env_clear()
            .envs(std::env::var_os("SSL_CERT_FILE").map(|v| ("SSL_CERT_FILE", v)))
            .env("CYLINDER_STATE_DIR", self.state())
            .env("CYLINDER_CONFIG_DIR", self.config())
            .env("PATH", &self.path)
            .current_dir(self.path());
        cmd
    }

    fn run(&self, args: &[&str]) -> Output {
        let out = self.cy().args(args).output().unwrap();
        let (o, e) = (text(&out.stdout), text(&out.stderr));
        assert!(
            !o.contains(PLANTED) && !e.contains(PLANTED),
            "planted secret printed: {o}{e}"
        );
        out
    }

    /// Runs and expects exit 0; returns standard output.
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "cy {args:?}\nstdout: {}\nstderr: {}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout)
    }

    fn policy(&self, rules: &str) {
        std::fs::write(self.config().join("policy.toml"), rules).unwrap();
    }

    fn add(&self, source: &str) -> String {
        self.policy(ALLOW_INSTALL);
        self.ok(&["plugin", "add", source, "--unsigned"])
    }

    fn owner(&self) -> String {
        std::fs::read_to_string(self.config().join("cylinder.toml")).unwrap_or_default()
    }

    fn stored(&self, hash: &str) -> PathBuf {
        self.state()
            .join("plugins/store")
            .join(hash.trim_start_matches("sha256:"))
    }

    fn hash(&self, dir: &Path) -> String {
        self.ok(&["plugin", "hash", dir.to_str().unwrap()])
            .trim()
            .to_owned()
    }
}

#[test]
fn a_github_repository_tree_installs_with_its_commit() {
    let remote = Remote::new();
    let tree = sample(&remote.dir("src"), "deploy-box-ssh");
    let commit = remote.github("acme", "deploy-box-ssh", &tree, "v1.0.0");
    let b = Box::new(&remote);
    let out = b.add("github:acme/deploy-box-ssh@v1.0.0");
    assert!(out.contains("installed deploy-box-ssh 1.0.0"), "{out}");
    let owner = b.owner();
    assert!(
        owner.contains("source = \"github:acme/deploy-box-ssh@v1.0.0\""),
        "{owner}"
    );
    assert!(
        owner.contains(&format!("acme/deploy-box-ssh.git#{commit}\"")),
        "{owner}"
    );
    assert!(owner.contains("resolved = \"git+file://"), "{owner}");
    // The clone is the published tree, executable bits included; no `.git` was kept.
    let hash = b.hash(&tree);
    assert!(owner.contains(&format!("hash = \"{hash}\"")), "{owner}");
    assert!(!b.stored(&hash).join(".git").exists());
    b.ok(&["plugin", "doctor"]);
    // The release lookup was asked first and answered 404.
    assert!(
        remote
            .http
            .hits()
            .contains(&"/repos/acme/deploy-box-ssh/releases/tags/v1.0.0".to_owned())
    );
}

#[test]
fn a_github_release_installs_the_asset_for_this_platform() {
    let remote = Remote::new();
    let tree = hello_script(&remote.dir("src"), "2.0.0");
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let os = if os == "macos" { "darwin" } else { os };
    let mine = remote.archive(
        &format!("/dl/hello-script-{os}-{arch}.tar.gz"),
        tar_gz(&tree, "hello-script-2.0.0/", &[]),
    );
    let other = remote.archive("/dl/hello-script-windows-x86_64.zip", b"not a zip".to_vec());
    let release = json!({ "assets": [
        { "name": "hello-script-windows-x86_64.zip", "browser_download_url": other },
        { "name": format!("hello-script-{os}-{arch}.tar.gz"), "browser_download_url": mine },
    ]});
    remote.http.route(
        "/repos/acme/hello/releases/tags/v2.0.0",
        200,
        serde_json::to_vec(&release).unwrap(),
    );
    let b = Box::new(&remote);
    b.add("github:acme/hello@v2.0.0");
    assert_eq!(b.ok(&["hello", "a"]).trim(), "hello from script 2.0.0: a");
    assert!(b.owner().contains(&format!("resolved = \"{mine}\"")));
    assert!(!remote.http.hits().iter().any(|h| h.contains("windows")));
}

#[test]
fn an_archive_url_installs_a_script_plugin_that_runs() {
    let remote = Remote::new();
    let tree = hello_script(&remote.dir("src"), "1.0.0");
    let url = remote.archive("/p/hello-script-1.0.0.tgz", tar_gz(&tree, "", &[]));
    let b = Box::new(&remote);
    let out = b.add(&url);
    assert!(out.contains(&format!("source: {url}")), "{out}");
    assert_eq!(
        b.ok(&["hello", "x", "y"]).trim(),
        "hello from script 1.0.0: x y"
    );
    let owner = b.owner();
    assert!(owner.contains(&format!("source = \"{url}\"")), "{owner}");
    assert!(!owner.contains("resolved"), "{owner}");
}

#[test]
fn an_npm_package_installs_without_running_its_scripts() {
    let remote = Remote::new();
    let markers = remote.dir("markers");
    let (pre, post) = (markers.join("preinstall"), markers.join("postinstall"));
    let tree = sample(&remote.dir("src"), "conformance-ts");
    remote.npm(
        &tree,
        "conformance-ts",
        &json!({ "scripts": {
            "preinstall": format!("touch {}", pre.display()),
            "postinstall": format!("touch {}", post.display()),
        }}),
    );
    let b = Box::new(&remote);
    let out = b.add("npm:conformance-ts");
    assert!(out.contains("installed conformance-ts 1.0.0"), "{out}");
    assert!(out.contains("interpreter: "), "{out}");
    assert_eq!(b.ok(&["hello-ts", "a"]), "hello from conformance-ts: a");
    assert!(!pre.exists() && !post.exists(), "an install script ran");
    let owner = b.owner();
    assert!(owner.contains("source = \"npm:conformance-ts\""), "{owner}");
    assert!(
        owner.contains("/tarballs/conformance-ts-1.0.0.tgz\""),
        "{owner}"
    );
}

#[test]
fn npm_packages_with_bad_digests_or_unbundled_dependencies_are_refused() {
    let remote = Remote::new();
    let tree = hello_script(&remote.dir("src"), "1.0.0");
    remote.npm(
        &tree,
        "tampered",
        &json!({ "integrity": sha512_integrity(b"something else") }),
    );
    remote.npm(
        &tree,
        "needs-deps",
        &json!({ "dependencies": { "left-pad": "^1.0.0", "kept": "1" },
                 "bundleDependencies": ["kept"] }),
    );
    let b = Box::new(&remote);
    b.policy(ALLOW_INSTALL);
    let out = b.run(&["plugin", "add", "npm:tampered", "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("integrity"),
        "{}",
        text(&out.stderr)
    );
    let out = b.run(&["plugin", "add", "npm:needs-deps", "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("left-pad") && !stderr.contains("kept"),
        "{stderr}"
    );
    assert!(!b.state().join("plugins/store").exists());
    assert!(!b.owner().contains("[plugins."));
}

#[test]
fn a_pypi_wheel_installs_and_an_sdist_never_does() {
    let remote = Remote::new();
    let tree = sample(&remote.dir("src"), "conformance-py");
    remote.pypi(&tree, "conformance-py", "conformance_py");
    let sdist_only = json!({
        "info": { "version": "2.0", "requires_dist": null },
        "urls": [{ "packagetype": "sdist", "filename": "only-2.0.tar.gz",
                   "url": remote.http.url("/files/only-2.0.tar.gz"),
                   "digests": { "sha256": "00" } }],
    });
    remote.http.route(
        "/pypi/only-sdist/json",
        200,
        serde_json::to_vec(&sdist_only).unwrap(),
    );
    let b = Box::new(&remote);
    b.add("pypi:conformance-py");
    assert_eq!(b.ok(&["hello-py", "a"]), "hello from conformance-py: a");
    assert!(
        b.owner()
            .contains("conformance_py-1.0.0-py3-none-any.whl\"")
    );
    let out = b.run(&["plugin", "add", "pypi:only-sdist", "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("only wheels are installed"),
        "{}",
        text(&out.stderr)
    );
    assert!(!remote.http.hits().iter().any(|h| h.ends_with(".tar.gz")));
}

#[test]
fn hostile_archives_and_unsafe_urls_are_refused() {
    let remote = Remote::new();
    let escape = format!("cylinder-escape-{}", std::process::id());
    let url = remote.archive("/evil.tgz", hostile_tar_gz(&format!("../{escape}")));
    let b = Box::new(&remote);
    b.policy(ALLOW_INSTALL);
    let out = b.run(&["plugin", "add", &url, "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(
        text(&out.stderr).contains("leaves the archive"),
        "{}",
        text(&out.stderr)
    );
    assert!(!std::env::temp_dir().join(&escape).exists());

    let with_secret = remote
        .http
        .url("/p.tgz")
        .replace("http://", &format!("http://user:{PLANTED}@"));
    let out = b.run(&["plugin", "add", &with_secret, "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("credentials"));
    let out = b.run(&["plugin", "add", "http://example.com/p.tgz", "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("plain http"));
    assert!(!b.owner().contains("[plugins."));
}

/// Pins `dir` in the owner config by hand (as an agent editing the file would), optionally
/// copying its tree into the store too.
fn pin_by_hand(b: &Box, dir: &Path, name: &str, into_store: bool) -> String {
    let hash = b.hash(dir);
    let manifest = format!(
        "sha256:{}",
        sha256_hex(&std::fs::read(dir.join("cylinder-plugin.toml")).unwrap())
    );
    if into_store {
        copy_tree(dir, &b.stored(&hash));
    }
    let mut owner = b.owner();
    let _ = write!(
        owner,
        "\n[plugins.{name}]\nsource = \"{}\"\nversion = \"1.0.0\"\nhash = \"{hash}\"\n\
         manifest = \"{manifest}\"\nsigned = false\nenabled = true\n",
        dir.display()
    );
    std::fs::write(b.config().join("cylinder.toml"), owner).unwrap();
    hash
}

#[test]
fn a_pin_added_by_hand_neither_loads_nor_syncs_without_approval() {
    let remote = Remote::new();
    let src = remote.dir("src");
    let url = remote.archive(
        "/p/hello-script-1.0.0.tgz",
        tar_gz(&hello_script(&src, "1.0.0"), "", &[]),
    );
    let b = Box::new(&remote);
    b.add(&url);
    pin_by_hand(&b, &sample(&src, "conformance-py"), "conformance-py", true);

    let out = b.run(&["hello-py", "a"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("not approved on this machine"),
        "{}",
        text(&out.stderr)
    );
    let out = b.run(&["plugin", "doctor"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("not approved on this machine"));

    let unstored = pin_by_hand(&b, &sample(&src, "deploy-box-ssh"), "deploy-box-ssh", false);
    std::fs::remove_file(b.config().join("policy.toml")).unwrap();
    let out = b.run(&["plugin", "sync"]);
    assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("conformance-py: needs approval"),
        "{stdout}"
    );
    assert!(
        stdout.contains("deploy-box-ssh: needs approval"),
        "{stdout}"
    );
    assert!(
        stdout.contains("hello-script: present (approved earlier)"),
        "{stdout}"
    );
    assert!(!b.stored(&unstored).exists());
    assert_eq!(b.run(&["hello-py", "a"]).status.code(), Some(2));
    assert_eq!(b.ok(&["hello", "z"]).trim(), "hello from script 1.0.0: z");

    // The owner approves the sync: both are installed and approved once.
    b.policy(ALLOW_INSTALL);
    let stdout = b.ok(&["plugin", "sync"]);
    assert!(
        stdout.contains("conformance-py: installed (approved as auto)"),
        "{stdout}"
    );
    assert!(b.stored(&unstored).exists());
    assert_eq!(b.ok(&["hello-py", "a"]), "hello from conformance-py: a");
}

fn find_on_path(program: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join(program))
        .find(|p| p.is_file())
        .unwrap()
}

#[test]
fn the_interpreter_is_pinned_and_python_runs_isolated() {
    let remote = Remote::new();
    let tools = remote.dir("tools");
    let (pinned, shim) = (tools.join("pinned"), tools.join("shim"));
    std::fs::create_dir_all(&pinned).unwrap();
    std::fs::create_dir_all(&shim).unwrap();
    let version = tools.join("version");
    std::fs::write(&version, "Python 9.9.1\n").unwrap();
    plugin_support::script(
        &pinned,
        "python3",
        &format!(
            "if [ \"$1\" = --version ]; then cat '{}'; exit 0; fi\nexec '{}' \"$@\"",
            version.display(),
            find_on_path("python3").display()
        ),
    );
    let marker = tools.join("shim-ran");
    plugin_support::script(
        &shim,
        "python3",
        &format!("touch '{}'\nexit 1", marker.display()),
    );
    // A Python plugin whose manifest leaves out -I and -B.
    let dir = python_fixture(
        &remote.dir("src"),
        "flags",
        "[commands.flags]\ndescription = \"Report interpreter flags\"\n",
        "@plugin.command(\"flags\")\ndef flags(ctx, args):\n    return {\"exit\": 0, \"output\": \
         \"isolated=%d nobytecode=%s\" % (sys.flags.isolated, sys.dont_write_bytecode)}\n",
    );
    let manifest = dir.join("cylinder-plugin.toml");
    let text_ = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("\"-I\", \"-B\", ", "");
    std::fs::write(&manifest, text_).unwrap();

    let original = std::env::var_os("PATH").unwrap();
    let path = |dirs: &[&Path]| {
        let mut all: Vec<PathBuf> = dirs.iter().map(|d| d.to_path_buf()).collect();
        all.extend(std::env::split_paths(&original));
        std::env::join_paths(all).unwrap()
    };
    let mut b = Box::new(&remote);
    b.path = path(&[&pinned]);
    let out = b.add(dir.to_str().unwrap());
    assert!(out.contains("(Python 9.9.1)"), "{out}");
    assert_eq!(b.ok(&["flags"]), "isolated=1 nobytecode=True");

    // A program of the same name earlier on PATH is never run.
    b.path = path(&[&shim, &pinned]);
    assert_eq!(b.ok(&["flags"]), "isolated=1 nobytecode=True");
    assert!(!marker.exists());

    // An interpreter that changed in place refuses to start the plugin.
    std::fs::write(&version, "Python 9.9.2\n").unwrap();
    let out = b.run(&["flags"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("interpreter `python3` changed"), "{stderr}");
    assert!(stderr.contains("9.9.2"), "{stderr}");
    let out = b.run(&["plugin", "doctor"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stdout).contains("now reports Python 9.9.2"));

    // Sync re-approves it under the install tier, with the interpreter found on PATH now.
    b.path = path(&[&pinned]);
    let stdout = b.ok(&["plugin", "sync"]);
    assert!(
        stdout.contains("flags: installed (approved as auto)"),
        "{stdout}"
    );
    assert_eq!(b.ok(&["flags"]), "isolated=1 nobytecode=True");
}

/// Publishes one plugin per source kind and installs them all on box `a`.
fn install_every_kind(remote: &Remote, a: &Box) -> Vec<String> {
    let src = remote.dir("src");
    let from_path = python_fixture(
        &src,
        "from-path",
        "[commands.from-path]\ndescription = \"x\"\n",
        "@plugin.command(\"from-path\")\ndef run(ctx, args):\n    return {\"exit\": 0, \"output\": \
         \"from path\"}\n",
    );
    remote.github(
        "acme",
        "deploy-box-ssh",
        &sample(&src, "deploy-box-ssh"),
        "v1.0.0",
    );
    let url = remote.archive(
        "/p/hello-script-1.0.0.tgz",
        tar_gz(&hello_script(&src, "1.0.0"), "", &[]),
    );
    remote.npm(
        &sample(&src, "conformance-ts"),
        "conformance-ts",
        &json!({}),
    );
    remote.pypi(
        &sample(&src, "conformance-py"),
        "conformance-py",
        "conformance_py",
    );
    let sources = vec![
        from_path.display().to_string(),
        "github:acme/deploy-box-ssh@v1.0.0".to_owned(),
        url,
        "npm:conformance-ts".to_owned(),
        "pypi:conformance-py".to_owned(),
    ];
    for s in &sources {
        a.add(s);
    }
    sources
}

#[test]
fn a_fresh_machine_reproduces_the_plugin_set_with_sync() {
    let remote = Remote::new();
    let a = Box::new(&remote);
    install_every_kind(&remote, &a);
    let pins = a.owner();

    let b = Box::new(&remote);
    std::fs::write(b.config().join("cylinder.toml"), &pins).unwrap();
    // Nothing loads before the sync: this machine approved nothing.
    assert_eq!(b.run(&["hello", "x"]).status.code(), Some(2));
    b.policy(ALLOW_INSTALL);
    let stdout = b.ok(&["plugin", "sync"]);
    for name in [
        "conformance-py",
        "conformance-ts",
        "deploy-box-ssh",
        "from-path",
        "hello-script",
    ] {
        assert!(
            stdout.contains(&format!("{name}: installed (approved as auto)")),
            "{stdout}"
        );
    }
    assert_eq!(b.owner(), pins, "sync must not change the lockfile");
    b.ok(&["plugin", "doctor"]);
    assert_eq!(b.ok(&["from-path"]), "from path");
    assert_eq!(b.ok(&["hello", "x"]).trim(), "hello from script 1.0.0: x");
    assert_eq!(b.ok(&["hello-ts", "a"]), "hello from conformance-ts: a");
    assert_eq!(b.ok(&["hello-py", "a"]), "hello from conformance-py: a");
    let records = b.ok(&["plugin", "list"]);
    assert_eq!(records.lines().count(), 5, "{records}");
    // A second sync has nothing to do.
    let again = b.ok(&["plugin", "sync"]);
    assert_eq!(
        again.matches("present (approved earlier)").count(),
        5,
        "{again}"
    );
}

#[test]
fn sync_fetches_the_pinned_commit_after_an_untagged_repository_moved_on() {
    let remote = Remote::new();
    let src = remote.dir("src");
    let tree = sample(&src, "deploy-box-ssh");
    let first = remote.github("acme", "deploy-box-ssh", &tree, "v1.0.0");
    let a = Box::new(&remote);
    a.add("github:acme/deploy-box-ssh");
    assert!(a.owner().contains(&format!("#{first}\"")));

    // The default branch moves on with a change to the plugin.
    let work = remote.dir("mirror").join("work/acme/deploy-box-ssh");
    std::fs::write(work.join("issue.sh"), "#!/bin/sh\necho changed\n").unwrap();
    plugin_support::fixtures::git(&work, &["commit", "-q", "-am", "change"]);
    let bare = remote.dir("mirror").join("acme/deploy-box-ssh.git");
    plugin_support::fixtures::git(&work, &["push", "-q", bare.to_str().unwrap(), "HEAD:main"]);

    let b = Box::new(&remote);
    std::fs::write(b.config().join("cylinder.toml"), a.owner()).unwrap();
    b.policy(ALLOW_INSTALL);
    let stdout = b.ok(&["plugin", "sync"]);
    assert!(
        stdout.contains("deploy-box-ssh: installed (approved as auto)"),
        "{stdout}"
    );
    b.ok(&["plugin", "doctor"]);
    assert!(b.stored(&b.hash(&tree)).join("issue.sh").is_file());
}

#[test]
fn sync_refuses_a_source_that_now_serves_another_tree() {
    let remote = Remote::new();
    let src = remote.dir("src");
    let url = remote.archive(
        "/p/hello-script.tgz",
        tar_gz(&hello_script(&src, "1.0.0"), "", &[]),
    );
    let a = Box::new(&remote);
    a.add(&url);
    let pinned = a.hash(&src.join("hello-script-1.0.0"));
    remote.archive(
        "/p/hello-script.tgz",
        tar_gz(&hello_script(&src, "6.6.6"), "", &[]),
    );
    let b = Box::new(&remote);
    std::fs::write(b.config().join("cylinder.toml"), a.owner()).unwrap();
    b.policy(ALLOW_INSTALL);
    let out = b.run(&["plugin", "sync"]);
    assert_eq!(out.status.code(), Some(1));
    let stdout = text(&out.stdout);
    let served = b.hash(&src.join("hello-script-6.6.6"));
    assert!(
        stdout.contains("hello-script: failed")
            && stdout.contains(&pinned)
            && stdout.contains(&served),
        "{stdout}"
    );
    assert!(!b.stored(&pinned).exists() && !b.stored(&served).exists());
}

#[test]
fn indexes_list_search_install_and_upgrade() {
    let remote = Remote::new();
    let src = remote.dir("src");
    let v1 = sample(&src, "conformance-py");
    let v2 = src.join("conformance-py-1.1.0");
    copy_tree(&v1, &v2);
    let manifest = v2.join("cylinder-plugin.toml");
    let bumped = std::fs::read_to_string(&manifest)
        .unwrap()
        .replace("version = \"1.0.0\"", "version = \"1.1.0\"");
    std::fs::write(&manifest, bumped).unwrap();
    let hello = hello_script(&src, "1.0.0");
    let b = Box::new(&remote);
    let (h1, h2) = (b.hash(&v1), b.hash(&v2));
    let wrong = format!("sha256:{}", "0".repeat(64));
    let index = remote.dir("index");
    std::fs::write(
        index.join("cylinder-index.toml"),
        format!(
            "[plugins.conformance-py]\ndescription = \"Conformance sample\"\n\
             [[plugins.conformance-py.versions]]\nversion = \"1.0.0\"\nsource = \"{}\"\nhash = \"{h1}\"\n\
             [[plugins.conformance-py.versions]]\nversion = \"1.1.0\"\nsource = \"{}\"\nhash = \"{h2}\"\n\
             [plugins.hello-script]\ndescription = \"Wrongly indexed\"\n\
             [[plugins.hello-script.versions]]\nversion = \"1.0.0\"\nsource = \"{}\"\nhash = \"{wrong}\"\n",
            v1.display(),
            v2.display(),
            hello.display()
        ),
    )
    .unwrap();

    let out = b.ok(&["plugin", "index", "add", "local", index.to_str().unwrap()]);
    assert!(
        out.contains("added index local") && out.contains("2 plugin(s)"),
        "{out}"
    );
    let list = b.ok(&["plugin", "index", "list"]);
    assert!(
        list.contains(&format!("local {}", index.display())),
        "{list}"
    );
    let found = b.ok(&["plugin", "search", "conf"]);
    assert_eq!(
        found.trim(),
        "conformance-py 1.1.0 (local) - Conformance sample"
    );

    let out = b.add("conformance-py@1.0.0");
    assert!(out.contains("installed conformance-py 1.0.0"), "{out}");
    assert!(b.owner().contains(&format!("hash = \"{h1}\"")));

    let out = b.run(&["plugin", "add", "hello-script", "--unsigned"]);
    assert_eq!(out.status.code(), Some(1));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains(&wrong) && stderr.contains(&b.hash(&hello)),
        "{stderr}"
    );

    // Upgrade without a source takes the newest index entry.
    let out = b.ok(&["plugin", "upgrade", "conformance-py", "--unsigned"]);
    assert!(
        out.contains("upgrade conformance-py: 1.0.0 -> 1.1.0"),
        "{out}"
    );
    assert!(b.owner().contains(&format!("hash = \"{h2}\"")));
    assert_eq!(b.ok(&["hello-py", "a"]), "hello from conformance-py: a");

    b.ok(&["plugin", "index", "remove", "local"]);
    assert_eq!(b.ok(&["plugin", "index", "list"]).trim(), "no indexes");
}
