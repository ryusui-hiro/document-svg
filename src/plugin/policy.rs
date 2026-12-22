//! The managed policy: what the administrator of a machine lets format
//! plugins do, read from a file ordinary users cannot write.

use std::fmt::{Display, Formatter};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value};

use super::manifest::{CommandLimits, MAX_TIMEOUT_SECONDS, Plugin, is_valid_name};
use super::read_limited_file;
use crate::error::{Error, Result};

/// The name of the managed settings file in the system folder.
pub const MANAGED_SETTINGS_FILE: &str = "managed-settings.json";
/// A variable that names another managed settings file. **Only debug
/// builds read it**, for tests; a release build ignores it, because a
/// variable is something the user controls and the file is not.
pub const MANAGED_SETTINGS_VARIABLE: &str = "DOCSVG_MANAGED_SETTINGS_FILE";

const MAX_POLICY_BYTES: u64 = 1024 * 1024;
const MAX_LIST_ENTRIES: usize = 4096;
const KNOWN_KEYS: [&str; 8] = [
    "enabled",
    "allowedPlugins",
    "blockedPlugins",
    "allowPluginDir",
    "allowProjectSettings",
    "maxTimeoutSeconds",
    "maxOutputBytes",
    "auditLog",
];

/// Where the managed settings file of this machine is:
///
/// - Linux and other Unix systems: `/etc/docsvg/managed-settings.json`
/// - macOS: `/Library/Application Support/docsvg/managed-settings.json`
/// - Windows: `C:\ProgramData\docsvg\managed-settings.json` when that file
///   exists, otherwise `%ProgramData%\docsvg\managed-settings.json`
///
/// A debug build takes the path from [`MANAGED_SETTINGS_VARIABLE`] when it
/// is set.
pub fn managed_settings_path() -> PathBuf {
    if cfg!(debug_assertions)
        && let Some(path) = std::env::var_os(MANAGED_SETTINGS_VARIABLE).filter(|v| !v.is_empty())
    {
        return PathBuf::from(path);
    }
    if cfg!(windows) {
        return windows_path(std::env::var_os("ProgramData").map(PathBuf::from), |path| {
            fs::symlink_metadata(path).is_ok()
        });
    }
    if cfg!(target_os = "macos") {
        return Path::new("/Library/Application Support/docsvg").join(MANAGED_SETTINGS_FILE);
    }
    Path::new("/etc/docsvg").join(MANAGED_SETTINGS_FILE)
}

/// The Windows location. The fixed path comes first, so that changing the
/// `ProgramData` variable cannot hide a policy stored there; the variable
/// is used when the system drive is not `C:`.
fn windows_path(program_data: Option<PathBuf>, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let fixed = Path::new(r"C:\ProgramData")
        .join("docsvg")
        .join(MANAGED_SETTINGS_FILE);
    if exists(&fixed) {
        return fixed;
    }
    match program_data {
        Some(folder) if folder.is_absolute() => folder.join("docsvg").join(MANAGED_SETTINGS_FILE),
        _ => fixed,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct AllowedPlugin {
    name: String,
    version: Option<String>,
    /// The hash of the manifest.
    sha256: Option<String>,
    /// The hash of every file in the plugin folder.
    folder_sha256: Option<String>,
}

/// Why the managed policy keeps a plugin from loading.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PolicyDenial {
    /// `plugins.enabled` is `false`.
    PluginsDisabled,
    /// The plugin is named in `plugins.blockedPlugins`.
    Blocked,
    /// `plugins.allowedPlugins` is set and does not name the plugin.
    NotAllowed,
    /// `plugins.allowedPlugins` names the plugin with a version, a
    /// manifest hash or a folder hash that this copy does not have.
    PinMismatch(String),
    /// `plugins.allowPluginDir` is `false` and the plugin came from
    /// `--plugin-dir`.
    PluginDirNotAllowed,
    /// `plugins.allowProjectSettings` is `false` and a project's settings
    /// enabled the plugin.
    ProjectSettingsNotAllowed,
}

impl PolicyDenial {
    /// A stable word for the reason, as `docsvg plugins --json` prints it.
    pub fn code(&self) -> &'static str {
        match self {
            Self::PluginsDisabled => "managed-plugins-disabled",
            Self::Blocked => "managed-blocked",
            Self::NotAllowed => "managed-not-allowed",
            Self::PinMismatch(_) => "managed-pin-mismatch",
            Self::PluginDirNotAllowed => "managed-plugin-dir-not-allowed",
            Self::ProjectSettingsNotAllowed => "managed-project-settings-not-allowed",
        }
    }
}

impl Display for PolicyDenial {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::PluginsDisabled => formatter.write_str("it turns format plugins off"),
            Self::Blocked => formatter.write_str("it blocks this plugin"),
            Self::NotAllowed => {
                formatter.write_str("its list of allowed plugins leaves this one out")
            }
            Self::PinMismatch(detail) => {
                write!(formatter, "it allows this plugin only as {detail}")
            }
            Self::PluginDirNotAllowed => formatter.write_str("it does not allow --plugin-dir"),
            Self::ProjectSettingsNotAllowed => {
                formatter.write_str("it does not let a project's settings enable plugins")
            }
        }
    }
}

/// What the administrator lets format plugins do. Its values win over the
/// user's and a project's settings and over a plugin's manifest; none of
/// those can loosen it.
///
/// The default is the policy of a machine without a managed settings file:
/// nothing is restricted.
#[derive(Clone, Debug)]
pub struct ManagedPolicy {
    source: Option<PathBuf>,
    enabled: bool,
    allowed: Option<Vec<AllowedPlugin>>,
    blocked: Vec<String>,
    allow_plugin_dir: bool,
    allow_project_settings: bool,
    max_timeout_seconds: Option<u64>,
    max_output_bytes: Option<u64>,
    audit_log: Option<PathBuf>,
}

impl Default for ManagedPolicy {
    fn default() -> Self {
        Self {
            source: None,
            enabled: true,
            allowed: None,
            blocked: Vec::new(),
            allow_plugin_dir: true,
            allow_project_settings: true,
            max_timeout_seconds: None,
            max_output_bytes: None,
            audit_log: None,
        }
    }
}

impl ManagedPolicy {
    /// Reads the managed settings file `path`. A file that does not exist
    /// is the unrestricted policy. Anything else that keeps the file from
    /// being read and understood in full is an error, and the caller must
    /// then load no plugin: a policy that cannot be read restricts
    /// everything.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let invalid = |message: String| {
            Error::InvalidInput(format!(
                "managed settings file {}: {message}; no format plugin is loaded until an administrator fixes it",
                path.display()
            ))
        };
        match fs::metadata(path) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(invalid("it is not a file".into())),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(invalid(format!("it cannot be opened: {error}"))),
        }
        let bytes = read_limited_file(path, MAX_POLICY_BYTES, "managed settings file")
            .map_err(|error| invalid(error.to_string()))?;
        let mut policy = Self::parse(&bytes).map_err(invalid)?;
        policy.source = Some(path.to_path_buf());
        Ok(policy)
    }

    fn parse(bytes: &[u8]) -> std::result::Result<Self, String> {
        let value: Value =
            serde_json::from_slice(bytes).map_err(|error| format!("it is not JSON: {error}"))?;
        let Value::Object(file) = value else {
            return Err("it must hold a JSON object".into());
        };
        let mut policy = Self::default();
        // Other top-level keys belong to later versions; inside `plugins`
        // an unknown key is an error, because a misspelt restriction that
        // was passed over would restrict nothing.
        let Some(plugins) = file.get("plugins") else {
            return Ok(policy);
        };
        let Value::Object(plugins) = plugins else {
            return Err("`plugins` must be an object".into());
        };
        if let Some(unknown) = plugins
            .keys()
            .find(|key| !KNOWN_KEYS.contains(&key.as_str()))
        {
            return Err(format!(
                "`plugins.{unknown}` is not a key this docsvg knows (known: {})",
                KNOWN_KEYS.join(", ")
            ));
        }
        if let Some(value) = boolean(plugins, "enabled")? {
            policy.enabled = value;
        }
        if let Some(value) = boolean(plugins, "allowPluginDir")? {
            policy.allow_plugin_dir = value;
        }
        if let Some(value) = boolean(plugins, "allowProjectSettings")? {
            policy.allow_project_settings = value;
        }
        if let Some(entries) = list(plugins, "allowedPlugins")? {
            let mut allowed = Vec::with_capacity(entries.len());
            for (index, entry) in entries.iter().enumerate() {
                allowed.push(
                    allowed_plugin(entry).map_err(|message| {
                        format!("`plugins.allowedPlugins[{index}]` {message}")
                    })?,
                );
            }
            policy.allowed = Some(allowed);
        }
        if let Some(entries) = list(plugins, "blockedPlugins")? {
            for (index, entry) in entries.iter().enumerate() {
                policy.blocked.push(
                    plugin_name(entry).map_err(|message| {
                        format!("`plugins.blockedPlugins[{index}]` {message}")
                    })?,
                );
            }
        }
        if let Some(value) = plugins.get("maxTimeoutSeconds") {
            match value.as_u64() {
                Some(seconds) if (1..=MAX_TIMEOUT_SECONDS).contains(&seconds) => {
                    policy.max_timeout_seconds = Some(seconds);
                }
                _ => {
                    return Err(format!(
                        "`plugins.maxTimeoutSeconds` must be a whole number from 1 to {MAX_TIMEOUT_SECONDS}"
                    ));
                }
            }
        }
        if let Some(value) = plugins.get("maxOutputBytes") {
            match value.as_u64() {
                Some(bytes) if bytes >= 1 => policy.max_output_bytes = Some(bytes),
                _ => {
                    return Err(
                        "`plugins.maxOutputBytes` must be a whole number of at least 1".into(),
                    );
                }
            }
        }
        if let Some(value) = plugins.get("auditLog") {
            let path = value.as_str().map(PathBuf::from).filter(|path| {
                path.is_absolute() && !value.as_str().is_some_and(|text| text.contains('\0'))
            });
            let Some(path) = path else {
                return Err("`plugins.auditLog` must be an absolute file path".into());
            };
            policy.audit_log = Some(path);
        }
        Ok(policy)
    }

    /// The file the policy was read from; `None` when there is none.
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }

    /// `plugins.enabled`: `false` loads no plugin at all, `--plugin-dir`
    /// included. Default `true`.
    pub fn plugins_enabled(&self) -> bool {
        self.enabled
    }

    /// `plugins.allowPluginDir`: whether `--plugin-dir` may be used.
    /// Default `true`.
    pub fn allows_plugin_dir(&self) -> bool {
        self.allow_plugin_dir
    }

    /// `plugins.allowProjectSettings`: whether the settings file of a
    /// trusted project may enable plugins. Default `true`.
    pub fn allows_project_settings(&self) -> bool {
        self.allow_project_settings
    }

    /// `plugins.maxTimeoutSeconds`: the longest any plugin command may run.
    pub fn max_timeout_seconds(&self) -> Option<u64> {
        self.max_timeout_seconds
    }

    /// `plugins.maxOutputBytes`: the most any plugin command may write to
    /// standard output.
    pub fn max_output_bytes(&self) -> Option<u64> {
        self.max_output_bytes
    }

    /// `plugins.auditLog`: the file that gets one line per plugin run.
    pub fn audit_log(&self) -> Option<&Path> {
        self.audit_log.as_deref()
    }

    /// How many entries `plugins.allowedPlugins` has; `None` when the key
    /// is absent and every plugin that is not blocked is allowed.
    pub fn allowed_count(&self) -> Option<usize> {
        self.allowed.as_ref().map(Vec::len)
    }

    /// The names in `plugins.blockedPlugins`.
    pub fn blocked(&self) -> &[String] {
        &self.blocked
    }

    /// The limits on a plugin's command under this policy: the defaults,
    /// lowered to the policy's caps. A manifest's `timeoutSeconds` counts
    /// only while it is shorter.
    pub fn limits(&self) -> CommandLimits {
        self.cap(CommandLimits::default())
    }

    /// `limits`, with each value lowered to the policy's cap where it is
    /// above it. A cap never raises a value.
    pub fn cap(&self, mut limits: CommandLimits) -> CommandLimits {
        if let Some(seconds) = self.max_timeout_seconds {
            limits.max_timeout = limits.max_timeout.min(Duration::from_secs(seconds));
        }
        if let Some(bytes) = self.max_output_bytes {
            limits.max_stdout_bytes = limits.max_stdout_bytes.min(bytes);
        }
        limits
    }

    /// Whether a plugin of this name may load at all, before its manifest
    /// is read.
    pub fn check_name(&self, name: &str) -> std::result::Result<(), PolicyDenial> {
        if !self.enabled {
            return Err(PolicyDenial::PluginsDisabled);
        }
        if self.blocked.iter().any(|blocked| blocked == name) {
            return Err(PolicyDenial::Blocked);
        }
        match &self.allowed {
            Some(allowed) if !allowed.iter().any(|entry| entry.name == name) => {
                Err(PolicyDenial::NotAllowed)
            }
            _ => Ok(()),
        }
    }

    /// Whether `plugin` may load: [`check_name`](Self::check_name), and
    /// when the allowlist pins the name to a version, a manifest hash or a
    /// folder hash, that this copy has it.
    pub fn check(&self, plugin: &Plugin) -> std::result::Result<(), PolicyDenial> {
        self.admit(plugin).map(|_| ())
    }

    /// [`check`](Self::check), with the folder hash that let the plugin in,
    /// for the check before each run. `None` when no pin of the folder was
    /// needed; the folder is then not read.
    pub(crate) fn admit(
        &self,
        plugin: &Plugin,
    ) -> std::result::Result<Option<String>, PolicyDenial> {
        self.check_name(plugin.name())?;
        let Some(allowed) = &self.allowed else {
            return Ok(None);
        };
        let entries: Vec<&AllowedPlugin> = allowed
            .iter()
            .filter(|entry| entry.name == plugin.name())
            .collect();
        let candidates: Vec<&&AllowedPlugin> = entries
            .iter()
            .filter(|entry| {
                entry
                    .version
                    .as_deref()
                    .is_none_or(|version| plugin.version() == Some(version))
                    && entry
                        .sha256
                        .as_deref()
                        .is_none_or(|sha256| plugin.manifest_sha256() == sha256)
            })
            .collect();
        if candidates.iter().any(|entry| entry.folder_sha256.is_none()) {
            return Ok(None);
        }
        let mut found = format!(
            "version {} with manifest sha256 {}",
            plugin.version().unwrap_or("(none)"),
            plugin.manifest_sha256()
        );
        if !candidates.is_empty() {
            match plugin.folder_sha256() {
                Ok(folder) => {
                    if candidates
                        .iter()
                        .any(|entry| entry.folder_sha256.as_ref() == Some(&folder))
                    {
                        return Ok(Some(folder));
                    }
                    found.push_str(&format!(" and folder sha256 {folder}"));
                }
                Err(error) => found.push_str(&format!(", and {error}")),
            }
        }
        let wanted = entries
            .iter()
            .map(|entry| {
                let mut parts = Vec::new();
                if let Some(version) = &entry.version {
                    parts.push(format!("version {version}"));
                }
                if let Some(sha256) = &entry.sha256 {
                    parts.push(format!("manifest sha256 {sha256}"));
                }
                if let Some(sha256) = &entry.folder_sha256 {
                    parts.push(format!("folder sha256 {sha256}"));
                }
                parts.join(" with ")
            })
            .collect::<Vec<_>>()
            .join(", or ");
        Err(PolicyDenial::PinMismatch(format!(
            "{wanted}; this copy is {found}"
        )))
    }

    /// The sentence that names the policy in a message about `denial`.
    pub(crate) fn explain(&self, denial: &PolicyDenial) -> String {
        match &self.source {
            Some(source) => format!("the managed policy ({}): {denial}", source.display()),
            None => format!("the managed policy: {denial}"),
        }
    }
}

fn boolean(plugins: &Map<String, Value>, key: &str) -> std::result::Result<Option<bool>, String> {
    match plugins.get(key) {
        None => Ok(None),
        Some(Value::Bool(value)) => Ok(Some(*value)),
        Some(_) => Err(format!("`plugins.{key}` must be true or false")),
    }
}

fn list<'a>(
    plugins: &'a Map<String, Value>,
    key: &str,
) -> std::result::Result<Option<&'a Vec<Value>>, String> {
    match plugins.get(key) {
        None => Ok(None),
        Some(Value::Array(entries)) if entries.len() <= MAX_LIST_ENTRIES => Ok(Some(entries)),
        Some(Value::Array(_)) => Err(format!(
            "`plugins.{key}` has more than {MAX_LIST_ENTRIES} entries"
        )),
        Some(_) => Err(format!("`plugins.{key}` must be a list")),
    }
}

fn plugin_name(value: &Value) -> std::result::Result<String, String> {
    match value.as_str() {
        Some(name) if is_valid_name(name) => Ok(name.to_owned()),
        _ => Err("must be a plugin name: lower-case letters, digits and hyphens".into()),
    }
}

fn allowed_plugin(value: &Value) -> std::result::Result<AllowedPlugin, String> {
    let Value::Object(entry) = value else {
        return plugin_name(value)
            .map(|name| AllowedPlugin {
                name,
                version: None,
                sha256: None,
                folder_sha256: None,
            })
            .map_err(|_| {
                "must be a plugin name or an object with `name` and optionally `version`, `sha256` and `folderSha256`"
                    .to_owned()
            });
    };
    if let Some(unknown) = entry
        .keys()
        .find(|key| !["name", "version", "sha256", "folderSha256"].contains(&key.as_str()))
    {
        return Err(format!("has the unknown key `{unknown}`"));
    }
    let name = entry
        .get("name")
        .ok_or_else(|| "has no `name`".to_owned())
        .and_then(|name| plugin_name(name).map_err(|message| format!("`name` {message}")))?;
    let version = match entry.get("version") {
        None => None,
        Some(Value::String(version)) if !version.trim().is_empty() => Some(version.clone()),
        Some(_) => return Err("`version` must be a non-empty string".into()),
    };
    let digest = |key: &str| match entry.get(key) {
        None => Ok(None),
        Some(Value::String(digest))
            if digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Ok(Some(digest.to_ascii_lowercase()))
        }
        Some(_) => Err(format!("`{key}` must be 64 hexadecimal digits")),
    };
    let sha256 = digest("sha256")?;
    let folder_sha256 = digest("folderSha256")?;
    Ok(AllowedPlugin {
        name,
        version,
        sha256,
        folder_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::MANIFEST_PATH;

    fn policy(json: serde_json::Value) -> ManagedPolicy {
        ManagedPolicy::parse(json.to_string().as_bytes()).unwrap()
    }

    fn refusal(json: &str) -> String {
        ManagedPolicy::parse(json.as_bytes()).unwrap_err()
    }

    fn plugin(parent: &Path, name: &str, version: &str) -> Plugin {
        let root = parent.join(format!("{name}-{version}"));
        fs::create_dir_all(root.join(".docsvg-plugin")).unwrap();
        fs::write(
            root.join(MANIFEST_PATH),
            serde_json::json!({
                "name": name, "version": version,
                "formats": [{"id": "f", "name": "F", "extensions": [], "command": "never-run"}]
            })
            .to_string(),
        )
        .unwrap();
        Plugin::load(&root).unwrap()
    }

    #[test]
    fn a_missing_file_restricts_nothing() {
        let directory = tempfile::tempdir().unwrap();
        let policy =
            ManagedPolicy::load(directory.path().join("absent/managed-settings.json")).unwrap();
        assert!(policy.source().is_none());
        assert!(policy.plugins_enabled());
        assert!(policy.allows_plugin_dir() && policy.allows_project_settings());
        assert!(policy.allowed_count().is_none() && policy.blocked().is_empty());
        assert!(policy.audit_log().is_none());
        let limits = policy.limits();
        let defaults = CommandLimits::default();
        assert_eq!(limits.max_timeout, defaults.max_timeout);
        assert_eq!(limits.max_stdout_bytes, defaults.max_stdout_bytes);
        assert!(policy.check_name("anything").is_ok());
        // A file with no `plugins` key, or with keys of a later version
        // beside it, is the same.
        for json in ["{}", r#"{"later": {"x": 1}, "plugins": {}}"#] {
            let policy = ManagedPolicy::parse(json.as_bytes()).unwrap();
            assert!(policy.plugins_enabled() && policy.allowed_count().is_none());
        }
    }

    #[test]
    fn every_key_is_read() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MANAGED_SETTINGS_FILE);
        let digest = "AB".repeat(32);
        fs::write(
            &path,
            serde_json::json!({"plugins": {
                "enabled": true,
                "allowedPlugins": ["acme", {"name": "pinned", "version": "1.2.0", "sha256": digest}],
                "blockedPlugins": ["bad"],
                "allowPluginDir": false,
                "allowProjectSettings": false,
                "maxTimeoutSeconds": 30,
                "maxOutputBytes": 4096,
                "auditLog": directory.path().join("audit.jsonl"),
            }})
            .to_string(),
        )
        .unwrap();
        let policy = ManagedPolicy::load(&path).unwrap();
        assert_eq!(policy.source(), Some(path.as_path()));
        assert!(!policy.allows_plugin_dir() && !policy.allows_project_settings());
        assert_eq!(policy.allowed_count(), Some(2));
        assert_eq!(policy.blocked(), ["bad"]);
        assert_eq!(policy.max_timeout_seconds(), Some(30));
        assert_eq!(policy.max_output_bytes(), Some(4096));
        assert_eq!(
            policy.audit_log(),
            Some(directory.path().join("audit.jsonl").as_path())
        );
        assert_eq!(policy.limits().max_timeout, Duration::from_secs(30));
        assert_eq!(policy.limits().max_stdout_bytes, 4096);
        // The digest is compared in lower case.
        assert_eq!(
            policy.allowed.as_ref().unwrap()[1].sha256.as_deref(),
            Some("ab".repeat(32).as_str())
        );
    }

    #[test]
    fn a_file_that_cannot_be_understood_is_an_error() {
        for (json, expected) in [
            ("{ not json", "not JSON"),
            ("", "not JSON"),
            ("[]", "must hold a JSON object"),
            (r#"{"plugins": true}"#, "`plugins` must be an object"),
            (r#"{"plugins": null}"#, "`plugins` must be an object"),
            // A misspelt restriction is not passed over.
            (
                r#"{"plugins": {"enable": false}}"#,
                "`plugins.enable` is not a key",
            ),
            (
                r#"{"plugins": {"blockedPlugin": ["x"]}}"#,
                "`plugins.blockedPlugin` is not a key",
            ),
            (
                r#"{"plugins": {"enabled": "false"}}"#,
                "`plugins.enabled` must be true or false",
            ),
            (
                r#"{"plugins": {"enabled": null}}"#,
                "`plugins.enabled` must be true or false",
            ),
            (
                r#"{"plugins": {"allowPluginDir": 0}}"#,
                "`plugins.allowPluginDir` must be true or false",
            ),
            (
                r#"{"plugins": {"allowProjectSettings": "no"}}"#,
                "`plugins.allowProjectSettings` must be",
            ),
            (
                r#"{"plugins": {"allowedPlugins": "acme"}}"#,
                "`plugins.allowedPlugins` must be a list",
            ),
            (
                r#"{"plugins": {"allowedPlugins": null}}"#,
                "`plugins.allowedPlugins` must be a list",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [7]}}"#,
                "`plugins.allowedPlugins[0]` must be a plugin name or an object",
            ),
            (
                r#"{"plugins": {"allowedPlugins": ["ok", "Not A Name"]}}"#,
                "`plugins.allowedPlugins[1]`",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [{"version": "1"}]}}"#,
                "has no `name`",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [{"name": "a", "sha": "x"}]}}"#,
                "unknown key `sha`",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [{"name": "a", "sha256": "abc"}]}}"#,
                "`sha256` must be 64 hexadecimal digits",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [{"name": "a", "folderSha256": 1}]}}"#,
                "`folderSha256` must be 64 hexadecimal digits",
            ),
            (
                r#"{"plugins": {"allowedPlugins": [{"name": "a", "version": 2}]}}"#,
                "`version` must be a non-empty string",
            ),
            (
                r#"{"plugins": {"blockedPlugins": [{"name": "a"}]}}"#,
                "`plugins.blockedPlugins[0]` must be a plugin name",
            ),
            (
                r#"{"plugins": {"blockedPlugins": {}}}"#,
                "`plugins.blockedPlugins` must be a list",
            ),
            (
                r#"{"plugins": {"maxTimeoutSeconds": 0}}"#,
                "`plugins.maxTimeoutSeconds` must be",
            ),
            (
                r#"{"plugins": {"maxTimeoutSeconds": 601}}"#,
                "`plugins.maxTimeoutSeconds` must be",
            ),
            (
                r#"{"plugins": {"maxTimeoutSeconds": "30"}}"#,
                "`plugins.maxTimeoutSeconds` must be",
            ),
            (
                r#"{"plugins": {"maxTimeoutSeconds": 1.5}}"#,
                "`plugins.maxTimeoutSeconds` must be",
            ),
            (
                r#"{"plugins": {"maxOutputBytes": 0}}"#,
                "`plugins.maxOutputBytes` must be",
            ),
            (
                r#"{"plugins": {"maxOutputBytes": -1}}"#,
                "`plugins.maxOutputBytes` must be",
            ),
            (
                r#"{"plugins": {"auditLog": "relative/audit.jsonl"}}"#,
                "`plugins.auditLog` must be an absolute",
            ),
            (
                r#"{"plugins": {"auditLog": true}}"#,
                "`plugins.auditLog` must be an absolute",
            ),
        ] {
            let message = refusal(json);
            assert!(message.contains(expected), "{json}: {message}");
        }

        // Through `load`, the error names the file and says what follows.
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MANAGED_SETTINGS_FILE);
        fs::write(&path, "{ not json").unwrap();
        let error = ManagedPolicy::load(&path).unwrap_err().to_string();
        assert!(
            error.contains("managed settings file") && error.contains("no format plugin is loaded"),
            "{error}"
        );
        assert!(error.contains(path.to_str().unwrap()), "{error}");
        // Something that is there but is not a file is not "no policy".
        let error = ManagedPolicy::load(directory.path())
            .unwrap_err()
            .to_string();
        assert!(error.contains("it is not a file"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_read_is_an_error_not_an_empty_policy() {
        use std::os::unix::fs::PermissionsExt;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(MANAGED_SETTINGS_FILE);
        fs::write(&path, r#"{"plugins": {"enabled": false}}"#).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
        if fs::read(&path).is_ok() {
            // Running as root: the permission bits do not apply.
            return;
        }
        let error = ManagedPolicy::load(&path).unwrap_err().to_string();
        assert!(error.contains("managed settings file"), "{error}");
    }

    #[test]
    fn disabled_blocked_and_allowlist_decide_by_name() {
        let off =
            policy(serde_json::json!({"plugins": {"enabled": false, "allowedPlugins": ["acme"]}}));
        assert_eq!(off.check_name("acme"), Err(PolicyDenial::PluginsDisabled));

        let lists = policy(serde_json::json!({"plugins": {
            "allowedPlugins": ["acme", "both"], "blockedPlugins": ["both", "bad"]
        }}));
        assert_eq!(lists.check_name("acme"), Ok(()));
        assert_eq!(lists.check_name("other"), Err(PolicyDenial::NotAllowed));
        assert_eq!(lists.check_name("bad"), Err(PolicyDenial::Blocked));
        // Blocking wins over allowing.
        assert_eq!(lists.check_name("both"), Err(PolicyDenial::Blocked));

        // An empty allowlist allows nothing; no allowlist allows what is
        // not blocked.
        let none = policy(serde_json::json!({"plugins": {"allowedPlugins": []}}));
        assert_eq!(none.check_name("acme"), Err(PolicyDenial::NotAllowed));
        let blocked_only = policy(serde_json::json!({"plugins": {"blockedPlugins": ["bad"]}}));
        assert_eq!(blocked_only.check_name("acme"), Ok(()));
    }

    #[test]
    fn a_pinned_entry_allows_only_the_copy_it_names() {
        let directory = tempfile::tempdir().unwrap();
        let first = plugin(directory.path(), "acme", "1.0.0");
        let second = plugin(directory.path(), "acme", "1.1.0");
        assert_ne!(first.manifest_sha256(), second.manifest_sha256());
        assert_eq!(first.manifest_sha256().len(), 64);

        let by_version = policy(serde_json::json!({"plugins": {
            "allowedPlugins": [{"name": "acme", "version": "1.0.0"}]
        }}));
        assert_eq!(by_version.check(&first), Ok(()));
        let denial = by_version.check(&second).unwrap_err();
        assert_eq!(denial.code(), "managed-pin-mismatch");
        assert!(denial.to_string().contains("version 1.0.0"), "{denial}");
        assert!(
            denial.to_string().contains("this copy is version 1.1.0"),
            "{denial}"
        );

        let by_hash = policy(serde_json::json!({"plugins": {
            "allowedPlugins": [{"name": "acme", "sha256": first.manifest_sha256().to_uppercase()}]
        }}));
        assert_eq!(by_hash.check(&first), Ok(()));
        assert_eq!(
            by_hash.check(&second).unwrap_err().code(),
            "managed-pin-mismatch"
        );

        // Both pins of one entry must hold; several entries are alternatives.
        let both = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "version": "1.0.0", "sha256": second.manifest_sha256()},
        ]}}));
        assert!(both.check(&first).is_err() && both.check(&second).is_err());
        let either = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "version": "1.0.0"},
            {"name": "acme", "sha256": second.manifest_sha256()},
        ]}}));
        assert!(either.check(&first).is_ok() && either.check(&second).is_ok());

        // A changed manifest no longer has the pinned hash, even when it
        // claims the same version.
        fs::write(
            first.root().join(MANIFEST_PATH),
            serde_json::json!({
                "name": "acme", "version": "1.0.0",
                "formats": [{"id": "f", "name": "F", "extensions": [], "command": "something-else"}]
            })
            .to_string(),
        )
        .unwrap();
        let changed = Plugin::load(first.root()).unwrap();
        assert_eq!(by_version.check(&changed), Ok(()));
        assert_eq!(
            by_hash.check(&changed).unwrap_err().code(),
            "managed-pin-mismatch"
        );
    }

    #[test]
    fn a_folder_pin_covers_every_file_of_the_plugin() {
        let directory = tempfile::tempdir().unwrap();
        let acme = plugin(directory.path(), "acme", "1.0.0");
        let script = acme.root().join("read.py");
        fs::write(&script, "good").unwrap();
        let folder = acme.folder_sha256().unwrap();
        let pinned = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "folderSha256": folder.to_uppercase()}
        ]}}));
        assert_eq!(pinned.admit(&acme), Ok(Some(folder.clone())));
        let manifest_only = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "sha256": acme.manifest_sha256()}
        ]}}));

        // The same manifest beside another script.
        fs::write(&script, "evil").unwrap();
        assert_eq!(manifest_only.admit(&acme), Ok(None));
        let denial = pinned.check(&acme).unwrap_err();
        assert_eq!(denial.code(), "managed-pin-mismatch");
        assert!(
            denial
                .to_string()
                .contains(&format!("folder sha256 {folder}; this copy")),
            "{denial}"
        );

        // Entries are alternatives, and every pin of one must hold.
        let either = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "folderSha256": folder}, {"name": "acme", "version": "1.0.0"}
        ]}}));
        assert_eq!(either.admit(&acme), Ok(None));
        fs::write(&script, "good").unwrap();
        let both = policy(serde_json::json!({"plugins": {"allowedPlugins": [
            {"name": "acme", "version": "2.0.0", "folderSha256": folder}
        ]}}));
        assert!(both.check(&acme).is_err());
        assert!(pinned.check(&acme).is_ok());

        // A manifest put in place after another one was read does not lend
        // that one its folder hash.
        let manifest = acme.root().join(MANIFEST_PATH);
        let original = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, original.replace("never-run", "evil-run")).unwrap();
        let evil = Plugin::load(acme.root()).unwrap();
        fs::write(&manifest, original).unwrap();
        let denial = pinned.check(&evil).unwrap_err().to_string();
        assert!(denial.contains("changed after it was read"), "{denial}");
    }

    #[test]
    fn caps_lower_limits_and_never_raise_them() {
        let capped = policy(
            serde_json::json!({"plugins": {"maxTimeoutSeconds": 5, "maxOutputBytes": 1000}}),
        );
        let limits = capped.cap(CommandLimits {
            max_stdout_bytes: 64 * 1024 * 1024,
            max_timeout: Duration::from_secs(600),
        });
        assert_eq!(
            (limits.max_timeout, limits.max_stdout_bytes),
            (Duration::from_secs(5), 1000)
        );
        let already_lower = capped.cap(CommandLimits {
            max_stdout_bytes: 10,
            max_timeout: Duration::from_secs(1),
        });
        assert_eq!(
            (already_lower.max_timeout, already_lower.max_stdout_bytes),
            (Duration::from_secs(1), 10)
        );
        // A cap above the built-in limit does not raise it.
        let generous = policy(serde_json::json!({"plugins": {"maxOutputBytes": u64::MAX}}));
        assert_eq!(
            generous.limits().max_stdout_bytes,
            CommandLimits::default().max_stdout_bytes
        );
    }

    #[test]
    fn the_windows_path_prefers_the_fixed_folder() {
        let fixed = Path::new(r"C:\ProgramData")
            .join("docsvg")
            .join(MANAGED_SETTINGS_FILE);
        // A changed variable cannot hide a policy in the fixed folder.
        assert_eq!(
            windows_path(Some(PathBuf::from("/tmp/elsewhere")), |_| true),
            fixed
        );
        assert_eq!(windows_path(None, |_| false), fixed);
        if cfg!(unix) {
            assert_eq!(
                windows_path(Some(PathBuf::from("/data/ProgramData")), |_| false),
                Path::new("/data/ProgramData/docsvg").join(MANAGED_SETTINGS_FILE)
            );
            // A relative value is not a system folder.
            assert_eq!(
                windows_path(Some(PathBuf::from("relative")), |_| false),
                fixed
            );
        }
    }

    #[test]
    fn the_path_of_this_machine_is_the_system_one() {
        // Tests are debug builds, where the variable is honoured; without
        // it the path is the system folder.
        if std::env::var_os(MANAGED_SETTINGS_VARIABLE).is_some() {
            return;
        }
        let path = managed_settings_path();
        assert!(
            path.ends_with(Path::new("docsvg").join(MANAGED_SETTINGS_FILE)),
            "{path:?}"
        );
        if cfg!(target_os = "linux") {
            assert_eq!(path, Path::new("/etc/docsvg/managed-settings.json"));
        }
    }
}
