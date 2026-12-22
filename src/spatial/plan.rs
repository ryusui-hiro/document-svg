//! A written map to compare measured points with.

use std::path::Path;

use super::nav2::{Image, MapYaml};
use super::raster::Shape;
use super::{MAP_YAML, Manifest, Occupancy, Region, RegionClass, load_manifest, manifest_path};
use super::{nav2, region_shapes};
use crate::error::{Error, Result};

/// A map folder with its image and its areas in the map frame.
pub(crate) struct Plan {
    pub manifest: Manifest,
    yaml: MapYaml,
    image: Image,
    shapes: Vec<Vec<Shape>>,
}

fn read_image(dir: &Path, name: &str) -> Result<(MapYaml, Image)> {
    let yaml =
        nav2::read_yaml(&std::fs::read_to_string(dir.join(name))?).map_err(Error::InvalidInput)?;
    let image =
        nav2::read_pgm(&std::fs::read(dir.join(&yaml.image))?).map_err(Error::InvalidInput)?;
    Ok((yaml, image))
}

impl Plan {
    /// Opens a map that reads back as it was written.
    pub fn open(path: &Path) -> Result<Self> {
        let readback = super::verify(path)?;
        if !readback.passed {
            return Err(Error::InvalidInput(format!(
                "{} does not read back as written; run docsvg spatial verify",
                path.display()
            )));
        }
        let manifest = load_manifest(path)?;
        let dir = manifest_path(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let Some(matrix) = manifest.frame.drawing_to_map else {
            return Err(Error::InvalidInput("no map was written".into()));
        };
        let (yaml, image) = read_image(&dir, MAP_YAML)?;
        let shapes = manifest
            .regions
            .iter()
            .map(|region| {
                if region.class.is_pose() {
                    Vec::new()
                } else {
                    region_shapes(region, matrix)
                }
            })
            .collect();
        Ok(Self {
            manifest,
            yaml,
            image,
            shapes,
        })
    }

    /// The keepout mask, when the map has one.
    pub fn mask(path: &Path, manifest: &Manifest) -> Result<Option<(MapYaml, Image)>> {
        let Some(keepout) = manifest.nav2.as_ref().and_then(|nav| nav.keepout.as_ref()) else {
            return Ok(None);
        };
        let file = manifest_path(path);
        read_image(file.parent().unwrap_or(Path::new("")), &keepout.mask_yaml).map(Some)
    }

    pub fn state(&self, point: [f64; 2]) -> Option<Occupancy> {
        self.yaml.occupancy_at(&self.image, point)
    }

    /// Whether the map has an occupied cell within `reach` metres.
    pub fn occupied_within(&self, point: [f64; 2], reach: f64) -> bool {
        let step = self.yaml.resolution;
        let steps = (reach / step).ceil() as i64;
        (-steps..=steps).any(|i| {
            (-steps..=steps).any(|j| {
                let (dx, dy) = (i as f64 * step, j as f64 * step);
                dx.hypot(dy) <= reach
                    && self.state([point[0] + dx, point[1] + dy]) == Some(Occupancy::Occupied)
            })
        })
    }

    /// The regions of `class` that `point` is in, or within `reach` of.
    pub fn regions_at(&self, class: RegionClass, point: [f64; 2], reach: f64) -> Vec<&Region> {
        self.manifest
            .regions
            .iter()
            .zip(&self.shapes)
            .filter(|(region, shapes)| {
                region.class == class
                    && shapes.iter().any(|shape| {
                        shape.contains(point)
                            || (reach > 0.0 && shape.boundary_distance(point) <= reach)
                    })
            })
            .map(|(region, _)| region)
            .collect()
    }
}
