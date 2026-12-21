//! A plugin folder: its manifest and the formats it declares.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use super::command::{CommandRun, run};
use super::{BoundedInput, ExternalFormat, PageOutput, is_valid_id};
use crate::ConvertOptions;
use crate::convert::{PageConsumer, read_limited_file};
use crate::error::{Error, Result};
use crate::ir::Page;

/// Where a plugin folder keeps its manifest. Nothing else belongs in
/// `.docsvg-plugin/`.
pub const MANIFEST_PATH: &str = ".docsvg-plugin/plugin.json";

/// The version of the exchange with a plugin's command that this crate
/// speaks: the command gets it as `DOCSVG_PROTOCOL` and answers with it.
const PROTOCOL: u32 = 1;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_NAME_BYTES: usize = 64;
const MAX_FORMATS: usize = 256;
const MAX_ARGUMENTS: usize = 256;
const DEFAULT_TIMEOUT_SECONDS: u64 = 60;
const MAX_TIMEOUT_SECONDS: u64 = 600;
const ROOT_VARIABLE: &str = "${DOCSVG_PLUGIN_ROOT}";
const INPUT_VARIABLE: &str = "${DOCSVG_INPUT}";

/// Bounds on the command of a plugin format, beside the timeout its
/// manifest sets.
#[derive(Clone, Copy, Debug)]
pub struct CommandLimits {
    /// Most bytes the command may write to standard output. Default 64 MiB.
    pub max_stdout_bytes: u64,
    /// A timeout that replaces the manifest's when it is shorter.
    pub max_timeout: Duration,
}

impl Default for CommandLimits {
    fn default() -> Self {
        Self {
            max_stdout_bytes: 64 * 1024 * 1024,
            max_timeout: Duration::from_secs(MAX_TIMEOUT_SECONDS),
        }
    }
}

#[derive(Deserialize)]
struct ManifestFile {
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    formats: Vec<ManifestFormat>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ManifestFormat {
    id: String,
    name: String,
    #[serde(default)]
    extensions: Vec<String>,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

/// One format of a plugin's manifest.
#[derive(Clone, Debug)]
pub struct PluginFormat {
    id: String,
    name: String,
    extensions: Vec<String>,
    program: OsString,
    arguments: Vec<String>,
    timeout: Duration,
}

impl PluginFormat {
    /// The id as reports carry it: `plugin-name:format-id`.
    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn extensions(&self) -> &[String] {
        &self.extensions
    }

    /// How long the command may run.
    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

/// A plugin folder whose manifest was read and checked. Loading one runs
/// nothing.
#[derive(Clone, Debug)]
pub struct Plugin {
    name: String,
    version: Option<String>,
    description: Option<String>,
    root: PathBuf,
    formats: Vec<PluginFormat>,
}

fn is_valid_name(name: &str) -> bool {
    name.len() <= MAX_NAME_BYTES && !name.contains(':') && is_valid_id(name)
}

fn printable(text: Option<String>, limit: usize) -> Option<String> {
    text.map(|text| {
        text.chars()
            .filter(|character| !character.is_control())
            .take(limit)
            .collect::<String>()
    })
    .filter(|text| !text.trim().is_empty())
}

impl Plugin {
    /// Reads the manifest of the plugin folder `root`.
    pub fn load(root: impl AsRef<Path>) -> Result<Self> {
        let root = root.as_ref();
        let manifest_path = root.join(MANIFEST_PATH);
        let invalid = |message: String| {
            Error::InvalidInput(format!(
                "plugin manifest {}: {message}",
                manifest_path.display()
            ))
        };
        let root = fs::canonicalize(root)
            .map_err(|error| invalid(format!("the plugin folder cannot be opened: {error}")))?;
        let bytes = read_limited_file(&manifest_path, MAX_MANIFEST_BYTES, "plugin manifest")
            .map_err(|error| invalid(error.to_string()))?;
        let file: ManifestFile =
            serde_json::from_slice(&bytes).map_err(|error| invalid(error.to_string()))?;
        if !is_valid_name(&file.name) {
            return Err(invalid(format!(
                "name {:?} must be lower-case letters, digits and hyphens",
                file.name
            )));
        }
        if file.formats.is_empty() {
            return Err(invalid("it declares no formats".into()));
        }
        if file.formats.len() > MAX_FORMATS {
            return Err(invalid(format!(
                "it declares more than {MAX_FORMATS} formats"
            )));
        }
        let mut formats: Vec<PluginFormat> = Vec::with_capacity(file.formats.len());
        for format in file.formats {
            if !is_valid_name(&format.id) {
                return Err(invalid(format!(
                    "format id {:?} must be lower-case letters, digits and hyphens",
                    format.id
                )));
            }
            let id = format!("{}:{}", file.name, format.id);
            if formats.iter().any(|known| known.id == id) {
                return Err(invalid(format!("format `{}` is declared twice", format.id)));
            }
            let timeout = format.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT_SECONDS);
            if !(1..=MAX_TIMEOUT_SECONDS).contains(&timeout) {
                return Err(invalid(format!(
                    "format `{}`: timeoutSeconds must be 1 to {MAX_TIMEOUT_SECONDS}",
                    format.id
                )));
            }
            if format.args.len() > MAX_ARGUMENTS {
                return Err(invalid(format!(
                    "format `{}` has more than {MAX_ARGUMENTS} arguments",
                    format.id
                )));
            }
            let program = resolve_program(&root, &format.command)
                .map_err(|message| invalid(format!("format `{}`: {message}", format.id)))?;
            // The checks on the name and the extensions are those of every
            // external format; run them now so that a broken manifest is
            // reported when it is loaded.
            let checked = ExternalFormat::new(
                id.clone(),
                format.name.clone(),
                &format.extensions,
                |_, _, _| Ok(Vec::new()),
            )
            .map_err(|error| invalid(error.to_string()))?;
            formats.push(PluginFormat {
                id,
                name: format.name,
                extensions: checked.extensions().to_vec(),
                program,
                arguments: format.args,
                timeout: Duration::from_secs(timeout),
            });
        }
        Ok(Self {
            name: file.name,
            version: printable(file.version, 64),
            description: printable(file.description, 400),
            root,
            formats,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    /// The plugin folder, as an absolute path.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn formats(&self) -> &[PluginFormat] {
        &self.formats
    }

    /// The name and, when the manifest gives one, the version.
    pub fn label(&self) -> String {
        match &self.version {
            Some(version) => format!("{} {version}", self.name),
            None => self.name.clone(),
        }
    }

    /// The formats of the manifest as external formats whose reader runs
    /// the declared command.
    pub fn external_formats(&self, limits: CommandLimits) -> Result<Vec<ExternalFormat>> {
        self.formats
            .iter()
            .map(|format| {
                let root = self.root.clone();
                let run_format = format.clone();
                ExternalFormat::new(
                    format.id.clone(),
                    format.name.clone(),
                    &format.extensions,
                    move |input, options, pages| {
                        read_with_command(&root, &run_format, limits, input, options, pages)
                    },
                )
                .map(|external| external.with_origin(self.label()))
            })
            .collect()
    }
}

/// The program a manifest's `command` names: a path below the plugin
/// folder when it starts with `./`, otherwise a program for the system to
/// find.
fn resolve_program(root: &Path, command: &str) -> std::result::Result<OsString, String> {
    if command.trim().is_empty() || command.chars().any(char::is_control) {
        return Err("command must name a program".into());
    }
    let Some(relative) = command.strip_prefix("./") else {
        return Ok(command.into());
    };
    let path = fs::canonicalize(root.join(relative))
        .map_err(|error| format!("command {command:?} cannot be opened: {error}"))?;
    if !path.starts_with(root) {
        return Err(format!("command {command:?} leaves the plugin folder"));
    }
    Ok(path.into_os_string())
}

/// The plugins `directory` holds, as `--plugin-dir` reads it: the plugin
/// itself when the folder has a manifest, otherwise every direct subfolder
/// that has one, in name order. A folder without any is an error.
pub fn plugins_in(directory: impl AsRef<Path>) -> Result<Vec<Plugin>> {
    let directory = directory.as_ref();
    if directory.join(MANIFEST_PATH).is_file() {
        return Ok(vec![Plugin::load(directory)?]);
    }
    let entries = fs::read_dir(directory).map_err(|error| {
        Error::InvalidInput(format!(
            "plugin folder {} cannot be read: {error}",
            directory.display()
        ))
    })?;
    let mut folders: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.join(MANIFEST_PATH).is_file())
        .collect();
    folders.sort();
    if folders.is_empty() {
        return Err(Error::InvalidInput(format!(
            "{} is not a plugin and holds none: no {MANIFEST_PATH} was found in it or in its direct subfolders",
            directory.display()
        )));
    }
    folders.iter().map(Plugin::load).collect()
}

#[derive(Deserialize)]
struct CommandOutput {
    protocol: u32,
    #[serde(default)]
    pages: Vec<CommandPage>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct CommandPage {
    svg: String,
}

/// Hands the pages the SVG reader draws to a [`PageOutput`] under the name
/// of the plugin format.
struct NamedPages<'a> {
    pages: &'a mut dyn PageOutput,
    source_format: &'a str,
}

impl PageConsumer for NamedPages<'_> {
    fn consume(&mut self, mut page: Page) -> Result<()> {
        page.source_format = self.source_format.to_owned();
        // The SVG reader keeps its input so that an SVG can be restored
        // from its own conversion; a plugin's page is not the source file.
        page.embedded_source = None;
        self.pages.push_page(page)
    }
}

fn read_with_command(
    root: &Path,
    format: &PluginFormat,
    limits: CommandLimits,
    input: &mut BoundedInput<'_>,
    options: &ConvertOptions,
    pages: &mut dyn PageOutput,
) -> Result<Vec<String>> {
    // The command runs in the plugin folder, so it needs the absolute path.
    let input_path = fs::canonicalize(input.path())?.into_os_string();
    let mut arguments: Vec<OsString> = Vec::with_capacity(format.arguments.len() + 1);
    let mut names_input = false;
    for argument in &format.arguments {
        let mut value = OsString::new();
        let mut rest = argument.as_str();
        while let Some(start) = rest.find("${") {
            value.push(&rest[..start]);
            let tail = &rest[start..];
            if let Some(after) = tail.strip_prefix(ROOT_VARIABLE) {
                value.push(root);
                rest = after;
            } else if let Some(after) = tail.strip_prefix(INPUT_VARIABLE) {
                value.push(&input_path);
                names_input = true;
                rest = after;
            } else {
                value.push("${");
                rest = &tail[2..];
            }
        }
        value.push(rest);
        arguments.push(value);
    }
    if !names_input {
        arguments.push(input_path.clone());
    }
    let max_stdout_bytes = limits.max_stdout_bytes;
    let output = run(CommandRun {
        label: &format.id,
        program: &format.program,
        arguments,
        directory: root,
        environment: vec![
            ("DOCSVG_PLUGIN_ROOT", root.as_os_str().to_owned()),
            ("DOCSVG_INPUT", input_path),
            ("DOCSVG_PROTOCOL", PROTOCOL.to_string().into()),
            ("DOCSVG_MAX_PAGES", options.max_pages.to_string().into()),
            (
                "DOCSVG_MAX_OUTPUT_BYTES",
                max_stdout_bytes.to_string().into(),
            ),
        ],
        timeout: format.timeout.min(limits.max_timeout),
        max_stdout_bytes,
    })?;

    let id = &format.id;
    let output: CommandOutput = serde_json::from_slice(&output).map_err(|error| {
        Error::InvalidInput(format!(
            "plugin format `{id}`: the command's standard output is not the expected JSON object: {error}"
        ))
    })?;
    if output.protocol != PROTOCOL {
        return Err(Error::InvalidInput(format!(
            "plugin format `{id}`: the command answered with protocol {}, this docsvg speaks {PROTOCOL}",
            output.protocol
        )));
    }
    if output.pages.len() > pages.remaining_pages() {
        return Err(Error::LimitExceeded(format!(
            "plugin format `{id}`: page count exceeds {}",
            options.max_pages
        )));
    }
    let mut warnings: Vec<String> = Vec::new();
    let mut warn = |warning: &str| {
        let warning = super::cut_foreign_message(warning);
        if !warning.is_empty() && !warnings.contains(&warning) && warnings.len() < 1_000 {
            warnings.push(warning);
        }
    };
    for warning in &output.warnings {
        warn(warning);
    }
    // Each page goes through the reader an `.svg` input goes through, with
    // its checks and its limits, and is written from the page model.
    let mut named = NamedPages {
        pages,
        source_format: &format.name,
    };
    for (index, page) in output.pages.iter().enumerate() {
        let mut file = tempfile::Builder::new()
            .prefix("docsvg-plugin-page-")
            .suffix(".svg")
            .tempfile()?;
        file.write_all(page.svg.as_bytes())?;
        file.flush()?;
        let page_warnings =
            crate::svg::convert(file.path(), options, &mut named).map_err(|error| match error {
                Error::InvalidInput(message) => Error::InvalidInput(format!(
                    "plugin format `{id}`: page {} is not an SVG docsvg reads: {message}",
                    index + 1
                )),
                other => other,
            })?;
        for warning in &page_warnings {
            warn(warning);
        }
    }
    Ok(warnings)
}

#[cfg(all(test, unix))]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::plugin::{Converter, FormatId};

    const ONE_PAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="80"><rect x="10" y="10" width="100" height="60" fill="#246BCE"/></svg>"##;

    /// A plugin folder named `name` below `parent` with one format, `plan`
    /// for `.aplan` files, whose command is the Python `script`.
    fn plugin_folder(parent: &Path, name: &str, extension: &str, script: &str) -> PathBuf {
        let root = parent.join(name);
        fs::create_dir_all(root.join(".docsvg-plugin")).unwrap();
        fs::write(root.join("read.py"), script).unwrap();
        fs::write(
            root.join(MANIFEST_PATH),
            serde_json::json!({
                "name": name,
                "version": "1.2.3",
                "description": "A test plugin",
                "futureKey": {"ignored": true},
                "formats": [{
                    "id": "plan",
                    "name": "ACME PLAN",
                    "extensions": [extension],
                    "command": "python3",
                    "args": ["${DOCSVG_PLUGIN_ROOT}/read.py", "--input", "${DOCSVG_INPUT}"],
                    "timeoutSeconds": 1,
                    "futureKey": 1
                }]
            })
            .to_string(),
        )
        .unwrap();
        root
    }

    fn manifest_with(parent: &Path, manifest: serde_json::Value) -> PathBuf {
        let root = parent.join("plugin");
        fs::create_dir_all(root.join(".docsvg-plugin")).unwrap();
        fs::write(root.join(MANIFEST_PATH), manifest.to_string()).unwrap();
        root
    }

    fn pages_script(pages: usize) -> String {
        format!(
            "import json, sys\njson.dump({{'protocol': 1, 'pages': [{{'svg': {ONE_PAGE:?}}}] * {pages}, 'warnings': ['from the plugin', 'from the plugin']}}, sys.stdout)\n"
        )
    }

    /// Converts a small `.aplan` file with the plugin whose command is
    /// `script`.
    fn convert_with(
        script: &str,
        limits: CommandLimits,
        options: &crate::ConvertOptions,
    ) -> (tempfile::TempDir, Result<crate::plugin::ConverterReport>) {
        let directory = tempfile::tempdir().unwrap();
        let root = plugin_folder(directory.path(), "acme-formats", "aplan", script);
        let plugin = Plugin::load(&root).unwrap();
        let converter = Converter::builder()
            .plugin_with_limits(&plugin, limits)
            .unwrap()
            .build();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan data").unwrap();
        let report = converter.convert_path(&input, directory.path().join("out"), options);
        (directory, report)
    }

    #[test]
    fn a_manifest_is_read_and_unknown_keys_are_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let root = plugin_folder(directory.path(), "acme-formats", "APlan", "");
        let plugin = Plugin::load(&root).unwrap();
        assert_eq!(plugin.name(), "acme-formats");
        assert_eq!(plugin.version(), Some("1.2.3"));
        assert_eq!(plugin.description(), Some("A test plugin"));
        assert_eq!(plugin.label(), "acme-formats 1.2.3");
        assert_eq!(plugin.root(), fs::canonicalize(&root).unwrap());
        let format = &plugin.formats()[0];
        assert_eq!(format.id(), "acme-formats:plan");
        assert_eq!(format.name(), "ACME PLAN");
        assert_eq!(format.extensions(), ["aplan"]);
        assert_eq!(format.timeout(), Duration::from_secs(1));
        let external = plugin.external_formats(CommandLimits::default()).unwrap();
        assert_eq!(external[0].id(), "acme-formats:plan");
        assert_eq!(external[0].origin(), Some("acme-formats 1.2.3"));
    }

    #[test]
    fn a_broken_manifest_is_a_clear_error() {
        let format = |overrides: serde_json::Value| {
            let mut format = serde_json::json!({
                "id": "plan", "name": "ACME PLAN", "extensions": ["aplan"], "command": "python3"
            });
            for (key, value) in overrides.as_object().unwrap() {
                format[key] = value.clone();
            }
            format
        };
        let cases = [
            (
                serde_json::json!({"name": "Acme", "formats": [format(serde_json::json!({}))]}),
                "name",
            ),
            (
                serde_json::json!({"name": "a:b", "formats": [format(serde_json::json!({}))]}),
                "name",
            ),
            (
                serde_json::json!({"name": "../acme", "formats": [format(serde_json::json!({}))]}),
                "name",
            ),
            (serde_json::json!({"name": "acme"}), "declares no formats"),
            (serde_json::json!({"formats": []}), "missing field `name`"),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({})), format(serde_json::json!({}))]}),
                "declared twice",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"id": "Plan"}))]}),
                "format id",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"timeoutSeconds": 0}))]}),
                "timeoutSeconds",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"timeoutSeconds": 601}))]}),
                "timeoutSeconds",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"command": " "}))]}),
                "command",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"command": "./missing.py"}))]}),
                "cannot be opened",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"command": "./../outside.py"}))]}),
                "leaves the plugin folder",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"extensions": ["a.b"]}))]}),
                "extension",
            ),
            (
                serde_json::json!({"name": "acme", "formats": [format(serde_json::json!({"name": ""}))]}),
                "display name",
            ),
        ];
        for (manifest, expected) in cases {
            let directory = tempfile::tempdir().unwrap();
            fs::write(directory.path().join("outside.py"), "").unwrap();
            let root = manifest_with(directory.path(), manifest.clone());
            let error = Plugin::load(&root).unwrap_err().to_string();
            assert!(error.contains(expected), "{manifest}: {error}");
            assert!(error.contains("plugin.json"), "{error}");
        }
        let directory = tempfile::tempdir().unwrap();
        let root = manifest_with(directory.path(), serde_json::json!({}));
        fs::write(root.join(MANIFEST_PATH), "not json").unwrap();
        assert!(Plugin::load(&root).is_err());
        assert!(Plugin::load(directory.path().join("absent")).is_err());
    }

    #[test]
    fn a_relative_command_is_resolved_inside_the_plugin_folder() {
        let directory = tempfile::tempdir().unwrap();
        let root = manifest_with(
            directory.path(),
            serde_json::json!({"name": "acme", "formats": [{
                "id": "plan", "name": "ACME PLAN", "extensions": ["aplan"], "command": "./bin/read"
            }]}),
        );
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/read"), "").unwrap();
        let plugin = Plugin::load(&root).unwrap();
        assert_eq!(
            plugin.formats()[0].program,
            fs::canonicalize(root.join("bin/read"))
                .unwrap()
                .into_os_string()
        );
    }

    #[test]
    fn a_plugin_cannot_take_a_built_in_extension_or_another_plugins() {
        let directory = tempfile::tempdir().unwrap();
        for extension in ["pdf", "xml", "json", "txt"] {
            let root = plugin_folder(
                directory.path(),
                &format!("takes-{extension}"),
                extension,
                "",
            );
            let plugin = Plugin::load(&root).unwrap();
            let error = Converter::builder()
                .plugin(&plugin)
                .unwrap_err()
                .to_string();
            assert!(
                error.contains(&format!("`.{extension}`")) && error.contains("cannot register"),
                "{error}"
            );
        }
        let first = Plugin::load(plugin_folder(directory.path(), "first", "aplan", "")).unwrap();
        let second = Plugin::load(plugin_folder(directory.path(), "second", "aplan", "")).unwrap();
        let error = Converter::builder()
            .plugin(&first)
            .unwrap()
            .plugin(&second)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("first:plan")
                && error.contains("second:plan")
                && error.contains("`.aplan`"),
            "{error}"
        );
    }

    #[test]
    fn plugin_dir_takes_a_plugin_or_a_folder_of_plugins() {
        let directory = tempfile::tempdir().unwrap();
        let root = plugin_folder(directory.path(), "beta", "bplan", "");
        plugin_folder(directory.path(), "alpha", "aplan", "");
        plugin_folder(directory.path(), ".hidden", "hplan", "");
        fs::create_dir_all(directory.path().join("not-a-plugin")).unwrap();
        fs::write(directory.path().join("file.txt"), "").unwrap();

        let single = plugins_in(&root).unwrap();
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].name(), "beta");

        let names: Vec<String> = plugins_in(directory.path())
            .unwrap()
            .iter()
            .map(|plugin| plugin.name().to_owned())
            .collect();
        assert_eq!(names, ["alpha", "beta"]);

        let empty = tempfile::tempdir().unwrap();
        let error = plugins_in(empty.path()).unwrap_err().to_string();
        assert!(error.contains("is not a plugin"), "{error}");
        assert!(plugins_in(empty.path().join("absent")).is_err());
    }

    #[test]
    fn the_command_gets_the_input_and_its_pages_are_written() {
        // The script fails unless the arguments, the environment and the
        // working directory are what the guide promises.
        let script = format!(
            r#"import json, os, sys
root = os.environ["DOCSVG_PLUGIN_ROOT"]
assert sys.argv[1] == "--input", sys.argv
assert sys.argv[2] == os.environ["DOCSVG_INPUT"], sys.argv
assert len(sys.argv) == 3, sys.argv
assert os.path.isabs(sys.argv[2])
assert os.path.realpath(os.getcwd()) == os.path.realpath(root)
assert os.path.dirname(os.path.abspath(__file__)) == root
assert os.environ["DOCSVG_PROTOCOL"] == "1"
assert os.environ["DOCSVG_MAX_PAGES"] == "10000"
assert int(os.environ["DOCSVG_MAX_OUTPUT_BYTES"]) == 64 * 1024 * 1024
assert sys.stdin.read() == ""
size = os.path.getsize(sys.argv[2])
svg = {ONE_PAGE:?}
json.dump({{"protocol": 1, "pages": [{{"svg": svg}}, {{"svg": svg}}], "warnings": ["read %d bytes" % size], "later": True}}, sys.stdout)
"#
        );
        let (directory, report) = convert_with(
            &script,
            CommandLimits::default(),
            &crate::ConvertOptions::default(),
        );
        let report = report.unwrap();
        assert_eq!(
            report.source_format,
            FormatId::External("acme-formats:plan".into())
        );
        assert_eq!(report.page_count, 2);
        assert_eq!(report.pages[1].svg, "page-0002.svg");
        assert_eq!(report.pages[0].width_points, 120.0);
        assert_eq!(report.warnings, ["read 9 bytes"]);
        let out = directory.path().join("out");
        let svg = fs::read_to_string(out.join("page-0002.svg")).unwrap();
        assert!(svg.contains("data-source-format=\"ACME PLAN\""), "{svg}");
        assert!(svg.contains("#246BCE") || svg.contains("#246bce"), "{svg}");
        // The plugin's SVG text is not carried along as an embedded source.
        assert!(!svg.contains("content="), "{svg}");
        let manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(out.join("conversion.json")).unwrap()).unwrap();
        assert_eq!(manifest["source_format"], "acme-formats:plan");
    }

    #[test]
    fn the_input_is_appended_when_no_argument_names_it() {
        let directory = tempfile::tempdir().unwrap();
        let root = manifest_with(
            directory.path(),
            serde_json::json!({"name": "acme", "formats": [{
                "id": "plan", "name": "ACME PLAN", "extensions": ["aplan"],
                "command": "python3", "args": ["./read.py", "${OTHER}", "$"]
            }]}),
        );
        fs::write(
            root.join("read.py"),
            format!(
                "import json, os, sys\nassert sys.argv[1:3] == ['${{OTHER}}', '$'], sys.argv\nassert sys.argv[3] == os.environ['DOCSVG_INPUT'], sys.argv\njson.dump({{'protocol': 1, 'pages': [{{'svg': {ONE_PAGE:?}}}]}}, sys.stdout)\n"
            ),
        )
        .unwrap();
        let converter = Converter::builder()
            .plugin(&Plugin::load(&root).unwrap())
            .unwrap()
            .build();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan").unwrap();
        converter
            .convert_path(
                &input,
                directory.path().join("out"),
                &crate::ConvertOptions::default(),
            )
            .unwrap();
    }

    #[test]
    fn a_command_that_runs_too_long_is_stopped() {
        let started = Instant::now();
        let (directory, report) = convert_with(
            "import time\ntime.sleep(30)\n",
            CommandLimits::default(),
            &crate::ConvertOptions::default(),
        );
        let error = report.unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message) if message.contains("acme-formats:plan") && message.contains("longer than 1 second")),
            "{error}"
        );
        assert!(started.elapsed() < Duration::from_secs(15));
        assert!(!directory.path().join("out").exists());
    }

    #[test]
    fn a_command_whose_child_keeps_the_pipes_open_does_not_hang_the_caller() {
        // The command exits at once with an error; a process it started
        // keeps standard output and standard error open for 30 seconds.
        let started = Instant::now();
        let (_directory, report) = convert_with(
            "import subprocess, sys\nsubprocess.Popen(['sleep', '30'])\nsys.exit(3)\n",
            CommandLimits::default(),
            &crate::ConvertOptions::default(),
        );
        assert!(report.is_err());
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn a_shorter_limit_replaces_the_manifest_timeout() {
        let started = Instant::now();
        let (_directory, report) = convert_with(
            "import time\ntime.sleep(30)\n",
            CommandLimits {
                max_timeout: Duration::from_millis(200),
                ..CommandLimits::default()
            },
            &crate::ConvertOptions::default(),
        );
        assert!(matches!(report.unwrap_err(), Error::LimitExceeded(_)));
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn a_command_that_writes_too_much_is_stopped() {
        let started = Instant::now();
        // It would write forever.
        let (directory, report) = convert_with(
            "import sys\nwhile True:\n    sys.stdout.write('x' * 65536)\n",
            CommandLimits {
                max_stdout_bytes: 100_000,
                ..CommandLimits::default()
            },
            &crate::ConvertOptions::default(),
        );
        let error = report.unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message) if message.contains("more than 100000 bytes")),
            "{error}"
        );
        assert!(started.elapsed() < Duration::from_secs(15));
        assert!(!directory.path().join("out").exists());
    }

    #[test]
    fn a_failing_command_is_an_error_with_the_start_of_its_stderr() {
        let (directory, report) = convert_with(
            "import sys\nsys.stderr.write('cannot read the plan: bad header\\n' + 'y' * 100000)\nsys.exit(3)\n",
            CommandLimits::default(),
            &crate::ConvertOptions::default(),
        );
        let message = report.unwrap_err().to_string();
        assert!(message.contains("acme-formats:plan"), "{message}");
        assert!(message.contains("exit status: 3"), "{message}");
        assert!(
            message.contains("cannot read the plan: bad header"),
            "{message}"
        );
        assert!(
            message.chars().count() < 2_400,
            "{}",
            message.chars().count()
        );
        assert!(!directory.path().join("out").exists());

        // A crash is reported the same way.
        let (_directory, report) = convert_with(
            "import os, signal\nos.kill(os.getpid(), signal.SIGKILL)\n",
            CommandLimits::default(),
            &crate::ConvertOptions::default(),
        );
        let message = report.unwrap_err().to_string();
        assert!(message.contains("signal"), "{message}");
        assert!(
            message.contains("wrote nothing to standard error"),
            "{message}"
        );
    }

    #[test]
    fn a_command_that_cannot_be_started_is_an_error() {
        let directory = tempfile::tempdir().unwrap();
        let root = manifest_with(
            directory.path(),
            serde_json::json!({"name": "acme", "formats": [{
                "id": "plan", "name": "ACME PLAN", "extensions": ["aplan"],
                "command": "docsvg-test-no-such-program"
            }]}),
        );
        let converter = Converter::builder()
            .plugin(&Plugin::load(&root).unwrap())
            .unwrap()
            .build();
        let input = directory.path().join("site.aplan");
        fs::write(&input, b"plan").unwrap();
        let message = converter
            .convert_path(
                &input,
                directory.path().join("out"),
                &crate::ConvertOptions::default(),
            )
            .unwrap_err()
            .to_string();
        assert!(message.contains("cannot start"), "{message}");
        assert!(message.contains("acme:plan"), "{message}");
    }

    #[test]
    fn output_that_is_not_the_protocol_is_invalid_input() {
        for (script, expected) in [
            ("print('<svg/>')\n", "not the expected JSON object"),
            ("print('{\"pages\": []}')\n", "not the expected JSON object"),
            ("print('{\"protocol\": 2, \"pages\": []}')\n", "protocol 2"),
            (
                "print('{\"protocol\": 1, \"pages\": []}')\n",
                "no renderable pages",
            ),
            (
                "print('{\"protocol\": 1, \"pages\": [{\"svg\": \"not svg\"}]}')\n",
                "page 1 is not an SVG docsvg reads",
            ),
            (
                "import json\nprint(json.dumps({'protocol': 1, 'pages': [{'svg': '<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><script>alert(1)</script></svg>'}]}))\n",
                "page 1 is not an SVG docsvg reads",
            ),
        ] {
            let (directory, report) = convert_with(
                script,
                CommandLimits::default(),
                &crate::ConvertOptions::default(),
            );
            let error = report.unwrap_err();
            assert!(
                matches!(&error, Error::InvalidInput(message) if message.contains(expected)),
                "{script}: {error}"
            );
            assert!(!directory.path().join("out").exists());
        }
    }

    #[test]
    fn more_pages_than_the_limit_is_limit_exceeded() {
        let options = crate::ConvertOptions {
            max_pages: 2,
            ..crate::ConvertOptions::default()
        };
        let (_directory, report) =
            convert_with(&pages_script(3), CommandLimits::default(), &options);
        let error = report.unwrap_err();
        assert!(
            matches!(&error, Error::LimitExceeded(message) if message.contains("page count exceeds 2")),
            "{error}"
        );
        let (_directory, report) =
            convert_with(&pages_script(2), CommandLimits::default(), &options);
        let report = report.unwrap();
        assert_eq!(report.page_count, 2);
        // Repeated warnings are reported once.
        assert_eq!(report.warnings, ["from the plugin"]);
    }

    #[test]
    fn input_larger_than_the_limit_never_starts_the_command() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("ran");
        let root = plugin_folder(
            directory.path(),
            "acme-formats",
            "aplan",
            &format!("open({:?}, 'w').close()\n", marker.to_str().unwrap()),
        );
        let converter = Converter::builder()
            .plugin(&Plugin::load(&root).unwrap())
            .unwrap()
            .build();
        let input = directory.path().join("site.aplan");
        fs::write(&input, vec![b'x'; 4096]).unwrap();
        let options = crate::ConvertOptions {
            max_input_bytes: 1024,
            ..crate::ConvertOptions::default()
        };
        let error = converter
            .convert_path(&input, directory.path().join("out"), &options)
            .unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)), "{error}");
        assert!(!marker.exists());
    }
}
