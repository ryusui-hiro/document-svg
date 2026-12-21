//! The `docsvg` command with format plugins (feature `format-plugins`):
//! `--plugin-dir`, the settings files, `--format` and `docsvg formats`.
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
/// folder, so that nothing of the machine's own settings is read.
fn docsvg(project: &Path, config: &Path, arguments: &[&str]) -> Output {
    Command::new(BINARY)
        .args(arguments)
        .current_dir(project)
        .env("DOCSVG_CONFIG_DIR", config)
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
