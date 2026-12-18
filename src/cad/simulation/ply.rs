//! Stanford PLY reader (ASCII vertices and faces).

use std::collections::HashMap;

use super::{MeshCell, MeshNode};
use crate::error::Result;

pub(super) fn parse_ply(text: &str) -> Result<(HashMap<usize, MeshNode>, Vec<MeshCell>, String)> {
    let mut nodes = HashMap::new();
    let mut cells = Vec::new();
    let mut title = "Stanford PLY Dataset".to_string();

    let mut num_verts = 0;
    let mut num_faces = 0;
    let in_header = true;
    let mut vert_props: Vec<String> = Vec::new();

    let mut lines = text.lines();

    for line in lines.by_ref() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }

        if in_header {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            if parts[0] == "comment" && parts.len() > 1 {
                title = parts[1..].join(" ");
            } else if parts[0] == "element" && parts.len() >= 3 {
                if parts[1] == "vertex" {
                    num_verts = parts[2].parse().unwrap_or(0);
                } else if parts[1] == "face" {
                    num_faces = parts[2].parse().unwrap_or(0);
                }
            } else if parts[0] == "property" && parts.len() >= 3 && num_faces == 0 {
                vert_props.push(parts[2].to_string());
            } else if line == "end_header" {
                break;
            }
        }
    }

    let x_idx = vert_props.iter().position(|p| p == "x").unwrap_or(0);
    let y_idx = vert_props.iter().position(|p| p == "y").unwrap_or(1);
    let z_idx = vert_props.iter().position(|p| p == "z").unwrap_or(2);

    for idx in 0..num_verts {
        if let Some(line) = lines.next() {
            let nums: Vec<f64> = line
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if nums.len() > y_idx {
                let x = nums.get(x_idx).copied().unwrap_or(0.0);
                let y = nums.get(y_idx).copied().unwrap_or(0.0);
                let z = nums.get(z_idx).copied().unwrap_or(0.0);
                let proj_x = (x - y) * 0.8660254;
                let proj_y = (x + y) * 0.5 - z;
                nodes.insert(
                    idx,
                    MeshNode {
                        x: proj_x,
                        y: proj_y,
                        scalar: None,
                    },
                );
            }
        }
    }

    for _ in 0..num_faces {
        if let Some(line) = lines.next() {
            let parts: Vec<usize> = line
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if parts.len() >= 2 {
                let count = parts[0];
                let node_ids = parts[1..=count.min(parts.len() - 1)].to_vec();
                cells.push(MeshCell {
                    node_ids,
                    scalar: None,
                });
            }
        }
    }

    Ok((nodes, cells, title))
}
