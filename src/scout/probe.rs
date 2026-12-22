//! One file converted in a process of its own.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::model::{Expectation, Limits, Signal, SignalCode};
use crate::ConvertOptions;
use crate::sdk::manifest::IndexOptions;

/// Pages drawn and compared; a defect usually shows on an early one.
const MAX_DRAWN_PAGES: usize = 10;
const MAX_KIND_CHARS: usize = 200;
const MAX_LISTED_PAGES: usize = 10;

/// What the process found.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Probe {
    /// Masked by [`kind_of`]; absent when it converted.
    pub failure: Option<String>,
    pub pages: usize,
    /// Warnings by masked message.
    pub warnings: BTreeMap<String, usize>,
    /// Whether any page has text; absent when it was not looked for.
    pub text: Option<bool>,
    pub blank_pages: Vec<usize>,
    /// The structure score of each page that has a reference.
    pub structure: BTreeMap<usize, f64>,
}

/// A message with every quotation, path and number masked. What is left are
/// docsvg's own words.
#[must_use]
pub fn kind_of(message: &str) -> String {
    let mut out = String::new();
    let mut quote = None;
    let mut before = ' ';
    let characters: Vec<char> = message.chars().collect();
    for (index, &c) in characters.iter().enumerate() {
        if let Some(close) = quote {
            // An apostrophe inside a quoted name does not close it.
            let next = characters.get(index + 1).copied().unwrap_or(' ');
            if c == close && !next.is_alphanumeric() {
                quote = None;
                out.push('…');
                out.push(close);
            }
        } else if matches!(c, '"' | '`' | '“' | '「') || (c == '\'' && !before.is_alphanumeric())
        {
            quote = Some(match c {
                '“' => '”',
                '「' => '」',
                other => other,
            });
            out.push(c);
        } else if c.is_control() {
            out.push(' ');
        } else {
            out.push(c);
        }
        before = c;
    }
    if quote.is_some() {
        out.push('…');
    }
    let mut kind = String::new();
    for word in out.split_whitespace() {
        if !kind.is_empty() {
            kind.push(' ');
        }
        // A word docsvg does not write itself: a path, a URL, a name in
        // another script. Its own messages are plain ASCII words.
        let foreign = word
            .chars()
            .any(|c| !c.is_ascii() && !matches!(c, '…' | '“' | '”' | '×' | '–' | '—'))
            || word.contains("://")
            || word.matches(['/', '\\']).count() > 1;
        if foreign {
            kind.push('…');
            continue;
        }
        let mut digits = false;
        for c in word.chars() {
            if c.is_ascii_digit() {
                if !digits {
                    kind.push('#');
                }
                digits = true;
            } else {
                digits = false;
                kind.push(c);
            }
        }
    }
    kind.chars().take(MAX_KIND_CHARS).collect()
}

fn options() -> ConvertOptions {
    ConvertOptions {
        max_input_bytes: 64 * 1024 * 1024,
        max_pages: 200,
        ..Default::default()
    }
}

/// Converts `input` in this process and looks at the pages. Run it in a
/// process that may be ended: [`in_child`] does.
///
/// # Errors
///
/// When the temporary folder cannot be used, not when the file does not
/// convert.
pub fn probe(
    input: &Path,
    expects: &[Expectation],
    references: Option<&Path>,
) -> std::io::Result<Probe> {
    let folder = tempfile::Builder::new()
        .prefix("document-svg-scout-")
        .tempdir()?;
    let output = folder.path().join("pages");
    let mut found = Probe::default();
    // A message may name the file, which is only its hash.
    let mask = |message: String| kind_of(&message.replace(&*input.to_string_lossy(), "'input'"));
    let report = match crate::convert_path(input, &output, &options()) {
        Ok(report) => report,
        Err(problem) => {
            found.failure = Some(mask(problem.to_string()));
            return Ok(found);
        }
    };
    found.pages = report.page_count;
    for warning in report.warnings {
        *found.warnings.entry(mask(warning)).or_default() += 1;
    }
    if expects.contains(&Expectation::Text) {
        found.text = Some(
            crate::sdk::manifest::index_path(input, &options(), IndexOptions::default()).is_ok_and(
                |index| {
                    index
                        .indexes()
                        .iter()
                        .any(|page| !page.text.trim().is_empty())
                },
            ),
        );
    }
    let ink = expects.contains(&Expectation::Ink);
    for page in report.pages.iter().take(MAX_DRAWN_PAGES) {
        let reference = references
            .map(|folder| folder.join(format!("page-{}.png", page.number)))
            .filter(|path| path.is_file());
        if !ink && reference.is_none() {
            continue;
        }
        let svg = std::fs::read(output.join(&page.svg))?;
        if ink && is_blank(&svg) {
            found.blank_pages.push(page.number);
        }
        if let Some(reference) = reference
            && let Ok(score) = crate::review::similarity(
                &svg,
                crate::review::Reference::Path(&reference),
                &Default::default(),
            )
        {
            found.structure.insert(page.number, score.structure);
        }
    }
    Ok(found)
}

/// Whether nothing but one colour is drawn. A page that cannot be drawn is
/// not called blank.
fn is_blank(svg: &[u8]) -> bool {
    crate::review::render_png(svg, &Default::default())
        .ok()
        .and_then(|drawn| image::load_from_memory(&drawn.png).ok())
        .is_some_and(|picture| {
            let picture = picture.to_rgba8();
            let mut pixels = picture
                .pixels()
                .map(|p| if p[3] == 0 { [0; 4] } else { p.0 });
            pixels
                .next()
                .is_none_or(|first| pixels.all(|other| other == first))
        })
}

/// What `program scout probe` found about `input`, as signals of `id`, with
/// its pages. The process is ended after `limits.file_seconds`.
///
/// # Errors
///
/// When the process cannot be started or its files not be written.
pub(super) fn in_child(
    program: &Path,
    id: &str,
    input: &Path,
    expects: &[Expectation],
    references: Option<&Path>,
    limits: &Limits,
) -> std::io::Result<(Vec<Signal>, Option<usize>)> {
    let folder = tempfile::Builder::new()
        .prefix("document-svg-scout-")
        .tempdir()?;
    let result = folder.path().join("probe.json");
    let errors = folder.path().join("stderr.txt");
    let mut command = Command::new(program);
    command
        .args(["scout", "probe"])
        .arg(input)
        .arg("--output")
        .arg(&result)
        .current_dir(folder.path())
        // The pages it writes go away with the folder even when it is ended.
        .env("TMPDIR", folder.path())
        .env("TMP", folder.path())
        .env("TEMP", folder.path())
        .env_remove("RUST_BACKTRACE")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(std::fs::File::create(&errors)?);
    for expectation in expects {
        command.arg(match expectation {
            Expectation::Text => "--text",
            Expectation::Ink => "--ink",
        });
    }
    if let Some(references) = references {
        command.arg("--references").arg(references);
    }
    let mut child = command.spawn()?;
    let until = Instant::now() + Duration::from_secs_f64(limits.file_seconds);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if Instant::now() >= until {
            let _ = child.kill();
            child.wait()?;
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let probe = std::fs::read(&result)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Probe>(&bytes).ok());
    Ok(match (status, probe) {
        (None, _) => (number(id, vec![signal(SignalCode::TimedOut, None)]), None),
        (Some(status), Some(probe)) if status.success() => {
            let pages = probe.failure.is_none().then_some(probe.pages);
            (number(id, signals(&probe, limits)), pages)
        }
        _ => (
            number(id, vec![signal(SignalCode::Crashed, panic_place(&errors))]),
            None,
        ),
    })
}

fn signal(code: SignalCode, kind: Option<String>) -> Signal {
    Signal {
        id: String::new(),
        code,
        kind,
        count: None,
        pages: Vec::new(),
    }
}

fn number(id: &str, mut signals: Vec<Signal>) -> Vec<Signal> {
    for (index, signal) in signals.iter_mut().enumerate() {
        signal.id = format!("{id}.{}", index + 1);
    }
    signals
}

fn signals(probe: &Probe, limits: &Limits) -> Vec<Signal> {
    if let Some(failure) = &probe.failure {
        return vec![signal(SignalCode::ConvertFailed, Some(failure.clone()))];
    }
    let mut found = Vec::new();
    for (kind, &count) in &probe.warnings {
        if count >= limits.many_warnings {
            found.push(Signal {
                count: Some(count),
                ..signal(SignalCode::ManyWarnings, Some(kind.clone()))
            });
        }
    }
    if probe.text == Some(false) {
        found.push(signal(SignalCode::NoText, None));
    }
    let unlike: Vec<usize> = probe
        .structure
        .iter()
        .filter(|(_, score)| **score < limits.min_structure)
        .map(|(page, _)| *page)
        .collect();
    for (code, pages) in [
        (SignalCode::BlankPage, &probe.blank_pages),
        (SignalCode::UnlikeReference, &unlike),
    ] {
        if !pages.is_empty() {
            found.push(Signal {
                count: Some(pages.len()),
                pages: pages.iter().copied().take(MAX_LISTED_PAGES).collect(),
                ..signal(code, None)
            });
        }
    }
    found
}

/// The source file a panic names, without its line: lines move.
fn panic_place(errors: &Path) -> Option<String> {
    let mut text = Vec::new();
    std::fs::File::open(errors)
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut text)
        .ok()?;
    let text = String::from_utf8_lossy(&text);
    let place = text.split("panicked at ").nth(1)?.split(':').next()?;
    let file = place.rsplit(['/', '\\']).take(2).collect::<Vec<_>>();
    let file: String = file.into_iter().rev().collect::<Vec<_>>().join("/");
    (!file.is_empty() && file.len() <= 100 && !file.contains(char::is_whitespace))
        .then(|| format!("panic in {file}"))
}

#[cfg(test)]
mod tests {
    use super::kind_of;

    #[test]
    fn a_kind_keeps_docsvgs_words_and_none_of_the_files() {
        for (message, kind) in [
            (
                "drawio shape 'mxgraph.aws4.s3' comes from a library",
                "drawio shape '…' comes from a library",
            ),
            ("page 12 of 340 skipped", "page # of # skipped"),
            (
                "the sheet's name \"Bob's 2024\" is long",
                "the sheet's name \"…\" is long",
            ),
            (
                "I/O error: /srv/data/x/秘密.xlsx is gone",
                "I/O error: … is gone",
            ),
            ("left open 'secret", "left open '…"),
        ] {
            assert_eq!(kind_of(message), kind);
        }
    }
}
