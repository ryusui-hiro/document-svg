//! Files written from a model: a closed triangle mesh (binary or ASCII STL,
//! OBJ), the 2D cutting profile as DXF R12, and a top-view SVG to look at.

use std::fmt::Write as _;

use super::Unit;
use super::evaluate::Model;
use super::geometry::Point;
use super::triangulate::triangulate;

/// A closed, consistently wound triangle mesh, placed.
#[derive(Clone, Debug)]
pub struct Mesh {
    pub vertices: Vec<[f64; 3]>,
    /// Counter-clockwise seen from outside.
    pub triangles: Vec<[usize; 3]>,
}

impl Mesh {
    /// Extrude every region of the model: a bottom face at z = 0, a top face
    /// at the thickness, and a wall along every ring.
    #[must_use]
    pub fn build(model: &Model) -> Self {
        let mut mesh = Self {
            vertices: Vec::new(),
            triangles: Vec::new(),
        };
        let t = model.thickness;
        for region in &model.regions {
            let mut ring_points: Vec<Point> = region.outer.clone();
            for hole in &region.holes {
                ring_points.extend_from_slice(hole);
            }
            let base = mesh.vertices.len();
            let n = ring_points.len();
            for p in &ring_points {
                mesh.vertices.push(model.place([p[0], p[1], 0.0]));
            }
            for p in &ring_points {
                mesh.vertices.push(model.place([p[0], p[1], t]));
            }
            for [a, b, c] in triangulate(&region.outer, &region.holes) {
                mesh.triangles
                    .push([base + n + a, base + n + b, base + n + c]);
                mesh.triangles.push([base + a, base + c, base + b]);
            }
            // Walls: the outer ring runs counter-clockwise and holes run
            // clockwise, so material is always on the left.
            let mut start = 0;
            for ring in std::iter::once(&region.outer).chain(region.holes.iter()) {
                let len = ring.len();
                for k in 0..len {
                    let a = base + start + k;
                    let b = base + start + (k + 1) % len;
                    mesh.triangles.push([a, b, b + n]);
                    mesh.triangles.push([a, b + n, a + n]);
                }
                start += len;
            }
        }
        mesh
    }

    fn normal(&self, triangle: &[usize; 3]) -> [f64; 3] {
        let [a, b, c] = triangle.map(|i| self.vertices[i]);
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        if length > 0.0 {
            [n[0] / length, n[1] / length, n[2] / length]
        } else {
            [0.0, 0.0, 0.0]
        }
    }

    #[must_use]
    pub fn to_binary_stl(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(84 + self.triangles.len() * 50);
        let mut header = [b' '; 80];
        let label = b"document-svg fabrication: units as in fabrication.json";
        header[..label.len()].copy_from_slice(label);
        out.extend_from_slice(&header);
        out.extend_from_slice(&(self.triangles.len() as u32).to_le_bytes());
        for triangle in &self.triangles {
            for value in self.normal(triangle) {
                out.extend_from_slice(&(value as f32).to_le_bytes());
            }
            for &i in triangle {
                for value in self.vertices[i] {
                    out.extend_from_slice(&(value as f32).to_le_bytes());
                }
            }
            out.extend_from_slice(&0u16.to_le_bytes());
        }
        out
    }

    #[must_use]
    pub fn to_ascii_stl(&self) -> String {
        let mut out = String::from("solid part\n");
        for triangle in &self.triangles {
            let n = self.normal(triangle);
            let _ = writeln!(out, "  facet normal {} {} {}", n[0], n[1], n[2]);
            out.push_str("    outer loop\n");
            for &i in triangle {
                let v = self.vertices[i];
                let _ = writeln!(out, "      vertex {} {} {}", v[0], v[1], v[2]);
            }
            out.push_str("    endloop\n  endfacet\n");
        }
        out.push_str("endsolid part\n");
        out
    }

    #[must_use]
    pub fn to_obj(&self) -> String {
        let mut out =
            String::from("# document-svg fabrication: units as in fabrication.json\no part\n");
        for v in &self.vertices {
            let _ = writeln!(out, "v {} {} {}", v[0], v[1], v[2]);
        }
        for [a, b, c] in &self.triangles {
            let _ = writeln!(out, "f {} {} {}", a + 1, b + 1, c + 1);
        }
        out
    }

    /// The mesh as a 3MF package: one object, one build item, the unit of
    /// `fabrication.json` declared on the model so slicers scale it right.
    pub fn to_3mf(&self, unit: Unit) -> crate::error::Result<Vec<u8>> {
        let unit_name = match unit {
            Unit::Mm => "millimeter",
            Unit::Cm => "centimeter",
            Unit::M => "meter",
            Unit::In => "inch",
        };
        let mut model = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"{unit_name}\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n  <metadata name=\"Application\">document-svg fabrication</metadata>\n  <resources>\n    <object id=\"1\" type=\"model\" name=\"part\">\n      <mesh>\n        <vertices>\n"
        );
        for v in &self.vertices {
            let _ = writeln!(
                model,
                "          <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>",
                v[0], v[1], v[2]
            );
        }
        model.push_str("        </vertices>\n        <triangles>\n");
        for [a, b, c] in &self.triangles {
            let _ = writeln!(
                model,
                "          <triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>"
            );
        }
        model.push_str(
            "        </triangles>\n      </mesh>\n    </object>\n  </resources>\n  <build>\n    <item objectid=\"1\"/>\n  </build>\n</model>\n",
        );

        let package_error = |error: zip::result::ZipError| {
            crate::error::Error::InvalidInput(format!("cannot write the 3MF package: {error}"))
        };
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        let parts: [(&str, &str); 3] = [
            (
                "[Content_Types].xml",
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\n  <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\n  <Default Extension=\"model\" ContentType=\"application/vnd.ms-package.3dmanufacturing-3dmodel+xml\"/>\n</Types>\n",
            ),
            (
                "_rels/.rels",
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\n  <Relationship Target=\"/3D/3dmodel.model\" Id=\"rel0\" Type=\"http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel\"/>\n</Relationships>\n",
            ),
            ("3D/3dmodel.model", &model),
        ];
        for (name, text) in parts {
            zip.start_file(name, options).map_err(package_error)?;
            std::io::Write::write_all(&mut zip, text.as_bytes())?;
        }
        Ok(zip.finish().map_err(package_error)?.into_inner())
    }
}

/// Numbers of the SVG preview: nine decimals, spelled by the shared SVG
/// number writer.
fn svg_num(value: f64) -> String {
    crate::svg::number(value, 9)
}

/// Numbers of the DXF profile: enough digits, no exponent.
fn num(value: f64) -> String {
    let rounded = (value * 1e9).round() / 1e9;
    let text = format!("{rounded:.9}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

/// The 2D profile in the part frame (before placement) as DXF R12: round
/// holes as CIRCLE, every other ring as a closed POLYLINE, outer rings on
/// layer CUT_OUTER and holes on CUT_INNER.
#[must_use]
pub fn profile_dxf(model: &Model) -> String {
    let mut out = String::new();
    let pair = |out: &mut String, code: u16, value: &str| {
        let _ = write!(out, "{code}\r\n{value}\r\n");
    };
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "HEADER");
    pair(&mut out, 9, "$ACADVER");
    pair(&mut out, 1, "AC1009");
    pair(&mut out, 9, "$INSUNITS");
    pair(&mut out, 70, &model.unit.dxf_code().to_string());
    pair(&mut out, 9, "$MEASUREMENT");
    pair(
        &mut out,
        70,
        if model.unit == super::Unit::In {
            "0"
        } else {
            "1"
        },
    );
    pair(&mut out, 9, "$EXTMIN");
    pair(&mut out, 10, &num(model.bounds.min[0]));
    pair(&mut out, 20, &num(model.bounds.min[1]));
    pair(&mut out, 9, "$EXTMAX");
    pair(&mut out, 10, &num(model.bounds.max[0]));
    pair(&mut out, 20, &num(model.bounds.max[1]));
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "TABLES");
    pair(&mut out, 0, "TABLE");
    pair(&mut out, 2, "LAYER");
    pair(&mut out, 70, "2");
    for (name, color) in [("CUT_OUTER", "7"), ("CUT_INNER", "1")] {
        pair(&mut out, 0, "LAYER");
        pair(&mut out, 2, name);
        pair(&mut out, 70, "0");
        pair(&mut out, 62, color);
        pair(&mut out, 6, "CONTINUOUS");
    }
    pair(&mut out, 0, "ENDTAB");
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "SECTION");
    pair(&mut out, 2, "ENTITIES");
    let round_holes: std::collections::HashMap<&str, (Point, f64)> = model
        .holes
        .iter()
        .filter_map(|hole| {
            hole.diameter
                .map(|d| (hole.from.as_str(), (hole.center, d / 2.0)))
        })
        .collect();
    for region in &model.regions {
        let rings = std::iter::once((&region.outer, &region.outer_from, "CUT_OUTER")).chain(
            region
                .holes
                .iter()
                .zip(&region.hole_from)
                .map(|(ring, from)| (ring, from, "CUT_INNER")),
        );
        for (ring, from, layer) in rings {
            if layer == "CUT_INNER"
                && let Some((center, radius)) = round_holes.get(from.as_str())
            {
                pair(&mut out, 0, "CIRCLE");
                pair(&mut out, 8, layer);
                pair(&mut out, 10, &num(center[0]));
                pair(&mut out, 20, &num(center[1]));
                pair(&mut out, 30, "0");
                pair(&mut out, 40, &num(*radius));
                continue;
            }
            pair(&mut out, 0, "POLYLINE");
            pair(&mut out, 8, layer);
            pair(&mut out, 66, "1");
            pair(&mut out, 10, "0");
            pair(&mut out, 20, "0");
            pair(&mut out, 30, "0");
            pair(&mut out, 70, "1");
            for p in ring {
                pair(&mut out, 0, "VERTEX");
                pair(&mut out, 8, layer);
                pair(&mut out, 10, &num(p[0]));
                pair(&mut out, 20, &num(p[1]));
                pair(&mut out, 30, "0");
            }
            pair(&mut out, 0, "SEQEND");
            pair(&mut out, 8, layer);
        }
    }
    pair(&mut out, 0, "ENDSEC");
    pair(&mut out, 0, "EOF");
    out
}

/// A top view of the profile in real units, with its size written on it.
/// It is a picture to look at, not a manufacturing file.
#[must_use]
pub fn preview_svg(model: &Model) -> String {
    let b = model.bounds;
    let margin = (b.width().max(b.height()) * 0.08).max(model.tolerance * 10.0);
    let (x0, y0) = (b.min[0] - margin, -b.max[1] - margin);
    let (w, h) = (b.width() + 2.0 * margin, b.height() + 3.0 * margin);
    let unit = model.unit.name();
    let mut path = String::new();
    let ring = |path: &mut String, points: &[Point]| {
        for (k, p) in points.iter().enumerate() {
            let _ = write!(
                path,
                "{}{} {}",
                if k == 0 { "M" } else { "L" },
                svg_num(p[0]),
                svg_num(-p[1])
            );
        }
        path.push('Z');
    };
    for region in &model.regions {
        ring(&mut path, &region.outer);
        for hole in &region.holes {
            ring(&mut path, hole);
        }
    }
    let font = (margin * 0.45).max(model.tolerance);
    let label = format!(
        "{} x {} {unit}, {} {unit} thick, {} hole(s): preview only",
        svg_num(b.width()),
        svg_num(b.height()),
        svg_num(model.thickness),
        model.holes.len()
    );
    let mut marks = String::new();
    for hole in &model.holes {
        let r = hole
            .diameter
            .map(|d| d / 2.0)
            .unwrap_or(margin * 0.1)
            .min(margin);
        let _ = write!(
            marks,
            "<path d=\"M{} {}h{}M{} {}v{}\" stroke=\"#c0392b\" stroke-width=\"{}\"/>",
            svg_num(hole.center[0] - r * 0.6),
            svg_num(-hole.center[1]),
            svg_num(r * 1.2),
            svg_num(hole.center[0]),
            svg_num(-hole.center[1] - r * 0.6),
            svg_num(r * 1.2),
            svg_num(font * 0.08)
        );
    }
    let area = model.area();
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}{unit}\" height=\"{}{unit}\" viewBox=\"{} {} {} {}\" data-capability=\"visual-preview\">\
<title>Fabrication preview</title>\
<desc>Visual preview only: not a manufacturing file. Cut from profile.dxf or print from the mesh. Area {} {unit}^2.</desc>\
<path d=\"{path}\" fill=\"#d5dde6\" fill-rule=\"evenodd\" stroke=\"#1f2d3a\" stroke-width=\"{}\"/>{marks}\
<text x=\"{}\" y=\"{}\" font-family=\"sans-serif\" font-size=\"{}\" fill=\"#1f2d3a\">{label}</text></svg>\n",
        svg_num(w),
        svg_num(h),
        svg_num(x0),
        svg_num(y0),
        svg_num(w),
        svg_num(h),
        svg_num(area),
        svg_num(font * 0.06),
        svg_num(b.min[0]),
        svg_num(-b.min[1] + margin * 1.2),
        svg_num(font)
    )
}

#[cfg(test)]
mod tests {
    use super::{num, svg_num};

    /// The preview's numbers come from the shared SVG number writer (#558).
    /// Ordinary values are spelled as before; NaN and infinity, which were
    /// written as `NaN` and `inf`, are `0`.
    #[test]
    fn preview_numbers_are_written_by_the_shared_svg_number_writer() {
        assert_eq!(svg_num(12.0), "12");
        assert_eq!(svg_num(-3.25), "-3.25");
        assert_eq!(svg_num(0.1 + 0.2), "0.3");
        assert_eq!(svg_num(1.0 / 3.0), "0.333333333");
        assert_eq!(svg_num(0.123_456_789_5), "0.12345679");
        assert_eq!(svg_num(-0.0), "0");
        assert_eq!(svg_num(-1e-12), "0");
        assert_eq!(svg_num(f64::NAN), "0");
        assert_eq!(svg_num(f64::INFINITY), "0");
        assert_eq!(svg_num(f64::NEG_INFINITY), "0");
        for value in [0.0, 1.5, -2.75, 80.0, 123.456, 1e-7, 4_321.000_000_001] {
            assert_eq!(svg_num(value), num(value), "{value}");
        }
    }

    /// The DXF profile keeps its own writer, so its output stays as it was.
    #[test]
    fn dxf_numbers_are_unchanged() {
        assert_eq!(num(12.0), "12");
        assert_eq!(num(-0.0), "0");
        assert_eq!(num(1.0 / 3.0), "0.333333333");
        assert_eq!(num(f64::NAN), "NaN");
        assert_eq!(num(f64::INFINITY), "inf");
    }
}
