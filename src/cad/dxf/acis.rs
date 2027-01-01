//! The edges of solids, regions and surfaces.
//!
//! AutoCAD keeps them as the records of its geometry kernel, ACIS: as text
//! up to the files of 2010, and in a binary form since. Of a body, the
//! edges are drawn, as AutoCAD draws one in its wireframe look, seen from
//! above.

use std::collections::HashSet;
use std::f64::consts::TAU;

use super::reader::DxfPair;
use super::types::{BY_BLOCK, Entity, LINE_WEIGHT_BY_BLOCK, LwVertex};
use crate::cad::nurbs::{NurbsCurve, Point3 as CurvePoint};

const MAX_TOKENS: usize = 20_000_000;
const MAX_CONTROL_POINTS: usize = 20_000;

type Point3 = [f64; 3];

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Word(String),
    /// The number of another record.
    Ref(i64),
    Number(f64),
    Flag(bool),
    Open,
    Close,
}

type Record = Vec<Token>;

/// The records of a body, by the numbers they refer to each other with.
struct Body {
    records: Vec<Record>,
    /// Parts of curves that others refer to, in the order they are opened:
    /// the record and the place in it.
    shared: Vec<(usize, usize)>,
}

/// The text an entity keeps its body in: hidden from plain sight, letter by
/// letter, and broken into lines.
pub(super) fn text_of(record: &[DxfPair]) -> Option<String> {
    let mut text = String::new();
    for pair in record.iter().filter(|pair| matches!(pair.code, 1 | 3)) {
        if pair.code == 1 && !text.is_empty() {
            text.push('\n');
        }
        text.extend(
            pair.value
                .replace("^ ", "^")
                .chars()
                .map(|c| match u32::from(c) {
                    code @ 33..=126 => char::from_u32(159 - code).unwrap_or(c),
                    _ => c,
                }),
        );
    }
    (!text.is_empty()).then_some(text)
}

fn read_text(text: &str) -> Option<Vec<Record>> {
    // Three lines on the file itself stand in front.
    let body = text.splitn(4, '\n').nth(3)?;
    let mut records = Vec::new();
    let mut record = Vec::new();
    let mut rest = body;
    let mut count = 0;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        count += 1;
        if count > MAX_TOKENS {
            return None;
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        rest = after;
        record.push(match word {
            "#" => {
                records.push(std::mem::take(&mut record));
                continue;
            }
            "{" => Token::Open,
            "}" => Token::Close,
            "reversed" => Token::Flag(true),
            "forward" => Token::Flag(false),
            _ => {
                if let Some(length) = word.strip_prefix('@') {
                    // A text of so many letters.
                    let length: usize = length.parse().ok()?;
                    rest = rest.get(1..)?.get(length..)?;
                    continue;
                }
                if let Some(Ok(number)) = word.strip_prefix('$').map(str::parse) {
                    Token::Ref(number)
                } else if let Ok(number) = word.parse() {
                    Token::Number(number)
                } else {
                    Token::Word(word.to_owned())
                }
            }
        });
    }
    Some(records)
}

fn read_binary(bytes: &[u8]) -> Option<Vec<Record>> {
    let is_known = [&b"ACIS BinaryFile"[..], b"ASM BinaryFile"]
        .iter()
        .any(|signature| bytes.starts_with(signature));
    if !is_known {
        return None;
    }
    // The newest files say so when their numbers have eight bytes.
    let width = if bytes.get(14) == Some(&b'8') { 8 } else { 4 };
    let mut at = 15 + 4 * width;
    let mut take = |count: usize| {
        let taken = bytes.get(at..)?.get(..count)?;
        at += count;
        Some(taken)
    };
    fn little(bytes: &[u8]) -> i64 {
        let mut value = [if bytes.last().is_some_and(|b| b & 0x80 != 0) {
            0xff
        } else {
            0
        }; 8];
        value[..bytes.len()].copy_from_slice(bytes);
        i64::from_le_bytes(value)
    }
    let mut records = Vec::new();
    let mut record: Record = Vec::new();
    let mut name = String::new();
    while let Some(tag) = take(1) {
        match tag[0] {
            4 | 0x15 => {
                let value = little(take(width)?) as f64;
                record.push(Token::Number(value));
            }
            12 => record.push(Token::Ref(little(take(width)?))),
            5 | 6 => {
                let size = if tag[0] == 5 { 4 } else { 8 };
                let value = take(size)?;
                record.push(Token::Number(if size == 4 {
                    f64::from(f32::from_le_bytes(value.try_into().ok()?))
                } else {
                    f64::from_le_bytes(value.try_into().ok()?)
                }));
            }
            0x13 | 0x14 | 0x16 => {
                let count = if tag[0] == 0x16 { 2 } else { 3 };
                for _ in 0..count {
                    let value = take(8)?.try_into().ok()?;
                    record.push(Token::Number(f64::from_le_bytes(value)));
                }
            }
            7 | 13 | 14 => {
                let length = usize::from(take(1)?[0]);
                let word = String::from_utf8_lossy(take(length)?).into_owned();
                match tag[0] {
                    // The name of a record comes in parts.
                    14 => name = format!("{name}{word}-"),
                    13 => {
                        if records.is_empty() && !record.contains(&Token::Open) {
                            // What stands in front of the first is no part
                            // of it.
                            record.clear();
                        }
                        record.push(Token::Word(std::mem::take(&mut name) + &word));
                    }
                    _ => record.push(Token::Word(word)),
                }
            }
            8 => {
                let length = little(take(2)?) as u16;
                take(usize::from(length))?;
            }
            9 | 18 => {
                let length = little(take(4)?) as u32;
                take(length as usize)?;
            }
            2 => {
                take(1)?;
            }
            3 => {
                take(2)?;
            }
            10 => record.push(Token::Flag(true)),
            11 => record.push(Token::Flag(false)),
            15 => record.push(Token::Open),
            16 => record.push(Token::Close),
            17 => records.push(std::mem::take(&mut record)),
            _ => return None,
        }
    }
    Some(records)
}

fn name_of(record: &Record) -> &str {
    match record.first() {
        Some(Token::Word(name)) => name,
        _ => "",
    }
}

fn refs(record: &Record) -> Vec<i64> {
    record
        .iter()
        .filter_map(|token| match token {
            Token::Ref(number) => Some(*number),
            _ => None,
        })
        .collect()
}

/// What follows the last reference to another record.
fn values(record: &Record) -> &[Token] {
    let start = record
        .iter()
        .rposition(|token| matches!(token, Token::Ref(_)))
        .map_or(1, |at| at + 1);
    record.get(start..).unwrap_or_default()
}

fn numbers(tokens: &[Token]) -> Vec<f64> {
    tokens
        .iter()
        .filter_map(|token| match token {
            Token::Number(number) => Some(*number),
            _ => None,
        })
        .collect()
}

fn triple(numbers: &[f64], at: usize) -> Option<Point3> {
    match numbers.get(at..at + 3)? {
        [x, y, z] if x.is_finite() && y.is_finite() && z.is_finite() => Some([*x, *y, *z]),
        _ => None,
    }
}

fn is_reversed(tokens: &[Token]) -> bool {
    tokens
        .iter()
        .find_map(|token| match token {
            Token::Flag(flag) => Some(*flag),
            _ => None,
        })
        .unwrap_or(false)
}

fn dot(a: Point3, b: Point3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn minus(a: Point3, b: Point3) -> Point3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn distance(a: Point3, b: Point3) -> f64 {
    let d = minus(a, b);
    dot(d, d).sqrt()
}

/// From the body's own axes to the drawing.
struct Placement {
    rows: [Point3; 3],
    offset: Point3,
    scale: f64,
}

impl Placement {
    fn turn(&self, p: Point3) -> Point3 {
        [0, 1, 2].map(|column| {
            (0..3)
                .map(|row| p[row] * self.rows[row][column])
                .sum::<f64>()
                * self.scale
        })
    }

    fn place(&self, p: Point3) -> Point3 {
        let turned = self.turn(p);
        [0, 1, 2].map(|index| turned[index] + self.offset[index])
    }
}

/// The edges of a body given as text or in the binary form.
pub(super) fn edges(source: Source<'_>) -> Option<Vec<Entity>> {
    let records = match source {
        Source::Text(text) => read_text(text)?,
        Source::Binary(bytes) => read_binary(bytes)?,
    };
    let mut shared = Vec::new();
    for (index, record) in records.iter().enumerate() {
        for (at, token) in record.iter().enumerate() {
            let names_other =
                matches!(record.get(at + 1), Some(Token::Word(word)) if word == "ref");
            if *token == Token::Open && !names_other {
                shared.push((index, at));
            }
        }
    }
    let body = Body { records, shared };
    let mut drawn = Drawing {
        place: body.placement(),
        entities: Vec::new(),
        lines: HashSet::new(),
    };
    for record in &body.records {
        match name_of(record) {
            "edge" => {
                // An edge that cannot be read is left out.
                let _ = body.edge(record, &mut drawn);
            }
            "face" => {
                let _ = body.ball(record, &mut drawn);
            }
            _ => {}
        }
    }
    Some(drawn.entities).filter(|entities| !entities.is_empty())
}

pub(super) enum Source<'a> {
    Text(&'a str),
    Binary(&'a [u8]),
}

impl Body {
    fn record(&self, number: i64) -> Option<&Record> {
        self.records.get(usize::try_from(number).ok()?)
    }

    fn placement(&self) -> Placement {
        let read = || {
            let body = self.records.iter().find(|r| name_of(r) == "body")?;
            let transform = self.record(*refs(body).last()?)?;
            (name_of(transform) == "transform").then_some(())?;
            // The newer files have a number of their own in front.
            let numbers = numbers(values(transform));
            let numbers = &numbers[numbers.len().checked_sub(13)?..];
            Some(Placement {
                rows: [
                    triple(numbers, 0)?,
                    triple(numbers, 3)?,
                    triple(numbers, 6)?,
                ],
                offset: triple(numbers, 9)?,
                scale: *numbers.get(12)?,
            })
        };
        read().unwrap_or(Placement {
            rows: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            offset: [0.0; 3],
            scale: 1.0,
        })
    }

    fn vertex(&self, number: i64) -> Option<Point3> {
        let point = self.record(*refs(self.record(number)?).last()?)?;
        triple(&numbers(values(point)), 0)
    }

    fn edge(&self, record: &Record, drawn: &mut Drawing) -> Option<()> {
        let refs = refs(record);
        let [start, end, _, curve] = refs[refs.len().checked_sub(4)?..] else {
            return None;
        };
        let (start, end) = (self.vertex(start)?, self.vertex(end)?);
        let curve = self.record(curve)?;
        let of_curve = values(curve);
        match name_of(curve) {
            "straight-curve" => drawn.line(start, end),
            "ellipse-curve" => {
                let numbers = numbers(of_curve);
                let (center, normal) = (triple(&numbers, 0)?, triple(&numbers, 3)?);
                let (major, ratio) = (triple(&numbers, 6)?, *numbers.get(9)?);
                let length = dot(normal, normal).sqrt();
                let minor = [
                    normal[1] * major[2] - normal[2] * major[1],
                    normal[2] * major[0] - normal[0] * major[2],
                    normal[0] * major[1] - normal[1] * major[0],
                ]
                .map(|part| part / length * ratio);
                let angle = |p: Point3| {
                    let p = minus(p, center);
                    (dot(p, minor) / dot(minor, minor)).atan2(dot(p, major) / dot(major, major))
                };
                let is_reversed = is_reversed(values(record));
                let (from, to) = if is_reversed {
                    (angle(end), angle(start))
                } else {
                    (angle(start), angle(end))
                };
                let mut sweep = (to - from).rem_euclid(TAU);
                let size = dot(major, major).sqrt();
                if distance(start, end) < 1e-6 * size {
                    sweep = TAU;
                }
                drawn.arc(center, major, minor, from, sweep);
            }
            "intcurve-curve" => {
                let points = self.spline(of_curve, 0)?;
                // The curve may go on beyond the edge.
                let nearest = |p: Point3| {
                    points
                        .iter()
                        .enumerate()
                        .min_by(|a, b| distance(*a.1, p).total_cmp(&distance(*b.1, p)))
                        .map_or(0, |(index, _)| index)
                };
                let (from, to) = (nearest(start), nearest(end));
                let part = if distance(start, end) < 1e-9 || from == to {
                    &points[..]
                } else {
                    &points[from.min(to)..=from.max(to)]
                };
                drawn.points(part);
            }
            _ => {}
        }
        Some(())
    }

    /// Points along the curve that a record keeps as a spline.
    fn spline(&self, tokens: &[Token], depth: usize) -> Option<Vec<Point3>> {
        let is_word = |token: &Token, words: &[&str]| matches!(token, Token::Word(word) if words.contains(&word.as_str()));
        if let [Token::Open, name, Token::Number(number), ..] =
            tokens.get(tokens.iter().position(|token| *token == Token::Open)?..)?
            && is_word(name, &["ref"])
        {
            let (record, at) = *self.shared.get(*number as usize)?;
            return if depth < 4 {
                self.spline(self.records.get(record)?.get(at..)?, depth + 1)
            } else {
                None
            };
        }
        let at = tokens
            .iter()
            .position(|token| is_word(token, &["nubs", "nurbs"]))?;
        let is_weighted = is_word(&tokens[at], &["nurbs"]);
        // Whether it is closed is a word or a number.
        let Token::Number(degree) = tokens.get(at + 1)? else {
            return None;
        };
        let Token::Number(count) = tokens.get(at + 3)? else {
            return None;
        };
        let (degree, count) = (*degree as usize, *count as usize);
        let numbers = numbers(
            tokens[at + 4..]
                .split(|token| !matches!(token, Token::Number(_)))
                .next()?,
        );
        if !(1..=25).contains(&degree) || count < 2 || numbers.len() < count * 2 {
            return None;
        }
        let mut knots = Vec::new();
        for pair in numbers[..count * 2].chunks_exact(2) {
            let times = pair[1] as usize;
            if times > degree + 1 || knots.len() > MAX_CONTROL_POINTS {
                return None;
            }
            knots.extend(std::iter::repeat_n(pair[0], times));
        }
        let points = (knots.len() + 1).checked_sub(degree)?;
        // One knot less stands at each end than is usual.
        knots.insert(0, knots[0]);
        knots.extend(knots.last().copied());
        let size = if is_weighted { 4 } else { 3 };
        let poles = numbers
            .get(count * 2..)?
            .get(..points.checked_mul(size)?)?
            .chunks_exact(size);
        let curve = NurbsCurve {
            degree,
            weights: poles
                .clone()
                .map(|pole| pole.get(3).copied().unwrap_or(1.0))
                .collect(),
            control_points: poles
                .map(|pole| CurvePoint {
                    x: pole[0],
                    y: pole[1],
                    z: pole[2],
                })
                .collect(),
            knots,
        };
        if !curve.is_valid() {
            return None;
        }
        let steps = ((points - degree) * 16).clamp(32, 2_000);
        let points: Vec<Point3> = curve
            .tessellate(steps)
            .into_iter()
            .map(|p| [p.x, p.y, p.z])
            .collect();
        (points.len() > 1).then_some(points)
    }

    /// A whole ball has no edges. It is drawn as its outline.
    fn ball(&self, face: &Record, drawn: &mut Drawing) -> Option<()> {
        let refs = refs(face);
        let [edges, _, _, surface] = refs[refs.len().checked_sub(4)?..] else {
            return None;
        };
        let surface = self.record(surface)?;
        if edges >= 0 || name_of(surface) != "sphere-surface" {
            return None;
        }
        let numbers = numbers(values(surface));
        let (center, radius) = (triple(&numbers, 0)?, *numbers.get(3)?);
        let center = drawn.place.place(center);
        let radius = radius.abs() * drawn.place.scale;
        drawn.flat_arc((center[0], center[1]), (radius, 0.0), 1.0, 0.0, TAU);
        Some(())
    }
}

/// What is drawn of a body, as entities that take the color and the weight
/// of the reference to them.
struct Drawing {
    place: Placement,
    entities: Vec<Entity>,
    /// The lines that are there, since the top and the bottom of a body
    /// often lie over each other.
    lines: HashSet<[i64; 4]>,
}

impl Drawing {
    fn line(&mut self, start: Point3, end: Point3) {
        let [start, end] = [start, end].map(|p| self.place.place(p));
        let round = |value: f64| (value * 1e6).round() as i64;
        let ends = [start, end].map(|p| [round(p[0]), round(p[1])]);
        if ends[0] == ends[1] {
            return;
        }
        let (a, b) = (ends[0].min(ends[1]), ends[0].max(ends[1]));
        if self.lines.insert([a[0], a[1], b[0], b[1]]) {
            self.entities.push(Entity::Line {
                start: (start[0], start[1]),
                end: (end[0], end[1]),
                layer: "0".into(),
                color: Some(BY_BLOCK.into()),
                line_weight: Some(LINE_WEIGHT_BY_BLOCK),
                linetype: Some(BY_BLOCK.into()),
                linetype_scale: 1.0,
            });
        }
    }

    fn arc(&mut self, center: Point3, major: Point3, minor: Point3, from: f64, sweep: f64) {
        let c = self.place.place(center);
        let (u, v) = (self.place.turn(major), self.place.turn(minor));
        let size = dot(u, u).sqrt();
        if u[2].abs() < 1e-9 * size && v[2].abs() < 1e-9 * size {
            // Seen from below it runs the other way.
            let turns_left = u[0] * v[1] - u[1] * v[0] > 0.0;
            let ratio = dot(v, v).sqrt() / size;
            let (from, to) = if turns_left {
                (from, from + sweep)
            } else {
                (-from - sweep, -from)
            };
            self.flat_arc((c[0], c[1]), (u[0], u[1]), ratio, from, to);
            return;
        }
        let steps = (sweep / TAU * 72.0).ceil().max(2.0) as usize;
        let points: Vec<Point3> = (0..=steps)
            .map(|step| {
                let (sin, cos) = (from + sweep * step as f64 / steps as f64).sin_cos();
                [0, 1, 2].map(|i| center[i] + major[i] * cos + minor[i] * sin)
            })
            .collect();
        self.points(&points);
    }

    fn flat_arc(&mut self, center: (f64, f64), major: (f64, f64), ratio: f64, from: f64, to: f64) {
        self.entities.push(Entity::Ellipse {
            center,
            major_axis: major,
            axis_ratio: ratio,
            start_param: from,
            end_param: to,
            layer: "0".into(),
            color: Some(BY_BLOCK.into()),
            line_weight: Some(LINE_WEIGHT_BY_BLOCK),
            linetype: Some(BY_BLOCK.into()),
            linetype_scale: 1.0,
        });
    }

    fn points(&mut self, points: &[Point3]) {
        let mut vertices: Vec<LwVertex> = Vec::with_capacity(points.len());
        for point in points {
            let [x, y, _] = self.place.place(*point);
            if vertices
                .last()
                .is_none_or(|last| (last.x - x).hypot(last.y - y) > 1e-9)
            {
                vertices.push(LwVertex { x, y, bulge: 0.0 });
            }
        }
        if vertices.len() > 1 {
            self.entities.push(Entity::LwPolyline {
                vertices,
                is_closed: false,
                layer: "0".into(),
                color: Some(BY_BLOCK.into()),
                line_weight: Some(LINE_WEIGHT_BY_BLOCK),
                linetype: Some(BY_BLOCK.into()),
                linetype_scale: 1.0,
                widths: Vec::new(),
                continuous_linetype: true,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "400 9 1 0\n4 test 4 test 4 test\n1 1e-06 1e-10\n";

    fn points(entity: &Entity) -> Vec<(f64, f64)> {
        match entity {
            Entity::Line { start, end, .. } => vec![*start, *end],
            Entity::LwPolyline { vertices, .. } => vertices.iter().map(|v| (v.x, v.y)).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn an_edge_is_placed_by_the_transform_of_its_body() {
        // Turned a quarter to the left, doubled, moved by 100 and 50.
        let text = format!(
            "{HEAD}body $-1 $-1 $-1 $1 #\ntransform $-1 -1 0 1 0 -1 0 0 0 0 1 100 50 0 2 rotate #\n\
             edge $-1 $3 $4 $-1 $5 forward @7 unk # wn #\nvertex $-1 $2 $6 #\nvertex $-1 $2 $7 #\n\
             straight-curve $-1 0 0 0 1 0 0 I I #\npoint $-1 0 0 0 #\npoint $-1 10 0 7 #\n"
        );
        let edges = edges(Source::Text(&text)).unwrap();
        assert_eq!(points(&edges[0]), vec![(100.0, 50.0), (100.0, 70.0)]);
    }

    #[test]
    fn a_spline_edge_is_followed_between_its_ends() {
        let text = format!(
            "{HEAD}edge $-1 $1 $2 $-1 $3 forward #\nvertex $-1 $0 $4 #\nvertex $-1 $0 $5 #\n\
             intcurve-curve $-1 forward {{ exactcur full nubs 2 open 2 0 2 1 2\n0 0 0\n5 10 0\n\
             10 0 0\n1e-06 }} I I #\npoint $-1 0 0 0 #\npoint $-1 10 0 0 #\n\
             intcurve-curve $-1 forward {{ ref 0 }} I I #\nedge $-1 $1 $2 $-1 $6 forward #\n"
        );
        let edges = edges(Source::Text(&text)).unwrap();
        assert_eq!(edges.len(), 2);
        for edge in &edges {
            let points = points(edge);
            assert_eq!(points[0], (0.0, 0.0));
            let top = points.iter().map(|p| p.1).fold(0.0, f64::max);
            assert!((top - 5.0).abs() < 1e-6, "{top}");
        }
    }

    #[test]
    fn a_circle_seen_from_the_side_is_a_line_and_a_ball_a_circle() {
        let text = format!(
            "{HEAD}edge $-1 $1 $1 $-1 $2 forward #\nvertex $-1 $0 $3 #\n\
             ellipse-curve $-1 0 0 0 0 1 0 4 0 0 1 I I #\npoint $-1 4 0 0 #\n\
             face $-1 $-1 $-1 $-1 $-1 $5 forward single #\n\
             sphere-surface $-1 1 2 3 5 1 0 0 0 0 1 forward_v I I I I #\n"
        );
        let edges = edges(Source::Text(&text)).unwrap();
        assert!(points(&edges[0]).iter().all(|p| p.1.abs() < 1e-9));
        assert!(matches!(
            edges[1],
            Entity::Ellipse {
                center: (1.0, 2.0),
                major_axis: (5.0, 0.0),
                ..
            }
        ));
    }

    #[test]
    fn a_damaged_body_is_refused() {
        assert!(edges(Source::Binary(b"ACIS BinaryFile\x01")).is_none());
        assert!(edges(Source::Text("@999999999999 x")).is_none());
        let text = format!("{HEAD}edge $5 $5 $0 $0 #\nedge #\n$1 # @9 #");
        assert!(edges(Source::Text(&text)).is_none());
    }
}
