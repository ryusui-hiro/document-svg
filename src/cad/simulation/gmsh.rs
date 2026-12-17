//! Gmsh MSH readers: ASCII and binary files, versions 2.2, 4.0 and 4.1.

use std::collections::{HashMap, HashSet};

use super::{
    MAX_SIMULATION_CELLS, MAX_SIMULATION_POINTS, MAX_VTK_RENDERED_PRIMITIVES, MAX_VTK_TOTAL_VALUES,
    MeshCell, MeshNode, SimulationParseOutput, vtk_cell_primitives,
};
use crate::error::{Error, Result};

#[derive(Default)]
struct GmshData {
    node_scalars: HashMap<usize, f64>,
    element_scalars: HashMap<usize, f64>,
    title: Option<String>,
    warnings: Vec<String>,
}

const MAX_GMSH_BINARY_LINE_BYTES: usize = 1024 * 1024;
const MAX_GMSH_BINARY_LINES: usize = 5_000_000;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GmshByteOrder {
    Little,
    Big,
}

struct GmshBinaryReader<'a> {
    bytes: &'a [u8],
    position: usize,
    byte_order: GmshByteOrder,
    size_t_width: usize,
    lines_read: usize,
}

impl<'a> GmshBinaryReader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            position: 0,
            byte_order: GmshByteOrder::Little,
            size_t_width: 4,
            lines_read: 0,
        }
    }

    fn line(&mut self, context: &str) -> Result<String> {
        self.lines_read = self.lines_read.saturating_add(1);
        if self.lines_read > MAX_GMSH_BINARY_LINES {
            return Err(Error::LimitExceeded(format!(
                "Gmsh binary input exceeds {MAX_GMSH_BINARY_LINES} text lines"
            )));
        }
        if self.position >= self.bytes.len() {
            return Err(Error::InvalidInput(format!(
                "Gmsh {context} line is missing"
            )));
        }
        let tail = self.bytes.get(self.position..).ok_or_else(|| {
            Error::InvalidInput(format!("Gmsh {context} offset is outside the input"))
        })?;
        let (end, consumed) = match tail.iter().position(|byte| *byte == b'\n') {
            Some(end) => (end, end + 1),
            None => (tail.len(), tail.len()),
        };
        if end > MAX_GMSH_BINARY_LINE_BYTES {
            return Err(Error::LimitExceeded(format!(
                "Gmsh {context} line exceeds {MAX_GMSH_BINARY_LINE_BYTES} bytes"
            )));
        }
        self.position = self
            .position
            .checked_add(consumed)
            .ok_or_else(|| Error::InvalidInput("Gmsh input offset overflowed".into()))?;
        let line = &tail[..end];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        std::str::from_utf8(line)
            .map(str::to_owned)
            .map_err(|error| Error::InvalidInput(format!("Gmsh {context} is not UTF-8: {error}")))
    }

    fn binary_bytes(&mut self, count: usize, context: &str) -> Result<&'a [u8]> {
        let end = self
            .position
            .checked_add(count)
            .ok_or_else(|| Error::LimitExceeded(format!("Gmsh {context} size overflowed")))?;
        let bytes = self
            .bytes
            .get(self.position..end)
            .ok_or_else(|| Error::InvalidInput(format!("Gmsh {context} is truncated")))?;
        self.position = end;
        Ok(bytes)
    }

    fn i32(&mut self, context: &str) -> Result<i32> {
        let bytes = self.binary_bytes(4, context)?;
        let raw: [u8; 4] = bytes
            .try_into()
            .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {context}")))?;
        Ok(match self.byte_order {
            GmshByteOrder::Little => i32::from_le_bytes(raw),
            GmshByteOrder::Big => i32::from_be_bytes(raw),
        })
    }

    fn u64(&mut self, context: &str) -> Result<u64> {
        let bytes = self.binary_bytes(8, context)?;
        let raw: [u8; 8] = bytes
            .try_into()
            .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {context}")))?;
        Ok(match self.byte_order {
            GmshByteOrder::Little => u64::from_le_bytes(raw),
            GmshByteOrder::Big => u64::from_be_bytes(raw),
        })
    }

    fn size_t(&mut self, context: &str) -> Result<usize> {
        let value = match self.size_t_width {
            4 => {
                let bytes = self.binary_bytes(4, context)?;
                let raw: [u8; 4] = bytes
                    .try_into()
                    .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {context}")))?;
                match self.byte_order {
                    GmshByteOrder::Little => u64::from(u32::from_le_bytes(raw)),
                    GmshByteOrder::Big => u64::from(u32::from_be_bytes(raw)),
                }
            }
            8 => self.u64(context)?,
            width => {
                return Err(Error::Unsupported(format!(
                    "Gmsh size_t width {width} is unsupported"
                )));
            }
        };
        usize::try_from(value).map_err(|_| {
            Error::LimitExceeded(format!(
                "Gmsh {context} exceeds this platform's address space"
            ))
        })
    }

    fn f64(&mut self, context: &str) -> Result<f64> {
        let bytes = self.binary_bytes(8, context)?;
        let raw: [u8; 8] = bytes
            .try_into()
            .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {context}")))?;
        let value = match self.byte_order {
            GmshByteOrder::Little => f64::from_le_bytes(raw),
            GmshByteOrder::Big => f64::from_be_bytes(raw),
        };
        if !value.is_finite() {
            return Err(Error::InvalidInput(format!("Gmsh {context} is non-finite")));
        }
        Ok(value)
    }

    fn binary_section_end(&mut self, expected: &str) -> Result<()> {
        if self
            .bytes
            .get(self.position..)
            .is_some_and(|tail| tail.starts_with(b"\r\n"))
        {
            self.position += 2;
        } else if self.bytes.get(self.position) == Some(&b'\n') {
            self.position += 1;
        } else if !self
            .bytes
            .get(self.position..)
            .is_some_and(|tail| tail.starts_with(expected.as_bytes()))
        {
            return Err(Error::InvalidInput(format!(
                "Gmsh binary {expected} section is missing its line break"
            )));
        }
        let actual = self.line(expected)?;
        if actual.trim() != expected {
            return Err(Error::InvalidInput(format!(
                "expected Gmsh {expected}, found '{actual}'"
            )));
        }
        Ok(())
    }
}

pub(super) fn gmsh_binary_header(bytes: &[u8]) -> Option<(f64, u8, usize)> {
    let mut lines = bytes.split(|byte| *byte == b'\n');
    let first = lines.next()?;
    let second = lines.next()?;
    let first = std::str::from_utf8(first).ok()?.trim();
    if first != "$MeshFormat" {
        return None;
    }
    let second = std::str::from_utf8(second).ok()?.trim();
    let mut fields = second.split_whitespace();
    let version = fields.next()?.parse::<f64>().ok()?;
    let file_type = fields.next()?.parse::<u8>().ok()?;
    let data_size = fields.next()?.parse::<usize>().ok()?;
    (file_type == 1).then_some((version, file_type, data_size))
}

fn parse_gmsh_data_sections(text: &str) -> Result<GmshData> {
    let lines = text.lines().map(str::trim).collect::<Vec<_>>();
    let mut data = GmshData::default();
    let mut selected_node_view = false;
    let mut selected_element_view = false;
    let mut index = 0usize;

    while index < lines.len() {
        let (is_node_data, end_marker) = match lines[index] {
            "$NodeData" => (true, "$EndNodeData"),
            "$ElementData" => (false, "$EndElementData"),
            "$ElementNodeData" => {
                let end = lines[index + 1..]
                    .iter()
                    .position(|line| *line == "$EndElementNodeData")
                    .map(|offset| index + 1 + offset)
                    .ok_or_else(|| {
                        Error::InvalidInput("Gmsh $ElementNodeData is not terminated".into())
                    })?;
                data.warnings.push(
                    "Gmsh ElementNodeData is not rendered; use NodeData or ElementData scalar views".into(),
                );
                index = end + 1;
                continue;
            }
            _ => {
                index += 1;
                continue;
            }
        };

        let section_name = lines[index];
        let end = lines[index + 1..]
            .iter()
            .position(|line| *line == end_marker)
            .map(|offset| index + 1 + offset)
            .ok_or_else(|| Error::InvalidInput(format!("Gmsh {section_name} is not terminated")))?;
        let mut cursor = index + 1;
        let string_tag_count = parse_gmsh_header_count(lines.get(cursor), "string tag count")?;
        cursor += 1;
        if string_tag_count > 64 {
            return Err(Error::LimitExceeded(
                "Gmsh data string tag count exceeds 64".into(),
            ));
        }
        let mut view_name = None;
        for tag_index in 0..string_tag_count {
            let tag = lines.get(cursor).ok_or_else(|| {
                Error::InvalidInput(format!("Gmsh {section_name} has a missing string tag"))
            })?;
            if tag_index == 0 {
                view_name = Some(tag.trim_matches('"').to_owned());
            }
            cursor += 1;
        }
        let real_tag_count = parse_gmsh_header_count(lines.get(cursor), "real tag count")?;
        cursor += 1;
        if real_tag_count > 64 {
            return Err(Error::LimitExceeded(
                "Gmsh data real tag count exceeds 64".into(),
            ));
        }
        for _ in 0..real_tag_count {
            let value = lines.get(cursor).ok_or_else(|| {
                Error::InvalidInput(format!("Gmsh {section_name} has a missing real tag"))
            })?;
            value.parse::<f64>().map_err(|_| {
                Error::InvalidInput(format!("invalid Gmsh {section_name} real tag '{value}'"))
            })?;
            cursor += 1;
        }
        let integer_tag_count = parse_gmsh_header_count(lines.get(cursor), "integer tag count")?;
        cursor += 1;
        if integer_tag_count > 64 {
            return Err(Error::LimitExceeded(
                "Gmsh data integer tag count exceeds 64".into(),
            ));
        }
        let mut integer_tags = Vec::with_capacity(integer_tag_count);
        for _ in 0..integer_tag_count {
            let value = lines.get(cursor).ok_or_else(|| {
                Error::InvalidInput(format!("Gmsh {section_name} has a missing integer tag"))
            })?;
            integer_tags.push(value.parse::<i64>().map_err(|_| {
                Error::InvalidInput(format!("invalid Gmsh {section_name} integer tag '{value}'"))
            })?);
            cursor += 1;
        }
        if integer_tags.len() < 3 {
            return Err(Error::InvalidInput(format!(
                "Gmsh {section_name} must provide time step, component count, and entry count"
            )));
        }
        let component_count = usize::try_from(integer_tags[1]).map_err(|_| {
            Error::InvalidInput(format!("invalid Gmsh {section_name} component count"))
        })?;
        let entry_count = usize::try_from(integer_tags[2])
            .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {section_name} entry count")))?;
        if component_count == 0 || component_count > 9 {
            data.warnings.push(format!(
                "Gmsh {section_name} view '{}' with {component_count} components was skipped",
                view_name.as_deref().unwrap_or("unnamed")
            ));
            index = end + 1;
            continue;
        }
        if entry_count > MAX_SIMULATION_POINTS.max(MAX_SIMULATION_CELLS)
            || entry_count
                .checked_mul(component_count.saturating_add(1))
                .is_none_or(|count| count > MAX_VTK_TOTAL_VALUES)
        {
            return Err(Error::LimitExceeded(format!(
                "Gmsh {section_name} data exceeds the bounded entry/value limit"
            )));
        }
        let selected = if is_node_data {
            if selected_node_view {
                false
            } else {
                selected_node_view = true;
                true
            }
        } else if selected_element_view {
            false
        } else {
            selected_element_view = true;
            true
        };
        if !selected {
            data.warnings.push(format!(
                "additional Gmsh {section_name} view was ignored; only the first view is rendered"
            ));
            index = end + 1;
            continue;
        }
        if component_count > 1 {
            data.warnings.push(format!(
                "Gmsh {section_name} view '{}' has {component_count} components; preview colors use Euclidean magnitude, not domain-specific equivalent stress",
                view_name.as_deref().unwrap_or("unnamed")
            ));
        }
        if let Some(name) = view_name {
            data.title = Some(match data.title.take() {
                Some(previous) => format!("{previous} / {name}"),
                None => name,
            });
        }

        let mut values = lines[cursor..end]
            .iter()
            .copied()
            .flat_map(str::split_whitespace);
        let target = if is_node_data {
            &mut data.node_scalars
        } else {
            &mut data.element_scalars
        };
        for _ in 0..entry_count {
            let tag = next_gmsh_value::<usize>(&mut values, "data record tag")?;
            if tag == 0 {
                return Err(Error::InvalidInput(format!(
                    "Gmsh {section_name} record tag must be positive"
                )));
            }
            let mut magnitude = 0.0f64;
            let mut scalar = None;
            for component_index in 0..component_count {
                let value = next_gmsh_value::<f64>(&mut values, "data record value")?;
                if !value.is_finite() {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh {section_name} contains a non-finite data value"
                    )));
                }
                magnitude = magnitude.hypot(value);
                if component_index == 0 {
                    scalar = Some(value);
                }
            }
            let preview_value = if component_count == 1 {
                scalar.unwrap_or(0.0)
            } else {
                magnitude
            };
            if !preview_value.is_finite() {
                return Err(Error::InvalidInput(format!(
                    "Gmsh {section_name} vector magnitude overflows the supported numeric range"
                )));
            }
            if target.insert(tag, preview_value).is_some() {
                return Err(Error::InvalidInput(format!(
                    "duplicate Gmsh {section_name} data tag {tag}"
                )));
            }
        }
        if values.next().is_some() {
            return Err(Error::InvalidInput(format!(
                "Gmsh {section_name} contains more data than its declared entry count"
            )));
        }
        index = end + 1;
    }
    Ok(data)
}

fn parse_gmsh_header_count(value: Option<&&str>, context: &str) -> Result<usize> {
    value
        .ok_or_else(|| Error::InvalidInput(format!("missing Gmsh {context}")))?
        .parse::<usize>()
        .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {context}")))
}

pub(super) fn parse_gmsh(text: &str) -> Result<SimulationParseOutput> {
    let data = parse_gmsh_data_sections(text)?;
    let lines = text.lines().map(str::trim).collect::<Vec<_>>();
    let (mut nodes, cells, mut title) =
        if let Some(mesh_format_index) = lines.iter().position(|line| *line == "$MeshFormat") {
            let format_line = lines.get(mesh_format_index + 1).ok_or_else(|| {
                Error::InvalidInput("Gmsh file has an incomplete $MeshFormat section".into())
            })?;
            let mut values = format_line.split_whitespace();
            let version = values
                .next()
                .and_then(|value| value.parse::<f64>().ok())
                .ok_or_else(|| Error::InvalidInput("invalid Gmsh MSH version".into()))?;
            let file_type = values
                .next()
                .and_then(|value| value.parse::<u8>().ok())
                .ok_or_else(|| Error::InvalidInput("invalid Gmsh file type".into()))?;
            if file_type != 0 {
                return Err(Error::Unsupported(
                    "binary Gmsh MSH files are not supported; export ASCII MSH".into(),
                ));
            }
            if (4.1..4.2).contains(&version) {
                parse_gmsh_v41(&lines, &data)?
            } else if (4.0..4.1).contains(&version) {
                parse_gmsh_v40(&lines, &data)?
            } else if (2.0..3.0).contains(&version) {
                parse_gmsh_v2(text, &data)?
            } else {
                return Err(Error::Unsupported(format!(
                    "Gmsh MSH version {version} is not supported; use ASCII MSH 2.x, 4.0, or 4.1"
                )));
            }
        } else {
            parse_gmsh_v2(text, &data)?
        };
    for (tag, value) in &data.node_scalars {
        if let Some(node) = nodes.get_mut(tag) {
            node.scalar = Some(*value);
        }
    }
    if let Some(name) = data.title.as_deref() {
        title = format!("{title}: {name}");
    }
    Ok((nodes, cells, title, data.warnings))
}

pub(super) fn parse_gmsh_binary_v22(bytes: &[u8]) -> Result<SimulationParseOutput> {
    let mut reader = GmshBinaryReader::new(bytes);
    if reader.line("mesh format marker")?.trim() != "$MeshFormat" {
        return Err(Error::InvalidInput(
            "binary Gmsh file is missing $MeshFormat".into(),
        ));
    }
    let format_line = reader.line("mesh format header")?;
    let mut fields = format_line.split_whitespace();
    let version = fields
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh MSH version".into()))?;
    let file_type = fields
        .next()
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh file type".into()))?;
    let data_size = fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh data size".into()))?;
    if version != 2.2 || file_type != 1 {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH version {version} is unsupported; use binary MSH 2.2 or ASCII MSH 2.x/4.0/4.1"
        )));
    }
    if data_size != 8 {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH data size {data_size} is unsupported; 8-byte doubles are required"
        )));
    }
    let marker = reader.binary_bytes(4, "byte-order marker")?;
    reader.byte_order = match marker {
        [1, 0, 0, 0] => GmshByteOrder::Little,
        [0, 0, 0, 1] => GmshByteOrder::Big,
        _ => {
            return Err(Error::InvalidInput(
                "binary Gmsh byte-order marker is invalid".into(),
            ));
        }
    };
    let end_format = read_gmsh_nonempty_line(&mut reader, "mesh format end marker")?;
    if end_format.trim() != "$EndMeshFormat" {
        return Err(Error::InvalidInput(format!(
            "expected Gmsh $EndMeshFormat, found '{end_format}'"
        )));
    }

    let mut nodes = HashMap::new();
    let mut elements = Vec::new();
    let mut data = GmshData::default();
    let mut selected_node_view = false;
    let mut selected_element_view = false;
    let mut seen_nodes_section = false;
    let mut seen_elements_section = false;

    while reader.position < bytes.len() {
        let line = read_gmsh_nonempty_line(&mut reader, "section marker")?;
        let section = line.trim();
        match section {
            "$Nodes" => {
                if seen_nodes_section {
                    return Err(Error::InvalidInput(
                        "binary Gmsh file contains multiple $Nodes sections".into(),
                    ));
                }
                seen_nodes_section = true;
                parse_gmsh_binary_nodes(&mut reader, &mut nodes)?;
            }
            "$Elements" => {
                if !seen_nodes_section || seen_elements_section {
                    return Err(Error::InvalidInput(
                        "binary Gmsh $Elements must follow exactly one $Nodes section".into(),
                    ));
                }
                seen_elements_section = true;
                parse_gmsh_binary_elements(&mut reader, &nodes, &mut elements)?;
            }
            "$NodeData" | "$ElementData" => {
                let is_node_data = section == "$NodeData";
                let selected = if is_node_data {
                    let selected = !selected_node_view;
                    selected_node_view = true;
                    selected
                } else {
                    let selected = !selected_element_view;
                    selected_element_view = true;
                    selected
                };
                parse_gmsh_binary_data(&mut reader, section, is_node_data, selected, &mut data)?;
            }
            "$ElementNodeData" => {
                parse_gmsh_binary_element_node_data(&mut reader, &mut data)?;
            }
            section if section.starts_with('$') && !section.starts_with("$End") => {
                skip_gmsh_ascii_section(&mut reader, section)?;
            }
            section if section.starts_with("$End") => {
                return Err(Error::InvalidInput(format!(
                    "binary Gmsh file has an unmatched section terminator '{section}'"
                )));
            }
            _ => {
                return Err(Error::InvalidInput(format!(
                    "unexpected text outside a binary Gmsh section: '{section}'"
                )));
            }
        }
    }

    if !seen_nodes_section || !seen_elements_section {
        return Err(Error::InvalidInput(
            "binary Gmsh file must contain $Nodes and $Elements sections".into(),
        ));
    }
    for (tag, value) in &data.node_scalars {
        if let Some(node) = nodes.get_mut(tag) {
            node.scalar = Some(*value);
        }
    }
    let mut cells = Vec::new();
    for (element_tag, vtk_type, corner_count, node_ids) in elements {
        let scalar = data.element_scalars.get(&element_tag).copied();
        for primitive in vtk_cell_primitives(vtk_type, &node_ids[..corner_count], scalar)? {
            if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                return Err(Error::LimitExceeded(format!(
                    "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                )));
            }
            cells.push(primitive);
        }
    }
    let title = match data.title.as_deref() {
        Some(name) => format!("Gmsh MSH 2.2 Binary FEA Mesh: {name}"),
        None => "Gmsh MSH 2.2 Binary FEA Mesh".into(),
    };
    Ok((nodes, cells, title, data.warnings))
}

pub(super) fn parse_gmsh_binary_v40(bytes: &[u8]) -> Result<SimulationParseOutput> {
    let header = gmsh_binary_header(bytes)
        .ok_or_else(|| Error::InvalidInput("binary Gmsh file is missing $MeshFormat".into()))?;
    if !(4.0..4.1).contains(&header.0) || header.1 != 1 {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH version {} is unsupported; use binary MSH 2.2, 4.0, or 4.1",
            header.0
        )));
    }
    if header.2 != 8 {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH 4.0 data size {} is unsupported; 8-byte doubles are required",
            header.2
        )));
    }

    // MSH 4.0 stores `unsigned long`, whose width is platform-dependent and is
    // not encoded independently from the double size in $MeshFormat. Try the
    // common 64-bit and 32-bit widths and require every section boundary to match.
    let mut last_error = None;
    for width in [8, 4] {
        match parse_gmsh_binary_v40_with_width(bytes, width) {
            Ok(output) => return Ok(output),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error
        .unwrap_or_else(|| Error::InvalidInput("binary Gmsh MSH 4.0 could not be parsed".into())))
}

fn parse_gmsh_binary_v40_with_width(
    bytes: &[u8],
    unsigned_long_width: usize,
) -> Result<SimulationParseOutput> {
    let mut reader = GmshBinaryReader::new(bytes);
    if reader.line("mesh format marker")?.trim() != "$MeshFormat" {
        return Err(Error::InvalidInput(
            "binary Gmsh file is missing $MeshFormat".into(),
        ));
    }
    let format_line = reader.line("mesh format header")?;
    let mut fields = format_line.split_whitespace();
    let version = fields
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh MSH version".into()))?;
    let file_type = fields
        .next()
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh file type".into()))?;
    let data_size = fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh data size".into()))?;
    if !(4.0..4.1).contains(&version) || file_type != 1 || data_size != 8 {
        return Err(Error::InvalidInput(
            "invalid binary Gmsh MSH 4.0 format header".into(),
        ));
    }
    reader.size_t_width = unsigned_long_width;
    let marker = reader.binary_bytes(4, "byte-order marker")?;
    reader.byte_order = match marker {
        [1, 0, 0, 0] => GmshByteOrder::Little,
        [0, 0, 0, 1] => GmshByteOrder::Big,
        _ => {
            return Err(Error::InvalidInput(
                "binary Gmsh byte-order marker is invalid".into(),
            ));
        }
    };
    let end_format = read_gmsh_nonempty_line(&mut reader, "mesh format end marker")?;
    if end_format.trim() != "$EndMeshFormat" {
        return Err(Error::InvalidInput(format!(
            "expected Gmsh $EndMeshFormat, found '{end_format}'"
        )));
    }

    let mut nodes = HashMap::new();
    let mut elements = Vec::<(usize, usize, usize, Vec<usize>)>::new();
    let mut data = GmshData::default();
    let mut selected_node_view = false;
    let mut selected_element_view = false;
    let mut seen_entities = false;
    let mut seen_nodes = false;
    let mut seen_elements = false;
    let mut total_element_nodes = 0usize;

    while reader.position < bytes.len() {
        let line = read_gmsh_nonempty_line(&mut reader, "section marker")?;
        let section = line.trim();
        match section {
            "$Entities" => {
                if seen_entities || seen_nodes {
                    return Err(Error::InvalidInput(
                        "binary Gmsh MSH 4.0 $Entities must appear once before $Nodes".into(),
                    ));
                }
                seen_entities = true;
                skip_gmsh_binary_v40_entities(&mut reader)?;
            }
            "$Nodes" => {
                if !seen_entities || seen_nodes {
                    return Err(Error::InvalidInput(
                        "binary Gmsh MSH 4.0 requires one $Entities section before $Nodes".into(),
                    ));
                }
                seen_nodes = true;
                parse_gmsh_binary_v40_nodes(&mut reader, &mut nodes)?;
            }
            "$Elements" => {
                if !seen_nodes || seen_elements {
                    return Err(Error::InvalidInput(
                        "binary Gmsh $Elements must follow exactly one $Nodes section".into(),
                    ));
                }
                seen_elements = true;
                parse_gmsh_binary_v40_elements(
                    &mut reader,
                    &nodes,
                    &mut elements,
                    &mut total_element_nodes,
                )?;
            }
            "$NodeData" | "$ElementData" => {
                if !seen_elements {
                    return Err(Error::InvalidInput(
                        "binary Gmsh data sections must follow the mesh sections".into(),
                    ));
                }
                let is_node_data = section == "$NodeData";
                let selected = if is_node_data {
                    let selected = !selected_node_view;
                    selected_node_view = true;
                    selected
                } else {
                    let selected = !selected_element_view;
                    selected_element_view = true;
                    selected
                };
                parse_gmsh_binary_data(&mut reader, section, is_node_data, selected, &mut data)?;
            }
            "$ElementNodeData" => {
                return Err(Error::Unsupported(
                    "binary Gmsh MSH 4.0 ElementNodeData is not supported".into(),
                ));
            }
            "$PhysicalNames" | "$Comments" | "$InterpolationScheme" => {
                skip_gmsh_ascii_section(&mut reader, section)?;
            }
            "$PartitionedEntities" | "$Periodic" | "$GhostElements" | "$Parametrizations" => {
                return Err(Error::Unsupported(format!(
                    "binary Gmsh section '{section}' is not supported"
                )));
            }
            section if section.starts_with('$') && !section.starts_with("$End") => {
                return Err(Error::Unsupported(format!(
                    "unknown binary Gmsh section '{section}' is not supported"
                )));
            }
            section if section.starts_with("$End") => {
                return Err(Error::InvalidInput(format!(
                    "binary Gmsh file has an unmatched section terminator '{section}'"
                )));
            }
            _ => {
                return Err(Error::InvalidInput(format!(
                    "unexpected text outside a binary Gmsh section: '{section}'"
                )));
            }
        }
    }

    if !seen_entities || !seen_nodes || !seen_elements {
        return Err(Error::InvalidInput(
            "binary Gmsh MSH 4.0 must contain $Entities, $Nodes and $Elements sections".into(),
        ));
    }
    for (tag, value) in &data.node_scalars {
        if let Some(node) = nodes.get_mut(tag) {
            node.scalar = Some(*value);
        }
    }
    let mut cells = Vec::new();
    for (element_tag, vtk_type, corner_count, node_ids) in elements {
        let scalar = data.element_scalars.get(&element_tag).copied();
        for primitive in vtk_cell_primitives(vtk_type, &node_ids[..corner_count], scalar)? {
            if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                return Err(Error::LimitExceeded(format!(
                    "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                )));
            }
            cells.push(primitive);
        }
    }
    let title = match data.title.as_deref() {
        Some(name) => format!("Gmsh MSH 4.0 Binary FEA Mesh: {name}"),
        None => "Gmsh MSH 4.0 Binary FEA Mesh".into(),
    };
    Ok((nodes, cells, title, data.warnings))
}

fn skip_gmsh_binary_v40_entities(reader: &mut GmshBinaryReader<'_>) -> Result<()> {
    let counts = [
        reader.size_t("point entity count")?,
        reader.size_t("curve entity count")?,
        reader.size_t("surface entity count")?,
        reader.size_t("volume entity count")?,
    ];
    let entity_count = counts
        .iter()
        .try_fold(0usize, |total, count| total.checked_add(*count))
        .ok_or_else(|| Error::LimitExceeded("Gmsh entity count overflowed".into()))?;
    if entity_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh entity count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    for (dimension, count) in counts.into_iter().enumerate() {
        for _ in 0..count {
            let tag = reader.i32("entity tag")?;
            if tag <= 0 {
                return Err(Error::InvalidInput(
                    "Gmsh entity tag must be positive".into(),
                ));
            }
            // MSH 4.0 writes six bounding-box coordinates for points too;
            // MSH 4.1 changes point entities to three coordinate values.
            for _ in 0..6 {
                let _ = reader.f64("entity bounding box")?;
            }
            let physical_tags = reader.size_t("entity physical tag count")?;
            if physical_tags > MAX_SIMULATION_CELLS {
                return Err(Error::LimitExceeded(
                    "Gmsh physical tag count is excessive".into(),
                ));
            }
            for _ in 0..physical_tags {
                let _ = reader.i32("entity physical tag")?;
            }
            if dimension > 0 {
                let boundary_count = reader.size_t("entity boundary count")?;
                if boundary_count > MAX_SIMULATION_POINTS {
                    return Err(Error::LimitExceeded(
                        "Gmsh entity boundary count is excessive".into(),
                    ));
                }
                for _ in 0..boundary_count {
                    let _ = reader.i32("entity boundary tag")?;
                }
            }
        }
    }
    reader.binary_section_end("$EndEntities")
}

fn parse_gmsh_binary_v40_nodes(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &mut HashMap<usize, MeshNode>,
) -> Result<()> {
    let block_count = reader.size_t("node block count")?;
    let declared_node_count = reader.size_t("node count")?;
    if block_count > MAX_SIMULATION_POINTS || declared_node_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.0 node or block count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    nodes.reserve(declared_node_count);
    for _ in 0..block_count {
        let entity_tag = reader.i32("node entity tag")?;
        let entity_dim = reader.i32("node entity dimension")?;
        let parametric = reader.i32("parametric flag")?;
        let nodes_in_block = reader.size_t("node block size")?;
        if entity_tag <= 0
            || !(0..=3).contains(&entity_dim)
            || !(0..=1).contains(&parametric)
            || nodes_in_block > declared_node_count.saturating_sub(nodes.len())
        {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.0 node block header".into(),
            ));
        }
        for _ in 0..nodes_in_block {
            let tag = usize::try_from(reader.i32("node tag")?)
                .ok()
                .filter(|tag| *tag > 0)
                .ok_or_else(|| Error::InvalidInput("Gmsh node tag must be positive".into()))?;
            let x = reader.f64("node x coordinate")?;
            let y = reader.f64("node y coordinate")?;
            let z = reader.f64("node z coordinate")?;
            if [x, y, z].iter().any(|coordinate| coordinate.abs() > 1.0e12) {
                return Err(Error::InvalidInput(
                    "Gmsh MSH 4.0 node coordinate is outside the supported range".into(),
                ));
            }
            if parametric == 1 {
                for _ in 0..entity_dim {
                    let parameter = reader.f64("node parametric coordinate")?;
                    if !parameter.is_finite() {
                        return Err(Error::InvalidInput(
                            "Gmsh node has a non-finite parametric coordinate".into(),
                        ));
                    }
                }
            }
            if nodes.insert(tag, MeshNode { x, y, scalar: None }).is_some() {
                return Err(Error::InvalidInput(format!(
                    "duplicate Gmsh node tag {tag}"
                )));
            }
        }
    }
    if nodes.len() != declared_node_count {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.0 node blocks do not match the declared total".into(),
        ));
    }
    reader.binary_section_end("$EndNodes")
}

fn parse_gmsh_binary_v40_elements(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &HashMap<usize, MeshNode>,
    elements: &mut Vec<(usize, usize, usize, Vec<usize>)>,
    total_element_nodes: &mut usize,
) -> Result<()> {
    let block_count = reader.size_t("element block count")?;
    let declared_element_count = reader.size_t("element count")?;
    if block_count > MAX_SIMULATION_CELLS || declared_element_count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.0 element or block count exceeds {MAX_SIMULATION_CELLS}"
        )));
    }
    elements.reserve(declared_element_count);
    let mut seen_elements = HashSet::with_capacity(declared_element_count);
    for _ in 0..block_count {
        let entity_tag = reader.i32("element entity tag")?;
        let entity_dim = reader.i32("element entity dimension")?;
        let element_type = usize::try_from(reader.i32("element type")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element type".into()))?;
        let elements_in_block = reader.size_t("element block size")?;
        if entity_tag <= 0
            || !(0..=3).contains(&entity_dim)
            || elements_in_block > declared_element_count.saturating_sub(seen_elements.len())
        {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.0 element block header".into(),
            ));
        }
        let (node_count, vtk_type, corner_count) =
            gmsh_element_info(element_type).ok_or_else(|| {
                Error::Unsupported(format!("Gmsh element type {element_type} is not supported"))
            })?;
        *total_element_nodes =
            total_element_nodes
                .checked_add(elements_in_block.checked_mul(node_count).ok_or_else(|| {
                    Error::LimitExceeded("Gmsh connectivity count overflowed".into())
                })?)
                .ok_or_else(|| Error::LimitExceeded("Gmsh connectivity count overflowed".into()))?;
        if *total_element_nodes > MAX_VTK_TOTAL_VALUES {
            return Err(Error::LimitExceeded(format!(
                "Gmsh connectivity exceeds {MAX_VTK_TOTAL_VALUES} node references"
            )));
        }
        for _ in 0..elements_in_block {
            let element_tag = usize::try_from(reader.i32("element tag")?)
                .ok()
                .filter(|tag| *tag > 0)
                .ok_or_else(|| Error::InvalidInput("Gmsh element tag must be positive".into()))?;
            if !seen_elements.insert(element_tag) {
                return Err(Error::InvalidInput(format!(
                    "duplicate Gmsh element tag {element_tag}"
                )));
            }
            let mut node_ids = Vec::with_capacity(node_count);
            for _ in 0..node_count {
                let node_tag = usize::try_from(reader.i32("element node tag")?)
                    .ok()
                    .filter(|tag| *tag > 0)
                    .ok_or_else(|| {
                        Error::InvalidInput("Gmsh element node tag must be positive".into())
                    })?;
                if !nodes.contains_key(&node_tag) {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} references unknown node {node_tag}"
                    )));
                }
                node_ids.push(node_tag);
            }
            elements.push((element_tag, vtk_type, corner_count, node_ids));
        }
    }
    if seen_elements.len() != declared_element_count {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.0 element blocks do not match the declared total".into(),
        ));
    }
    reader.binary_section_end("$EndElements")
}

pub(super) fn parse_gmsh_binary_v41(bytes: &[u8]) -> Result<SimulationParseOutput> {
    let mut reader = GmshBinaryReader::new(bytes);
    if reader.line("mesh format marker")?.trim() != "$MeshFormat" {
        return Err(Error::InvalidInput(
            "binary Gmsh file is missing $MeshFormat".into(),
        ));
    }
    let format_line = reader.line("mesh format header")?;
    let mut fields = format_line.split_whitespace();
    let version = fields
        .next()
        .and_then(|value| value.parse::<f64>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh MSH version".into()))?;
    let file_type = fields
        .next()
        .and_then(|value| value.parse::<u8>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh file type".into()))?;
    let size_t_width = fields
        .next()
        .and_then(|value| value.parse::<usize>().ok())
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh data size".into()))?;
    if !(4.1..4.2).contains(&version) || file_type != 1 {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH version {version} is unsupported; use binary MSH 2.2 or 4.1"
        )));
    }
    if !matches!(size_t_width, 4 | 8) {
        return Err(Error::Unsupported(format!(
            "binary Gmsh MSH 4.1 size_t width {size_t_width} is unsupported"
        )));
    }
    reader.size_t_width = size_t_width;
    let marker = reader.binary_bytes(4, "byte-order marker")?;
    reader.byte_order = match marker {
        [1, 0, 0, 0] => GmshByteOrder::Little,
        [0, 0, 0, 1] => GmshByteOrder::Big,
        _ => {
            return Err(Error::InvalidInput(
                "binary Gmsh byte-order marker is invalid".into(),
            ));
        }
    };
    let end_format = read_gmsh_nonempty_line(&mut reader, "mesh format end marker")?;
    if end_format.trim() != "$EndMeshFormat" {
        return Err(Error::InvalidInput(format!(
            "expected Gmsh $EndMeshFormat, found '{end_format}'"
        )));
    }

    let mut nodes = HashMap::new();
    let mut elements = Vec::<(usize, usize, usize, Vec<usize>)>::new();
    let mut data = GmshData::default();
    let mut selected_node_view = false;
    let mut selected_element_view = false;
    let mut seen_nodes = false;
    let mut seen_elements = false;
    let mut total_element_nodes = 0usize;

    while reader.position < bytes.len() {
        let line = read_gmsh_nonempty_line(&mut reader, "section marker")?;
        let section = line.trim();
        match section {
            "$Entities" => skip_gmsh_binary_v41_entities(&mut reader)?,
            "$Nodes" => {
                if seen_nodes {
                    return Err(Error::InvalidInput(
                        "binary Gmsh file contains multiple $Nodes sections".into(),
                    ));
                }
                seen_nodes = true;
                parse_gmsh_binary_v41_nodes(&mut reader, &mut nodes)?;
            }
            "$Elements" => {
                if !seen_nodes || seen_elements {
                    return Err(Error::InvalidInput(
                        "binary Gmsh $Elements must follow exactly one $Nodes section".into(),
                    ));
                }
                seen_elements = true;
                parse_gmsh_binary_v41_elements(
                    &mut reader,
                    &nodes,
                    &mut elements,
                    &mut total_element_nodes,
                )?;
            }
            "$NodeData" | "$ElementData" => {
                if !seen_elements {
                    return Err(Error::InvalidInput(
                        "binary Gmsh data sections must follow the mesh sections".into(),
                    ));
                }
                let is_node_data = section == "$NodeData";
                let selected = if is_node_data {
                    let selected = !selected_node_view;
                    selected_node_view = true;
                    selected
                } else {
                    let selected = !selected_element_view;
                    selected_element_view = true;
                    selected
                };
                parse_gmsh_binary_data(&mut reader, section, is_node_data, selected, &mut data)?;
            }
            "$ElementNodeData" => {
                if !seen_elements {
                    return Err(Error::InvalidInput(
                        "binary Gmsh data sections must follow the mesh sections".into(),
                    ));
                }
                parse_gmsh_binary_element_node_data(&mut reader, &mut data)?;
            }
            "$PhysicalNames" | "$Comments" | "$InterpolationScheme" => {
                skip_gmsh_ascii_section(&mut reader, section)?;
            }
            "$PartitionedEntities" | "$Periodic" | "$GhostElements" | "$Parametrizations" => {
                return Err(Error::Unsupported(format!(
                    "binary Gmsh section '{section}' is not supported"
                )));
            }
            section if section.starts_with('$') && !section.starts_with("$End") => {
                return Err(Error::Unsupported(format!(
                    "unknown binary Gmsh section '{section}' is not supported"
                )));
            }
            section if section.starts_with("$End") => {
                return Err(Error::InvalidInput(format!(
                    "binary Gmsh file has an unmatched section terminator '{section}'"
                )));
            }
            _ => {
                return Err(Error::InvalidInput(format!(
                    "unexpected text outside a binary Gmsh section: '{section}'"
                )));
            }
        }
    }

    if !seen_nodes || !seen_elements {
        return Err(Error::InvalidInput(
            "binary Gmsh MSH 4.1 must contain $Nodes and $Elements sections".into(),
        ));
    }
    for (tag, value) in &data.node_scalars {
        if let Some(node) = nodes.get_mut(tag) {
            node.scalar = Some(*value);
        }
    }
    let mut cells = Vec::new();
    for (element_tag, vtk_type, corner_count, node_ids) in elements {
        let scalar = data.element_scalars.get(&element_tag).copied();
        for primitive in vtk_cell_primitives(vtk_type, &node_ids[..corner_count], scalar)? {
            if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                return Err(Error::LimitExceeded(format!(
                    "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                )));
            }
            cells.push(primitive);
        }
    }
    let title = match data.title.as_deref() {
        Some(name) => format!("Gmsh MSH 4.1 Binary FEA Mesh: {name}"),
        None => "Gmsh MSH 4.1 Binary FEA Mesh".into(),
    };
    Ok((nodes, cells, title, data.warnings))
}

fn parse_gmsh_binary_v41_nodes(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &mut HashMap<usize, MeshNode>,
) -> Result<()> {
    let block_count = reader.size_t("node block count")?;
    let declared_node_count = reader.size_t("node count")?;
    let min_node_tag = reader.size_t("minimum node tag")?;
    let max_node_tag = reader.size_t("maximum node tag")?;
    if block_count > MAX_SIMULATION_POINTS || declared_node_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.1 node or block count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    if declared_node_count > 0 && (min_node_tag == 0 || min_node_tag > max_node_tag) {
        return Err(Error::InvalidInput("invalid Gmsh node tag range".into()));
    }
    nodes.reserve(declared_node_count);
    for _ in 0..block_count {
        let entity_dim = usize::try_from(reader.i32("node entity dimension")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh node entity dimension".into()))?;
        let _entity_tag = reader.i32("node entity tag")?;
        let parametric = reader.i32("parametric flag")?;
        let nodes_in_block = reader.size_t("node block size")?;
        if entity_dim > 3 || !(0..=1).contains(&parametric) {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.1 node block header".into(),
            ));
        }
        if nodes_in_block > declared_node_count.saturating_sub(nodes.len()) {
            return Err(Error::InvalidInput(
                "Gmsh node block sizes exceed the declared node count".into(),
            ));
        }
        let mut tags = Vec::with_capacity(nodes_in_block);
        for _ in 0..nodes_in_block {
            let tag = reader.size_t("node tag")?;
            if tag == 0 || tag < min_node_tag || tag > max_node_tag || nodes.contains_key(&tag) {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh node tag {tag}"
                )));
            }
            tags.push(tag);
        }
        for tag in tags {
            let x = reader.f64("node x coordinate")?;
            let y = reader.f64("node y coordinate")?;
            let z = reader.f64("node z coordinate")?;
            if [x, y, z].iter().any(|coordinate| coordinate.abs() > 1.0e12) {
                return Err(Error::InvalidInput(
                    "Gmsh MSH 4.1 node coordinate is outside the supported range".into(),
                ));
            }
            if parametric == 1 {
                for _ in 0..entity_dim {
                    let parameter = reader.f64("node parametric coordinate")?;
                    if !parameter.is_finite() {
                        return Err(Error::InvalidInput(
                            "Gmsh node has a non-finite parametric coordinate".into(),
                        ));
                    }
                }
            }
            nodes.insert(tag, MeshNode { x, y, scalar: None });
        }
    }
    if nodes.len() != declared_node_count {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.1 node blocks do not match the declared total".into(),
        ));
    }
    reader.binary_section_end("$EndNodes")
}

fn parse_gmsh_binary_v41_elements(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &HashMap<usize, MeshNode>,
    elements: &mut Vec<(usize, usize, usize, Vec<usize>)>,
    total_element_nodes: &mut usize,
) -> Result<()> {
    let block_count = reader.size_t("element block count")?;
    let declared_element_count = reader.size_t("element count")?;
    let min_element_tag = reader.size_t("minimum element tag")?;
    let max_element_tag = reader.size_t("maximum element tag")?;
    if block_count > MAX_SIMULATION_CELLS || declared_element_count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.1 element or block count exceeds {MAX_SIMULATION_CELLS}"
        )));
    }
    if declared_element_count > 0 && (min_element_tag == 0 || min_element_tag > max_element_tag) {
        return Err(Error::InvalidInput("invalid Gmsh element tag range".into()));
    }
    elements.reserve(declared_element_count);
    let mut seen_elements = HashSet::with_capacity(declared_element_count);
    for _ in 0..block_count {
        let entity_dim = usize::try_from(reader.i32("element entity dimension")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element entity dimension".into()))?;
        let _entity_tag = reader.i32("element entity tag")?;
        let element_type = usize::try_from(reader.i32("element type")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element type".into()))?;
        let elements_in_block = reader.size_t("element block size")?;
        if entity_dim > 3
            || elements_in_block > declared_element_count.saturating_sub(seen_elements.len())
        {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.1 element block header".into(),
            ));
        }
        let (node_count, vtk_type, corner_count) =
            gmsh_element_info(element_type).ok_or_else(|| {
                Error::Unsupported(format!("Gmsh element type {element_type} is not supported"))
            })?;
        *total_element_nodes =
            total_element_nodes
                .checked_add(elements_in_block.checked_mul(node_count).ok_or_else(|| {
                    Error::LimitExceeded("Gmsh connectivity count overflowed".into())
                })?)
                .ok_or_else(|| Error::LimitExceeded("Gmsh connectivity count overflowed".into()))?;
        if *total_element_nodes > MAX_VTK_TOTAL_VALUES {
            return Err(Error::LimitExceeded(format!(
                "Gmsh connectivity exceeds {MAX_VTK_TOTAL_VALUES} node references"
            )));
        }
        for _ in 0..elements_in_block {
            let element_tag = reader.size_t("element tag")?;
            if element_tag == 0
                || element_tag < min_element_tag
                || element_tag > max_element_tag
                || !seen_elements.insert(element_tag)
            {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh element tag {element_tag}"
                )));
            }
            let mut node_ids = Vec::with_capacity(node_count);
            for _ in 0..node_count {
                let node_id = reader.size_t("element node tag")?;
                if node_id == 0 || !nodes.contains_key(&node_id) {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} references invalid or unknown node {node_id}"
                    )));
                }
                node_ids.push(node_id);
            }
            elements.push((element_tag, vtk_type, corner_count, node_ids));
        }
    }
    if seen_elements.len() != declared_element_count {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.1 element blocks do not match the declared total".into(),
        ));
    }
    reader.binary_section_end("$EndElements")
}

fn skip_gmsh_binary_v41_entities(reader: &mut GmshBinaryReader<'_>) -> Result<()> {
    let counts = [
        reader.size_t("point entity count")?,
        reader.size_t("curve entity count")?,
        reader.size_t("surface entity count")?,
        reader.size_t("volume entity count")?,
    ];
    let entity_count = counts
        .iter()
        .try_fold(0usize, |total, count| total.checked_add(*count))
        .ok_or_else(|| Error::LimitExceeded("Gmsh entity count overflowed".into()))?;
    if entity_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh entity count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    for (dimension, count) in counts.into_iter().enumerate() {
        for _ in 0..count {
            let _tag = reader.i32("entity tag")?;
            if dimension == 0 {
                for _ in 0..3 {
                    let _ = reader.f64("point entity coordinate")?;
                }
            } else {
                for _ in 0..6 {
                    let _ = reader.f64("entity bounding box")?;
                }
            }
            let physical_tags = reader.size_t("entity physical tag count")?;
            if physical_tags > MAX_SIMULATION_CELLS {
                return Err(Error::LimitExceeded(
                    "Gmsh physical tag count is excessive".into(),
                ));
            }
            for _ in 0..physical_tags {
                let _ = reader.i32("entity physical tag")?;
            }
            if dimension > 0 {
                let boundary_count = reader.size_t("entity boundary count")?;
                if boundary_count > MAX_SIMULATION_POINTS {
                    return Err(Error::LimitExceeded(
                        "Gmsh entity boundary count is excessive".into(),
                    ));
                }
                for _ in 0..boundary_count {
                    let _ = reader.i32("entity boundary tag")?;
                }
            }
        }
    }
    reader.binary_section_end("$EndEntities")
}

fn read_gmsh_nonempty_line(reader: &mut GmshBinaryReader<'_>, context: &str) -> Result<String> {
    loop {
        let line = reader.line(context)?;
        if !line.trim().is_empty() {
            return Ok(line);
        }
    }
}

fn parse_gmsh_ascii_count(reader: &mut GmshBinaryReader<'_>, context: &str) -> Result<usize> {
    let line = read_gmsh_nonempty_line(reader, context)?;
    line.trim()
        .parse::<usize>()
        .map_err(|_| Error::InvalidInput(format!("invalid binary Gmsh {context} count '{line}'")))
}

fn parse_gmsh_binary_nodes(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &mut HashMap<usize, MeshNode>,
) -> Result<()> {
    let count = parse_gmsh_ascii_count(reader, "node")?;
    if count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh node count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    nodes.reserve(count);
    for _ in 0..count {
        let tag = reader.i32("node tag")?;
        let id = usize::try_from(tag)
            .ok()
            .filter(|id| *id > 0)
            .ok_or_else(|| Error::InvalidInput("Gmsh node tag must be positive".into()))?;
        let x = reader.f64("node x coordinate")?;
        let y = reader.f64("node y coordinate")?;
        let z = reader.f64("node z coordinate")?;
        if [x, y, z].iter().any(|value| value.abs() > 1.0e12) {
            return Err(Error::InvalidInput(
                "Gmsh node coordinate is outside the supported range".into(),
            ));
        }
        if nodes.insert(id, MeshNode { x, y, scalar: None }).is_some() {
            return Err(Error::InvalidInput(format!("duplicate Gmsh node tag {id}")));
        }
    }
    reader.binary_section_end("$EndNodes")
}

fn parse_gmsh_binary_elements(
    reader: &mut GmshBinaryReader<'_>,
    nodes: &HashMap<usize, MeshNode>,
    elements: &mut Vec<(usize, usize, usize, Vec<usize>)>,
) -> Result<()> {
    let count = parse_gmsh_ascii_count(reader, "element")?;
    if count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh element count exceeds {MAX_SIMULATION_CELLS}"
        )));
    }
    elements.reserve(count);
    let mut seen_elements = HashSet::with_capacity(count);
    let mut read_count = 0usize;
    while read_count < count {
        let element_type = usize::try_from(reader.i32("element type")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element type".into()))?;
        let block_count = usize::try_from(reader.i32("element block count")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element block count".into()))?;
        let tag_count = usize::try_from(reader.i32("element tag count")?)
            .map_err(|_| Error::InvalidInput("invalid Gmsh element tag count".into()))?;
        if block_count == 0 || block_count > count.saturating_sub(read_count) || tag_count > 64 {
            return Err(Error::InvalidInput(
                "invalid binary Gmsh element block dimensions".into(),
            ));
        }
        let (node_count, vtk_type, corner_count) =
            gmsh_element_info(element_type).ok_or_else(|| {
                Error::Unsupported(format!("Gmsh element type {element_type} is not supported"))
            })?;
        for _ in 0..block_count {
            let element_tag = usize::try_from(reader.i32("element tag")?)
                .ok()
                .filter(|tag| *tag > 0)
                .ok_or_else(|| Error::InvalidInput("Gmsh element tag must be positive".into()))?;
            if !seen_elements.insert(element_tag) {
                return Err(Error::InvalidInput(format!(
                    "duplicate Gmsh element tag {element_tag}"
                )));
            }
            for _ in 0..tag_count {
                let _ = reader.i32("element metadata tag")?;
            }
            let mut node_ids = Vec::with_capacity(node_count);
            for _ in 0..node_count {
                let node_id = usize::try_from(reader.i32("element node tag")?)
                    .ok()
                    .filter(|tag| *tag > 0)
                    .ok_or_else(|| {
                        Error::InvalidInput("Gmsh element node tag must be positive".into())
                    })?;
                if !nodes.contains_key(&node_id) {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} references unknown node {node_id}"
                    )));
                }
                node_ids.push(node_id);
            }
            elements.push((element_tag, vtk_type, corner_count, node_ids));
        }
        read_count += block_count;
    }
    reader.binary_section_end("$EndElements")
}

fn parse_gmsh_binary_data(
    reader: &mut GmshBinaryReader<'_>,
    section: &str,
    is_node_data: bool,
    selected: bool,
    data: &mut GmshData,
) -> Result<()> {
    let string_tag_count = parse_gmsh_ascii_count(reader, "data string tag")?;
    if string_tag_count > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh data string tag count exceeds 64".into(),
        ));
    }
    let mut view_name = None;
    for index in 0..string_tag_count {
        let tag = read_gmsh_nonempty_line(reader, "data string tag")?;
        if index == 0 {
            view_name = Some(tag.trim().trim_matches('"').to_owned());
        }
    }
    let real_tag_count = parse_gmsh_ascii_count(reader, "data real tag")?;
    if real_tag_count > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh data real tag count exceeds 64".into(),
        ));
    }
    for _ in 0..real_tag_count {
        let value = read_gmsh_nonempty_line(reader, "data real tag")?;
        let parsed = value
            .trim()
            .parse::<f64>()
            .map_err(|_| Error::InvalidInput(format!("invalid Gmsh data real tag '{value}'")))?;
        if !parsed.is_finite() {
            return Err(Error::InvalidInput(
                "Gmsh data real tag is non-finite".into(),
            ));
        }
    }
    let integer_tag_count = parse_gmsh_ascii_count(reader, "data integer tag")?;
    if integer_tag_count > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh data integer tag count exceeds 64".into(),
        ));
    }
    let mut integer_tags = Vec::with_capacity(integer_tag_count);
    for _ in 0..integer_tag_count {
        let value = read_gmsh_nonempty_line(reader, "data integer tag")?;
        integer_tags.push(value.trim().parse::<i64>().map_err(|_| {
            Error::InvalidInput(format!("invalid Gmsh data integer tag '{value}'"))
        })?);
    }
    if integer_tags.len() < 3 {
        return Err(Error::InvalidInput(format!(
            "Gmsh {section} must provide time step, component count, and entry count"
        )));
    }
    let component_count = usize::try_from(integer_tags[1])
        .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {section} component count")))?;
    let entry_count = usize::try_from(integer_tags[2])
        .map_err(|_| Error::InvalidInput(format!("invalid Gmsh {section} entry count")))?;
    if component_count == 0 || component_count > 256 {
        return Err(Error::LimitExceeded(format!(
            "Gmsh {section} component count must be between 1 and 256"
        )));
    }
    if entry_count > MAX_SIMULATION_POINTS.max(MAX_SIMULATION_CELLS)
        || entry_count
            .checked_mul(component_count)
            .is_none_or(|count| count > MAX_VTK_TOTAL_VALUES)
    {
        return Err(Error::LimitExceeded(format!(
            "Gmsh {section} data exceeds the bounded entry/value limit"
        )));
    }
    if !selected {
        data.warnings.push(format!(
            "additional Gmsh {section} view was ignored; only the first view is rendered"
        ));
    } else if component_count > 9 {
        data.warnings.push(format!(
            "Gmsh {section} view '{}' with {component_count} components was skipped",
            view_name.as_deref().unwrap_or("unnamed")
        ));
    } else if component_count > 1 {
        data.warnings.push(format!(
            "Gmsh {section} view '{}' has {component_count} components; preview colors use Euclidean magnitude, not domain-specific equivalent stress",
            view_name.as_deref().unwrap_or("unnamed")
        ));
    }
    if selected
        && component_count <= 9
        && let Some(name) = view_name.as_deref()
    {
        data.title = Some(match data.title.take() {
            Some(previous) => format!("{previous} / {name}"),
            None => name.to_owned(),
        });
    }
    let target = if is_node_data {
        &mut data.node_scalars
    } else {
        &mut data.element_scalars
    };
    for _ in 0..entry_count {
        let tag = usize::try_from(reader.i32("data record tag")?)
            .ok()
            .filter(|tag| *tag > 0)
            .ok_or_else(|| Error::InvalidInput("Gmsh data record tag must be positive".into()))?;
        let mut magnitude = 0.0f64;
        let mut scalar = 0.0;
        for component_index in 0..component_count {
            let value = reader.f64("data value")?;
            if component_index == 0 {
                scalar = value;
            }
            magnitude = magnitude.hypot(value);
        }
        if selected && component_count <= 9 {
            let preview_value = if component_count == 1 {
                scalar
            } else {
                magnitude
            };
            if !preview_value.is_finite() {
                return Err(Error::InvalidInput(format!(
                    "Gmsh {section} vector magnitude overflows the supported numeric range"
                )));
            }
            if target.insert(tag, preview_value).is_some() {
                return Err(Error::InvalidInput(format!(
                    "duplicate Gmsh {section} data tag {tag}"
                )));
            }
        }
    }
    reader.binary_section_end(if is_node_data {
        "$EndNodeData"
    } else {
        "$EndElementData"
    })
}

fn parse_gmsh_binary_element_node_data(
    reader: &mut GmshBinaryReader<'_>,
    data: &mut GmshData,
) -> Result<()> {
    let string_tags = parse_gmsh_ascii_count(reader, "ElementNodeData string tag")?;
    if string_tags > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh ElementNodeData string tag count exceeds 64".into(),
        ));
    }
    for _ in 0..string_tags {
        let _ = read_gmsh_nonempty_line(reader, "ElementNodeData string tag")?;
    }
    let real_tags = parse_gmsh_ascii_count(reader, "ElementNodeData real tag")?;
    if real_tags > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh ElementNodeData real tag count exceeds 64".into(),
        ));
    }
    for _ in 0..real_tags {
        let _ = read_gmsh_nonempty_line(reader, "ElementNodeData real tag")?;
    }
    let integer_tags = parse_gmsh_ascii_count(reader, "ElementNodeData integer tag")?;
    if integer_tags > 64 {
        return Err(Error::LimitExceeded(
            "Gmsh ElementNodeData integer tag count exceeds 64".into(),
        ));
    }
    let mut values = Vec::with_capacity(integer_tags);
    for _ in 0..integer_tags {
        let value = read_gmsh_nonempty_line(reader, "ElementNodeData integer tag")?;
        values.push(value.trim().parse::<i64>().map_err(|_| {
            Error::InvalidInput(format!(
                "invalid Gmsh ElementNodeData integer tag '{value}'"
            ))
        })?);
    }
    if values.len() < 3 {
        return Err(Error::InvalidInput(
            "Gmsh ElementNodeData must provide component and entry counts".into(),
        ));
    }
    let component_count = usize::try_from(values[1])
        .map_err(|_| Error::InvalidInput("invalid Gmsh ElementNodeData component count".into()))?;
    let entry_count = usize::try_from(values[2])
        .map_err(|_| Error::InvalidInput("invalid Gmsh ElementNodeData entry count".into()))?;
    if component_count == 0 || component_count > 256 || entry_count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(
            "Gmsh ElementNodeData exceeds the bounded entry/component limit".into(),
        ));
    }
    let mut total_values = 0usize;
    for _ in 0..entry_count {
        let _tag = reader.i32("ElementNodeData element tag")?;
        let nodes_per_element = usize::try_from(reader.i32("ElementNodeData node count")?)
            .map_err(|_| Error::InvalidInput("invalid ElementNodeData node count".into()))?;
        total_values = total_values
            .checked_add(
                nodes_per_element
                    .checked_mul(component_count)
                    .ok_or_else(|| {
                        Error::LimitExceeded("Gmsh ElementNodeData value count overflowed".into())
                    })?,
            )
            .ok_or_else(|| Error::LimitExceeded("Gmsh ElementNodeData size overflowed".into()))?;
        if total_values > MAX_VTK_TOTAL_VALUES {
            return Err(Error::LimitExceeded(
                "Gmsh ElementNodeData exceeds the bounded value limit".into(),
            ));
        }
        for _ in 0..nodes_per_element.saturating_mul(component_count) {
            let _ = reader.f64("ElementNodeData value")?;
        }
    }
    data.warnings.push(
        "Gmsh ElementNodeData is not rendered; use NodeData or ElementData scalar views".into(),
    );
    reader.binary_section_end("$EndElementNodeData")
}

fn skip_gmsh_ascii_section(reader: &mut GmshBinaryReader<'_>, start: &str) -> Result<()> {
    let section_name = start
        .strip_prefix('$')
        .ok_or_else(|| Error::InvalidInput("invalid Gmsh section name".into()))?;
    let expected = format!("$End{section_name}");
    loop {
        let line = reader.line("optional section")?;
        if line.trim() == expected {
            return Ok(());
        }
        if line.trim().starts_with("$End") {
            return Err(Error::InvalidInput(format!(
                "Gmsh section {start} was terminated by '{}'",
                line.trim()
            )));
        }
    }
}

fn parse_gmsh_v2(
    text: &str,
    data: &GmshData,
) -> Result<(HashMap<usize, MeshNode>, Vec<MeshCell>, String)> {
    let mut nodes = HashMap::new();
    let mut cells = Vec::new();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if line == "$Nodes" {
            i += 1;
            let count_line = lines
                .get(i)
                .ok_or_else(|| Error::InvalidInput("Gmsh $Nodes is missing its count".into()))?;
            let count = count_line
                .parse::<usize>()
                .map_err(|_| Error::InvalidInput("invalid Gmsh node count".into()))?;
            if count > MAX_SIMULATION_POINTS {
                return Err(Error::LimitExceeded(format!(
                    "Gmsh node count exceeds {MAX_SIMULATION_POINTS}"
                )));
            }
            i += 1;
            for _ in 0..count {
                let record = lines
                    .get(i)
                    .filter(|line| !line.starts_with('$'))
                    .ok_or_else(|| {
                        Error::InvalidInput(
                            "Gmsh $Nodes section ends before its declared count".into(),
                        )
                    })?;
                let parts: Vec<&str> = record.split_whitespace().collect();
                if parts.len() < 4 {
                    return Err(Error::InvalidInput("incomplete Gmsh node record".into()));
                }
                let id = parts[0]
                    .parse::<usize>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh node tag".into()))?;
                let x = parts[1]
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh node x coordinate".into()))?;
                let y = parts[2]
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh node y coordinate".into()))?;
                let z = parts[3]
                    .parse::<f64>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh node z coordinate".into()))?;
                if id == 0 || [x, y, z].iter().any(|value| !value.is_finite()) {
                    return Err(Error::InvalidInput(
                        "Gmsh node has a zero tag or non-finite coordinate".into(),
                    ));
                }
                if nodes.insert(id, MeshNode { x, y, scalar: None }).is_some() {
                    return Err(Error::InvalidInput(format!("duplicate Gmsh node tag {id}")));
                }
                i += 1;
            }
        } else if line == "$Elements" {
            i += 1;
            let count_line = lines
                .get(i)
                .ok_or_else(|| Error::InvalidInput("Gmsh $Elements is missing its count".into()))?;
            let count = count_line
                .parse::<usize>()
                .map_err(|_| Error::InvalidInput("invalid Gmsh element count".into()))?;
            if count > MAX_SIMULATION_CELLS {
                return Err(Error::LimitExceeded(format!(
                    "Gmsh element count exceeds {MAX_SIMULATION_CELLS}"
                )));
            }
            i += 1;
            let mut seen_elements = HashSet::with_capacity(count);
            for _ in 0..count {
                let record = lines
                    .get(i)
                    .filter(|line| !line.starts_with('$'))
                    .ok_or_else(|| {
                        Error::InvalidInput(
                            "Gmsh $Elements section ends before its declared count".into(),
                        )
                    })?;
                let parts: Vec<&str> = record.split_whitespace().collect();
                if parts.len() < 4 {
                    return Err(Error::InvalidInput("incomplete Gmsh element record".into()));
                }
                let element_tag = parts[0]
                    .parse::<usize>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh element tag".into()))?;
                let element_type = parts[1]
                    .parse::<usize>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh element type".into()))?;
                let num_tags = parts[2]
                    .parse::<usize>()
                    .map_err(|_| Error::InvalidInput("invalid Gmsh element tag count".into()))?;
                if element_tag == 0 || !seen_elements.insert(element_tag) {
                    return Err(Error::InvalidInput(format!(
                        "invalid or duplicate Gmsh element tag {element_tag}"
                    )));
                }
                let node_start = 3usize.checked_add(num_tags).ok_or_else(|| {
                    Error::LimitExceeded("Gmsh element tag offset overflowed".into())
                })?;
                let (node_count, vtk_type, corner_count) = gmsh_element_info(element_type)
                    .ok_or_else(|| {
                        Error::Unsupported(format!(
                            "Gmsh element type {element_type} is not supported"
                        ))
                    })?;
                let node_end = node_start.checked_add(node_count).ok_or_else(|| {
                    Error::LimitExceeded("Gmsh element node list size overflowed".into())
                })?;
                if node_end > parts.len() {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} has an incomplete node list"
                    )));
                }
                let node_ids = parts[node_start..node_end]
                    .iter()
                    .map(|token| {
                        token.parse::<usize>().map_err(|_| {
                            Error::InvalidInput(format!(
                                "invalid node tag in Gmsh element {element_tag}"
                            ))
                        })
                    })
                    .collect::<Result<Vec<_>>>()?;
                for &node_id in &node_ids {
                    if !nodes.contains_key(&node_id) {
                        return Err(Error::InvalidInput(format!(
                            "Gmsh element {element_tag} references unknown node {node_id}"
                        )));
                    }
                }
                let scalar = data.element_scalars.get(&element_tag).copied();
                for primitive in vtk_cell_primitives(vtk_type, &node_ids[..corner_count], scalar)? {
                    if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                        return Err(Error::LimitExceeded(format!(
                            "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                        )));
                    }
                    cells.push(primitive);
                }
                i += 1;
            }
        }
        i += 1;
    }

    Ok((nodes, cells, "Gmsh FEA Mesh".into()))
}

fn gmsh_section_lines<'a>(lines: &'a [&'a str], name: &str) -> Result<&'a [&'a str]> {
    let marker = format!("${name}");
    let end_marker = format!("$End{name}");
    let start = lines
        .iter()
        .position(|line| *line == marker)
        .ok_or_else(|| Error::InvalidInput(format!("Gmsh file is missing {marker}")))?;
    let end = lines[start + 1..]
        .iter()
        .position(|line| *line == end_marker)
        .map(|offset| start + 1 + offset)
        .ok_or_else(|| Error::InvalidInput(format!("Gmsh file is missing {end_marker}")))?;
    Ok(&lines[start + 1..end])
}

fn next_gmsh_value<'a, T>(tokens: &mut impl Iterator<Item = &'a str>, context: &str) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    let value = tokens
        .next()
        .ok_or_else(|| Error::InvalidInput(format!("missing Gmsh {context}")))?;
    value
        .parse::<T>()
        .map_err(|error| Error::InvalidInput(format!("invalid Gmsh {context} '{value}': {error}")))
}

fn parse_gmsh_v41(
    lines: &[&str],
    data: &GmshData,
) -> Result<(HashMap<usize, MeshNode>, Vec<MeshCell>, String)> {
    let node_lines = gmsh_section_lines(lines, "Nodes")?;
    let mut node_tokens = node_lines.iter().copied().flat_map(str::split_whitespace);
    let block_count = next_gmsh_value::<usize>(&mut node_tokens, "node block count")?;
    let declared_node_count = next_gmsh_value::<usize>(&mut node_tokens, "node count")?;
    let min_node_tag = next_gmsh_value::<usize>(&mut node_tokens, "minimum node tag")?;
    let max_node_tag = next_gmsh_value::<usize>(&mut node_tokens, "maximum node tag")?;
    if block_count > MAX_SIMULATION_POINTS || declared_node_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.1 node or block count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }
    if declared_node_count > 0 && (min_node_tag == 0 || min_node_tag > max_node_tag) {
        return Err(Error::InvalidInput("invalid Gmsh node tag range".into()));
    }

    let mut nodes = HashMap::with_capacity(declared_node_count);
    for _ in 0..block_count {
        let entity_dim = next_gmsh_value::<usize>(&mut node_tokens, "node entity dimension")?;
        let _entity_tag = next_gmsh_value::<usize>(&mut node_tokens, "node entity tag")?;
        let parametric = next_gmsh_value::<usize>(&mut node_tokens, "parametric flag")?;
        let nodes_in_block = next_gmsh_value::<usize>(&mut node_tokens, "node block size")?;
        if entity_dim > 3 || parametric > 1 {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.1 node block header".into(),
            ));
        }
        if nodes_in_block > declared_node_count.saturating_sub(nodes.len()) {
            return Err(Error::InvalidInput(
                "Gmsh node block sizes exceed the declared node count".into(),
            ));
        }
        let mut tags = Vec::with_capacity(nodes_in_block);
        for _ in 0..nodes_in_block {
            let tag = next_gmsh_value::<usize>(&mut node_tokens, "node tag")?;
            if tag == 0 || tag < min_node_tag || tag > max_node_tag || nodes.contains_key(&tag) {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh node tag {tag}"
                )));
            }
            tags.push(tag);
        }
        for tag in tags {
            let x = next_gmsh_value::<f64>(&mut node_tokens, "node x coordinate")?;
            let y = next_gmsh_value::<f64>(&mut node_tokens, "node y coordinate")?;
            let z = next_gmsh_value::<f64>(&mut node_tokens, "node z coordinate")?;
            if [x, y, z]
                .iter()
                .any(|coordinate| !coordinate.is_finite() || coordinate.abs() > 1.0e12)
            {
                return Err(Error::InvalidInput(
                    "Gmsh MSH 4.1 node has a non-finite or out-of-range coordinate".into(),
                ));
            }
            if parametric == 1 {
                for _ in 0..entity_dim {
                    let parameter = next_gmsh_value::<f64>(&mut node_tokens, "node parameter")?;
                    if !parameter.is_finite() {
                        return Err(Error::InvalidInput(
                            "Gmsh node has a non-finite parametric coordinate".into(),
                        ));
                    }
                }
            }
            nodes.insert(tag, MeshNode { x, y, scalar: None });
        }
    }
    if nodes.len() != declared_node_count || node_tokens.next().is_some() {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.1 node blocks do not match the declared total".into(),
        ));
    }

    let element_lines = gmsh_section_lines(lines, "Elements")?;
    let mut element_tokens = element_lines
        .iter()
        .copied()
        .flat_map(str::split_whitespace);
    let block_count = next_gmsh_value::<usize>(&mut element_tokens, "element block count")?;
    let declared_element_count = next_gmsh_value::<usize>(&mut element_tokens, "element count")?;
    let min_element_tag = next_gmsh_value::<usize>(&mut element_tokens, "minimum element tag")?;
    let max_element_tag = next_gmsh_value::<usize>(&mut element_tokens, "maximum element tag")?;
    if block_count > MAX_SIMULATION_CELLS || declared_element_count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.1 element or block count exceeds {MAX_SIMULATION_CELLS}"
        )));
    }
    if declared_element_count > 0 && (min_element_tag == 0 || min_element_tag > max_element_tag) {
        return Err(Error::InvalidInput("invalid Gmsh element tag range".into()));
    }

    let mut cells = Vec::new();
    let mut seen_elements = HashSet::with_capacity(declared_element_count);
    for _ in 0..block_count {
        let entity_dim = next_gmsh_value::<usize>(&mut element_tokens, "element entity dimension")?;
        let _entity_tag = next_gmsh_value::<usize>(&mut element_tokens, "element entity tag")?;
        let element_type = next_gmsh_value::<usize>(&mut element_tokens, "element type")?;
        let elements_in_block =
            next_gmsh_value::<usize>(&mut element_tokens, "element block size")?;
        if entity_dim > 3
            || elements_in_block > declared_element_count.saturating_sub(seen_elements.len())
        {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.1 element block header".into(),
            ));
        }
        let (node_count, vtk_type, corner_count) =
            gmsh_element_info(element_type).ok_or_else(|| {
                Error::Unsupported(format!("Gmsh element type {element_type} is not supported"))
            })?;
        for _ in 0..elements_in_block {
            let element_tag = next_gmsh_value::<usize>(&mut element_tokens, "element tag")?;
            if element_tag == 0
                || element_tag < min_element_tag
                || element_tag > max_element_tag
                || !seen_elements.insert(element_tag)
            {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh element tag {element_tag}"
                )));
            }
            let mut node_ids = Vec::with_capacity(node_count);
            for _ in 0..node_count {
                let node_id = next_gmsh_value::<usize>(&mut element_tokens, "element node tag")?;
                if !nodes.contains_key(&node_id) {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} references unknown node {node_id}"
                    )));
                }
                node_ids.push(node_id);
            }
            let corners = &node_ids[..corner_count];
            let scalar = data.element_scalars.get(&element_tag).copied();
            for primitive in vtk_cell_primitives(vtk_type, corners, scalar)? {
                if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                    return Err(Error::LimitExceeded(format!(
                        "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                    )));
                }
                cells.push(primitive);
            }
        }
    }
    if seen_elements.len() != declared_element_count || element_tokens.next().is_some() {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.1 element blocks do not match the declared total".into(),
        ));
    }
    Ok((nodes, cells, "Gmsh MSH 4.1 FEA Mesh".into()))
}

fn parse_gmsh_v40(
    lines: &[&str],
    data: &GmshData,
) -> Result<(HashMap<usize, MeshNode>, Vec<MeshCell>, String)> {
    let node_lines = gmsh_section_lines(lines, "Nodes")?;
    let mut node_tokens = node_lines.iter().copied().flat_map(str::split_whitespace);
    let block_count = next_gmsh_value::<usize>(&mut node_tokens, "node block count")?;
    let declared_node_count = next_gmsh_value::<usize>(&mut node_tokens, "node count")?;
    if block_count > MAX_SIMULATION_POINTS || declared_node_count > MAX_SIMULATION_POINTS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.0 node or block count exceeds {MAX_SIMULATION_POINTS}"
        )));
    }

    let mut nodes = HashMap::with_capacity(declared_node_count);
    for _ in 0..block_count {
        // MSH 4.0 writes entityTag before entityDim and interleaves each node
        // tag with that node's coordinates. MSH 4.1 changes both conventions.
        let _entity_tag = next_gmsh_value::<usize>(&mut node_tokens, "node entity tag")?;
        let entity_dim = next_gmsh_value::<usize>(&mut node_tokens, "node entity dimension")?;
        let parametric = next_gmsh_value::<usize>(&mut node_tokens, "parametric flag")?;
        let nodes_in_block = next_gmsh_value::<usize>(&mut node_tokens, "node block size")?;
        if entity_dim > 3 || parametric > 1 {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.0 node block header".into(),
            ));
        }
        if nodes_in_block > declared_node_count.saturating_sub(nodes.len()) {
            return Err(Error::InvalidInput(
                "Gmsh MSH 4.0 node block sizes exceed the declared node count".into(),
            ));
        }
        for _ in 0..nodes_in_block {
            let tag = next_gmsh_value::<usize>(&mut node_tokens, "node tag")?;
            if tag == 0 || nodes.contains_key(&tag) {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh node tag {tag}"
                )));
            }
            let x = next_gmsh_value::<f64>(&mut node_tokens, "node x coordinate")?;
            let y = next_gmsh_value::<f64>(&mut node_tokens, "node y coordinate")?;
            let z = next_gmsh_value::<f64>(&mut node_tokens, "node z coordinate")?;
            if [x, y, z]
                .iter()
                .any(|coordinate| !coordinate.is_finite() || coordinate.abs() > 1.0e12)
            {
                return Err(Error::InvalidInput(
                    "Gmsh MSH 4.0 node has a non-finite or out-of-range coordinate".into(),
                ));
            }
            if parametric == 1 {
                for _ in 0..entity_dim {
                    let parameter = next_gmsh_value::<f64>(&mut node_tokens, "node parameter")?;
                    if !parameter.is_finite() {
                        return Err(Error::InvalidInput(
                            "Gmsh node has a non-finite parametric coordinate".into(),
                        ));
                    }
                }
            }
            nodes.insert(tag, MeshNode { x, y, scalar: None });
        }
    }
    if nodes.len() != declared_node_count || node_tokens.next().is_some() {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.0 node blocks do not match the declared total".into(),
        ));
    }

    let element_lines = gmsh_section_lines(lines, "Elements")?;
    let mut element_tokens = element_lines
        .iter()
        .copied()
        .flat_map(str::split_whitespace);
    let block_count = next_gmsh_value::<usize>(&mut element_tokens, "element block count")?;
    let declared_element_count = next_gmsh_value::<usize>(&mut element_tokens, "element count")?;
    if block_count > MAX_SIMULATION_CELLS || declared_element_count > MAX_SIMULATION_CELLS {
        return Err(Error::LimitExceeded(format!(
            "Gmsh MSH 4.0 element or block count exceeds {MAX_SIMULATION_CELLS}"
        )));
    }

    let mut cells = Vec::new();
    let mut seen_elements = HashSet::with_capacity(declared_element_count);
    for _ in 0..block_count {
        let _entity_tag = next_gmsh_value::<usize>(&mut element_tokens, "element entity tag")?;
        let entity_dim = next_gmsh_value::<usize>(&mut element_tokens, "element entity dimension")?;
        let element_type = next_gmsh_value::<usize>(&mut element_tokens, "element type")?;
        let elements_in_block =
            next_gmsh_value::<usize>(&mut element_tokens, "element block size")?;
        if entity_dim > 3
            || elements_in_block > declared_element_count.saturating_sub(seen_elements.len())
        {
            return Err(Error::InvalidInput(
                "invalid Gmsh MSH 4.0 element block header".into(),
            ));
        }
        let (node_count, vtk_type, corner_count) =
            gmsh_element_info(element_type).ok_or_else(|| {
                Error::Unsupported(format!("Gmsh element type {element_type} is not supported"))
            })?;
        for _ in 0..elements_in_block {
            let element_tag = next_gmsh_value::<usize>(&mut element_tokens, "element tag")?;
            if element_tag == 0 || !seen_elements.insert(element_tag) {
                return Err(Error::InvalidInput(format!(
                    "invalid or duplicate Gmsh element tag {element_tag}"
                )));
            }
            let mut node_ids = Vec::with_capacity(node_count);
            for _ in 0..node_count {
                let node_id = next_gmsh_value::<usize>(&mut element_tokens, "element node tag")?;
                if !nodes.contains_key(&node_id) {
                    return Err(Error::InvalidInput(format!(
                        "Gmsh element {element_tag} references unknown node {node_id}"
                    )));
                }
                node_ids.push(node_id);
            }
            let scalar = data.element_scalars.get(&element_tag).copied();
            for primitive in vtk_cell_primitives(vtk_type, &node_ids[..corner_count], scalar)? {
                if cells.len() >= MAX_VTK_RENDERED_PRIMITIVES {
                    return Err(Error::LimitExceeded(format!(
                        "Gmsh rendered primitive count exceeds {MAX_VTK_RENDERED_PRIMITIVES}"
                    )));
                }
                cells.push(primitive);
            }
        }
    }
    if seen_elements.len() != declared_element_count || element_tokens.next().is_some() {
        return Err(Error::InvalidInput(
            "Gmsh MSH 4.0 element blocks do not match the declared total".into(),
        ));
    }
    Ok((nodes, cells, "Gmsh MSH 4.0 FEA Mesh".into()))
}

fn gmsh_element_info(element_type: usize) -> Option<(usize, usize, usize)> {
    Some(match element_type {
        1 => (2, 3, 2),
        2 => (3, 5, 3),
        3 => (4, 9, 4),
        4 => (4, 10, 4),
        5 => (8, 12, 8),
        6 => (6, 13, 6),
        7 => (5, 14, 5),
        8 => (3, 21, 2),
        9 => (6, 22, 3),
        10 => (9, 23, 4),
        11 => (10, 24, 4),
        12 => (27, 25, 8),
        13 => (18, 26, 6),
        14 => (14, 27, 5),
        15 => (1, 1, 1),
        16 => (8, 23, 4),
        17 => (20, 25, 8),
        18 => (15, 26, 6),
        19 => (13, 27, 5),
        20 => (9, 22, 3),
        21 => (10, 22, 3),
        22 => (12, 22, 3),
        23 => (15, 22, 3),
        24 => (15, 22, 3),
        25 => (21, 22, 3),
        26 => (4, 21, 2),
        27 => (5, 21, 2),
        28 => (6, 21, 2),
        29 => (20, 24, 4),
        30 => (35, 24, 4),
        31 => (56, 24, 4),
        92 => (64, 25, 8),
        93 => (125, 25, 8),
        _ => return None,
    })
}
