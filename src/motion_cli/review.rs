//! Read-only review against a specific exported set of sample times. Never
//! open a PNG, path or URL from a sidecar and never apply an edit.
use anyhow::{Context, ensure};
use document_svg::motion::{self, AssetInfo, Limits, Motion};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::io::Read;
use std::path::Path;

const SCHEMA: &str = "document-svg/motion-review";
const TIME_BASIS: &str = "index_sample_seconds";
const MAX_OBSERVATIONS: usize = 128;

#[derive(Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Source {
    asset_sha256: String,
    motion_sha256: String,
}

#[derive(Deserialize)]
struct Index {
    schema: String,
    schema_version: String,
    source: Source,
    state: String,
    frames: Vec<Frame>,
}

#[derive(Deserialize)]
struct Frame {
    sequence: usize,
    png: String,
    seconds: f64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    schema: String,
    schema_version: String,
    time_basis: String,
    index_sha256: String,
    source: Source,
    observations: Vec<Observation>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    start_seconds: f64,
    end_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    element_id: Option<String>,
    evidence: String,
    review_state: ReviewState,
    // Inert prose, not a patch or an instruction to execute.
    #[serde(skip_serializing_if = "Option::is_none")]
    suggested_edit: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum ReviewState {
    Pending,
    Accepted,
    Rejected,
}

fn read(path: &Path, limit: usize) -> anyhow::Result<Vec<u8>> {
    let f = std::fs::File::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    ensure!(
        f.metadata()?.is_file(),
        "expected a regular file: {}",
        path.display()
    );
    let mut bytes = Vec::new();
    f.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() <= limit,
        "{} exceeds {limit} bytes",
        path.display()
    );
    Ok(bytes)
}

fn hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn check_id(info: &AssetInfo, id: Option<&str>) -> Option<&'static str> {
    let Some(id) = id.filter(|id| !id.trim().is_empty()) else {
        return Some("no_element_id");
    };
    if id.contains(char::is_whitespace) {
        return Some("invalid_id");
    }
    if info.duplicate_ids.iter().any(|other| other == id) {
        return Some("ambiguous_id");
    }
    let Some(el) = info.elements.get(id) else {
        return Some("unknown_id");
    };
    if el.in_defs
        || !matches!(
            el.name.as_str(),
            "g" | "text"
                | "tspan"
                | "path"
                | "rect"
                | "circle"
                | "ellipse"
                | "polygon"
                | "polyline"
                | "line"
                | "image"
                | "use"
        )
    {
        return Some("unsupported_element");
    }
    None
}

pub(super) fn review(
    asset: &Path,
    recipe: &Path,
    index_path: &Path,
    sidecar: Option<&Path>,
) -> anyhow::Result<()> {
    let limits = Limits::default();
    let raw = read(index_path, limits.max_motion_bytes)?;
    let index: Index = serde_json::from_slice(&raw).context("invalid frame index")?;
    ensure!(
        index.schema == "document-svg/motion-frame-index" && index.schema_version == "1.0",
        "unsupported frame index"
    );
    ensure!(
        hash(&index.source.asset_sha256)
            && hash(&index.source.motion_sha256)
            && !index.state.is_empty(),
        "invalid frame source or state"
    );
    ensure!(
        (1..=limits.max_frames).contains(&index.frames.len()),
        "invalid frame count"
    );
    for (i, f) in index.frames.iter().enumerate() {
        ensure!(
            f.sequence == i + 1
                && f.seconds.is_finite()
                && f.seconds >= 0.
                && hash(&f.sha256)
                && f.png.starts_with(&format!("frame-{:04}-", f.sequence))
                && f.png.ends_with("s.png")
                && f.png
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'),
            "invalid frame {}",
            i + 1
        );
    }
    let digest = motion::sha256_hex(&raw);
    let svg = read(asset, limits.max_asset_bytes)?;
    let motion_bytes = read(recipe, limits.max_motion_bytes)?;
    let source = Source {
        asset_sha256: motion::sha256_hex(&svg),
        motion_sha256: motion::sha256_hex(&motion_bytes),
    };
    let review = sidecar
        .map(|path| -> anyhow::Result<Review> {
            serde_json::from_slice(&read(path, 1024 * 1024)?).context("invalid review")
        })
        .transpose()?;
    let mut stale = Vec::new();
    if index.source != source {
        stale.push("index_source_changed");
    }
    if let Some(ref r) = review {
        ensure!(
            r.schema == SCHEMA && r.schema_version == "1.0",
            "unsupported review schema"
        );
        ensure!(
            r.time_basis == TIME_BASIS,
            "expected index_sample_seconds; video timestamps or PTS require a separately verified mapping"
        );
        ensure!(
            hash(&r.index_sha256) && hash(&r.source.asset_sha256) && hash(&r.source.motion_sha256),
            "invalid review hash"
        );
        ensure!(
            (1..=MAX_OBSERVATIONS).contains(&r.observations.len()),
            "expected 1 to {MAX_OBSERVATIONS} observations"
        );
        for o in &r.observations {
            ensure!(
                o.start_seconds.is_finite()
                    && o.end_seconds.is_finite()
                    && o.start_seconds >= 0.
                    && o.end_seconds > o.start_seconds
                    && !o.evidence.trim().is_empty(),
                "each observation requires evidence and a non-empty [start,end) interval"
            );
        }
        if r.index_sha256 != digest {
            stale.push("index_changed");
        }
        if r.source != source {
            stale.push("review_source_changed");
        }
    }
    // Do not even parse new asset content when the revision is stale.
    if !stale.is_empty() {
        crate::write_json_report(
            &json!({"status":"stale","reasons":stale,"results":[],"index_sha256":digest,"source":source}),
        )?;
        std::process::exit(1);
    }
    let motion = Motion::from_json(std::str::from_utf8(&motion_bytes)?)?;
    let (_, state) = motion.state(Some(&index.state))?;
    let svg = if document_svg::svgz::is_compressed(&svg) {
        document_svg::svgz::decompress(&svg, limits.max_asset_bytes as u64)?
    } else {
        svg
    };
    let svg = String::from_utf8_lossy(&svg);
    ensure!(
        svg.len() <= limits.max_asset_bytes,
        "decoded SVG exceeds motion limit"
    );
    let info = AssetInfo::read_exact_ids(&svg).map_err(anyhow::Error::msg)?;
    let Some(review) = review else {
        return crate::write_json_report(&json!({
            "schema":SCHEMA,"schema_version":"1.0","time_basis":TIME_BASIS,
            "index_sha256":digest,"source":source,"observations":[]
        }));
    };
    let mut results = Vec::new();
    let mut complete = true;
    for observation in review.observations {
        let times = observation.start_seconds..observation.end_seconds;
        // The array may be non-monotone and contain repeated seconds. Preserve
        // all matching sequence numbers; don't guess an interval or loop phase.
        let samples: Vec<_> = index
            .frames
            .iter()
            .filter(|f| times.contains(&f.seconds))
            .map(|f| f.sequence)
            .collect();
        let reason = check_id(&info, observation.element_id.as_deref())
            .or_else(|| samples.is_empty().then_some("no_sample"));
        if let Some(reason) = reason {
            complete = false;
            results.push(json!({"status":"unresolved","reason":reason,"observation":observation}));
        } else {
            let id = observation.element_id.as_deref().expect("checked above");
            let tracked = state.tracks.iter().any(|t| t.target == id);
            results.push(json!({"status":"matched","observation":observation,"sequences":samples,"tracked_in_state":tracked}));
        }
    }
    crate::write_json_report(&json!({"status":if complete{"matched"}else{"unresolved"},
        "index_sha256":digest,"source":source,"state":index.state,"time_basis":TIME_BASIS,
        "results":results}))?;
    if !complete {
        std::process::exit(1);
    }
    Ok(())
}
