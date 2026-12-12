//! `docsvg trace`: an index between SVG elements, an action log and
//! firmware instruction traces, and queries over it.

use std::io::BufReader;
use std::path::{Path, PathBuf};

use anyhow::Context;
use clap::{Parser, Subcommand};
use document_svg::fwtrace::{
    Address, IndexStatus, Inputs, OverlayOptions, Query, QueryOptions, QueryStatus, ReadContext,
    Session, SourceLine, TraceIndex, adapter, adapter_catalog, adapter_for, check_index, correlate,
    overlay, parse_index, parse_session, parse_symbols, query, read_actions, to_jsonl,
    validate_session,
};

#[derive(Debug, Parser)]
#[command(
    name = "docsvg trace",
    about = "Link SVG elements, an action log and firmware instruction traces of one run: build the index, query it from an element or from code, draw the activity over the drawing",
    after_help = "Examples:\n  docsvg trace index session.json --actions actions.jsonl --instructions cpu0.jsonl --symbols symbols.json --svg plot.svg --output index.json\n  docsvg trace query index.json --element stroke-b\n  docsvg trace query index.json --function limit_switch_isr --build-id fw-xy-1.4.0+a1b2c3\n  docsvg trace query index.json --time 3.0..3.2\n  docsvg trace overlay index.json --svg plot.svg --output overlay.svg\n  docsvg trace import cpu0.txt --session session.json --stream cpu0 --output cpu0.jsonl\n\nExit status: 0 when done (an empty answer included), 1 when the index is\npartial or cancelled, 3 on a refusal (another run, revision, calibration,\nframe or build). Links are correspondences with their evidence, not causes."
)]
pub struct TraceCli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Build the index from a session, an action log, instruction traces
    /// and (optionally) a symbol table and the drawing.
    Index {
        session: PathBuf,
        #[arg(long, value_name = "FILE")]
        actions: PathBuf,
        /// An instruction trace, as FILE or STREAM=FILE (required for
        /// formats that do not name their stream). Repeat for more cores.
        #[arg(long, value_name = "[STREAM=]FILE", required = true)]
        instructions: Vec<String>,
        #[arg(long, value_name = "FILE")]
        symbols: Option<PathBuf>,
        /// The drawing: refused when it is not the session's revision;
        /// element ids are checked against it.
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Print the index as JSON as well.
        #[arg(long)]
        json: bool,
    },
    /// Query an index: give one of --element, --operation, --time, --pc,
    /// --range, --function or --line. Prints the result as JSON.
    Query {
        index: PathBuf,
        #[arg(long, value_name = "ID")]
        element: Option<String>,
        #[arg(long, value_name = "ID")]
        operation: Option<String>,
        /// FROM..TO seconds on --clock (default the reference clock).
        #[arg(long, value_name = "FROM..TO")]
        time: Option<String>,
        #[arg(long, value_name = "ID")]
        clock: Option<String>,
        #[arg(long, value_name = "ADDRESS")]
        pc: Option<String>,
        /// LOW..HIGH addresses, inclusive.
        #[arg(long, value_name = "LOW..HIGH")]
        range: Option<String>,
        #[arg(long, value_name = "NAME")]
        function: Option<String>,
        /// FILE:LINE of the source.
        #[arg(long, value_name = "FILE:LINE")]
        line: Option<String>,
        /// The build the address or function is of; refused unless it is
        /// the index's.
        #[arg(long, value_name = "ID")]
        build_id: Option<String>,
        /// Refuse unless the drawing is the index's revision.
        #[arg(long, value_name = "FILE")]
        svg: Option<PathBuf>,
        #[arg(long)]
        limit: Option<usize>,
        #[arg(long, default_value_t = 0)]
        cursor: usize,
    },
    /// Draw the elements over the drawing by the firmware activity linked
    /// to them; with a query option, only what it finds.
    Overlay {
        index: PathBuf,
        #[arg(long, value_name = "FILE")]
        svg: PathBuf,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        #[arg(long, value_name = "NAME")]
        function: Option<String>,
        #[arg(long, value_name = "ADDRESS")]
        pc: Option<String>,
        #[arg(long, value_name = "ID")]
        element: Option<String>,
    },
    /// Read a trace with the adapter the session declares for its stream
    /// and write it as docsvg's JSON Lines.
    Import {
        trace: PathBuf,
        #[arg(long, value_name = "FILE")]
        session: PathBuf,
        #[arg(long, value_name = "ID")]
        stream: Option<String>,
        /// An adapter name, instead of the session's.
        #[arg(long, value_name = "NAME")]
        format: Option<String>,
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
    },
    /// List trace adapters: implemented or not, verified or not.
    Adapters,
    /// Print the JSON Schema of sessions, symbol tables, logs, the index
    /// and query results.
    Schema,
}

fn read_text(path: &Path) -> anyhow::Result<String> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > document_svg::fwtrace::MAX_DOCUMENT_BYTES as u64 {
        anyhow::bail!("{} is too large", path.display());
    }
    std::fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))
}

fn read_svg(path: &Path) -> anyhow::Result<Vec<u8>> {
    let metadata =
        std::fs::metadata(path).with_context(|| format!("failed to read {}", path.display()))?;
    if metadata.len() > document_svg::fabrication::MAX_SOURCE_BYTES {
        anyhow::bail!("{} is too large", path.display());
    }
    std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))
}

fn open(path: &Path) -> anyhow::Result<BufReader<std::fs::File>> {
    Ok(BufReader::new(std::fs::File::open(path).with_context(
        || format!("failed to read {}", path.display()),
    )?))
}

fn refused(refusals: &[document_svg::fwtrace::Refusal]) -> ! {
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({"ok": false, "refusals": refusals}))
            .unwrap_or_default()
    );
    for refusal in refusals {
        eprintln!("refused {refusal}");
    }
    std::process::exit(3);
}

fn load_session(path: &Path) -> anyhow::Result<(Session, String)> {
    let text = read_text(path)?;
    match parse_session(&text) {
        Ok(session) => {
            let refusals = validate_session(&session);
            if !refusals.is_empty() {
                refused(&refusals);
            }
            Ok((session, text))
        }
        Err(refusal) => refused(&[refusal]),
    }
}

fn load_index(path: &Path) -> anyhow::Result<TraceIndex> {
    parse_index(&read_text(path)?)
        .map_err(|refusal| anyhow::anyhow!("{} is not a usable index: {refusal}", path.display()))
}

fn range<T>(text: &str, parse: impl Fn(&str) -> Result<T, String>) -> anyhow::Result<[T; 2]> {
    let (a, b) = text
        .split_once("..")
        .with_context(|| format!("{text:?} is not FROM..TO"))?;
    Ok([
        parse(a).map_err(anyhow::Error::msg)?,
        parse(b).map_err(anyhow::Error::msg)?,
    ])
}

fn seconds(text: &str) -> Result<f64, String> {
    text.trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a number of seconds"))
}

#[allow(clippy::too_many_arguments)]
fn build_query(
    element: Option<String>,
    operation: Option<String>,
    time: Option<&str>,
    clock: Option<String>,
    pc: Option<&str>,
    range_text: Option<&str>,
    function: Option<String>,
    line: Option<&str>,
    build_id: Option<String>,
) -> anyhow::Result<Query> {
    let given = [
        element.is_some(),
        operation.is_some(),
        time.is_some(),
        pc.is_some(),
        range_text.is_some(),
        function.is_some(),
        line.is_some(),
    ]
    .iter()
    .filter(|g| **g)
    .count();
    if given != 1 {
        anyhow::bail!(
            "give exactly one of --element, --operation, --time, --pc, --range, --function or --line"
        );
    }
    if let Some(element_id) = element {
        return Ok(Query::Element { element_id });
    }
    if let Some(operation_id) = operation {
        return Ok(Query::Operation { operation_id });
    }
    if let Some(time) = time {
        let [from, to] = range(time, seconds)?;
        return Ok(Query::Time { clock, from, to });
    }
    let line = match line {
        Some(text) => {
            let (file, number) = text
                .rsplit_once(':')
                .with_context(|| format!("{text:?} is not FILE:LINE"))?;
            Some(SourceLine {
                file: file.into(),
                line: number
                    .parse()
                    .with_context(|| format!("{number:?} is not a line number"))?,
            })
        }
        None => None,
    };
    Ok(Query::Code {
        pc: pc
            .map(str::parse::<Address>)
            .transpose()
            .map_err(anyhow::Error::msg)?,
        range: range_text
            .map(|text| range(text, str::parse::<Address>))
            .transpose()?,
        function,
        line,
        build_id,
    })
}

pub fn run(cli: TraceCli) -> anyhow::Result<()> {
    match cli.command {
        Command::Index {
            session,
            actions,
            instructions,
            symbols,
            svg,
            output,
            json,
        } => {
            let (session, session_text) = load_session(&session)?;
            let symbols = match &symbols {
                Some(path) => {
                    let text = read_text(path)?;
                    match parse_symbols(&text) {
                        Ok(table) => Some((table, text)),
                        Err(refusal) => refused(&[refusal]),
                    }
                }
                None => None,
            };
            let actions = match read_actions(&mut open(&actions)?, &session.limits, None) {
                Ok(actions) => actions,
                Err(refusal) => refused(&[refusal]),
            };
            let mut traces = Vec::new();
            let mut refusals = Vec::new();
            for given in &instructions {
                let (stream, path) = match given.split_once('=') {
                    Some((stream, path)) if !stream.is_empty() && !stream.contains('/') => {
                        (Some(stream), Path::new(path))
                    }
                    _ => (None, Path::new(given.as_str())),
                };
                let result = adapter_for(&session, stream).and_then(|adapter| {
                    let mut reader =
                        open(path).map_err(|error| document_svg::fwtrace::Refusal {
                            code: "invalid_trace".into(),
                            subject: stream.map(str::to_string),
                            message: error.to_string(),
                        })?;
                    adapter.read(
                        &mut reader,
                        ReadContext {
                            session: &session,
                            stream,
                            cancel: None,
                        },
                    )
                });
                match result {
                    Ok(trace) => traces.push(trace),
                    Err(refusal) => refusals.push(refusal),
                }
            }
            if !refusals.is_empty() {
                refused(&refusals);
            }
            let svg = svg.as_deref().map(read_svg).transpose()?;
            let index = match correlate(&Inputs {
                session: &session,
                session_bytes: Some(session_text.as_bytes()),
                actions: &actions,
                instructions: &traces,
                symbols: symbols
                    .as_ref()
                    .map(|(table, text)| (table, text.as_bytes())),
                svg: svg.as_deref(),
                cancel: None,
            }) {
                Ok(index) => index,
                Err(refusals) => refused(&refusals),
            };
            let text = index.to_json()?;
            std::fs::write(&output, &text)
                .with_context(|| format!("failed to write {}", output.display()))?;
            if json {
                print!("{text}");
            } else {
                report(&index);
            }
            if index.status != IndexStatus::Complete {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Query {
            index,
            element,
            operation,
            time,
            clock,
            pc,
            range,
            function,
            line,
            build_id,
            svg,
            limit,
            cursor,
        } => {
            let index = load_index(&index)?;
            if let Some(svg) = &svg {
                let refusals = check_index(&index, Some(&read_svg(svg)?), None);
                if !refusals.is_empty() {
                    refused(&refusals);
                }
            }
            let question = build_query(
                element,
                operation,
                time.as_deref(),
                clock,
                pc.as_deref(),
                range.as_deref(),
                function,
                line.as_deref(),
                build_id,
            )?;
            let result = query(&index, &question, &QueryOptions { limit, cursor });
            print!("{}", result.to_json()?);
            if result.status == QueryStatus::Refused {
                std::process::exit(3);
            }
            Ok(())
        }
        Command::Overlay {
            index,
            svg,
            output,
            function,
            pc,
            element,
        } => {
            let index = load_index(&index)?;
            let bytes = read_svg(&svg)?;
            let refusals = check_index(&index, Some(&bytes), None);
            if !refusals.is_empty() {
                refused(&refusals);
            }
            let highlight = if function.is_none() && pc.is_none() && element.is_none() {
                None
            } else {
                Some(build_query(
                    element,
                    None,
                    None,
                    None,
                    pc.as_deref(),
                    None,
                    function,
                    None,
                    None,
                )?)
            };
            let drawn = overlay(&index, &bytes, &OverlayOptions { highlight })?;
            std::fs::write(&output, drawn)
                .with_context(|| format!("failed to write {}", output.display()))?;
            eprintln!("Wrote {}", output.display());
            Ok(())
        }
        Command::Import {
            trace,
            session,
            stream,
            format,
            output,
        } => {
            let (session, _) = load_session(&session)?;
            let chosen = match &format {
                Some(name) => adapter(name).with_context(|| {
                    format!("no adapter {name:?}; docsvg trace adapters lists them")
                })?,
                None => match adapter_for(&session, stream.as_deref()) {
                    Ok(adapter) => adapter,
                    Err(refusal) => refused(&[refusal]),
                },
            };
            let imported = match chosen.read(
                &mut open(&trace)?,
                ReadContext {
                    session: &session,
                    stream: stream.as_deref(),
                    cancel: None,
                },
            ) {
                Ok(imported) => imported,
                Err(refusal) => refused(&[refusal]),
            };
            std::fs::write(&output, to_jsonl(&imported))
                .with_context(|| format!("failed to write {}", output.display()))?;
            println!("{}", serde_json::to_string_pretty(&imported.report)?);
            Ok(())
        }
        Command::Adapters => {
            println!("{}", serde_json::to_string_pretty(&adapter_catalog())?);
            Ok(())
        }
        Command::Schema => {
            print!("{}", document_svg::fwtrace::SCHEMA);
            Ok(())
        }
    }
}

fn report(index: &TraceIndex) {
    use document_svg::fwtrace::LinkStatus;
    let count = |status: LinkStatus| index.links.iter().filter(|l| l.status == status).count();
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    println!(
        "Run {} ({}): {} on {}, {} from {}, drawing {}",
        index.run_id,
        match index.status {
            IndexStatus::Complete => "complete",
            IndexStatus::Partial => "partial",
            IndexStatus::Cancelled => "cancelled",
        },
        plural(index.operations.len(), "operation", "operations"),
        plural(index.elements.len(), "element", "elements"),
        plural(index.spans.len(), "span", "spans"),
        plural(
            index.streams.len().saturating_sub(1),
            "instruction stream",
            "instruction streams"
        ),
        index.source_check.replace('_', " ")
    );
    println!(
        "{} confirmed, {} probable, {} ambiguous links; {} unresolved",
        count(LinkStatus::Confirmed),
        count(LinkStatus::Probable),
        count(LinkStatus::Ambiguous),
        index.unresolved.len()
    );
    for flag in &index.flags {
        match &flag.subject {
            Some(subject) => println!("flag {} ({subject}): {}", flag.code, flag.message),
            None => println!("flag {}: {}", flag.code, flag.message),
        }
    }
}
