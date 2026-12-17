//! Mesh shadings (ISO 32000-1, 8.7.4.5.5 to 8.7.4.5.8): reading the packed
//! vertex data of free-form and lattice triangle meshes (types 4 and 5) and
//! Coons and tensor-product patch meshes (types 6 and 7), and cutting them
//! into flat triangles small enough to fill with one colour each.

use super::fmt;

pub(super) fn complete_mesh_decode_ranges(
    decode: &[f64],
    component_count: usize,
) -> Option<Vec<f64>> {
    let required = 4usize.checked_add(component_count.checked_mul(2)?)?;
    if decode.len() >= required {
        return Some(decode[..required].to_vec());
    }
    if decode.len() < 6 || !(decode.len() - 4).is_multiple_of(2) {
        return None;
    }
    let mut completed = decode.to_vec();
    let last_pair = [decode[decode.len() - 2], decode[decode.len() - 1]];
    while completed.len() < required {
        completed.extend_from_slice(&last_pair);
    }
    Some(completed)
}

#[derive(Clone, Debug)]
pub(super) struct MeshVertex {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) components: Vec<f64>,
}

#[derive(Clone, Debug)]
pub(super) struct MeshTriangle(pub(super) [MeshVertex; 3]);

impl MeshTriangle {
    pub(super) fn average_components(&self) -> Vec<f64> {
        let count = self.0[0].components.len();
        (0..count)
            .map(|index| {
                self.0
                    .iter()
                    .map(|vertex| vertex.components.get(index).copied().unwrap_or(0.0))
                    .sum::<f64>()
                    / 3.0
            })
            .collect()
    }

    pub(super) fn path_data(&self) -> String {
        format!(
            "M {} {} L {} {} L {} {} Z",
            fmt(self.0[0].x),
            fmt(self.0[0].y),
            fmt(self.0[1].x),
            fmt(self.0[1].y),
            fmt(self.0[2].x),
            fmt(self.0[2].y)
        )
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_mesh_triangles(
    data: &[u8],
    shading_type: i64,
    coordinate_bits: usize,
    component_bits: usize,
    flag_bits: usize,
    component_count: usize,
    decode: &[f64],
    vertices_per_row: usize,
) -> Vec<MeshTriangle> {
    let mut reader = MeshBitReader::new(data);
    if shading_type == 4 {
        let mut triangles = Vec::new();
        let mut previous = None::<MeshTriangle>;
        while let Some((flag, vertex)) = read_mesh_vertex(
            &mut reader,
            flag_bits,
            coordinate_bits,
            component_bits,
            component_count,
            decode,
        ) {
            let triangle = if flag == 0 || previous.is_none() {
                let Some((_, second)) = read_mesh_vertex(
                    &mut reader,
                    flag_bits,
                    coordinate_bits,
                    component_bits,
                    component_count,
                    decode,
                ) else {
                    break;
                };
                let Some((_, third)) = read_mesh_vertex(
                    &mut reader,
                    flag_bits,
                    coordinate_bits,
                    component_bits,
                    component_count,
                    decode,
                ) else {
                    break;
                };
                MeshTriangle([vertex, second, third])
            } else {
                let Some(previous) = previous.as_ref() else {
                    continue;
                };
                if flag == 1 {
                    MeshTriangle([previous.0[1].clone(), previous.0[2].clone(), vertex])
                } else {
                    MeshTriangle([previous.0[0].clone(), previous.0[2].clone(), vertex])
                }
            };
            previous = Some(triangle.clone());
            triangles.push(triangle);
        }
        return triangles;
    }
    if shading_type == 5 && vertices_per_row >= 2 {
        let mut vertices = Vec::new();
        while let Some((_, vertex)) = read_mesh_vertex(
            &mut reader,
            0,
            coordinate_bits,
            component_bits,
            component_count,
            decode,
        ) {
            vertices.push(vertex);
        }
        let rows = vertices.len() / vertices_per_row;
        let mut triangles = Vec::new();
        for row in 0..rows.saturating_sub(1) {
            for column in 0..vertices_per_row - 1 {
                let upper_left = vertices[row * vertices_per_row + column].clone();
                let upper_right = vertices[row * vertices_per_row + column + 1].clone();
                let lower_left = vertices[(row + 1) * vertices_per_row + column].clone();
                let lower_right = vertices[(row + 1) * vertices_per_row + column + 1].clone();
                triangles.push(MeshTriangle([
                    upper_left,
                    upper_right.clone(),
                    lower_left.clone(),
                ]));
                triangles.push(MeshTriangle([upper_right, lower_right, lower_left]));
            }
        }
        return triangles;
    }
    Vec::new()
}

fn read_mesh_vertex(
    reader: &mut MeshBitReader<'_>,
    flag_bits: usize,
    coordinate_bits: usize,
    component_bits: usize,
    component_count: usize,
    decode: &[f64],
) -> Option<(u32, MeshVertex)> {
    let flag = if flag_bits == 0 {
        0
    } else {
        reader.read(flag_bits)? as u32
    };
    let x = decode_mesh_value(
        reader.read(coordinate_bits)?,
        coordinate_bits,
        decode[0],
        decode[1],
    );
    let y = decode_mesh_value(
        reader.read(coordinate_bits)?,
        coordinate_bits,
        decode[2],
        decode[3],
    );
    let mut components = Vec::with_capacity(component_count);
    for index in 0..component_count {
        components.push(decode_mesh_value(
            reader.read(component_bits)?,
            component_bits,
            decode[4 + index * 2],
            decode[5 + index * 2],
        ));
    }
    Some((flag, MeshVertex { x, y, components }))
}

fn decode_mesh_value(raw: u64, bits: usize, minimum: f64, maximum: f64) -> f64 {
    let largest = if bits == 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    };
    if largest == 0 {
        minimum
    } else {
        minimum + raw as f64 / largest as f64 * (maximum - minimum)
    }
}

pub(super) fn subdivide_mesh_triangle(
    triangle: &MeshTriangle,
    divisions: usize,
) -> Vec<MeshTriangle> {
    let mut output = Vec::with_capacity(divisions * divisions);
    for first in 0..divisions {
        for second in 0..divisions - first {
            let a = mesh_barycentric_vertex(triangle, first, second, divisions);
            let b = mesh_barycentric_vertex(triangle, first + 1, second, divisions);
            let c = mesh_barycentric_vertex(triangle, first, second + 1, divisions);
            output.push(MeshTriangle([a, b.clone(), c.clone()]));
            if first + second + 1 < divisions {
                let d = mesh_barycentric_vertex(triangle, first + 1, second + 1, divisions);
                output.push(MeshTriangle([b, d, c]));
            }
        }
    }
    output
}

fn mesh_barycentric_vertex(
    triangle: &MeshTriangle,
    first: usize,
    second: usize,
    divisions: usize,
) -> MeshVertex {
    let first_weight = first as f64 / divisions as f64;
    let second_weight = second as f64 / divisions as f64;
    let third_weight = 1.0 - first_weight - second_weight;
    let weights = [third_weight, first_weight, second_weight];
    let component_count = triangle.0[0].components.len();
    MeshVertex {
        x: triangle
            .0
            .iter()
            .zip(weights)
            .map(|(vertex, weight)| vertex.x * weight)
            .sum(),
        y: triangle
            .0
            .iter()
            .zip(weights)
            .map(|(vertex, weight)| vertex.y * weight)
            .sum(),
        components: (0..component_count)
            .map(|index| {
                triangle
                    .0
                    .iter()
                    .zip(weights)
                    .map(|(vertex, weight)| {
                        vertex.components.get(index).copied().unwrap_or(0.0) * weight
                    })
                    .sum()
            })
            .collect(),
    }
}

#[derive(Clone, Debug)]
pub(super) struct PatchMesh {
    shading_type: i64,
    points: Vec<(f64, f64)>,
    colors: [Vec<f64>; 4],
}

#[allow(clippy::too_many_arguments)]
pub(super) fn parse_patch_meshes(
    data: &[u8],
    shading_type: i64,
    coordinate_bits: usize,
    component_bits: usize,
    flag_bits: usize,
    component_count: usize,
    decode: &[f64],
) -> (Vec<PatchMesh>, bool) {
    let mut reader = MeshBitReader::new(data);
    let mut patches = Vec::new();
    let mut has_reused_patch = false;
    let point_count = if shading_type == 6 { 12 } else { 16 };
    let mut previous = None::<PatchMesh>;
    loop {
        let Some(flag) = reader.read(flag_bits.max(1)) else {
            break;
        };
        if flag > 3 || (flag != 0 && previous.is_none()) {
            has_reused_patch = true;
            break;
        }
        let mut points = if flag == 0 {
            Vec::with_capacity(point_count)
        } else {
            let previous = previous.as_ref().expect("checked above");
            patch_shared_edge(previous, flag as usize).to_vec()
        };
        let mut complete = true;
        for _ in points.len()..point_count {
            let Some(raw_x) = reader.read(coordinate_bits) else {
                complete = false;
                break;
            };
            let Some(raw_y) = reader.read(coordinate_bits) else {
                complete = false;
                break;
            };
            points.push((
                decode_mesh_value(raw_x, coordinate_bits, decode[0], decode[1]),
                decode_mesh_value(raw_y, coordinate_bits, decode[2], decode[3]),
            ));
        }
        if !complete {
            break;
        }
        let mut colors: [Vec<f64>; 4] = if flag == 0 {
            std::array::from_fn(|_| Vec::new())
        } else {
            let previous = previous.as_ref().expect("checked above");
            let (first, second) = patch_shared_colors(previous, flag as usize);
            [first.clone(), second.clone(), Vec::new(), Vec::new()]
        };
        let color_start = if flag == 0 { 0 } else { 2 };
        for color in &mut colors[color_start..] {
            for component in 0..component_count {
                let Some(raw) = reader.read(component_bits) else {
                    complete = false;
                    break;
                };
                color.push(decode_mesh_value(
                    raw,
                    component_bits,
                    decode[4 + component * 2],
                    decode[5 + component * 2],
                ));
            }
        }
        if !complete {
            break;
        }
        let patch = PatchMesh {
            shading_type,
            points,
            colors,
        };
        previous = Some(patch.clone());
        patches.push(patch);
    }
    (patches, has_reused_patch)
}

fn patch_shared_edge(patch: &PatchMesh, flag: usize) -> [(f64, f64); 4] {
    match flag {
        1 => [
            patch.points[3],
            patch.points[4],
            patch.points[5],
            patch.points[6],
        ],
        2 => [
            patch.points[6],
            patch.points[7],
            patch.points[8],
            patch.points[9],
        ],
        _ => [
            patch.points[9],
            patch.points[10],
            patch.points[11],
            patch.points[0],
        ],
    }
}

fn patch_shared_colors(patch: &PatchMesh, flag: usize) -> (&Vec<f64>, &Vec<f64>) {
    match flag {
        1 => (&patch.colors[1], &patch.colors[2]),
        2 => (&patch.colors[2], &patch.colors[3]),
        _ => (&patch.colors[3], &patch.colors[0]),
    }
}

pub(super) fn tessellate_patch(patch: &PatchMesh, divisions: usize) -> Vec<MeshTriangle> {
    let mut triangles = Vec::with_capacity(divisions * divisions * 2);
    for u_index in 0..divisions {
        for v_index in 0..divisions {
            let u0 = u_index as f64 / divisions as f64;
            let u1 = (u_index + 1) as f64 / divisions as f64;
            let v0 = v_index as f64 / divisions as f64;
            let v1 = (v_index + 1) as f64 / divisions as f64;
            let lower_left = patch_vertex(patch, u0, v0);
            let lower_right = patch_vertex(patch, u1, v0);
            let upper_left = patch_vertex(patch, u0, v1);
            let upper_right = patch_vertex(patch, u1, v1);
            triangles.push(MeshTriangle([
                lower_left,
                lower_right.clone(),
                upper_left.clone(),
            ]));
            triangles.push(MeshTriangle([lower_right, upper_right, upper_left]));
        }
    }
    triangles
}

fn patch_vertex(patch: &PatchMesh, u: f64, v: f64) -> MeshVertex {
    let (x, y) = if patch.shading_type == 7 {
        tensor_patch_point(&patch.points, u, v)
    } else {
        coons_patch_point(&patch.points, u, v)
    };
    let component_count = patch.colors[0].len();
    let weights = [(1.0 - u) * (1.0 - v), (1.0 - u) * v, u * v, u * (1.0 - v)];
    MeshVertex {
        x,
        y,
        components: (0..component_count)
            .map(|index| {
                patch
                    .colors
                    .iter()
                    .zip(weights)
                    .map(|(color, weight)| color.get(index).copied().unwrap_or(0.0) * weight)
                    .sum()
            })
            .collect(),
    }
}

fn tensor_patch_point(points: &[(f64, f64)], u: f64, v: f64) -> (f64, f64) {
    if points.len() < 16 {
        return (0.0, 0.0);
    }
    let grid = [
        [points[0], points[1], points[2], points[3]],
        [points[11], points[12], points[13], points[4]],
        [points[10], points[15], points[14], points[5]],
        [points[9], points[8], points[7], points[6]],
    ];
    let u_basis = cubic_bernstein(u);
    let v_basis = cubic_bernstein(v);
    let mut x = 0.0;
    let mut y = 0.0;
    for u_index in 0..4 {
        for v_index in 0..4 {
            let weight = u_basis[u_index] * v_basis[v_index];
            x += grid[u_index][v_index].0 * weight;
            y += grid[u_index][v_index].1 * weight;
        }
    }
    (x, y)
}

fn coons_patch_point(points: &[(f64, f64)], u: f64, v: f64) -> (f64, f64) {
    if points.len() < 12 {
        return (0.0, 0.0);
    }
    let left = cubic_bezier_point([points[0], points[1], points[2], points[3]], v);
    let top = cubic_bezier_point([points[3], points[4], points[5], points[6]], u);
    let right = cubic_bezier_point([points[9], points[8], points[7], points[6]], v);
    let bottom = cubic_bezier_point([points[0], points[11], points[10], points[9]], u);
    let bottom_left = points[0];
    let top_left = points[3];
    let top_right = points[6];
    let bottom_right = points[9];
    let bilinear = (
        bottom_left.0 * (1.0 - u) * (1.0 - v)
            + top_left.0 * (1.0 - u) * v
            + top_right.0 * u * v
            + bottom_right.0 * u * (1.0 - v),
        bottom_left.1 * (1.0 - u) * (1.0 - v)
            + top_left.1 * (1.0 - u) * v
            + top_right.1 * u * v
            + bottom_right.1 * u * (1.0 - v),
    );
    (
        (1.0 - u) * left.0 + u * right.0 + (1.0 - v) * bottom.0 + v * top.0 - bilinear.0,
        (1.0 - u) * left.1 + u * right.1 + (1.0 - v) * bottom.1 + v * top.1 - bilinear.1,
    )
}

fn cubic_bezier_point(points: [(f64, f64); 4], value: f64) -> (f64, f64) {
    let basis = cubic_bernstein(value);
    (
        points
            .iter()
            .zip(basis)
            .map(|(point, weight)| point.0 * weight)
            .sum(),
        points
            .iter()
            .zip(basis)
            .map(|(point, weight)| point.1 * weight)
            .sum(),
    )
}

fn cubic_bernstein(value: f64) -> [f64; 4] {
    let inverse = 1.0 - value;
    [
        inverse * inverse * inverse,
        3.0 * value * inverse * inverse,
        3.0 * value * value * inverse,
        value * value * value,
    ]
}

struct MeshBitReader<'a> {
    data: &'a [u8],
    bit_position: usize,
}

impl<'a> MeshBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_position: 0,
        }
    }

    fn read(&mut self, bits: usize) -> Option<u64> {
        if bits == 0 || bits > 64 || self.bit_position + bits > self.data.len() * 8 {
            return None;
        }
        let mut value = 0u64;
        for _ in 0..bits {
            let byte = self.data[self.bit_position / 8];
            let bit = (byte >> (7 - self.bit_position % 8)) & 1;
            value = (value << 1) | u64::from(bit);
            self.bit_position += 1;
        }
        Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_shared_mesh_decode_component_range() {
        let decode = [-10.0, 20.0, -5.0, 15.0, 0.0, 1.0];
        assert_eq!(
            complete_mesh_decode_ranges(&decode, 3),
            Some(vec![-10.0, 20.0, -5.0, 15.0, 0.0, 1.0, 0.0, 1.0, 0.0, 1.0])
        );
    }

    #[test]
    fn rejects_mesh_decode_without_complete_component_pair() {
        assert!(complete_mesh_decode_ranges(&[0.0, 1.0, 0.0, 1.0], 3).is_none());
        assert!(complete_mesh_decode_ranges(&[0.0, 1.0, 0.0, 1.0, 0.0], 3).is_none());
    }
}
