//! Bounded reading of ZIP entries for formats that open the archive
//! themselves instead of going through [`super::ZipPackage`].
//!
//! Each such reader had its own copy of the same checks: an entry's declared
//! size, the bytes it really expands to, and a running total for the whole
//! document. [`ZipBudget`] keeps those checks and their messages in one place.

use std::io::{Read, Seek};

use zip::ZipArchive;
use zip::read::ZipFile;

use crate::error::{Error, Result};

/// Size limits for the entries read out of one archive, with the running
/// total of what has been read so far.
pub(crate) struct ZipBudget {
    format: &'static str,
    max_entry_bytes: u64,
    max_total_bytes: u64,
    used_bytes: u64,
}

impl ZipBudget {
    /// `format` names the format in error messages, such as `"IDML"`.
    /// Pass `u64::MAX` as `max_total_bytes` for a format that only limits
    /// single entries.
    pub(crate) fn new(format: &'static str, max_entry_bytes: u64, max_total_bytes: u64) -> Self {
        Self {
            format,
            max_entry_bytes,
            max_total_bytes,
            used_bytes: 0,
        }
    }

    /// Bytes read so far through this budget.
    #[cfg(test)]
    pub(crate) fn used_bytes(&self) -> u64 {
        self.used_bytes
    }

    /// Read the entry called `name`; a missing entry is reported as invalid
    /// input that names the part.
    pub(crate) fn read_named<R: Read + Seek>(
        &mut self,
        archive: &mut ZipArchive<R>,
        name: &str,
    ) -> Result<Vec<u8>> {
        let mut entry = archive.by_name(name).map_err(|error| match error {
            zip::result::ZipError::FileNotFound => {
                Error::InvalidInput(format!("{} is missing package part {name}", self.format))
            }
            error => error.into(),
        })?;
        self.read_entry(&mut entry, name)
    }

    /// Read an entry already opened from the archive.
    pub(crate) fn read_entry<R: Read>(
        &mut self,
        entry: &mut ZipFile<'_, R>,
        name: &str,
    ) -> Result<Vec<u8>> {
        let format = self.format;
        if entry.is_dir() {
            return Err(Error::InvalidInput(format!(
                "{format} entry '{name}' is a folder, not a part"
            )));
        }
        let limit = self.max_entry_bytes;
        let declared = entry.size();
        if declared > limit {
            return Err(Error::LimitExceeded(format!(
                "{format} entry '{name}' exceeds {limit} bytes"
            )));
        }
        let mut data = Vec::with_capacity(declared.min(8 * 1024 * 1024) as usize);
        entry
            .by_ref()
            .take(limit.saturating_add(1))
            .read_to_end(&mut data)?;
        if data.len() as u64 > limit {
            return Err(Error::LimitExceeded(format!(
                "{format} entry '{name}' expands beyond {limit} bytes"
            )));
        }
        self.used_bytes = self.used_bytes.saturating_add(data.len() as u64);
        if self.used_bytes > self.max_total_bytes {
            let total = self.max_total_bytes;
            return Err(Error::LimitExceeded(format!(
                "{format} expanded entries exceed {total} bytes"
            )));
        }
        Ok(data)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use super::ZipBudget;
    use crate::error::Error;

    fn archive(entries: &[(&str, &[u8])]) -> zip::ZipArchive<Cursor<Vec<u8>>> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in entries {
            writer
                .start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        zip::ZipArchive::new(Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn reads_entries_and_counts_their_bytes() {
        let mut archive = archive(&[("a.xml", b"<a/>"), ("b.xml", b"<bb/>")]);
        let mut budget = ZipBudget::new("TEST", 16, 64);
        assert_eq!(budget.read_named(&mut archive, "a.xml").unwrap(), b"<a/>");
        assert_eq!(budget.read_named(&mut archive, "b.xml").unwrap(), b"<bb/>");
        assert_eq!(budget.used_bytes(), 9);
        let missing = budget.read_named(&mut archive, "missing.xml").unwrap_err();
        assert!(
            missing
                .to_string()
                .contains("TEST is missing package part missing.xml"),
            "{missing}"
        );
    }

    #[test]
    fn rejects_an_entry_over_the_entry_limit() {
        let mut archive = archive(&[("big.xml", &[b'x'; 32])]);
        let mut budget = ZipBudget::new("TEST", 16, 64);
        let error = budget.read_named(&mut archive, "big.xml").unwrap_err();
        assert!(matches!(error, Error::LimitExceeded(_)));
        assert!(
            error.to_string().contains("TEST entry 'big.xml'"),
            "{error}"
        );
    }

    #[test]
    fn rejects_entries_that_together_pass_the_total_limit() {
        let mut archive = archive(&[("a.xml", &[b'a'; 10]), ("b.xml", &[b'b'; 10])]);
        let mut budget = ZipBudget::new("TEST", 16, 15);
        budget.read_named(&mut archive, "a.xml").unwrap();
        let error = budget.read_named(&mut archive, "b.xml").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("TEST expanded entries exceed 15"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_folder_entry() {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .add_directory("Contents/", zip::write::SimpleFileOptions::default())
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut budget = ZipBudget::new("TEST", 16, 64);
        let error = budget.read_named(&mut archive, "Contents/").unwrap_err();
        assert!(error.to_string().contains("is a folder"), "{error}");
    }

    #[test]
    fn reads_an_entry_opened_by_index() {
        let mut archive = archive(&[("only.xml", b"<only/>")]);
        let mut budget = ZipBudget::new("TEST", 16, u64::MAX);
        let mut entry = archive.by_index(0).unwrap();
        assert_eq!(
            budget.read_entry(&mut entry, "only.xml").unwrap(),
            b"<only/>"
        );
    }
}
