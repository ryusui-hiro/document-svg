//! The hash of a whole plugin folder, for a managed policy that pins one.

use std::fmt::Write as _;
use std::fs;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::digest::{hex, sha256_hex};

/// Most files and folders a folder that is hashed may hold.
const MAX_ENTRIES: usize = 10_000;
/// Most bytes its files may hold together.
const MAX_BYTES: u64 = 256 * 1024 * 1024;

/// The SHA-256 of every file below a folder.
#[derive(Debug)]
pub(crate) struct FolderDigest {
    /// The hash of the whole folder.
    pub(crate) sha256: String,
    /// The hash of the one file the caller asked about, when it is there.
    pub(crate) file_sha256: Option<String>,
}

/// Hashes the folder `root`: the SHA-256 of one line per file, in the byte
/// order of the paths, each `<sha256 of the file>  ./<path>` as `sha256sum`
/// prints it. An administrator can therefore compute the value without
/// `docsvg`:
///
/// ```text
/// find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum
/// ```
///
/// Every file counts, hidden ones too. What the lines could not describe
/// faithfully is refused rather than passed over: symbolic links, which can
/// point out of the folder; devices, sockets and pipes; and names that are
/// not UTF-8 or hold a backslash or a control character, which `sha256sum`
/// writes in another way. `file` is a path below `root` with `/` between
/// its parts.
pub(crate) fn hash_folder(root: &Path, file: &str) -> Result<FolderDigest, String> {
    hash_folder_within(root, file, MAX_ENTRIES, MAX_BYTES)
}

fn hash_folder_within(
    root: &Path,
    file: &str,
    max_entries: usize,
    max_bytes: u64,
) -> Result<FolderDigest, String> {
    let mut files: Vec<String> = Vec::new();
    let mut folders = vec![String::new()];
    let mut entries_seen = 0_usize;
    while let Some(folder) = folders.pop() {
        let unreadable = |error: std::io::Error| format!("./{folder} cannot be read: {error}");
        for entry in fs::read_dir(root.join(&folder)).map_err(unreadable)? {
            let entry = entry.map_err(unreadable)?;
            entries_seen += 1;
            if entries_seen > max_entries {
                return Err(format!(
                    "it holds more than {max_entries} files and folders"
                ));
            }
            let name = entry.file_name();
            let name = name
                .to_str()
                .filter(|name| !name.contains('\\') && !name.chars().any(char::is_control))
                .ok_or_else(|| {
                    format!(
                        "the name {name:?} in ./{folder} is not UTF-8 or holds a backslash or a control character"
                    )
                })?;
            let path = if folder.is_empty() {
                name.to_owned()
            } else {
                format!("{folder}/{name}")
            };
            // The type of the entry itself; a link is not followed.
            let kind = entry
                .file_type()
                .map_err(|error| format!("./{path} cannot be read: {error}"))?;
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file() {
                files.push(path);
            } else if kind.is_symlink() {
                return Err(format!("./{path} is a symbolic link"));
            } else {
                return Err(format!("./{path} is not a regular file"));
            }
        }
    }
    files.sort_unstable();

    let mut list = String::new();
    let mut remaining = max_bytes;
    let mut file_sha256 = None;
    for path in &files {
        let unreadable = |error: std::io::Error| format!("./{path} cannot be read: {error}");
        let mut reader = fs::File::open(root.join(path))
            .map_err(unreadable)?
            .take(remaining.saturating_add(1));
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        loop {
            let read = match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(unreadable(error)),
            };
            remaining = remaining
                .checked_sub(read as u64)
                .ok_or_else(|| format!("its files hold more than {max_bytes} bytes"))?;
            hasher.update(&buffer[..read]);
        }
        let digest = hex(&hasher.finalize());
        let _ = writeln!(list, "{digest}  ./{path}");
        if path == file {
            file_sha256 = Some(digest);
        }
    }
    Ok(FolderDigest {
        sha256: sha256_hex(list.as_bytes()),
        file_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let directory = tempfile::tempdir().unwrap();
        for (path, content) in files {
            let path = directory.path().join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        }
        directory
    }

    fn hash(directory: &tempfile::TempDir) -> String {
        hash_folder(directory.path(), "").unwrap().sha256
    }

    #[test]
    fn the_hash_is_that_of_the_list_sha256sum_prints() {
        // `a-b` sorts before `a/b`, and `a/b` before `a0`: the order is that
        // of the whole path's bytes, not of folder after folder.
        let directory = folder(&[("a0", ""), ("a/b", "abc"), ("a-b", "")]);
        let empty = sha256_hex(b"");
        let abc = sha256_hex(b"abc");
        let list = format!("{empty}  ./a-b\n{abc}  ./a/b\n{empty}  ./a0\n");
        let digest = hash_folder(directory.path(), "a/b").unwrap();
        assert_eq!(digest.sha256, sha256_hex(list.as_bytes()));
        assert_eq!(digest.file_sha256, Some(abc));
        assert_eq!(
            hash_folder(directory.path(), "gone").unwrap().file_sha256,
            None
        );
    }

    #[test]
    fn any_change_to_a_file_changes_the_hash() {
        let files = [("read.py", "one"), (".hidden/data", "two")];
        let original = hash(&folder(&files));
        assert_eq!(hash(&folder(&files)), original);
        for changed in [
            &[("read.py", "ONE"), (".hidden/data", "two")][..],
            &[("read.py", "one"), (".hidden/data", "TWO")],
            &[("read2.py", "one"), (".hidden/data", "two")],
            &[("read.py", "one"), ("hidden/data", "two")],
            &[("read.py", "one")],
            &[("read.py", "one"), (".hidden/data", "two"), ("json.py", "")],
        ] {
            assert_ne!(hash(&folder(changed)), original, "{changed:?}");
        }
    }

    #[test]
    fn a_folder_past_a_limit_is_refused() {
        let directory = folder(&[("a/one", "12345"), ("two", "12345")]);
        let hash = |entries, bytes| hash_folder_within(directory.path(), "", entries, bytes);
        assert!(hash(3, 10).is_ok());
        assert!(hash(2, 10).unwrap_err().contains("more than 2 files"));
        assert!(hash(3, 9).unwrap_err().contains("more than 9 bytes"));
    }

    #[cfg(unix)]
    #[test]
    fn what_the_list_cannot_describe_is_refused() {
        let outside = folder(&[("target", "x")]);
        for (name, target) in [
            ("file", outside.path().join("target")),
            ("folder", outside.path().into()),
        ] {
            let directory = folder(&[("read.py", "")]);
            std::os::unix::fs::symlink(target, directory.path().join(name)).unwrap();
            let error = hash_folder(directory.path(), "").unwrap_err();
            assert_eq!(error, format!("./{name} is a symbolic link"));
        }
        let socket = folder(&[]);
        let _listener = std::os::unix::net::UnixListener::bind(socket.path().join("s")).unwrap();
        let error = hash_folder(socket.path(), "").unwrap_err();
        assert_eq!(error, "./s is not a regular file");
        for name in ["back\\slash", "new\nline"] {
            let error = hash_folder(folder(&[(name, "")]).path(), "").unwrap_err();
            assert!(error.contains("control character"), "{error}");
        }
    }
}
