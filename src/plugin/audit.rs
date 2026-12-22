//! The audit log: one line for every run of a plugin's command.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::Serialize;

use crate::error::{Error, Result};

/// Where the line about each run of a plugin's command goes. The default
/// writes none.
///
/// A line is one JSON object: `time`, `event` (`plugin-run`), `plugin`,
/// `version`, `manifestSha256`, `folderSha256` (when the managed policy pins
/// the folder), `format`, `input` (the path), `outcome` (`ok`, `failed`, `limit`, `invalid-output` or `not-started`),
/// `exitCode`, `durationMs`, `pages` and `limit` (`timeout`,
/// `output-bytes`, `pages` or `page-size` when one stopped the run). It
/// never holds anything the input file or the command's output contained.
#[derive(Clone, Debug, Default)]
pub struct AuditLog {
    file: Option<PathBuf>,
    stderr: bool,
}

impl AuditLog {
    /// Appends each line to `path`, which is created when it is missing.
    /// When the file cannot be opened, the command is not started.
    pub fn file(mut self, path: impl Into<PathBuf>) -> Self {
        self.file = Some(path.into());
        self
    }

    /// Also writes each line to standard error.
    pub fn stderr(mut self, on: bool) -> Self {
        self.stderr = on;
        self
    }

    /// The file lines are appended to.
    pub fn path(&self) -> Option<&Path> {
        self.file.as_deref()
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.file.is_some() || self.stderr
    }

    /// Opens the log file, before the command of `format` starts.
    pub(crate) fn open(&self, format: &str) -> Result<Option<File>> {
        let Some(path) = &self.file else {
            return Ok(None);
        };
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map(Some)
            .map_err(|error| {
                Error::Io(std::io::Error::other(format!(
                    "plugin format `{format}`: the audit log {} cannot be opened, so the command was not started: {error}",
                    path.display()
                )))
            })
    }

    pub(crate) fn write(
        &self,
        file: Option<File>,
        record: &AuditRecord<'_>,
        format: &str,
    ) -> Result<()> {
        let mut line = serde_json::to_string(record).map_err(std::io::Error::other)?;
        line.push('\n');
        if self.stderr {
            // Standard error that is closed is not a reason to fail.
            let _ = std::io::stderr().lock().write_all(line.as_bytes());
        }
        if let Some(mut file) = file {
            // One write of one line, on a file opened for appending, so
            // that lines of runs side by side do not mix.
            file.write_all(line.as_bytes())
                .and_then(|()| file.flush())
                .map_err(|error| {
                    Error::Io(std::io::Error::other(format!(
                        "plugin format `{format}`: the audit log could not be written: {error}"
                    )))
                })?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AuditRecord<'a> {
    pub(crate) time: String,
    pub(crate) event: &'static str,
    pub(crate) plugin: &'a str,
    pub(crate) version: Option<&'a str>,
    pub(crate) manifest_sha256: &'a str,
    pub(crate) folder_sha256: Option<&'a str>,
    pub(crate) format: &'a str,
    pub(crate) input: String,
    pub(crate) outcome: &'static str,
    pub(crate) exit_code: Option<i32>,
    pub(crate) duration_ms: u64,
    pub(crate) pages: usize,
    pub(crate) limit: Option<&'static str>,
}

/// The time now in UTC, to the second: `2026-12-21T11:22:05Z`.
pub(crate) fn utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs() as i64);
    chrono::DateTime::from_timestamp(seconds, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}
