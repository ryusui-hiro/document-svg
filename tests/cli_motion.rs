//! `docsvg motion`: editable motion for still SVG assets.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

fn docsvg(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(arguments)
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap()
}

fn fixture(name: &str) -> String {
    Path::new("tests/fixtures/motion")
        .join(name)
        .display()
        .to_string()
}

fn ok(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn path(folder: &tempfile::TempDir, name: &str) -> PathBuf {
    folder.path().join(name)
}

#[test]
fn validate_passes_the_fixtures_and_names_unresolved_ids() {
    for name in ["logo", "icon", "caption"] {
        let out = ok(&docsvg(&[
            "motion",
            "validate",
            &fixture(&format!("{name}.svg")),
            &fixture(&format!("{name}.motion.json")),
        ]));
        assert!(out.contains("binding(s) resolve"), "{out}");
        assert!(!out.contains("not valid"), "{out}");
    }
    let folder = tempfile::tempdir().unwrap();
    let renamed = path(&folder, "logo.svg");
    std::fs::write(
        &renamed,
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(fixture("logo.svg")))
            .unwrap()
            .replace(r#"id="word""#, r#"id="wordmark""#),
    )
    .unwrap();
    let output = docsvg(&[
        "motion",
        "validate",
        renamed.to_str().unwrap(),
        &fixture("logo.motion.json"),
        "--json",
    ]);
    assert_eq!(output.status.code(), Some(1));
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["unresolved"], serde_json::json!(["word"]));
    assert_eq!(report["issues"][0]["code"], "unresolved-id");
}

#[test]
fn export_writes_svg_and_lottie_with_their_reports() {
    let folder = tempfile::tempdir().unwrap();
    let svg = path(&folder, "caption.svg");
    let out = ok(&docsvg(&[
        "motion",
        "export",
        &fixture("caption.svg"),
        &fixture("caption.motion.json"),
        "--output",
        svg.to_str().unwrap(),
        "--text",
        "name=佐藤 太郎",
        "--recolor",
        "#14213d=#7b1e3c",
        "--speed",
        "2",
    ]));
    assert!(out.contains("animated SVG"), "{out}");
    let written = std::fs::read_to_string(&svg).unwrap();
    assert!(written.contains("佐藤 太郎"));
    assert!(written.contains("#7b1e3c"));
    assert!(written.contains(r#"dur="0.6s""#));
    assert!(written.contains("<animateTransform"));
    let lottie = path(&folder, "caption.json");
    let output = docsvg(&[
        "motion",
        "export",
        &fixture("caption.svg"),
        &fixture("caption.motion.json"),
        "--output",
        lottie.to_str().unwrap(),
        "--json",
    ]);
    let report: Value = serde_json::from_str(&ok(&output)).unwrap();
    assert_eq!(report["format"], "lottie");
    assert!(
        report["dropped"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d.as_str().unwrap().contains("clip"))
    );
    let document: Value = serde_json::from_str(&std::fs::read_to_string(&lottie).unwrap()).unwrap();
    assert_eq!(document["fr"], 25.0);
    assert_eq!(document["op"], 30.0);
}

#[test]
fn frames_sample_draft_and_schema() {
    let folder = tempfile::tempdir().unwrap();
    let frames = path(&folder, "frames");
    let output = docsvg(&[
        "motion",
        "frames",
        &fixture("icon.svg"),
        &fixture("icon.motion.json"),
        "--output",
        frames.to_str().unwrap(),
        "--state",
        "success",
        "--width",
        "32",
        "--json",
    ]);
    let report: Value = serde_json::from_str(&ok(&output)).unwrap();
    assert_eq!(report["state"], "success");
    // 0.6 s at 20 fps, ends included.
    assert_eq!(report["frames"].as_array().unwrap().len(), 13);
    assert!(frames.join("frame-0013-0.600s.png").is_file());

    let out = ok(&docsvg(&[
        "motion",
        "sample",
        &fixture("logo.motion.json"),
        "--at",
        "0,1",
    ]));
    let samples: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        samples[1]["elements"][0]["scale"],
        serde_json::json!([1.0, 1.0])
    );

    let draft = path(&folder, "draft.json");
    ok(&docsvg(&[
        "motion",
        "draft",
        &fixture("icon.svg"),
        "--prompt",
        "成功したら弾む",
        "--state",
        "success",
        "--duration",
        "0.8",
        "--id",
        "check",
        "--output",
        draft.to_str().unwrap(),
    ]));
    ok(&docsvg(&[
        "motion",
        "validate",
        &fixture("icon.svg"),
        draft.to_str().unwrap(),
    ]));

    let schema: Value = serde_json::from_str(&ok(&docsvg(&["motion", "schema"]))).unwrap();
    assert_eq!(schema["properties"]["motion"]["const"], "1.0");
}

fn frames(dir: &Path, asset: &str, recipe: &str, extra: &[&str]) -> Output {
    let mut args = vec![
        "motion",
        "frames",
        asset,
        recipe,
        "--output",
        dir.to_str().unwrap(),
    ];
    args.extend_from_slice(extra);
    docsvg(&args)
}

fn frame_index(dir: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(dir.join("frames.index.json")).unwrap()).unwrap()
}

#[test]
fn frame_index_preserves_explicit_seconds_edits_and_source_bytes() {
    use document_svg::motion::sha256_hex;
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("caption.svg");
    let recipe = fixture("caption.motion.json");
    let edits = [
        "--speed",
        "2",
        "--amplitude",
        "0.5",
        "--width",
        "240",
        "--text",
        "name=佐藤 太郎",
        "--recolor",
        "#14213d=#7b1e3c",
    ];
    let mut args = edits.to_vec();
    args.extend(["--at", "0.4001,0.4002,0.05,0.4001", "--index", "--json"]);
    let dir = path(&folder, "first");
    let report: Value = serde_json::from_str(&ok(&frames(&dir, &asset, &recipe, &args))).unwrap();
    let index = frame_index(&dir);
    assert_eq!(index["schema"], "document-svg/motion-frame-index");
    assert_eq!(index["schema_version"], "1.0");
    assert_eq!(
        index["source"]["asset_sha256"],
        sha256_hex(&std::fs::read(&asset).unwrap())
    );
    assert_eq!(
        index["source"]["motion_sha256"],
        sha256_hex(&std::fs::read(&recipe).unwrap())
    );
    assert_eq!(index["sampling"], serde_json::json!({"mode":"explicit"}));
    assert_eq!(index["state"], "in");
    assert_eq!(index["state_duration_seconds"], 0.6);
    assert_eq!(index["loop"], false);
    assert_eq!(
        index["canvas"],
        serde_json::json!({"width":240,"height":60,"background":"transparent"})
    );
    assert_eq!(
        index["render"],
        serde_json::json!({"speed":2.0,"amplitude":0.5,"width":240,
       "text":[["name","佐藤 太郎"]],"recolor":[["#14213d","#7b1e3c"]]})
    );
    let other = path(&folder, "repeat");
    ok(&frames(&other, &asset, &recipe, &args));
    assert_eq!(
        std::fs::read(dir.join("frames.index.json")).unwrap(),
        std::fs::read(other.join("frames.index.json")).unwrap()
    );
    for (i, seconds) in [0.4001, 0.4002, 0.05, 0.4001].into_iter().enumerate() {
        let row = &index["frames"][i];
        assert_eq!(row["seconds"], seconds);
        assert_eq!(row["sequence"], i + 1);
        let filename = format!("frame-{:04}-{seconds:.3}s.png", i + 1);
        assert_eq!(row["png"], filename);
        assert_eq!(report["frames"][i]["seconds"], seconds);
        let bytes = std::fs::read(dir.join(&filename)).unwrap();
        assert_eq!(row["sha256"], sha256_hex(&bytes));
        assert_eq!(bytes, std::fs::read(other.join(&filename)).unwrap());
    }
    // Re-render a selected time with the existing interface, without an index.
    let single = path(&folder, "single");
    let mut one = edits.to_vec();
    let selected = &index["frames"][1];
    let at = selected["seconds"].to_string();
    one.extend(["--at", &at]);
    ok(&frames(&single, &asset, &recipe, &one));
    let png = std::fs::read(single.join("frame-0001-0.400s.png")).unwrap();
    assert_eq!(sha256_hex(&png), selected["sha256"]);
    assert!(!single.join("frames.index.json").exists());
    let pixels = image::load_from_memory(&png).unwrap().to_rgba8();
    assert_eq!(pixels.dimensions(), (240, 60));
    assert!(pixels.pixels().any(|p| p[3] == 0));
    assert!(pixels.pixels().any(|p| p[3] > 0));
}

#[test]
fn frame_index_reports_sampling_source_loop_and_diagnostics() {
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("icon.svg");
    let recipe = fixture("icon.motion.json");
    let dir = path(&folder, "loop");
    ok(&frames(&dir, &asset, &recipe, &["--index", "--fps", "2"]));
    let index = frame_index(&dir);
    assert_eq!(
        index["sampling"],
        serde_json::json!({"mode":"fps","fps":2.0,"source":"override"})
    );
    assert_eq!(index["loop"], true);
    assert_eq!(index["frames"].as_array().unwrap().len(), 4);
    assert_eq!(index["frames"][3]["seconds"], 1.5);
    let explicit = path(&folder, "endpoints");
    ok(&frames(
        &explicit,
        &asset,
        &recipe,
        &["--index", "--at", "0,2"],
    ));
    let rows = &frame_index(&explicit)["frames"];
    assert_eq!(rows[1]["seconds"], 2.0);
    assert_eq!(rows[0]["sha256"], rows[1]["sha256"]);
    let edited = path(&folder, "script.svg");
    let svg = std::fs::read_to_string(asset)
        .unwrap()
        .replace("</svg>", "<script>ignored()</script></svg>");
    std::fs::write(&edited, svg).unwrap();
    let dir = path(&folder, "notes");
    ok(&frames(
        &dir,
        edited.to_str().unwrap(),
        &recipe,
        &["--index", "--state", "success", "--width", "32"],
    ));
    let index = frame_index(&dir);
    assert_eq!(index["state"], "success");
    assert_eq!(
        index["sampling"],
        serde_json::json!({"mode":"fps","fps":20.0,"source":"motion"})
    );
    assert_eq!(index["frames"].as_array().unwrap().len(), 13);
    assert!(
        index["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("script(s)"))
    );
}

#[test]
fn failed_frames_do_not_publish_an_index_or_overwrite_a_previous_run() {
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("icon.svg");
    let recipe = fixture("icon.motion.json");
    let dir = path(&folder, "bad");
    for args in [
        &["--index", "--at", "0", "--fps", "25"][..],
        &["--index", "--fps", "121"],
        &["--index", "--width", "0"],
        &["--index", "--at", "0,NaN"],
    ] {
        assert!(!frames(&dir, &asset, &recipe, args).status.success());
        assert!(!dir.join("frames.index.json").exists());
    }
    let dir = path(&folder, "prior");
    ok(&frames(&dir, &asset, &recipe, &["--index", "--at", "0"]));
    let png = dir.join("frame-0001-0.000s.png");
    let old = std::fs::read(&png).unwrap();
    let index = frame_index(&dir);
    for args in [
        &["--at", "0", "--width", "20", "--index"][..],
        &["--at", "0", "--width", "20"],
    ] {
        assert!(!frames(&dir, &asset, &recipe, args).status.success());
        assert_eq!(std::fs::read(&png).unwrap(), old);
        assert_eq!(frame_index(&dir), index);
    }
    let dir = path(&folder, "unrelated");
    std::fs::create_dir(&dir).unwrap();
    let user_file = dir.join("frame-0002-1.000s.png");
    std::fs::write(&user_file, b"do not replace").unwrap();
    assert!(
        !frames(&dir, &asset, &recipe, &["--index", "--at", "0,1"])
            .status
            .success()
    );
    assert_eq!(std::fs::read(user_file).unwrap(), b"do not replace");
    assert!(!dir.join("frames.index.json").exists());
    assert!(!dir.join("frame-0001-0.000s.png").exists());
}

/// A small validator for exactly the keywords the frame index schema uses;
/// any other keyword fails, so the schema cannot outgrow the check.
fn check(root: &Value, schema: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    for key in schema.as_object().unwrap().keys() {
        assert!(
            [
                "$schema",
                "$id",
                "$defs",
                "$ref",
                "title",
                "description",
                "type",
                "const",
                "enum",
                "oneOf",
                "required",
                "properties",
                "additionalProperties",
                "items",
                "minItems",
                "maxItems",
                "minimum",
                "exclusiveMinimum",
                "minLength",
                "maxLength",
            ]
            .contains(&key.as_str()),
            "the test validator does not know {key}"
        );
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        let name = reference.strip_prefix("#/$defs/").unwrap();
        check(root, &root["$defs"][name], value, at, problems);
    }
    if let Some(kind) = schema.get("type") {
        let kinds: Vec<&str> = match kind {
            Value::String(one) => vec![one.as_str()],
            Value::Array(many) => many.iter().filter_map(Value::as_str).collect(),
            _ => panic!("type {kind}"),
        };
        let fits = kinds.iter().any(|kind| match *kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "integer" => value.is_u64() || value.is_i64(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            other => panic!("type {other}"),
        });
        if !fits {
            problems.push(format!("{at}: {value} is not {kinds:?}"));
            return;
        }
    }
    if let Some(constant) = schema.get("const")
        && constant != value
    {
        problems.push(format!("{at}: {value} is not {constant}"));
    }
    if let Some(options) = schema.get("enum").and_then(Value::as_array)
        && !options.contains(value)
    {
        problems.push(format!("{at}: {value} is not one of {options:?}"));
    }
    if let Some(choices) = schema.get("oneOf").and_then(Value::as_array) {
        let fitting = choices
            .iter()
            .filter(|choice| {
                let mut inner = Vec::new();
                check(root, choice, value, at, &mut inner);
                inner.is_empty()
            })
            .count();
        if fitting != 1 {
            problems.push(format!("{at}: {value} fits {fitting} of oneOf"));
        }
    }
    if let Some(number) = value.as_f64() {
        if let Some(minimum) = schema.get("minimum").and_then(Value::as_f64)
            && number < minimum
        {
            problems.push(format!("{at}: {number} is below {minimum}"));
        }
        if let Some(minimum) = schema.get("exclusiveMinimum").and_then(Value::as_f64)
            && number <= minimum
        {
            problems.push(format!("{at}: {number} is not above {minimum}"));
        }
    }
    if let Some(text) = value.as_str() {
        let length = text.chars().count() as u64;
        if let Some(minimum) = schema.get("minLength").and_then(Value::as_u64)
            && length < minimum
        {
            problems.push(format!("{at}: shorter than {minimum}"));
        }
        if let Some(maximum) = schema.get("maxLength").and_then(Value::as_u64)
            && length > maximum
        {
            problems.push(format!("{at}: longer than {maximum}"));
        }
    }
    if let Some(object) = value.as_object() {
        let properties = schema.get("properties").and_then(Value::as_object);
        for name in schema
            .get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if !object.contains_key(name.as_str().unwrap()) {
                problems.push(format!("{at}: {name} is missing"));
            }
        }
        for (name, item) in object {
            match properties.and_then(|p| p.get(name)) {
                Some(property) => check(root, property, item, &format!("{at}.{name}"), problems),
                None if schema.get("additionalProperties") == Some(&Value::Bool(false)) => {
                    problems.push(format!("{at}: {name} is not allowed"))
                }
                None => {}
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(minimum) = schema.get("minItems").and_then(Value::as_u64)
            && (items.len() as u64) < minimum
        {
            problems.push(format!("{at}: fewer than {minimum} items"));
        }
        if let Some(maximum) = schema.get("maxItems").and_then(Value::as_u64)
            && items.len() as u64 > maximum
        {
            problems.push(format!("{at}: more than {maximum} items"));
        }
        if let Some(item) = schema.get("items") {
            for (index, entry) in items.iter().enumerate() {
                check(root, item, entry, &format!("{at}[{index}]"), problems);
            }
        }
    }
}

fn index_problems(schema: &Value, index: &Value) -> Vec<String> {
    let mut problems = Vec::new();
    check(schema, schema, index, "$", &mut problems);
    problems
}

#[test]
fn frame_indexes_follow_their_published_schema() {
    let file = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("schemas/motion-frame-index-1.0.schema.json"),
    )
    .unwrap();
    assert_eq!(ok(&docsvg(&["motion", "schema", "--frame-index"])), file);
    assert_eq!(file, document_svg::motion::FRAME_INDEX_SCHEMA);
    let schema: Value = serde_json::from_str(&file).unwrap();
    assert_eq!(
        schema["properties"]["schema"]["const"],
        document_svg::motion::FRAME_INDEX_SCHEMA_NAME
    );
    let folder = tempfile::tempdir().unwrap();
    let runs: [(&str, &[&str]); 4] = [
        (
            "caption",
            &[
                "--at",
                "0.4001,0.4002,0.05",
                "--text",
                "name=佐藤 太郎",
                "--recolor",
                "#14213d=#7b1e3c",
                "--speed",
                "2",
                "--width",
                "120",
            ],
        ),
        ("icon", &["--fps", "3"]),
        ("icon", &["--state", "success", "--width", "16"]),
        ("logo", &["--at", "0", "--amplitude", "0.5"]),
    ];
    let mut indexes = Vec::new();
    for (number, (name, extra)) in runs.into_iter().enumerate() {
        let dir = path(&folder, &number.to_string());
        let mut args = vec!["--index"];
        args.extend_from_slice(extra);
        ok(&frames(
            &dir,
            &fixture(&format!("{name}.svg")),
            &fixture(&format!("{name}.motion.json")),
            &args,
        ));
        let index = frame_index(&dir);
        assert_eq!(index_problems(&schema, &index), Vec::<String>::new());
        for hash in [
            &index["source"]["asset_sha256"],
            &index["source"]["motion_sha256"],
            &index["frames"][0]["sha256"],
        ] {
            assert!(
                hash.as_str()
                    .unwrap()
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            );
        }
        indexes.push(index);
    }
    assert_eq!(indexes[0]["generator"]["name"], "docsvg");
    assert_eq!(
        indexes[0]["generator"]["version"],
        env!("CARGO_PKG_VERSION")
    );
    // What each edit did is kept beside what was asked for.
    let notes: Vec<&str> = indexes[0]["edit_notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert!(notes.iter().any(|n| n.contains("recoloured")), "{notes:?}");
    assert!(notes.iter().any(|n| n.contains("佐藤 太郎")), "{notes:?}");
    assert_eq!(indexes[1]["edit_notes"], serde_json::json!([]));

    // The validator rejects what the schema forbids.
    let good = &indexes[1];
    let broken = [
        (
            "explicit with a rate",
            "/sampling",
            serde_json::json!({"mode": "explicit", "fps": 3.0}),
        ),
        (
            "rate without a source",
            "/sampling",
            serde_json::json!({"mode": "fps", "fps": 3.0}),
        ),
        ("video PTS", "/frames/0/pts", serde_json::json!(0)),
        (
            "short hash",
            "/source/asset_sha256",
            serde_json::json!("abc"),
        ),
        (
            "text seconds",
            "/frames/0/seconds",
            serde_json::json!("0.333"),
        ),
        ("no frames", "/frames", serde_json::json!([])),
        ("other version", "/schema_version", serde_json::json!("2.0")),
    ];
    for (what, pointer, value) in broken {
        let mut bad = good.clone();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        bad.pointer_mut(parent)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), value);
        assert!(!index_problems(&schema, &bad).is_empty(), "{what}");
    }
    let mut missing = good.clone();
    missing["frames"][0]
        .as_object_mut()
        .unwrap()
        .remove("seconds");
    assert!(!index_problems(&schema, &missing).is_empty());
}

#[test]
fn frame_index_seconds_are_exact_whatever_the_names_or_numbers_say() {
    use document_svg::motion::sha256_hex;
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("icon.svg");
    let recipe = fixture("icon.motion.json");
    let even = path(&folder, "even");
    // A looping 2 s state every 1/3 s: six samples, the end (= the start) not drawn.
    ok(&frames(&even, &asset, &recipe, &["--index", "--fps", "3"]));
    let index = frame_index(&even);
    let rows = index["frames"].as_array().unwrap();
    assert_eq!(rows.len(), 6);
    let mut exact = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let seconds = row["seconds"].as_f64().unwrap();
        assert_eq!(row["sequence"], i + 1);
        assert!((seconds - i as f64 / 3.0).abs() < 1e-12);
        // The name shows the time to 3 decimals; the index keeps every digit.
        let shown: f64 = row["png"].as_str().unwrap()[11..]
            .trim_end_matches("s.png")
            .parse()
            .unwrap();
        assert_eq!(format!("{seconds:.3}"), format!("{shown:.3}"));
        if i % 3 != 0 {
            assert_ne!(seconds, shown, "{row}");
        }
        exact.push(row["seconds"].to_string());
    }
    assert!(exact[1].len() > "0.333".len(), "{exact:?}");

    // The same seconds given unevenly, out of order and repeated: each PNG
    // matches the evenly spaced one drawn at the same second, whatever its
    // sequence number or name.
    let order = [5, 0, 2, 2, 1];
    let at = order.map(|i| exact[i].clone()).join(",");
    let uneven = path(&folder, "uneven");
    ok(&frames(&uneven, &asset, &recipe, &["--index", "--at", &at]));
    let picked = frame_index(&uneven);
    assert_eq!(picked["sampling"], serde_json::json!({"mode": "explicit"}));
    assert_eq!(picked["loop"], true);
    for (position, &i) in order.iter().enumerate() {
        let row = &picked["frames"][position];
        assert_eq!(row["sequence"], position + 1);
        assert_eq!(row["seconds"], rows[i]["seconds"]);
        assert_eq!(row["sha256"], rows[i]["sha256"]);
        let png = std::fs::read(uneven.join(row["png"].as_str().unwrap())).unwrap();
        assert_eq!(sha256_hex(&png), rows[i]["sha256"].as_str().unwrap());
    }
    // The loop boundary: the end of a looping state draws its start.
    let boundary = path(&folder, "boundary");
    ok(&frames(
        &boundary,
        &asset,
        &recipe,
        &["--index", "--at", "2,0,1.9999"],
    ));
    let ends = &frame_index(&boundary)["frames"];
    assert_eq!(ends[0]["sha256"], rows[0]["sha256"]);
    assert_eq!(ends[1]["sha256"], rows[0]["sha256"]);
    assert_eq!(ends[0]["seconds"], 2.0);
    assert_eq!(ends[2]["seconds"], 1.9999);
    assert_eq!(ends[2]["png"], "frame-0003-2.000s.png");
}

#[test]
fn the_index_changes_neither_stdout_nor_the_pngs() {
    let folder = tempfile::tempdir().unwrap();
    let asset = fixture("caption.svg");
    let recipe = fixture("caption.motion.json");
    for json in [false, true] {
        let plain = path(&folder, &format!("plain-{json}"));
        let indexed = path(&folder, &format!("indexed-{json}"));
        let mut args = vec!["--at", "0.4001,0.4002", "--text", "name=佐藤 太郎"];
        if json {
            args.push("--json");
        }
        let before = ok(&frames(&plain, &asset, &recipe, &args));
        args.push("--index");
        let after = ok(&frames(&indexed, &asset, &recipe, &args));
        let plain_name = plain.to_str().unwrap();
        let indexed_name = indexed.to_str().unwrap();
        let (before, after) = if json {
            (
                before.replace(&plain_name.replace('\\', "\\\\"), "DIR"),
                after.replace(&indexed_name.replace('\\', "\\\\"), "DIR"),
            )
        } else {
            (
                before.replace(plain_name, "DIR"),
                after.replace(indexed_name, "DIR"),
            )
        };
        assert_eq!(before, after);
        for name in ["frame-0001-0.400s.png", "frame-0002-0.400s.png"] {
            assert_eq!(
                std::fs::read(plain.join(name)).unwrap(),
                std::fs::read(indexed.join(name)).unwrap()
            );
        }
        assert!(!plain.join("frames.index.json").exists());
        assert!(indexed.join("frames.index.json").is_file());
    }
}

#[test]
fn an_interrupted_run_leaves_no_index() {
    let folder = tempfile::tempdir().unwrap();
    let dir = path(&folder, "stopped");
    // 240 large frames take seconds; stop the run once the first PNG exists.
    let mut child = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args([
            "motion",
            "frames",
            &fixture("icon.svg"),
            &fixture("icon.motion.json"),
            "--output",
            dir.to_str().unwrap(),
            "--fps",
            "120",
            "--width",
            "1024",
            "--index",
        ])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !dir.join("frame-0001-0.000s.png").exists() {
        assert!(
            child.try_wait().unwrap().is_none(),
            "the run ended before its first frame"
        );
        assert!(start.elapsed() < std::time::Duration::from_secs(120));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    child.kill().unwrap();
    let status = child.wait().unwrap();
    assert!(!status.success());
    let names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n == "frames.index.json"), "{names:?}");
    assert!(names.len() < 240, "{names:?}");
    // The folder is not reused for an index: a retry needs a fresh one.
    assert!(
        !frames(
            &dir,
            &fixture("icon.svg"),
            &fixture("icon.motion.json"),
            &["--index", "--at", "0"]
        )
        .status
        .success()
    );
    assert!(!dir.join("frames.index.json").exists());
}
