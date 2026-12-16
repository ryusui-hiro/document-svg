//! Stand-ins for the point cloud readers when document-svg is built without
//! the `pointcloud` feature.
//!
//! The formats are still recognised, so a caller learns that the build
//! leaves them out instead of being told the file is unknown.

use std::path::Path;

use crate::convert::{ConvertOptions, PageConsumer};
use crate::error::{Error, Result};

fn missing_feature(format: &str) -> Error {
    Error::Unsupported(format!(
        "{format} input needs document-svg built with the `pointcloud` feature"
    ))
}

pub(crate) mod e57 {
    use super::*;

    pub(crate) fn looks_like_prefix(bytes: &[u8]) -> bool {
        bytes.starts_with(b"ASTM-E57")
    }

    pub(crate) fn convert(
        _path: &Path,
        _options: &ConvertOptions,
        _sink: &mut dyn PageConsumer,
    ) -> Result<Vec<String>> {
        Err(missing_feature("E57"))
    }
}

pub(crate) mod las {
    use super::*;

    pub(crate) fn convert(
        _path: &Path,
        _options: &ConvertOptions,
        _sink: &mut dyn PageConsumer,
    ) -> Result<Vec<String>> {
        Err(missing_feature("LAS"))
    }
}
