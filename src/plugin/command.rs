//! Runs the command of a plugin format under a timeout and an output limit.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use super::cut_foreign_message;
use crate::error::{Error, Result};

/// Most of the command's standard error kept for an error message, before
/// it is cut to what a message may hold.
const MAX_STDERR_BYTES: u64 = 64 * 1024;
/// How long the error of a failed command waits for its standard error. A
/// process the command started can keep the pipe open after it.
const STDERR_GRACE: Duration = Duration::from_millis(500);
const EXIT_POLL: Duration = Duration::from_millis(5);

pub(crate) struct CommandRun<'a> {
    /// The id of the format, for error messages.
    pub(crate) label: &'a str,
    pub(crate) program: &'a OsString,
    pub(crate) arguments: Vec<OsString>,
    pub(crate) directory: &'a Path,
    pub(crate) environment: Vec<(&'static str, OsString)>,
    pub(crate) timeout: Duration,
    pub(crate) max_stdout_bytes: u64,
    /// Filled in as the run goes, for the audit log.
    pub(crate) outcome: &'a mut RunOutcome,
}

/// What became of a run, beside its result.
#[derive(Debug, Default)]
pub(crate) struct RunOutcome {
    /// The command was started.
    pub(crate) started: bool,
    /// The exit status, when the command ended by itself with one.
    pub(crate) exit_code: Option<i32>,
    /// The limit that stopped the run: `timeout`, `output-bytes` or `pages`.
    pub(crate) limit: Option<&'static str>,
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Runs the command and returns what it wrote to standard output.
///
/// The command is started directly, without a shell, with standard input
/// closed. It is killed, and the call returns [`Error::LimitExceeded`],
/// when it runs longer than the timeout or writes more than the output
/// limit. A command that cannot be started or does not exit with success
/// is an error that carries the start of its standard error. The call
/// never waits past the timeout: readers of pipes that a process started
/// by the command still holds are left behind, not joined.
pub(crate) fn run(run: CommandRun<'_>) -> Result<Vec<u8>> {
    let outcome = run.outcome;
    let label = run.label;
    let mut command = Command::new(run.program);
    command
        .args(&run.arguments)
        .current_dir(run.directory)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in &run.environment {
        command.env(name, value);
    }
    let mut child = command.spawn().map_err(|error| {
        Error::Io(std::io::Error::other(format!(
            "plugin format `{label}`: cannot start {:?}: {error}",
            run.program
        )))
    })?;
    outcome.started = true;
    let deadline = Instant::now() + run.timeout;
    let timed_out = || {
        Error::LimitExceeded(format!(
            "plugin format `{label}`: the command ran longer than {} seconds and was stopped",
            run.timeout.as_secs_f64()
        ))
    };

    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");
    let max_stdout_bytes = run.max_stdout_bytes;
    let (stdout_sender, stdout_receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = stdout
            .take(max_stdout_bytes.saturating_add(1))
            .read_to_end(&mut bytes);
        let _ = stdout_sender.send(read.map(|_| bytes));
    });
    let (stderr_sender, stderr_receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut stderr = stderr;
        let mut kept = Vec::new();
        let _ = Read::by_ref(&mut stderr)
            .take(MAX_STDERR_BYTES)
            .read_to_end(&mut kept);
        let _ = stderr_sender.send(kept);
        // Keep reading so that a command that writes more does not block.
        let _ = std::io::copy(&mut stderr, &mut std::io::sink());
    });

    let bytes = match stdout_receiver.recv_timeout(run.timeout) {
        Ok(Ok(bytes)) => bytes,
        Ok(Err(error)) => {
            stop(&mut child);
            return Err(Error::Io(error));
        }
        Err(_) => {
            stop(&mut child);
            outcome.limit = Some("timeout");
            return Err(timed_out());
        }
    };
    if bytes.len() as u64 > max_stdout_bytes {
        stop(&mut child);
        outcome.limit = Some("output-bytes");
        return Err(Error::LimitExceeded(format!(
            "plugin format `{label}`: the command wrote more than {max_stdout_bytes} bytes to standard output and was stopped"
        )));
    }
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                stop(&mut child);
                outcome.limit = Some("timeout");
                return Err(timed_out());
            }
            Ok(None) => thread::sleep(EXIT_POLL),
            Err(error) => {
                stop(&mut child);
                return Err(Error::Io(error));
            }
        }
    };
    outcome.exit_code = status.code();
    if !status.success() {
        let stderr = stderr_receiver
            .recv_timeout(STDERR_GRACE)
            .unwrap_or_default();
        let stderr = cut_foreign_message(&String::from_utf8_lossy(&stderr));
        let detail = if stderr.is_empty() {
            "it wrote nothing to standard error".to_owned()
        } else {
            format!("standard error: {stderr}")
        };
        return Err(Error::Io(std::io::Error::other(format!(
            "plugin format `{label}`: the command ended with {status}; {detail}"
        ))));
    }
    Ok(bytes)
}
