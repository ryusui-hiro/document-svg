//! Which plugins the user asked for: `--plugin-dir` folders and the
//! plugins enabled by name in a settings file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::manifest::{MANIFEST_PATH, Plugin, plugins_in};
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
}

impl PluginSources {
    /// The given `--plugin-dir` folders, the user's settings folder
    /// ([`default_config_dir`]) and the current directory as the project.
    pub fn from_environment(plugin_dirs: Vec<PathBuf>) -> Self {
        Self {
            plugin_dirs,
            config_dir: default_config_dir(),
            project_dir: std::env::current_dir().ok(),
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
pub fn load_plugins(sources: &PluginSources) -> Result<LoadedPlugins> {
    let mut loaded = LoadedPlugins::default();
    for directory in &sources.plugin_dirs {
        for plugin in plugins_in(directory)? {
            if let Some(other) = loaded
                .plugins
                .iter()
                .find(|known| known.name() == plugin.name())
            {
                return Err(Error::InvalidInput(format!(
                    "plugin `{}` was given twice with --plugin-dir: {} and {}",
                    plugin.name(),
                    other.root().display(),
                    plugin.root().display()
                )));
            }
            loaded.plugins.push(plugin);
        }
    }

    let user_file = sources
        .config_dir
        .as_ref()
        .map(|directory| directory.join(SETTINGS_FILE));
    let user = match &user_file {
        Some(path) => read_settings(path)?,
        None => None,
    }
    .unwrap_or_default();

    // name -> (enabled, the folder whose `plugins/` holds it, the file that said so)
    let mut enabled: BTreeMap<String, (bool, PathBuf, PathBuf)> = BTreeMap::new();
    if let Some(project) = &sources.project_dir {
        let project_folder = project.join(PROJECT_FOLDER);
        let project_file = project_folder.join(SETTINGS_FILE);
        let canonical_project = fs::canonicalize(project).ok();
        let trusted = canonical_project.is_some()
            && user
                .trusted_projects
                .iter()
                .any(|listed| fs::canonicalize(listed).ok() == canonical_project);
        if trusted {
            if let Some(settings) = read_settings(&project_file)? {
                for (name, on) in settings.enabled_plugins {
                    enabled.insert(name, (on, project_folder.clone(), project_file.clone()));
                }
            }
        } else if let Ok(Some(settings)) = read_settings(&project_file) {
            // The file of a project that is not trusted decides nothing,
            // not even whether the run fails: one that cannot be read is
            // passed over like one that enables nothing.
            if settings.enabled_plugins.values().any(|on| *on) {
                loaded.notes.push(format!(
                    "skipped the plugins enabled in {}: the project is not trusted; to trust it, add its folder to \"trustedProjects\" in {}",
                    project_file.display(),
                    user_file.as_ref().map_or_else(
                        || "your docsvg settings file (set DOCSVG_CONFIG_DIR)".to_owned(),
                        |path| path.display().to_string()
                    )
                ));
            }
        }
    }
    if let (Some(directory), Some(file)) = (&sources.config_dir, &user_file) {
        for (name, on) in user.enabled_plugins {
            enabled.insert(name, (on, directory.clone(), file.clone()));
        }
    }

    for (name, (on, folder, file)) in enabled {
        if !on || loaded.plugins.iter().any(|known| known.name() == name) {
            continue;
        }
        // The name becomes a folder name, so it must not be a path.
        if !is_valid_id(&name) || name.contains(':') {
            return Err(Error::InvalidInput(format!(
                "settings file {}: {name:?} is not a plugin name",
                file.display()
            )));
        }
        let root = folder.join("plugins").join(&name);
        if !root.join(MANIFEST_PATH).is_file() {
            return Err(Error::InvalidInput(format!(
                "plugin `{name}` is enabled in {} but {} has no {MANIFEST_PATH}",
                file.display(),
                root.display()
            )));
        }
        let plugin = Plugin::load(&root)?;
        if plugin.name() != name {
            return Err(Error::InvalidInput(format!(
                "the plugin in {} is named `{}` in its manifest, not `{name}`",
                root.display(),
                plugin.name()
            )));
        }
        loaded.plugins.push(plugin);
    }
    Ok(loaded)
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
            }
        }

        fn sources(&self, plugin_dirs: &[&Path]) -> PluginSources {
            PluginSources {
                plugin_dirs: plugin_dirs.iter().map(|path| path.to_path_buf()).collect(),
                config_dir: Some(self.config.clone()),
                project_dir: Some(self.project.clone()),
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
}
