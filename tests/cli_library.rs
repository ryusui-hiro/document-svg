use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    library: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        Self {
            library: root.join("library"),
            root,
            _dir: dir,
        }
    }

    fn file(&self, name: &str, text: &str) -> PathBuf {
        let path = self.root.join(name);
        std::fs::write(&path, text).unwrap();
        path
    }

    fn run(&self, arguments: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_docsvg"))
            .arg("library")
            .args(arguments)
            .env("DOCSVG_LIBRARY", &self.library)
            .output()
            .unwrap()
    }

    fn ok(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        assert!(
            output.status.success(),
            "docsvg library {arguments:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    fn json(&self, arguments: &[&str]) -> Value {
        serde_json::from_str(&self.ok(arguments)).unwrap()
    }

    fn add(&self, path: &Path, extra: &[&str]) -> Value {
        let mut arguments = vec!["add", path.to_str().unwrap(), "--json"];
        arguments.extend_from_slice(extra);
        self.json(&arguments)
    }
}

const TABLE: &str = "name,amount\napples,3\npears,5\n";

#[test]
fn adding_converts_once_and_reuses_the_entry() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);

    let first = fixture.add(&input, &["--tag", "groceries"]);
    assert_eq!(first["reused"], false);
    assert!(first["report"]["page_count"].as_u64().unwrap() >= 1);
    let entry = &first["entry"];
    let id = entry["id"].as_str().unwrap();
    assert_eq!(id.len(), 16);
    assert_eq!(entry["title"], "fruit.csv");
    assert_eq!(entry["tags"], serde_json::json!(["groceries"]));
    assert_eq!(entry["source"]["name"], "fruit.csv");
    assert_eq!(entry["source"]["bytes"], TABLE.len() as u64);
    assert_eq!(entry["source"]["sha256"].as_str().unwrap().len(), 64);
    assert_eq!(entry["docsvg_version"], env!("CARGO_PKG_VERSION"));

    let directory = PathBuf::from(first["directory"].as_str().unwrap());
    assert_eq!(directory, fixture.library.join("entries").join(id));
    for page in entry["pages"].as_array().unwrap() {
        assert!(directory.join(page.as_str().unwrap()).is_file());
    }
    // The stored report names the entry folder, not the staging folder.
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join("conversion.json")).unwrap())
            .unwrap();
    assert_eq!(
        Path::new(report["output_directory"].as_str().unwrap()),
        directory
    );

    let again = fixture.add(&input, &[]);
    assert_eq!(again["reused"], true);
    assert!(again["report"].is_null());
    assert_eq!(again["entry"]["id"], id);

    // The same bytes under another name are the same entry.
    let copy = fixture.file("copy.csv", TABLE);
    assert_eq!(fixture.add(&copy, &[])["entry"]["id"], id);

    // Options that change the drawing make a new entry; limits do not.
    assert_eq!(
        fixture.add(&input, &["--max-pages", "50"])["entry"]["id"],
        id
    );
    let other = fixture.add(&input, &["--precision", "2"]);
    assert_eq!(other["reused"], false);
    assert_ne!(other["entry"]["id"], id);
    assert_eq!(
        fixture.json(&["list", "--json"]).as_array().unwrap().len(),
        2
    );
}

#[test]
fn list_show_path_and_find_reference_entries() {
    let fixture = Fixture::new();
    let fruit = fixture.file("fruit.csv", TABLE);
    let tools = fixture.file("tools.csv", "tool,count\nhammer,1\n");
    let id = fixture.add(&fruit, &["--title", "Quarterly fruit", "--tag", "food"])["entry"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    fixture.add(&tools, &[]);

    let all = fixture.json(&["list", "--json"]);
    assert_eq!(all.as_array().unwrap().len(), 2);
    let found = fixture.json(&["list", "FRUIT", "--json"]);
    assert_eq!(found.as_array().unwrap().len(), 1);
    assert_eq!(found[0]["id"], id.as_str());
    assert_eq!(
        fixture.json(&["list", "food", "--json"])[0]["id"],
        id.as_str()
    );
    assert!(fixture.ok(&["list"]).contains("Quarterly fruit  [food]"));

    let shown = fixture.json(&["show", &id[..6], "--json"]);
    assert_eq!(shown["title"], "Quarterly fruit");

    let folder = fixture.ok(&["path", &id[..5]]);
    assert_eq!(
        Path::new(folder.trim()),
        fixture.library.join("entries").join(&id)
    );
    let page = fixture.ok(&["path", &id, "--page", "1"]);
    assert!(Path::new(page.trim()).is_file());
    assert!(page.trim().ends_with("page-0001.svg"));
    let missing = fixture.run(&["path", &id, "--page", "99"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stderr).contains("there is no page 99"));

    let same_bytes = fixture.file("renamed.csv", TABLE);
    let hits = fixture.json(&["find", same_bytes.to_str().unwrap(), "--json"]);
    assert_eq!(hits.as_array().unwrap().len(), 1);
    assert_eq!(hits[0]["id"], id.as_str());
    let stranger = fixture.file("new.csv", "a,b\n1,2\n");
    let miss = fixture.run(&["find", stranger.to_str().unwrap()]);
    assert_eq!(miss.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&miss.stderr).contains("is not in the library"));
}

#[test]
fn edit_export_and_remove() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let id = fixture.add(&input, &["--tag", "draft"])["entry"]["id"]
        .as_str()
        .unwrap()
        .to_string();

    fixture.ok(&[
        "edit", &id, "--title", "Final", "--tag", "final", "--untag", "draft",
    ]);
    let entry = fixture.json(&["show", &id, "--json"]);
    assert_eq!(entry["title"], "Final");
    assert_eq!(entry["tags"], serde_json::json!(["final"]));

    // Adding again with labels updates the existing entry.
    let relabelled = fixture.add(&input, &["--tag", "shared"]);
    assert_eq!(relabelled["reused"], true);
    assert_eq!(
        relabelled["entry"]["tags"],
        serde_json::json!(["final", "shared"])
    );

    let export = fixture.root.join("export");
    fixture.ok(&["export", &id, "--output", export.to_str().unwrap()]);
    assert!(export.join("page-0001.svg").is_file());
    assert!(export.join("conversion.json").is_file());
    assert!(!export.join("entry.json").exists());
    let again = fixture.run(&["export", &id, "--output", export.to_str().unwrap()]);
    assert!(
        !again.status.success(),
        "export must not write into a full folder"
    );

    fixture.ok(&["remove", &id]);
    assert!(!fixture.library.join("entries").join(&id).exists());
    assert!(
        fixture
            .json(&["list", "--json"])
            .as_array()
            .unwrap()
            .is_empty()
    );
    let leftovers: Vec<_> = std::fs::read_dir(fixture.library.join("entries"))
        .unwrap()
        .collect();
    assert!(leftovers.is_empty(), "removal left {leftovers:?}");
}

#[test]
fn keep_source_and_refresh() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let first = fixture.add(&input, &["--keep-source", "--title", "Kept"]);
    let id = first["entry"]["id"].as_str().unwrap().to_string();
    assert_eq!(first["entry"]["kept_source"], "source/fruit.csv");
    let directory = PathBuf::from(first["directory"].as_str().unwrap());
    assert_eq!(
        std::fs::read_to_string(directory.join("source/fruit.csv")).unwrap(),
        TABLE
    );

    let refreshed = fixture.add(&input, &["--refresh"]);
    assert_eq!(refreshed["reused"], false);
    assert_eq!(refreshed["entry"]["id"], id.as_str());
    // A refresh keeps the title and tags it is not told to change.
    assert_eq!(refreshed["entry"]["title"], "Kept");
    assert!(refreshed["entry"]["kept_source"].is_null());
    assert!(!directory.join("source").exists());
}

#[test]
fn ids_are_checked_before_they_name_a_folder() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    fixture.add(&input, &[]);
    for bad in ["../..", "zz", "abc", "0123456789abcdef0", "..%2f", ""] {
        let output = fixture.run(&["show", bad]);
        assert!(!output.status.success(), "{bad:?} was accepted");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("hex characters"),
            "{bad:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let output = fixture.run(&["show", "ffff"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("no library entry ffff"));
}

#[test]
fn an_entry_json_naming_another_id_is_not_used() {
    // `remove` and `edit` find the folder from the id inside entry.json, so
    // a copied-in entry claiming "../../victim" used to delete that folder.
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let added = fixture.add(&input, &[]);
    let directory = PathBuf::from(added["directory"].as_str().unwrap());
    let victim = fixture.root.join("victim");
    std::fs::create_dir(&victim).unwrap();
    std::fs::write(victim.join("keep.txt"), "keep").unwrap();

    let mut entry: Value =
        serde_json::from_str(&std::fs::read_to_string(directory.join("entry.json")).unwrap())
            .unwrap();
    entry["id"] = Value::from("../../victim");
    let foreign = fixture.library.join("entries").join("0123456789abcdef");
    std::fs::create_dir(&foreign).unwrap();
    std::fs::write(foreign.join("entry.json"), entry.to_string()).unwrap();

    for arguments in [
        vec!["remove", "0123456789abcdef"],
        vec!["edit", "0123456789abcdef", "--title", "x"],
        vec!["show", "0123456789abcdef"],
    ] {
        let output = fixture.run(&arguments);
        assert!(!output.status.success(), "{arguments:?} was accepted");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("was not used"),
            "{arguments:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(
        std::fs::read_to_string(victim.join("keep.txt")).unwrap(),
        "keep"
    );
    assert!(foreign.join("entry.json").exists());
}

#[test]
fn refresh_replaces_an_unreadable_entry() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let added = fixture.add(&input, &[]);
    let id = added["entry"]["id"].as_str().unwrap().to_string();
    let directory = PathBuf::from(added["directory"].as_str().unwrap());
    std::fs::write(directory.join("entry.json"), "not json").unwrap();

    let refreshed = fixture.add(&input, &["--refresh"]);
    assert_eq!(refreshed["reused"], false);
    assert_eq!(refreshed["entry"]["id"], id.as_str());
    assert_eq!(refreshed["entry"]["title"], "fruit.csv");
    fixture.ok(&["show", &id]);
}

#[test]
fn unreadable_and_foreign_folders_are_skipped() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    fixture.add(&input, &[]);
    let entries = fixture.library.join("entries");
    std::fs::create_dir(entries.join("0000000000000000")).unwrap();
    std::fs::create_dir(entries.join("broken")).unwrap();
    std::fs::write(entries.join("broken/entry.json"), "{").unwrap();

    let output = fixture.run(&["list"]);
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).lines().count(), 1);
    assert!(String::from_utf8_lossy(&output.stderr).contains("skipped 2 folder(s)"));
}

#[test]
fn labels_are_bounded() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let long = "x".repeat(201);
    let output = fixture.run(&["add", input.to_str().unwrap(), "--title", &long]);
    assert!(!output.status.success());
    let output = fixture.run(&["add", input.to_str().unwrap(), "--tag", "  "]);
    assert!(!output.status.success());
    let entry = fixture.add(&input, &["--title", "line\nbreak"]);
    assert_eq!(entry["entry"]["title"], "line break");
}

#[cfg(unix)]
#[test]
fn the_library_is_private_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    fixture.add(&input, &[]);
    for folder in [fixture.library.clone(), fixture.library.join("entries")] {
        let mode = std::fs::metadata(&folder).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", folder.display());
    }
}

#[test]
fn library_option_overrides_the_environment() {
    let fixture = Fixture::new();
    let input = fixture.file("fruit.csv", TABLE);
    let elsewhere = fixture.root.join("elsewhere");
    let output = Command::new(env!("CARGO_BIN_EXE_docsvg"))
        .args(["library", "--library", elsewhere.to_str().unwrap(), "add"])
        .arg(&input)
        .env("DOCSVG_LIBRARY", &fixture.library)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(elsewhere.join("entries").is_dir());
    assert!(!fixture.library.exists());
}
