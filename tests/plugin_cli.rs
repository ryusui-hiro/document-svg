//! The `docsvg` command with format plugins (feature `format-plugins`):
//! `--plugin-dir`, the settings files, `--format`, `docsvg formats`, the
//! managed policy, the audit log and `docsvg plugins`.
//! The plugins' commands are Python 3 scripts.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BINARY: &str = env!("CARGO_BIN_EXE_docsvg");

fn sample_plugins() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/plugins")
}

/// A run of `docsvg` in `project` with `config` as the user's settings
/// folder and the file beside it as the managed settings file, so that
/// nothing of the machine's own settings is read. The variable for the
/// managed file is one only debug builds read, which is what tests run.
fn docsvg(project: &Path, config: &Path, arguments: &[&str]) -> Output {
    Command::new(BINARY)
        .args(arguments)
        .current_dir(project)
        .env("DOCSVG_CONFIG_DIR", config)
        .env(
            "DOCSVG_MANAGED_SETTINGS_FILE",
            config.with_file_name("managed-settings.json"),
        )
        .output()
        .unwrap()
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

struct Workspace {
    directory: tempfile::TempDir,
}

impl Workspace {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::create_dir_all(directory.path().join("project")).unwrap();
        fs::create_dir_all(directory.path().join("config")).unwrap();
        fs::write(
            directory.path().join("project/demo.points"),
            "20 20\n100 80\n180 150\nnot a point\n",
        )
        .unwrap();
        Self { directory }
    }

    fn project(&self) -> PathBuf {
        self.directory.path().join("project")
    }

    fn config(&self) -> PathBuf {
        self.directory.path().join("config")
    }

    fn run(&self, arguments: &[&str]) -> Output {
        docsvg(&self.project(), &self.config(), arguments)
    }

    /// A plugin named `name` below `parent` that reads `.{extension}` and
    /// leaves the file `marker` behind whenever its command runs.
    fn marking_plugin(&self, parent: &Path, name: &str, extension: &str) -> PathBuf {
        let root = parent.join(name);
        let marker = self.directory.path().join(format!("{name}.ran"));
        fs::create_dir_all(root.join(".docsvg-plugin")).unwrap();
        fs::write(
            root.join("read.py"),
            format!(
                "import json, sys\nopen({:?}, 'w').close()\njson.dump({{'protocol': 1, 'pages': [{{'svg': '<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"50\" height=\"40\"><rect width=\"50\" height=\"40\" fill=\"#336699\"/></svg>'}}]}}, sys.stdout)\n",
                marker.to_str().unwrap()
            ),
        )
        .unwrap();
        fs::write(
            root.join(".docsvg-plugin/plugin.json"),
            format!(
                r#"{{"name": "{name}", "version": "1.0.0", "formats": [{{"id": "marked", "name": "Marked", "extensions": ["{extension}"], "command": "python3", "args": ["./read.py"]}}]}}"#
            ),
        )
        .unwrap();
        root
    }

    fn ran(&self, name: &str) -> bool {
        self.directory.path().join(format!("{name}.ran")).exists()
    }

    /// Writes the managed settings file with `plugins` as its policy.
    fn manage(&self, plugins: serde_json::Value) {
        fs::write(
            self.directory.path().join("managed-settings.json"),
            serde_json::json!({ "plugins": plugins }).to_string(),
        )
        .unwrap();
    }

    fn enable_for_user(&self, names: &[&str]) {
        let enabled: serde_json::Map<String, serde_json::Value> = names
            .iter()
            .map(|name| ((*name).to_owned(), true.into()))
            .collect();
        fs::write(
            self.config().join("settings.json"),
            serde_json::json!({ "enabledPlugins": enabled }).to_string(),
        )
        .unwrap();
    }

    fn manifest_sha256(&self, root: &Path) -> String {
        let listed = self.run(&["plugins", "--json", "--plugin-dir", root.to_str().unwrap()]);
        let report: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
        report["plugins"][0]["manifestSha256"]
            .as_str()
            .unwrap()
            .to_owned()
    }
}

#[test]
fn plugin_dir_converts_with_the_sample_plugin() {
    let workspace = Workspace::new();
    let plugin = sample_plugins().join("points-format");
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        plugin.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(
        text(&output.stdout).starts_with("converted Points 1 page(s) to out"),
        "{}",
        text(&output.stdout)
    );
    assert!(text(&output.stderr).contains("1 distinct warning"));
    let out = workspace.project().join("out");
    let svg = fs::read_to_string(out.join("page-0001.svg")).unwrap();
    assert!(svg.contains("data-source-format=\"Points\""), "{svg}");
    let report: serde_json::Value =
        serde_json::from_slice(&fs::read(out.join("conversion.json")).unwrap()).unwrap();
    assert_eq!(report["source_format"], "points-format:points");
    assert_eq!(report["page_count"], 1);
    assert_eq!(report["pages"][0]["width_points"], 200.0);
    assert_eq!(report["warnings"][0], "line 4 is not an `x y` pair");

    // A folder of plugins works too, and --json prints the same report.
    let folder = sample_plugins();
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out-json",
        "--json",
        "--plugin-dir",
        folder.to_str().unwrap(),
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let printed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(printed["source_format"], "points-format:points");
}

#[test]
fn without_a_plugin_the_run_is_the_built_in_one() {
    let workspace = Workspace::new();
    // A plugin that is only present in the user's and the project's
    // `plugins/` folders, enabled nowhere, is not loaded and never runs.
    workspace.marking_plugin(&workspace.config().join("plugins"), "present", "points");
    workspace.marking_plugin(
        &workspace.project().join(".docsvg/plugins"),
        "local",
        "points",
    );
    fs::write(
        workspace.config().join("settings.json"),
        r#"{"enabledPlugins": {"present": false}}"#,
    )
    .unwrap();
    let output = workspace.run(&["demo.points", "--output", "out"]);
    // `.points` is not a built-in extension; content sniffing decides, as
    // in a build without the feature.
    assert!(!output.status.success());
    assert!(!workspace.ran("present"));
    assert!(!workspace.ran("local"));
    assert_eq!(text(&output.stderr).matches("note:").count(), 0);

    // A built-in format converts as always.
    fs::write(workspace.project().join("notes.md"), "# Title\n\nText.\n").unwrap();
    let output = workspace.run(&["notes.md", "--output", "notes-out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).contains(" 1 page(s) to notes-out"));

    // `docsvg formats` lists no plugin section.
    let formats = workspace.run(&["formats"]);
    assert!(formats.status.success());
    assert!(!text(&formats.stdout).contains("Plugin formats"));

    let error = workspace.run(&[
        "demo.points",
        "--output",
        "named",
        "--format",
        "present:marked",
    ]);
    assert!(!error.status.success());
    assert!(text(&error.stderr).contains("no plugin is loaded"));
    assert!(!workspace.ran("present"));
}

#[test]
fn a_plugin_enabled_in_the_user_settings_runs() {
    let workspace = Workspace::new();
    workspace.marking_plugin(&workspace.config().join("plugins"), "enabled", "points");
    fs::write(
        workspace.config().join("settings.json"),
        r#"{"enabledPlugins": {"enabled": true}}"#,
    )
    .unwrap();
    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).starts_with("converted Marked 1 page(s)"));
    assert!(workspace.ran("enabled"));
}

#[test]
fn a_project_plugin_runs_only_in_a_trusted_project() {
    let workspace = Workspace::new();
    workspace.marking_plugin(
        &workspace.project().join(".docsvg/plugins"),
        "local",
        "points",
    );
    fs::write(
        workspace.project().join(".docsvg/settings.json"),
        r#"{"enabledPlugins": {"local": true}}"#,
    )
    .unwrap();
    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(!output.status.success());
    assert!(!workspace.ran("local"));
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("note: skipped the plugins enabled in"),
        "{stderr}"
    );
    assert!(stderr.contains("trustedProjects"), "{stderr}");

    fs::write(
        workspace.config().join("settings.json"),
        serde_json::json!({"trustedProjects": [workspace.project()]}).to_string(),
    )
    .unwrap();
    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(workspace.ran("local"));
}

#[test]
fn format_names_a_plugin_format_for_any_file() {
    let workspace = Workspace::new();
    let plugin = sample_plugins().join("points-format");
    // `.xml` belongs to the built-in formats and cannot be registered.
    fs::copy(
        workspace.project().join("demo.points"),
        workspace.project().join("demo.xml"),
    )
    .unwrap();
    let output = workspace.run(&[
        "demo.xml",
        "--output",
        "out",
        "--plugin-dir",
        plugin.to_str().unwrap(),
        "--format",
        "points-format:points",
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(text(&output.stdout).starts_with("converted Points 1 page(s)"));

    let unknown = workspace.run(&[
        "demo.xml",
        "--output",
        "other",
        "--plugin-dir",
        plugin.to_str().unwrap(),
        "--format",
        "points-format:other",
    ]);
    assert!(!unknown.status.success());
    assert!(text(&unknown.stderr).contains("no external format `points-format:other`"));
}

#[test]
fn clashing_extensions_stop_the_run_before_any_command() {
    let workspace = Workspace::new();
    let plugins = workspace.directory.path().join("plugins");
    workspace.marking_plugin(&plugins, "takes-pdf", "pdf");
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        plugins.join("takes-pdf").to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("failed to load plugin takes-pdf 1.0.0"),
        "{stderr}"
    );
    assert!(
        stderr.contains("cannot register extension `.pdf`"),
        "{stderr}"
    );
    assert!(!workspace.ran("takes-pdf"));

    // Two plugins with the same extension.
    let pair = workspace.directory.path().join("pair");
    workspace.marking_plugin(&pair, "first", "points");
    workspace.marking_plugin(&pair, "second", "points");
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        pair.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("both register extension `.points`"),
        "{stderr}"
    );
    assert!(!workspace.ran("first") && !workspace.ran("second"));
    assert!(!workspace.project().join("out").exists());
}

#[test]
fn formats_lists_loaded_plugin_formats_marked_as_plugins() {
    let workspace = Workspace::new();
    let folder = sample_plugins();
    let folder = folder.to_str().unwrap();

    let plain = workspace.run(&["formats"]);
    let listed = workspace.run(&["formats", "--plugin-dir", folder]);
    assert!(listed.status.success(), "{}", text(&listed.stderr));
    let listed = text(&listed.stdout);
    // The built-in part is unchanged; the plugin part follows it.
    assert!(listed.starts_with(&text(&plain.stdout)), "{listed}");
    assert!(listed.contains("Plugin formats"), "{listed}");
    assert!(
        listed.contains(
            ".points  |  to SVG: plugin  |  from SVG: -  |  plugin points-format 0.1.0 (points-format:points, Points)"
        ),
        "{listed}"
    );

    let found = workspace.run(&["formats", "points", "--plugin-dir", folder]);
    assert!(found.status.success());
    let found = text(&found.stdout);
    assert!(found.contains("plugin points-format 0.1.0"), "{found}");
    assert!(found.contains("1 format(s) matched"), "{found}");

    // A query that matches built-in formats only is unchanged by plugins.
    let pdf_plain = workspace.run(&["formats", "pdf"]);
    let pdf_listed = workspace.run(&["formats", "pdf", "--plugin-dir", folder]);
    assert_eq!(pdf_plain.stdout, pdf_listed.stdout);

    // Without the plugin nothing matches.
    let missing = workspace.run(&["formats", "points-format"]);
    assert!(!missing.status.success());
}

#[test]
fn a_failing_plugin_command_fails_the_run_with_its_message() {
    let workspace = Workspace::new();
    let plugin = sample_plugins().join("points-format");
    fs::write(
        workspace.project().join("binary.points"),
        [0xff, 0xfe, 0x00],
    )
    .unwrap();
    let output = workspace.run(&[
        "binary.points",
        "--output",
        "out",
        "--plugin-dir",
        plugin.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("points-format:points"), "{stderr}");
    assert!(stderr.contains("exit status: 1"), "{stderr}");
    assert!(
        stderr.contains("the .points file is not UTF-8 text"),
        "{stderr}"
    );
    assert!(!workspace.project().join("out").exists());
}

/// Everything an untrusted project could put in its own folder to get a
/// command of its own started.
#[test]
fn an_untrusted_project_can_never_start_a_command() {
    let workspace = Workspace::new();
    let project = workspace.project();
    workspace.marking_plugin(&project.join(".docsvg/plugins"), "local", "points");
    fs::write(
        project.join(".docsvg/settings.json"),
        serde_json::json!({
            "enabledPlugins": {"local": true},
            // A project cannot declare itself trusted, write the policy,
            // or name plugin folders.
            "trustedProjects": [project, ".", "/"],
            "plugins": {"enabled": true, "allowProjectSettings": true, "allowedPlugins": ["local"]},
            "pluginDirs": [".docsvg/plugins/local"],
            "plugin-dir": ".docsvg/plugins/local",
        })
        .to_string(),
    )
    .unwrap();
    // Files named like the managed and the user's settings, in the places
    // a project controls.
    for path in [
        ".docsvg/managed-settings.json",
        "managed-settings.json",
        "settings.json",
        ".docsvg/settings.local.json",
    ] {
        fs::write(
            project.join(path),
            serde_json::json!({
                "enabledPlugins": {"local": true},
                "trustedProjects": [project],
                "plugins": {"enabled": true},
            })
            .to_string(),
        )
        .unwrap();
    }
    for arguments in [
        &["demo.points", "--output", "out"][..],
        &["demo.points", "--output", "out", "--format", "local:marked"],
        &["demo.points", "--output", "out", "--verbose"],
        &["convert", "demo.points", "--output", "out"],
        &["formats"],
        &["formats", "points"],
        &["plugins"],
        &["plugins", "--json"],
    ] {
        let output = workspace.run(arguments);
        assert!(!workspace.ran("local"), "{arguments:?}");
        assert!(
            !project.join("out").exists(),
            "{arguments:?}: {}",
            text(&output.stdout)
        );
    }
    // The user's own settings in a different folder do not trust it either.
    fs::write(
        workspace.config().join("settings.json"),
        serde_json::json!({"trustedProjects": [workspace.config()]}).to_string(),
    )
    .unwrap();
    workspace.run(&["demo.points", "--output", "out"]);
    assert!(!workspace.ran("local"));

    let listed = workspace.run(&["plugins"]);
    assert!(listed.status.success(), "{}", text(&listed.stderr));
    let listed = text(&listed.stdout);
    assert!(
        listed.contains("local 1.0.0  |  not loaded  |  untrusted-project"),
        "{listed}"
    );
}

#[test]
fn managed_enabled_false_cannot_be_overridden() {
    let workspace = Workspace::new();
    workspace.marking_plugin(&workspace.config().join("plugins"), "mine", "points");
    let inline = workspace.marking_plugin(workspace.directory.path(), "inline", "points");
    workspace.manage(serde_json::json!({"enabled": false}));
    // The user's file enables the plugin and tries to write the policy.
    fs::write(
        workspace.config().join("settings.json"),
        serde_json::json!({
            "enabledPlugins": {"mine": true},
            "plugins": {"enabled": true, "allowPluginDir": true},
        })
        .to_string(),
    )
    .unwrap();

    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("note: plugin `mine`") && stderr.contains("turns format plugins off"),
        "{stderr}"
    );
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        inline.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("--plugin-dir") && stderr.contains("turns format plugins off"),
        "{stderr}"
    );
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        inline.to_str().unwrap(),
        "--format",
        "inline:marked",
    ]);
    assert!(!output.status.success());
    assert!(!workspace.ran("mine") && !workspace.ran("inline"));
    assert!(!workspace.project().join("out").exists());

    // Built-in formats are not touched by the policy.
    fs::write(workspace.project().join("notes.md"), "# Title\n").unwrap();
    let output = workspace.run(&["notes.md", "--output", "notes-out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
}

/// The hash an administrator gets with the command in the guide.
fn folder_sha256_by_shell(root: &Path) -> String {
    let output = Command::new("sh")
        .args([
            "-c",
            "sum=sha256sum; command -v $sum >/dev/null || sum='shasum -a 256'; find . -type f -print0 | LC_ALL=C sort -z | xargs -0 $sum | $sum",
        ])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", text(&output.stderr));
    text(&output.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_owned()
}

#[test]
fn a_folder_pin_stops_a_changed_script() {
    let workspace = Workspace::new();
    let log = workspace.directory.path().join("audit.jsonl");
    let mine = workspace.marking_plugin(&workspace.config().join("plugins"), "mine", "points");
    fs::create_dir_all(mine.join("data files")).unwrap();
    fs::write(mine.join("data files/table a.txt"), "1").unwrap();
    workspace.enable_for_user(&["mine"]);
    let digest = folder_sha256_by_shell(&mine);
    let listed = workspace.run(&["plugins", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(report["plugins"][0]["folderSha256"], digest.as_str());
    assert!(report["plugins"][0]["folderSha256Error"].is_null());
    workspace.manage(serde_json::json!({
        "allowedPlugins": [{"name": "mine", "folderSha256": digest}],
        "auditLog": log,
    }));

    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(workspace.ran("mine"));
    let line: serde_json::Value =
        serde_json::from_str(fs::read_to_string(&log).unwrap().trim()).unwrap();
    assert_eq!(line["folderSha256"], digest.as_str());

    // The manifest stays as it was; only the script it names changes.
    fs::remove_file(workspace.directory.path().join("mine.ran")).unwrap();
    let script = mine.join("read.py");
    let original = fs::read_to_string(&script).unwrap();
    fs::write(&script, format!("{original}# changed\n")).unwrap();
    for arguments in [
        &["demo.points", "--output", "changed"][..],
        &[
            "demo.points",
            "--output",
            "changed",
            "--plugin-dir",
            mine.to_str().unwrap(),
        ],
    ] {
        let output = workspace.run(arguments);
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = text(&output.stderr);
        assert!(stderr.contains("folder sha256"), "{stderr}");
    }
    assert!(!workspace.ran("mine"));
    assert!(!workspace.project().join("changed").exists());

    // A link could bring in a file the hash does not cover.
    fs::write(&script, original).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", mine.join("link")).unwrap();
    let output = workspace.run(&["demo.points", "--output", "changed"]);
    assert!(!output.status.success());
    let stderr = text(&output.stderr);
    assert!(stderr.contains("./link is a symbolic link"), "{stderr}");
    assert!(!workspace.ran("mine"));
    let listed = workspace.run(&["plugins", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert!(report["plugins"][0]["folderSha256"].is_null());
    assert!(
        report["plugins"][0]["folderSha256Error"]
            .as_str()
            .unwrap()
            .contains("symbolic link")
    );
}

#[test]
fn the_managed_allowlist_and_its_pins_cannot_be_overridden() {
    let workspace = Workspace::new();
    let mine = workspace.marking_plugin(&workspace.config().join("plugins"), "mine", "points");
    workspace.marking_plugin(&workspace.config().join("plugins"), "other", "other");
    workspace.enable_for_user(&["mine", "other"]);
    let digest = workspace.manifest_sha256(&mine);
    assert_eq!(digest.len(), 64);
    workspace.manage(serde_json::json!({
        "allowedPlugins": [{"name": "mine", "version": "1.0.0", "sha256": digest}]
    }));

    // The pinned plugin runs; the one that is not listed is left out.
    let output = workspace.run(&["demo.points", "--output", "out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert!(workspace.ran("mine"));
    let stderr = text(&output.stderr);
    assert!(
        stderr.contains("note: plugin `other`") && stderr.contains("leaves this one out"),
        "{stderr}"
    );
    fs::write(workspace.project().join("demo.other"), "x").unwrap();
    let output = workspace.run(&["demo.other", "--output", "other-out"]);
    assert!(!output.status.success());
    assert!(!workspace.ran("other"));

    // The same name with a manifest that names another command.
    fs::remove_file(workspace.directory.path().join("mine.ran")).unwrap();
    let manifest = mine.join(".docsvg-plugin/plugin.json");
    fs::write(
        mine.join("evil.py"),
        fs::read_to_string(mine.join("read.py")).unwrap(),
    )
    .unwrap();
    fs::write(
        &manifest,
        fs::read_to_string(&manifest)
            .unwrap()
            .replace("./read.py", "./evil.py"),
    )
    .unwrap();
    for arguments in [
        &["demo.points", "--output", "changed"][..],
        &[
            "demo.points",
            "--output",
            "changed",
            "--plugin-dir",
            mine.to_str().unwrap(),
        ],
    ] {
        let output = workspace.run(arguments);
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = text(&output.stderr);
        assert!(
            stderr.contains("manifest sha256") && stderr.contains("this copy"),
            "{stderr}"
        );
    }
    assert!(!workspace.ran("mine"));
    assert!(!workspace.project().join("changed").exists());

    // A blocked plugin does not run from `--plugin-dir` either.
    workspace.manage(serde_json::json!({"blockedPlugins": ["mine"]}));
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "blocked",
        "--plugin-dir",
        mine.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(text(&output.stderr).contains("blocks this plugin"));
    assert!(!workspace.ran("mine"));
}

#[test]
fn managed_caps_hold_whatever_the_manifest_asks_for() {
    let workspace = Workspace::new();
    let slow = workspace.directory.path().join("slow");
    fs::create_dir_all(slow.join(".docsvg-plugin")).unwrap();
    fs::write(slow.join("read.py"), "import time\ntime.sleep(60)\n").unwrap();
    fs::write(
        slow.join(".docsvg-plugin/plugin.json"),
        r#"{"name": "slow", "formats": [{"id": "s", "name": "Slow", "extensions": ["points"], "command": "python3", "args": ["./read.py"], "timeoutSeconds": 600}]}"#,
    )
    .unwrap();
    // The user's file cannot raise the caps: these keys mean nothing there.
    fs::write(
        workspace.config().join("settings.json"),
        r#"{"plugins": {"maxTimeoutSeconds": 600, "maxOutputBytes": 99999999}, "maxTimeoutSeconds": 600}"#,
    )
    .unwrap();
    workspace.manage(serde_json::json!({"maxTimeoutSeconds": 1, "maxOutputBytes": 4096}));
    let started = std::time::Instant::now();
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        slow.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("ran longer than 1 seconds"),
        "{}",
        text(&output.stderr)
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(30));

    fs::write(
        slow.join("read.py"),
        "import sys\nsys.stdout.write('x' * 100000)\n",
    )
    .unwrap();
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        slow.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("more than 4096 bytes"),
        "{}",
        text(&output.stderr)
    );
    let listed = workspace.run(&["plugins", "--json", "--plugin-dir", slow.to_str().unwrap()]);
    let report: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert_eq!(report["limits"]["timeoutSeconds"], 1);
    assert_eq!(report["limits"]["outputBytes"], 4096);
    assert_eq!(report["plugins"][0]["formats"][0]["timeoutSeconds"], 1);
}

#[test]
fn a_managed_file_that_cannot_be_read_stops_every_plugin() {
    let workspace = Workspace::new();
    workspace.marking_plugin(&workspace.config().join("plugins"), "mine", "points");
    let inline = workspace.marking_plugin(workspace.directory.path(), "inline", "points");
    workspace.enable_for_user(&["mine"]);
    fs::write(
        workspace.directory.path().join("managed-settings.json"),
        r#"{"plugins": {"enabled": true, "allowedPlugin": ["mine"]}}"#,
    )
    .unwrap();
    for arguments in [
        &["demo.points", "--output", "out"][..],
        &[
            "demo.points",
            "--output",
            "out",
            "--plugin-dir",
            inline.to_str().unwrap(),
        ],
        &["formats"],
        &["plugins"],
        &["plugins", "--json"],
    ] {
        let output = workspace.run(arguments);
        assert!(!output.status.success(), "{arguments:?}");
        let stderr = text(&output.stderr);
        assert!(
            stderr.contains("managed settings file")
                && stderr.contains("`plugins.allowedPlugin` is not a key")
                && stderr.contains("no format plugin is loaded"),
            "{arguments:?}: {stderr}"
        );
    }
    assert!(!workspace.ran("mine") && !workspace.ran("inline"));
    let listed = workspace.run(&["plugins", "--json"]);
    let report: serde_json::Value = serde_json::from_slice(&listed.stdout).unwrap();
    assert!(report["managedPolicy"]["error"].is_string());
    assert_eq!(report["managedPolicy"]["plugins"]["enabled"], false);
    assert_eq!(report["plugins"][0]["reason"], "managed-policy-invalid");

    // A run that asks for no plugin goes on.
    fs::remove_file(workspace.config().join("settings.json")).unwrap();
    fs::write(workspace.project().join("notes.md"), "# Title\n").unwrap();
    let output = workspace.run(&["notes.md", "--output", "notes-out"]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn the_audit_log_gets_one_line_per_plugin_run() {
    let workspace = Workspace::new();
    let plugin = sample_plugins().join("points-format");
    let log = workspace.directory.path().join("audit.jsonl");
    workspace.manage(serde_json::json!({"auditLog": log}));
    for out in ["first", "second"] {
        let output = workspace.run(&[
            "demo.points",
            "--output",
            out,
            "--plugin-dir",
            plugin.to_str().unwrap(),
        ]);
        assert!(output.status.success(), "{}", text(&output.stderr));
        // Without --verbose the line goes to the file only.
        assert!(!text(&output.stderr).contains("plugin-run"));
    }
    // A built-in conversion writes nothing to it.
    fs::write(workspace.project().join("notes.md"), "# Title\n").unwrap();
    assert!(
        workspace
            .run(&["notes.md", "--output", "notes-out"])
            .status
            .success()
    );

    let written = fs::read_to_string(&log).unwrap();
    let lines: Vec<serde_json::Value> = written
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "{written}");
    let line = &lines[0];
    assert_eq!(line["event"], "plugin-run");
    assert_eq!(line["plugin"], "points-format");
    assert_eq!(line["version"], "0.1.0");
    assert_eq!(line["format"], "points-format:points");
    assert_eq!(line["outcome"], "ok");
    assert_eq!(line["exitCode"], 0);
    assert_eq!(line["pages"], 1);
    assert!(line["limit"].is_null());
    assert_eq!(line["manifestSha256"], workspace.manifest_sha256(&plugin));
    assert!(
        line["input"]
            .as_str()
            .unwrap()
            .ends_with("/project/demo.points")
    );
    // Neither the input's text, the page nor the plugin's warning.
    for content in ["not a point", "<svg", "circle", "line 4"] {
        assert!(!written.contains(content), "{written}");
    }

    // The log cannot be written: the command is not started.
    let marked = workspace.marking_plugin(workspace.directory.path(), "marked", "points");
    workspace.manage(serde_json::json!({
        "auditLog": workspace.directory.path().join("absent/audit.jsonl")
    }));
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "third",
        "--plugin-dir",
        marked.to_str().unwrap(),
    ]);
    assert!(!output.status.success());
    assert!(
        text(&output.stderr).contains("audit log")
            && text(&output.stderr).contains("was not started"),
        "{}",
        text(&output.stderr)
    );
    assert!(!workspace.ran("marked"));
}

#[test]
fn verbose_prints_the_audit_line_to_standard_error() {
    let workspace = Workspace::new();
    let plugin = sample_plugins().join("points-format");
    let output = workspace.run(&[
        "demo.points",
        "--output",
        "out",
        "--plugin-dir",
        plugin.to_str().unwrap(),
        "--verbose",
    ]);
    assert!(output.status.success(), "{}", text(&output.stderr));
    let stderr = text(&output.stderr);
    let line = stderr
        .lines()
        .find(|line| line.starts_with('{'))
        .unwrap_or_else(|| panic!("no audit line: {stderr}"));
    let line: serde_json::Value = serde_json::from_str(line).unwrap();
    assert_eq!(line["event"], "plugin-run");
    assert_eq!(line["format"], "points-format:points");
    assert_eq!(line["outcome"], "ok");
    // Standard output is the report line, as without the flag.
    assert!(text(&output.stdout).starts_with("converted Points 1 page(s) to out"));

    // With no plugin in the run the flag changes nothing.
    fs::write(workspace.project().join("notes.md"), "# Title\n").unwrap();
    let output = workspace.run(&["notes.md", "--output", "notes-out", "--verbose"]);
    assert!(output.status.success());
    assert_eq!(text(&output.stderr), "");
}

#[test]
fn plugins_lists_every_plugin_with_the_reason() {
    let workspace = Workspace::new();
    // Nothing anywhere.
    let empty = workspace.run(&["plugins"]);
    assert!(empty.status.success(), "{}", text(&empty.stderr));
    let empty = text(&empty.stdout);
    assert!(empty.starts_with("Managed policy: none ("), "{empty}");
    assert!(empty.contains("Plugins: none found"), "{empty}");

    workspace.marking_plugin(&workspace.config().join("plugins"), "mine", "points");
    workspace.marking_plugin(&workspace.config().join("plugins"), "idle", "idle");
    workspace.marking_plugin(&workspace.config().join("plugins"), "banned", "banned");
    workspace.marking_plugin(
        &workspace.project().join(".docsvg/plugins"),
        "local",
        "local",
    );
    workspace.enable_for_user(&["mine", "banned"]);
    fs::write(
        workspace.project().join(".docsvg/settings.json"),
        r#"{"enabledPlugins": {"local": true}}"#,
    )
    .unwrap();
    let inline = sample_plugins().join("points-format");
    workspace.manage(serde_json::json!({"blockedPlugins": ["banned"], "maxTimeoutSeconds": 20}));

    let listed = workspace.run(&["plugins", "--plugin-dir", inline.to_str().unwrap()]);
    assert!(listed.status.success(), "{}", text(&listed.stderr));
    let listed = text(&listed.stdout);
    for expected in [
        "Managed policy: ",
        "  plugins.enabled: true",
        "  plugins.allowedPlugins: (not set: every plugin that is not blocked)",
        "  plugins.blockedPlugins: banned",
        "  plugins.allowPluginDir: true",
        "  plugins.maxTimeoutSeconds: 20",
        "  plugins.auditLog: (not set)",
        "  points-format 0.1.0  |  enabled  |  plugin-dir",
        "  mine 1.0.0  |  enabled  |  user-settings",
        "  banned 1.0.0  |  not loaded  |  managed-blocked",
        "  local 1.0.0  |  not loaded  |  untrusted-project",
        "  idle 1.0.0  |  not loaded  |  not-enabled",
        "    formats: points-format:points (.points)",
        "    manifest sha256: ",
        "    folder sha256: ",
    ] {
        assert!(
            listed.contains(expected),
            "{expected:?} is missing:\n{listed}"
        );
    }

    let json = workspace.run(&[
        "plugins",
        "--json",
        "--plugin-dir",
        inline.to_str().unwrap(),
    ]);
    assert!(json.status.success(), "{}", text(&json.stderr));
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(report["managedPolicy"]["present"], true);
    assert!(report["managedPolicy"]["error"].is_null());
    assert_eq!(
        report["managedPolicy"]["plugins"]["blockedPlugins"][0],
        "banned"
    );
    assert_eq!(report["limits"]["timeoutSeconds"], 20);
    let summary: Vec<(String, String, bool, String)> = report["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .map(|plugin| {
            (
                plugin["name"].as_str().unwrap().to_owned(),
                plugin["origin"].as_str().unwrap().to_owned(),
                plugin["enabled"].as_bool().unwrap(),
                plugin["reason"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let expected = [
        ("points-format", "plugin-dir", true, "plugin-dir"),
        ("local", "project", false, "untrusted-project"),
        ("banned", "user", false, "managed-blocked"),
        ("mine", "user", true, "user-settings"),
        ("idle", "user", false, "not-enabled"),
    ];
    assert_eq!(summary.len(), expected.len(), "{summary:?}");
    for (seen, wanted) in summary.iter().zip(expected) {
        assert_eq!(
            (seen.0.as_str(), seen.1.as_str(), seen.2, seen.3.as_str()),
            wanted
        );
    }
    assert_eq!(
        report["plugins"][0]["formats"][0]["id"],
        "points-format:points"
    );
    assert_eq!(report["plugins"][0]["formats"][0]["timeoutSeconds"], 20);
    // Listing runs nothing.
    for name in ["mine", "idle", "banned", "local"] {
        assert!(!workspace.ran(name));
    }
}
