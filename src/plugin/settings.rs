//! Which plugins the user asked for: `--plugin-dir` folders and the
//! plugins enabled by name in a settings file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::manifest::{MANIFEST_PATH, Plugin, plugins_in};
use super::policy::{ManagedPolicy, PolicyDenial, managed_settings_path};
use super::{is_valid_id, read_limited_file};
use crate::error::{Error, Result};

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;
const SETTINGS_FILE: &str = "settings.json";
/// The folder of a project that holds its `settings.json` and `plugins/`.
const PROJECT_FOLDER: &str = ".docsvg";

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsFile {
    #[serde(default)]
    enabled_plugins: BTreeMap<String, bool>,
    /// Read from the user's file only.
    #[serde(default)]
    trusted_projects: Vec<PathBuf>,
}

fn read_settings(path: &Path) -> Result<Option<SettingsFile>> {
    if !path.is_file() {
        return Ok(None);
    }
    let invalid = |message: String| {
        Error::InvalidInput(format!("settings file {}: {message}", path.display()))
    };
    let bytes = read_limited_file(path, MAX_SETTINGS_BYTES, "settings file")
        .map_err(|error| invalid(error.to_string()))?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|error| invalid(error.to_string()))
}

/// The user's settings folder: `DOCSVG_CONFIG_DIR`, else
/// `$XDG_CONFIG_HOME/docsvg`, else `~/.config/docsvg` (`%APPDATA%\docsvg`
/// on Windows). `None` when none of the variables is set.
pub fn default_config_dir() -> Option<PathBuf> {
    let variable = |name: &str| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    if let Some(directory) = variable("DOCSVG_CONFIG_DIR") {
        return Some(directory);
    }
    if let Some(directory) = variable("XDG_CONFIG_HOME") {
        return Some(directory.join("docsvg"));
    }
    if cfg!(windows) {
        return variable("APPDATA").map(|directory| directory.join("docsvg"));
    }
    variable("HOME").map(|directory| directory.join(".config").join("docsvg"))
}

/// Where [`load_plugins`] looks.
#[derive(Clone, Debug, Default)]
pub struct PluginSources {
    /// `--plugin-dir` folders: a plugin, or a folder of plugins. Every
    /// plugin found is loaded.
    pub plugin_dirs: Vec<PathBuf>,
    /// The user's settings folder, holding `settings.json` and
    /// `plugins/<name>/`.
    pub config_dir: Option<PathBuf>,
    /// The project folder, holding `.docsvg/settings.json` and
    /// `.docsvg/plugins/<name>/`. It is read only when the user's settings
    /// list it under `trustedProjects`.
    pub project_dir: Option<PathBuf>,
    /// The managed settings file, whose policy wins over everything above.
    /// `None` applies no policy; a path whose file does not exist is the
    /// same; a file that cannot be read in full loads no plugin.
    pub managed_settings: Option<PathBuf>,
}

impl PluginSources {
    /// The given `--plugin-dir` folders, the user's settings folder
    /// ([`default_config_dir`]), the current directory as the project and
    /// the managed settings file of this machine
    /// ([`managed_settings_path`]).
    pub fn from_environment(plugin_dirs: Vec<PathBuf>) -> Self {
        Self {
            plugin_dirs,
            config_dir: default_config_dir(),
            project_dir: std::env::current_dir().ok(),
            managed_settings: Some(managed_settings_path()),
        }
    }
}

/// What [`load_plugins`] found.
#[derive(Clone, Debug, Default)]
pub struct LoadedPlugins {
    /// The plugins to register: those of `--plugin-dir` in the order given,
    /// then those enabled by name, in name order.
    pub plugins: Vec<Plugin>,
    /// What was skipped and why, for the user to read.
    pub notes: Vec<String>,
    /// The managed policy the plugins were chosen under. Register them
    /// with its [`limits`](ManagedPolicy::limits) and its audit log.
    pub policy: ManagedPolicy,
}

/// One plugin [`survey_plugins`] came across, and whether it loads.
#[derive(Clone, Debug)]
pub struct PluginStatus {
    /// The plugin's name; for a `--plugin-dir` folder that could not be
    /// read, the folder.
    pub name: String,
    /// Who asked for it: `plugin-dir`, `user` or `project`.
    pub origin: &'static str,
    /// The plugin folder.
    pub root: Option<PathBuf>,
    /// The plugin, when its manifest could be read.
    pub plugin: Option<Plugin>,
    /// Whether a conversion would load it.
    pub enabled: bool,
    /// A stable word for why: `plugin-dir`, `user-settings` or
    /// `project-settings` for a plugin that loads; otherwise `not-enabled`,
    /// `disabled-in-user-settings`, `disabled-in-project-settings`,
    /// `untrusted-project`, `replaced-by-plugin-dir`, `invalid-name`,
    /// `missing`, `invalid-manifest`, `name-mismatch`,
    /// `managed-policy-invalid` or the [`code`](PolicyDenial::code) of a
    /// managed policy's refusal.
    pub reason: &'static str,
    /// The same as a sentence.
    pub detail: String,
}

/// Every plugin the sources name or hold, with the decision on each.
#[derive(Debug)]
pub struct PluginSurvey {
    /// The managed policy in force; the unrestricted one when there is no
    /// managed settings file or it could not be read.
    pub policy: ManagedPolicy,
    /// Why the managed settings file could not be read. While this is set,
    /// no plugin loads.
    pub policy_error: Option<String>,
    /// The plugins of `--plugin-dir` in the order given, then the others
    /// by name.
    pub statuses: Vec<PluginStatus>,
    /// What was skipped and why, for the user to read.
    pub notes: Vec<String>,
    /// The first thing that keeps a conversion from going on.
    failure: Option<Error>,
}

/// Reads the manifests of the plugins the user asked for. Nothing is run.
///
/// A plugin is loaded when it is in a `--plugin-dir` folder, or when a
/// settings file sets `enabledPlugins.<name>` to `true` and
/// `plugins/<name>/` beside that file holds it. The user's file wins over
/// the project's for the same name, and a `--plugin-dir` plugin replaces
/// an enabled one of the same name. The project's file is read only when
/// the user's file lists the project under `trustedProjects`; otherwise a
/// note says that it was skipped. A plugin that is only present in a
/// `plugins/` folder is not loaded.
///
/// The managed policy ([`PluginSources::managed_settings`]) is applied
/// last and wins: a plugin a settings file enabled and the policy refuses
/// is left out with a note, and a `--plugin-dir` the policy refuses is an
/// error. When the managed settings file exists and cannot be read in
/// full, asking for any plugin is an error.
pub fn load_plugins(sources: &PluginSources) -> Result<LoadedPlugins> {
    let survey = survey(sources, false)?;
    if let Some(failure) = survey.failure {
        return Err(failure);
    }
    Ok(LoadedPlugins {
        plugins: survey
            .statuses
            .into_iter()
            .filter(|status| status.enabled)
            .filter_map(|status| status.plugin)
            .collect(),
        notes: survey.notes,
        policy: survey.policy,
    })
}

/// What [`load_plugins`] would decide, plugin by plugin, with the plugins
/// it would leave out: those a `plugins/` folder holds and nothing
/// enables, those switched off, and those the managed policy refuses.
/// Nothing is run. A settings file that cannot be read is an error, as it
/// is for a conversion.
pub fn survey_plugins(sources: &PluginSources) -> Result<PluginSurvey> {
    survey(sources, true)
}

struct Requested {
    on: bool,
    /// The folder whose `plugins/` holds the plugin.
    folder: PathBuf,
    /// The settings file that named it.
    file: PathBuf,
    origin: &'static str,
}

fn survey(sources: &PluginSources, with_idle: bool) -> Result<PluginSurvey> {
    let (policy, policy_error) = match &sources.managed_settings {
        Some(path) => match ManagedPolicy::load(path) {
            Ok(policy) => (policy, None),
            Err(error) => (ManagedPolicy::default(), Some(error)),
        },
        None => (ManagedPolicy::default(), None),
    };
    let mut survey = PluginSurvey {
        policy_error: policy_error.as_ref().map(ToString::to_string),
        policy,
        statuses: Vec::new(),
        notes: Vec::new(),
        failure: None,
    };
    let policy = survey.policy.clone();
    let mut policy_failure = policy_error;
    // The error of the unreadable policy, once; later uses repeat its text.
    let mut policy_invalid = |text: &str| {
        policy_failure
            .take()
            .unwrap_or_else(|| Error::InvalidInput(text.to_owned()))
    };

    // What stops every `--plugin-dir` plugin, whatever its name.
    let dir_gate: Option<(&'static str, String)> = if let Some(text) = &survey.policy_error {
        Some(("managed-policy-invalid", text.clone()))
    } else if !policy.plugins_enabled() {
        let denial = PolicyDenial::PluginsDisabled;
        Some((denial.code(), policy.explain(&denial)))
    } else if !policy.allows_plugin_dir() {
        let denial = PolicyDenial::PluginDirNotAllowed;
        Some((denial.code(), policy.explain(&denial)))
    } else {
        None
    };
    for directory in &sources.plugin_dirs {
        let refused = |code: &'static str, detail: &str| {
            let error = Error::InvalidInput(format!(
                "--plugin-dir {} is refused by {detail}",
                directory.display()
            ));
            (code, error)
        };
        let found = match (plugins_in(directory), &dir_gate) {
            (Ok(found), _) => found,
            (Err(error), None) => return Err(error),
            (Err(_), Some((code, detail))) => {
                let (code, error) = refused(code, detail);
                survey.statuses.push(PluginStatus {
                    name: directory.display().to_string(),
                    origin: "plugin-dir",
                    root: Some(directory.clone()),
                    plugin: None,
                    enabled: false,
                    reason: code,
                    detail: error.to_string(),
                });
                let failure = if code == "managed-policy-invalid" {
                    policy_invalid(detail)
                } else {
                    error
                };
                survey.failure.get_or_insert(failure);
                continue;
            }
        };
        for mut plugin in found {
            if dir_gate.is_none()
                && let Some(other) = survey
                    .statuses
                    .iter()
                    .find(|known| known.name == plugin.name())
            {
                return Err(Error::InvalidInput(format!(
                    "plugin `{}` was given twice with --plugin-dir: {} and {}",
                    plugin.name(),
                    other.root.as_deref().unwrap_or(Path::new("?")).display(),
                    plugin.root().display()
                )));
            }
            let gate = match &dir_gate {
                Some((code, detail)) => Some((*code, detail.clone())),
                None => match policy.admit(&plugin) {
                    Ok(folder) => {
                        plugin.pin_folder(folder);
                        None
                    }
                    Err(denial) => Some((denial.code(), policy.explain(&denial))),
                },
            };
            let (enabled, reason, detail) = match gate {
                None => (
                    true,
                    "plugin-dir",
                    format!(
                        "loaded for this run by --plugin-dir {}",
                        directory.display()
                    ),
                ),
                Some((code, detail)) => {
                    let (code, error) = refused(code, &detail);
                    let text = error.to_string();
                    let failure = if code == "managed-policy-invalid" {
                        policy_invalid(&detail)
                    } else {
                        error
                    };
                    survey.failure.get_or_insert(failure);
                    (false, code, text)
                }
            };
            survey.statuses.push(PluginStatus {
                name: plugin.name().to_owned(),
                origin: "plugin-dir",
                root: Some(plugin.root().to_path_buf()),
                plugin: Some(plugin),
                enabled,
                reason,
                detail,
            });
        }
    }
    let from_plugin_dir = survey.statuses.len();

    let user_file = sources
        .config_dir
        .as_ref()
        .map(|directory| directory.join(SETTINGS_FILE));
    let user = match &user_file {
        Some(path) => read_settings(path)?,
        None => None,
    }
    .unwrap_or_default();

    let mut requested: BTreeMap<String, Requested> = BTreeMap::new();
    // Plugins a project's file enables that the file may not enable.
    let mut set_aside: Vec<(String, PathBuf, &'static str, String)> = Vec::new();
    if let Some(project) = &sources.project_dir {
        let project_folder = project.join(PROJECT_FOLDER);
        let project_file = project_folder.join(SETTINGS_FILE);
        let canonical_project = fs::canonicalize(project).ok();
        let trusted = canonical_project.is_some()
            && user
                .trusted_projects
                .iter()
                .any(|listed| fs::canonicalize(listed).ok() == canonical_project);
        let allowed = survey.policy_error.is_some() || policy.allows_project_settings();
        if trusted && allowed {
            if let Some(settings) = read_settings(&project_file)? {
                for (name, on) in settings.enabled_plugins {
                    requested.insert(
                        name,
                        Requested {
                            on,
                            folder: project_folder.clone(),
                            file: project_file.clone(),
                            origin: "project",
                        },
                    );
                }
            }
        } else if let Ok(Some(settings)) = read_settings(&project_file) {
            // The file of a project that is not trusted decides nothing,
            // not even whether the run fails: one that cannot be read is
            // passed over like one that enables nothing. The same goes for
            // a project whose settings the managed policy does not read.
            if settings.enabled_plugins.values().any(|on| *on) {
                let (code, detail) = if trusted {
                    let denial = PolicyDenial::ProjectSettingsNotAllowed;
                    (
                        denial.code(),
                        format!(
                            "skipped the plugins enabled in {}: {}",
                            project_file.display(),
                            policy.explain(&denial)
                        ),
                    )
                } else {
                    (
                        "untrusted-project",
                        format!(
                            "skipped the plugins enabled in {}: the project is not trusted; to trust it, add its folder to \"trustedProjects\" in {}",
                            project_file.display(),
                            user_file.as_ref().map_or_else(
                                || "your docsvg settings file (set DOCSVG_CONFIG_DIR)".to_owned(),
                                |path| path.display().to_string()
                            )
                        ),
                    )
                };
                survey.notes.push(detail.clone());
                for (name, on) in settings.enabled_plugins {
                    if on {
                        set_aside.push((name, project_folder.clone(), code, detail.clone()));
                    }
                }
            }
        }
    }
    if let (Some(directory), Some(file)) = (&sources.config_dir, &user_file) {
        for (name, on) in user.enabled_plugins {
            requested.insert(
                name,
                Requested {
                    on,
                    folder: directory.clone(),
                    file: file.clone(),
                    origin: "user",
                },
            );
        }
    }
    for (name, folder, code, detail) in set_aside {
        // Only a survey shows them; a conversion does not open what an
        // untrusted project put in its folder.
        if !with_idle || requested.contains_key(&name) {
            continue;
        }
        // The name is the project's word; it is shown, never used as a path.
        let root =
            (is_valid_id(&name) && !name.contains(':')).then(|| folder.join("plugins").join(&name));
        survey.statuses.push(PluginStatus {
            plugin: root.as_ref().and_then(|root| Plugin::load(root).ok()),
            name,
            origin: "project",
            root,
            enabled: false,
            reason: code,
            detail,
        });
    }

    for (name, request) in requested {
        let Requested {
            on,
            folder,
            file,
            origin,
        } = request;
        let valid_name = is_valid_id(&name) && !name.contains(':');
        // The name becomes a folder name, so it must not be a path.
        let root = valid_name.then(|| folder.join("plugins").join(&name));
        let mut status = PluginStatus {
            name: name.clone(),
            origin,
            root: root.clone(),
            plugin: None,
            enabled: false,
            reason: "",
            detail: String::new(),
        };
        let mut fail = |status: &mut PluginStatus, reason: &'static str, error: Error| {
            status.reason = reason;
            status.detail = error.to_string();
            survey.failure.get_or_insert(error);
        };
        if !on {
            status.reason = if origin == "user" {
                "disabled-in-user-settings"
            } else {
                "disabled-in-project-settings"
            };
            status.detail = format!("switched off in {}", file.display());
            if with_idle {
                status.plugin = root.as_ref().and_then(|root| Plugin::load(root).ok());
                survey.statuses.push(status);
            }
            continue;
        }
        if survey.statuses[..from_plugin_dir]
            .iter()
            .any(|known| known.plugin.is_some() && known.name == name)
        {
            status.reason = "replaced-by-plugin-dir";
            status.detail = format!(
                "enabled in {}, but the plugin of the same name from --plugin-dir is used",
                file.display()
            );
            if with_idle {
                survey.statuses.push(status);
            }
            continue;
        }
        if let Some(text) = &survey.policy_error {
            status.reason = "managed-policy-invalid";
            status.detail = text.clone();
            survey.failure.get_or_insert(policy_invalid(text));
            survey.statuses.push(status);
            continue;
        }
        let Some(root) = root else {
            fail(
                &mut status,
                "invalid-name",
                Error::InvalidInput(format!(
                    "settings file {}: {name:?} is not a plugin name",
                    file.display()
                )),
            );
            survey.statuses.push(status);
            continue;
        };
        let refuse = |status: &mut PluginStatus, notes: &mut Vec<String>, denial: PolicyDenial| {
            status.reason = denial.code();
            status.detail = format!(
                "plugin `{name}`, enabled in {}, is not loaded because of {}",
                file.display(),
                policy.explain(&denial)
            );
            notes.push(status.detail.clone());
        };
        // Decided by name first: a plugin the policy refuses outright is
        // not even opened.
        if let Err(denial) = policy.check_name(&name) {
            refuse(&mut status, &mut survey.notes, denial);
            status.plugin = with_idle.then(|| Plugin::load(&root).ok()).flatten();
            survey.statuses.push(status);
            continue;
        }
        if !root.join(MANIFEST_PATH).is_file() {
            fail(
                &mut status,
                "missing",
                Error::InvalidInput(format!(
                    "plugin `{name}` is enabled in {} but {} has no {MANIFEST_PATH}",
                    file.display(),
                    root.display()
                )),
            );
            survey.statuses.push(status);
            continue;
        }
        let mut plugin = match Plugin::load(&root) {
            Ok(plugin) => plugin,
            Err(error) => {
                fail(&mut status, "invalid-manifest", error);
                survey.statuses.push(status);
                continue;
            }
        };
        if plugin.name() != name {
            fail(
                &mut status,
                "name-mismatch",
                Error::InvalidInput(format!(
                    "the plugin in {} is named `{}` in its manifest, not `{name}`",
                    root.display(),
                    plugin.name()
                )),
            );
            survey.statuses.push(status);
            continue;
        }
        match policy.admit(&plugin) {
            Ok(folder) => {
                plugin.pin_folder(folder);
                status.enabled = true;
                status.reason = if origin == "user" {
                    "user-settings"
                } else {
                    "project-settings"
                };
                status.detail = format!("enabled in {}", file.display());
            }
            Err(denial) => refuse(&mut status, &mut survey.notes, denial),
        }
        status.plugin = Some(plugin);
        survey.statuses.push(status);
    }

    if with_idle {
        let folders = [
            (sources.config_dir.clone(), "user"),
            (
                sources
                    .project_dir
                    .as_ref()
                    .map(|project| project.join(PROJECT_FOLDER)),
                "project",
            ),
        ];
        for (folder, origin) in folders {
            let Some(folder) = folder else { continue };
            let Ok(entries) = fs::read_dir(folder.join("plugins")) else {
                continue;
            };
            let mut roots: Vec<PathBuf> = entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path())
                .filter(|path| path.join(MANIFEST_PATH).is_file())
                .collect();
            roots.sort();
            for root in roots {
                let Some(name) = root.file_name().and_then(|name| name.to_str()) else {
                    continue;
                };
                if survey.statuses[from_plugin_dir..]
                    .iter()
                    .any(|known| known.name == name && known.origin == origin)
                {
                    continue;
                }
                survey.statuses.push(PluginStatus {
                    name: name.to_owned(),
                    origin,
                    plugin: Plugin::load(&root).ok(),
                    enabled: false,
                    reason: "not-enabled",
                    detail: format!(
                        "present in {} but no settings file enables it",
                        root.display()
                    ),
                    root: Some(root),
                });
            }
        }
    }
    Ok(survey)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A plugin folder `parent/name` whose manifest is named
    /// `manifest_name`. Its command is never run here.
    fn plugin_folder(parent: &Path, name: &str, manifest_name: &str) -> PathBuf {
        let root = parent.join(name);
        fs::create_dir_all(root.join(".docsvg-plugin")).unwrap();
        fs::write(
            root.join(MANIFEST_PATH),
            serde_json::json!({
                "name": manifest_name,
                "formats": [{
                    "id": "plan", "name": "PLAN", "extensions": [format!("{manifest_name}x")],
                    "command": "docsvg-test-never-run"
                }]
            })
            .to_string(),
        )
        .unwrap();
        root
    }

    fn write_settings(folder: &Path, settings: serde_json::Value) {
        fs::create_dir_all(folder).unwrap();
        fs::write(folder.join(SETTINGS_FILE), settings.to_string()).unwrap();
    }

    fn names(loaded: &LoadedPlugins) -> Vec<&str> {
        loaded.plugins.iter().map(Plugin::name).collect()
    }

    struct Layout {
        _directory: tempfile::TempDir,
        config: PathBuf,
        project: PathBuf,
        elsewhere: PathBuf,
        /// The managed settings file, once a test wrote one.
        managed: Option<PathBuf>,
    }

    impl Layout {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let config = directory.path().join("config");
            let project = directory.path().join("project");
            let elsewhere = directory.path().join("elsewhere");
            for folder in [&config, &project, &elsewhere] {
                fs::create_dir_all(folder).unwrap();
            }
            Self {
                _directory: directory,
                config,
                project,
                elsewhere,
                managed: None,
            }
        }

        /// Writes the managed settings file with `plugins` as its policy.
        fn manage(&mut self, plugins: serde_json::Value) {
            let path = self._directory.path().join("managed-settings.json");
            fs::write(&path, serde_json::json!({ "plugins": plugins }).to_string()).unwrap();
            self.managed = Some(path);
        }

        fn sources(&self, plugin_dirs: &[&Path]) -> PluginSources {
            PluginSources {
                plugin_dirs: plugin_dirs.iter().map(|path| path.to_path_buf()).collect(),
                config_dir: Some(self.config.clone()),
                project_dir: Some(self.project.clone()),
                managed_settings: self.managed.clone(),
            }
        }
    }

    #[test]
    fn nothing_is_loaded_without_a_flag_or_a_setting() {
        let layout = Layout::new();
        // Present in both `plugins/` folders, enabled nowhere.
        plugin_folder(&layout.config.join("plugins"), "user-plugin", "user-plugin");
        plugin_folder(
            &layout.project.join(".docsvg/plugins"),
            "project-plugin",
            "project-plugin",
        );
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty());
        assert!(loaded.notes.is_empty());

        // Explicitly disabled is the same.
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"user-plugin": false}}),
        );
        assert!(
            load_plugins(&layout.sources(&[]))
                .unwrap()
                .plugins
                .is_empty()
        );
        // No folders at all is fine too.
        assert!(
            load_plugins(&PluginSources::default())
                .unwrap()
                .plugins
                .is_empty()
        );
    }

    #[test]
    fn plugin_dir_and_user_settings_load_plugins() {
        let layout = Layout::new();
        plugin_folder(&layout.config.join("plugins"), "zeta", "zeta");
        plugin_folder(&layout.config.join("plugins"), "alpha", "alpha");
        plugin_folder(&layout.config.join("plugins"), "off", "off");
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"zeta": true, "alpha": true, "off": false}, "later": 1}),
        );
        let inline = plugin_folder(&layout.elsewhere, "inline", "inline");
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "alpha", "zeta"]);
        assert!(loaded.notes.is_empty());
    }

    #[test]
    fn a_plugin_dir_plugin_replaces_an_enabled_one_of_the_same_name() {
        let layout = Layout::new();
        plugin_folder(&layout.config.join("plugins"), "acme", "acme");
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"acme": true}}),
        );
        let development = plugin_folder(&layout.elsewhere, "acme-dev", "acme");
        let loaded = load_plugins(&layout.sources(&[&development])).unwrap();
        assert_eq!(names(&loaded), ["acme"]);
        assert_eq!(
            loaded.plugins[0].root(),
            fs::canonicalize(&development).unwrap()
        );

        let again = plugin_folder(&layout.elsewhere, "acme-again", "acme");
        let error = load_plugins(&layout.sources(&[&development, &again]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("given twice"), "{error}");
    }

    #[test]
    fn project_settings_count_only_for_a_trusted_project() {
        let layout = Layout::new();
        plugin_folder(&layout.project.join(".docsvg/plugins"), "site", "site");
        write_settings(
            &layout.project.join(".docsvg"),
            serde_json::json!({
                "enabledPlugins": {"site": true},
                // A project cannot declare itself trusted.
                "trustedProjects": [layout.project]
            }),
        );
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty());
        assert_eq!(loaded.notes.len(), 1);
        assert!(
            loaded.notes[0].contains("not trusted"),
            "{:?}",
            loaded.notes
        );
        assert!(loaded.notes[0].contains("trustedProjects"));

        // Trusting another folder changes nothing.
        write_settings(
            &layout.config,
            serde_json::json!({"trustedProjects": [layout.elsewhere]}),
        );
        assert!(
            load_plugins(&layout.sources(&[]))
                .unwrap()
                .plugins
                .is_empty()
        );

        write_settings(
            &layout.config,
            serde_json::json!({"trustedProjects": [layout.project]}),
        );
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(names(&loaded), ["site"]);
        assert!(loaded.notes.is_empty());

        // The user's file wins for the same name.
        write_settings(
            &layout.config,
            serde_json::json!({
                "trustedProjects": [layout.project],
                "enabledPlugins": {"site": false}
            }),
        );
        assert!(
            load_plugins(&layout.sources(&[]))
                .unwrap()
                .plugins
                .is_empty()
        );
    }

    #[test]
    fn a_project_file_that_enables_nothing_leaves_no_note() {
        let layout = Layout::new();
        write_settings(
            &layout.project.join(".docsvg"),
            serde_json::json!({"enabledPlugins": {"site": false}}),
        );
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty() && loaded.notes.is_empty());
    }

    #[test]
    fn a_broken_file_of_an_untrusted_project_does_not_fail_the_run() {
        let layout = Layout::new();
        fs::create_dir_all(layout.project.join(".docsvg")).unwrap();
        fs::write(
            layout.project.join(".docsvg").join(SETTINGS_FILE),
            "{ not json",
        )
        .unwrap();
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty() && loaded.notes.is_empty());

        // Once the project is trusted, its broken file is an error.
        write_settings(
            &layout.config,
            serde_json::json!({"trustedProjects": [layout.project]}),
        );
        let error = load_plugins(&layout.sources(&[])).unwrap_err().to_string();
        assert!(error.contains("settings file"), "{error}");
    }

    #[test]
    fn a_setting_that_cannot_be_honoured_is_an_error() {
        let layout = Layout::new();
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"absent": true}}),
        );
        let error = load_plugins(&layout.sources(&[])).unwrap_err().to_string();
        assert!(
            error.contains("`absent` is enabled") && error.contains("has no"),
            "{error}"
        );

        plugin_folder(&layout.config.join("plugins"), "renamed", "other-name");
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"renamed": true}}),
        );
        let error = load_plugins(&layout.sources(&[])).unwrap_err().to_string();
        assert!(error.contains("is named `other-name`"), "{error}");

        // A name is never used as a path.
        plugin_folder(&layout.elsewhere, "escape", "escape");
        for name in ["../../elsewhere/escape", "/tmp/x", "a:b", "Upper"] {
            write_settings(
                &layout.config,
                serde_json::json!({"enabledPlugins": {name: true}}),
            );
            let error = load_plugins(&layout.sources(&[])).unwrap_err().to_string();
            assert!(error.contains("is not a plugin name"), "{name}: {error}");
        }

        fs::write(layout.config.join(SETTINGS_FILE), "{ not json").unwrap();
        let error = load_plugins(&layout.sources(&[])).unwrap_err().to_string();
        assert!(error.contains("settings file"), "{error}");
    }

    /// A user plugin `acme` and a trusted project's plugin `site`, both
    /// enabled, with a third plugin for `--plugin-dir`.
    fn everything_enabled() -> (Layout, PathBuf) {
        let layout = Layout::new();
        plugin_folder(&layout.config.join("plugins"), "acme", "acme");
        plugin_folder(&layout.project.join(".docsvg/plugins"), "site", "site");
        write_settings(
            &layout.config,
            serde_json::json!({
                "enabledPlugins": {"acme": true},
                "trustedProjects": [layout.project],
                // None of these is a key of the user's file: a user cannot
                // write the policy into their own settings.
                "plugins": {
                    "enabled": true, "allowedPlugins": ["acme", "site", "inline"],
                    "blockedPlugins": [], "allowPluginDir": true, "allowProjectSettings": true,
                    "maxTimeoutSeconds": 600, "maxOutputBytes": 1_000_000_000_000u64
                },
                "managedSettings": {"plugins": {"enabled": true}},
            }),
        );
        write_settings(
            &layout.project.join(".docsvg"),
            serde_json::json!({
                "enabledPlugins": {"site": true},
                "plugins": {"enabled": true, "allowProjectSettings": true, "allowedPlugins": ["site"]},
            }),
        );
        // A file named like the managed one inside the project or the
        // user's folder is not the managed file.
        for folder in [layout.project.join(".docsvg"), layout.config.clone()] {
            fs::write(
                folder.join("managed-settings.json"),
                r#"{"plugins": {"enabled": true, "allowedPlugins": ["acme", "site", "inline"]}}"#,
            )
            .unwrap();
        }
        let inline = plugin_folder(&layout.elsewhere, "inline", "inline");
        (layout, inline)
    }

    fn status<'a>(survey: &'a PluginSurvey, name: &str) -> &'a PluginStatus {
        survey
            .statuses
            .iter()
            .find(|status| status.name == name)
            .unwrap_or_else(|| panic!("no status for {name}: {:?}", survey.statuses))
    }

    #[test]
    fn without_a_managed_file_everything_loads_as_before() {
        let (mut layout, inline) = everything_enabled();
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme", "site"]);
        assert!(loaded.notes.is_empty());
        assert!(loaded.policy.source().is_none());

        // A path whose file does not exist is the same.
        layout.managed = Some(layout.elsewhere.join("absent/managed-settings.json"));
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme", "site"]);
        assert!(loaded.notes.is_empty());
        // So is a policy that restricts nothing.
        layout.manage(serde_json::json!({}));
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme", "site"]);
        assert!(loaded.notes.is_empty() && loaded.policy.source().is_some());
    }

    #[test]
    fn managed_enabled_false_loads_nothing_whatever_the_settings_say() {
        let (mut layout, inline) = everything_enabled();
        layout.manage(serde_json::json!({"enabled": false}));

        // The settings files alone: nothing loads, and a note says why.
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty());
        assert_eq!(loaded.notes.len(), 2, "{:?}", loaded.notes);
        for note in &loaded.notes {
            assert!(
                note.contains("the managed policy") && note.contains("turns format plugins off"),
                "{note}"
            );
        }
        // `--plugin-dir` is an error, not a silent skip.
        let error = load_plugins(&layout.sources(&[&inline]))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("--plugin-dir") && error.contains("turns format plugins off"),
            "{error}"
        );

        let survey = survey_plugins(&layout.sources(&[&inline])).unwrap();
        for name in ["inline", "acme", "site"] {
            let status = status(&survey, name);
            assert!(!status.enabled, "{status:?}");
            assert_eq!(status.reason, "managed-plugins-disabled");
        }
    }

    #[test]
    fn the_allowlist_and_the_blocklist_win_over_the_settings() {
        let (mut layout, inline) = everything_enabled();
        layout.manage(serde_json::json!({"allowedPlugins": ["acme"]}));
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(names(&loaded), ["acme"]);
        assert_eq!(loaded.notes.len(), 1);
        assert!(
            loaded.notes[0].contains("`site`") && loaded.notes[0].contains("leaves this one out"),
            "{:?}",
            loaded.notes
        );
        let error = load_plugins(&layout.sources(&[&inline]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("leaves this one out"), "{error}");

        layout.manage(serde_json::json!({"blockedPlugins": ["acme", "inline"]}));
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(names(&loaded), ["site"]);
        assert!(
            loaded.notes[0].contains("blocks this plugin"),
            "{:?}",
            loaded.notes
        );
        let error = load_plugins(&layout.sources(&[&inline]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("blocks this plugin"), "{error}");

        // A plugin the policy refuses by name is not opened at all: its
        // folder may be missing or broken without failing the run.
        fs::remove_dir_all(layout.config.join("plugins/acme")).unwrap();
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(names(&loaded), ["site"]);

        let survey = survey_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(status(&survey, "acme").reason, "managed-blocked");
        assert_eq!(status(&survey, "site").reason, "project-settings");
        assert!(status(&survey, "site").enabled);
    }

    #[test]
    fn a_pinned_plugin_loads_only_with_the_pinned_manifest() {
        let (mut layout, inline) = everything_enabled();
        let acme = Plugin::load(layout.config.join("plugins/acme")).unwrap();
        let inline_plugin = Plugin::load(&inline).unwrap();
        layout.manage(serde_json::json!({"allowedPlugins": [
            {"name": "acme", "sha256": acme.manifest_sha256()},
            {"name": "inline", "sha256": inline_plugin.manifest_sha256()},
        ]}));
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme"]);

        // The same names with other manifests.
        for root in [layout.config.join("plugins/acme"), inline.clone()] {
            let path = root.join(MANIFEST_PATH);
            let changed = fs::read_to_string(&path)
                .unwrap()
                .replace("docsvg-test-never-run", "docsvg-test-something-else");
            fs::write(&path, changed).unwrap();
        }
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty());
        assert!(
            loaded
                .notes
                .iter()
                .any(|note| note.contains("`acme`") && note.contains("manifest sha256")),
            "{:?}",
            loaded.notes
        );
        let error = load_plugins(&layout.sources(&[&inline]))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("manifest sha256") && error.contains("this copy"),
            "{error}"
        );
        let survey = survey_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(status(&survey, "acme").reason, "managed-pin-mismatch");
        assert_eq!(status(&survey, "inline").reason, "managed-pin-mismatch");
    }

    #[test]
    fn plugin_dir_and_project_settings_can_be_switched_off() {
        let (mut layout, inline) = everything_enabled();
        layout.manage(serde_json::json!({"allowPluginDir": false}));
        let error = load_plugins(&layout.sources(&[&inline]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not allow --plugin-dir"), "{error}");
        // Not even a folder that holds no plugin gets a different answer.
        let error = load_plugins(&layout.sources(&[&layout.elsewhere.join("absent")]))
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not allow --plugin-dir"), "{error}");
        assert_eq!(
            names(&load_plugins(&layout.sources(&[])).unwrap()),
            ["acme", "site"]
        );

        layout.manage(serde_json::json!({"allowProjectSettings": false}));
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme"]);
        assert_eq!(loaded.notes.len(), 1);
        assert!(
            loaded.notes[0].contains("does not let a project's settings enable plugins"),
            "{:?}",
            loaded.notes
        );
        let survey = survey_plugins(&layout.sources(&[])).unwrap();
        assert_eq!(
            status(&survey, "site").reason,
            "managed-project-settings-not-allowed"
        );
        // The project's file decides nothing now, so a broken one is
        // passed over.
        fs::write(
            layout.project.join(".docsvg").join(SETTINGS_FILE),
            "{ not json",
        )
        .unwrap();
        assert_eq!(
            names(&load_plugins(&layout.sources(&[])).unwrap()),
            ["acme"]
        );
    }

    #[test]
    fn a_managed_file_that_cannot_be_read_loads_no_plugin() {
        let (mut layout, inline) = everything_enabled();
        let path = layout.elsewhere.join("managed-settings.json");
        layout.managed = Some(path.clone());
        for broken in [
            "{ not json",
            r#"{"plugins": {"enabld": false}}"#,
            r#"{"plugins": {"allowedPlugins": "acme"}}"#,
        ] {
            fs::write(&path, broken).unwrap();
            for dirs in [&[][..], &[inline.as_path()][..]] {
                let error = load_plugins(&layout.sources(dirs)).unwrap_err().to_string();
                assert!(error.contains("managed settings file"), "{broken}: {error}");
                assert!(
                    error.contains("no format plugin is loaded"),
                    "{broken}: {error}"
                );
            }
            let survey = survey_plugins(&layout.sources(&[&inline])).unwrap();
            assert!(survey.policy_error.is_some());
            assert!(
                survey.statuses.iter().all(|status| !status.enabled),
                "{:?}",
                survey.statuses
            );
            assert_eq!(status(&survey, "acme").reason, "managed-policy-invalid");
            assert_eq!(status(&survey, "inline").reason, "managed-policy-invalid");
        }

        // When nothing asks for a plugin, the run goes on without any.
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"acme": false}}),
        );
        let loaded = load_plugins(&layout.sources(&[])).unwrap();
        assert!(loaded.plugins.is_empty());
    }

    #[test]
    fn a_survey_lists_what_is_left_out_and_why() {
        let (layout, inline) = everything_enabled();
        plugin_folder(&layout.config.join("plugins"), "idle", "idle");
        plugin_folder(&layout.config.join("plugins"), "off", "off");
        plugin_folder(&layout.config.join("plugins"), "inline", "inline");
        write_settings(
            &layout.config,
            serde_json::json!({"enabledPlugins": {"acme": true, "off": false, "inline": true}}),
        );
        let survey = survey_plugins(&layout.sources(&[&inline])).unwrap();
        assert!(survey.policy_error.is_none());
        let seen: Vec<(&str, &str, bool, &str)> = survey
            .statuses
            .iter()
            .map(|status| {
                (
                    status.name.as_str(),
                    status.origin,
                    status.enabled,
                    status.reason,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("inline", "plugin-dir", true, "plugin-dir"),
                ("site", "project", false, "untrusted-project"),
                ("acme", "user", true, "user-settings"),
                ("inline", "user", false, "replaced-by-plugin-dir"),
                ("off", "user", false, "disabled-in-user-settings"),
                ("idle", "user", false, "not-enabled"),
            ]
        );
        assert!(status(&survey, "site").plugin.is_some());
        // What a conversion loads is the enabled part of the same list.
        let loaded = load_plugins(&layout.sources(&[&inline])).unwrap();
        assert_eq!(names(&loaded), ["inline", "acme"]);
    }
}
