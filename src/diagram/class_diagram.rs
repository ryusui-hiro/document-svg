//! Class and entity-relationship diagrams: boxes with their members, joined
//! by lines whose ends say what the relationship is.

use std::collections::{HashMap, HashSet};

use crate::ir::{
    IDENTITY, LineCap, LineJoin, Node, Page, Paint, SourceMeta, Stroke, TextAnchor, TextRun,
};
use crate::ooxml::text_advance_factor;

const NAME_SIZE: f64 = 13.0;
const TEXT_SIZE: f64 = 11.0;
const LINE_HEIGHT: f64 = 16.0;
const PADDING: f64 = 10.0;
const MARGIN: f64 = 40.0;
const COLUMN_GAP: f64 = 60.0;
const ROW_GAP: f64 = 90.0;
/// A row of boxes wider than this continues on the next one.
const MAX_ROW_WIDTH: f64 = 2_400.0;
const FONT: &str = "Helvetica, Arial, sans-serif";
const LINE_COLOR: &str = "#4b5563";

/// A class or an entity.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct MemberBox {
    pub id: String,
    pub name: String,
    /// `<<interface>>` and the like, without the angle brackets.
    pub stereotype: Option<String>,
    pub attributes: Vec<String>,
    pub methods: Vec<String>,
}

/// What one end of a relationship is drawn as.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum End {
    #[default]
    None,
    /// A hollow triangle: inheritance, realization.
    Triangle,
    /// A filled diamond: composition.
    Diamond,
    /// A hollow diamond: aggregation.
    HollowDiamond,
    /// Two strokes: association, dependency.
    Arrow,
    /// A circle: a lollipop interface.
    Circle,
    /// Crow's-foot ends: whether the least is one rather than none, and
    /// whether the most is many rather than one.
    Crow { at_least_one: bool, many: bool },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Relation {
    pub left: String,
    pub right: String,
    pub left_end: End,
    pub right_end: End,
    pub dashed: bool,
    pub label: Option<String>,
    /// The multiplicity written beside an end, such as `0..*`.
    pub left_note: Option<String>,
    pub right_note: Option<String>,
}

impl Relation {
    /// The box to place above the other: the general class, the whole, or
    /// the one written first.
    fn upper(&self) -> (&str, &str) {
        let owns = |end| matches!(end, End::Triangle | End::Diamond | End::HollowDiamond);
        if owns(self.right_end) && !owns(self.left_end) {
            (&self.right, &self.left)
        } else {
            (&self.left, &self.right)
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct ClassGraph {
    pub boxes: Vec<MemberBox>,
    pub relations: Vec<Relation>,
}

#[derive(Clone, Copy, Debug)]
struct Frame {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Frame {
    fn center_x(self) -> f64 {
        self.x + self.width / 2.0
    }
    fn center_y(self) -> f64 {
        self.y + self.height / 2.0
    }
    fn bottom(self) -> f64 {
        self.y + self.height
    }
    fn right(self) -> f64 {
        self.x + self.width
    }
}

fn text_width(text: &str, size: f64) -> f64 {
    text.chars().map(text_advance_factor).sum::<f64>() * size
}

fn box_size(member_box: &MemberBox) -> (f64, f64) {
    let rows = member_box.attributes.iter().chain(&member_box.methods);
    let widest = rows
        .map(|row| text_width(row, TEXT_SIZE))
        .chain([text_width(&member_box.name, NAME_SIZE) * 1.06])
        .chain(
            member_box
                .stereotype
                .iter()
                .map(|name| text_width(name, TEXT_SIZE) + 2.0 * TEXT_SIZE),
        )
        .fold(110.0, f64::max);
    let mut height = head_height(member_box);
    for rows in [&member_box.attributes, &member_box.methods] {
        if !rows.is_empty() {
            height += rows.len() as f64 * LINE_HEIGHT + PADDING;
        }
    }
    (widest + PADDING * 2.0, height)
}

fn head_height(member_box: &MemberBox) -> f64 {
    30.0 + if member_box.stereotype.is_some() {
        LINE_HEIGHT
    } else {
        0.0
    }
}

/// Which row each box goes on: one below the lowest box that points to it.
/// A box in a cycle keeps the row it got first.
fn rows(graph: &ClassGraph, index: &HashMap<&str, usize>) -> Vec<Vec<usize>> {
    let count = graph.boxes.len();
    let mut below = vec![Vec::new(); count];
    let mut above = vec![0usize; count];
    for relation in &graph.relations {
        let (upper, lower) = relation.upper();
        if let (Some(&upper), Some(&lower)) = (index.get(upper), index.get(lower))
            && upper != lower
        {
            below[upper].push(lower);
            above[lower] += 1;
        }
    }
    let mut level = vec![0usize; count];
    let mut done = vec![false; count];
    let mut queued = above.iter().map(|above| *above == 0).collect::<Vec<_>>();
    let mut ready = (0..count).filter(|&node| queued[node]).collect::<Vec<_>>();
    let mut unvisited = 0usize;
    let mut next = 0usize;
    loop {
        while next < ready.len() {
            let node = ready[next];
            next += 1;
            done[node] = true;
            for &child in &below[node] {
                if done[child] {
                    continue;
                }
                level[child] = level[child].max(level[node] + 1);
                above[child] = above[child].saturating_sub(1);
                if above[child] == 0 && !queued[child] {
                    queued[child] = true;
                    ready.push(child);
                }
            }
        }
        // What is left stands in a cycle; open it at the first box.
        while unvisited < count && done[unvisited] {
            unvisited += 1;
        }
        if unvisited == count {
            break;
        }
        queued[unvisited] = true;
        ready.push(unvisited);
    }
    let mut rows = vec![Vec::new(); level.iter().max().map_or(0, |last| last + 1)];
    for (node, level) in level.into_iter().enumerate() {
        rows[level].push(node);
    }
    // Boxes with no relationship at all go below the rest.
    let related = graph
        .relations
        .iter()
        .flat_map(|relation| [relation.left.as_str(), relation.right.as_str()])
        .collect::<HashSet<_>>();
    if let Some(first) = rows.first_mut() {
        let (kept, alone) = first
            .iter()
            .partition::<Vec<usize>, _>(|node| related.contains(graph.boxes[**node].id.as_str()));
        if !kept.is_empty() && !alone.is_empty() {
            *first = kept;
            rows.push(alone);
        }
    }
    rows
}

fn place(graph: &ClassGraph, index: &HashMap<&str, usize>) -> (Vec<Frame>, f64, f64) {
    let sizes = graph.boxes.iter().map(box_size).collect::<Vec<_>>();
    let mut lines = Vec::<(Vec<usize>, f64)>::new();
    for row in rows(graph, index) {
        let mut line = Vec::new();
        let mut width = 0.0;
        for node in row {
            let added = sizes[node].0 + if line.is_empty() { 0.0 } else { COLUMN_GAP };
            if !line.is_empty() && width + added > MAX_ROW_WIDTH {
                lines.push((std::mem::take(&mut line), width));
                width = sizes[node].0;
            } else {
                width += added;
            }
            line.push(node);
        }
        if !line.is_empty() {
            lines.push((line, width));
        }
    }
    let widest = lines.iter().map(|line| line.1).fold(220.0, f64::max);
    let mut frames = vec![
        Frame {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
        };
        graph.boxes.len()
    ];
    let mut y = MARGIN;
    for (line, width) in &lines {
        let mut x = MARGIN + (widest - width) / 2.0;
        let mut tallest = 0.0f64;
        for &node in line {
            let (width, height) = sizes[node];
            frames[node] = Frame {
                x,
                y,
                width,
                height,
            };
            x += width + COLUMN_GAP;
            tallest = tallest.max(height);
        }
        y += tallest + ROW_GAP;
    }
    (frames, widest + MARGIN * 2.0, y - ROW_GAP + MARGIN)
}

/// Lays the boxes out in rows and draws them with their relationships.
pub(super) fn render(graph: &ClassGraph, source: &str) -> Page {
    let index = graph
        .boxes
        .iter()
        .enumerate()
        .map(|(position, member_box)| (member_box.id.as_str(), position))
        .collect::<HashMap<_, _>>();
    let (frames, width, height) = place(graph, &index);
    let mut page = Page::new(1, width, height.max(MARGIN * 2.0), "diagram");
    page.embedded_source = Some(source.to_owned());
    let mut seen = HashMap::<(usize, usize), usize>::new();
    for relation in &graph.relations {
        if let (Some(&left), Some(&right)) = (
            index.get(relation.left.as_str()),
            index.get(relation.right.as_str()),
        ) {
            // Several relationships between two boxes run side by side.
            let count = seen
                .entry((left.min(right), left.max(right)))
                .or_insert(0usize);
            let shift = (*count).div_ceil(2) as f64 * if *count % 2 == 1 { 22.0 } else { -22.0 };
            *count += 1;
            draw_relation(&mut page, relation, frames[left], frames[right], shift);
        }
    }
    for (member_box, frame) in graph.boxes.iter().zip(frames) {
        draw_box(&mut page, member_box, frame);
    }
    page
}

fn draw_box(page: &mut Page, member_box: &MemberBox, frame: Frame) {
    let Frame {
        x,
        y,
        width,
        height,
    } = frame;
    path(
        page,
        rectangle(x, y, width, height),
        Paint::solid("#ffffff"),
        outline("#2563eb", 1.5),
        &member_box.id,
    );
    let head = head_height(member_box);
    path(
        page,
        rectangle(x, y, width, head),
        Paint::solid("#eff6ff"),
        outline("#2563eb", 1.5),
        &member_box.id,
    );
    let mut baseline = y + 20.0;
    if let Some(stereotype) = &member_box.stereotype {
        text(
            page,
            &format!("«{stereotype}»"),
            (frame.center_x(), baseline - 3.0),
            TextAnchor::Middle,
            TEXT_SIZE,
            false,
            &member_box.id,
        );
        baseline += LINE_HEIGHT;
    }
    text(
        page,
        &member_box.name,
        (frame.center_x(), baseline),
        TextAnchor::Middle,
        NAME_SIZE,
        true,
        &member_box.id,
    );
    let mut top = y + head;
    for (section, rows) in [&member_box.attributes, &member_box.methods]
        .into_iter()
        .enumerate()
    {
        if rows.is_empty() {
            continue;
        }
        if section == 1 && !member_box.attributes.is_empty() {
            path(
                page,
                format!("M {x:.2} {top:.2} H {:.2}", x + width),
                Paint::None,
                outline("#2563eb", 1.0),
                &member_box.id,
            );
        }
        for (row, member) in rows.iter().enumerate() {
            text(
                page,
                member,
                (
                    x + PADDING,
                    top + PADDING / 2.0 + (row as f64 + 0.75) * LINE_HEIGHT,
                ),
                TextAnchor::Start,
                TEXT_SIZE,
                false,
                &member_box.id,
            );
        }
        top += rows.len() as f64 * LINE_HEIGHT + PADDING;
    }
}

fn draw_relation(page: &mut Page, relation: &Relation, left: Frame, right: Frame, shift: f64) {
    let id = format!("{} {}", relation.left, relation.right);
    // Where the line leaves each box, and the direction it leaves in.
    let (start, start_way, end, end_way) = if relation.left == relation.right {
        // A box related to itself: a loop on its right side.
        (
            (left.right(), left.center_y() - 14.0 + shift),
            (1.0, 0.0),
            (left.right(), left.center_y() + 14.0 + shift),
            (1.0, 0.0),
        )
    } else if left.bottom() < right.y {
        (
            (aimed(left, right, shift), left.bottom()),
            (0.0, 1.0),
            (aimed(right, left, shift), right.y),
            (0.0, -1.0),
        )
    } else if right.bottom() < left.y {
        (
            (aimed(left, right, shift), left.y),
            (0.0, -1.0),
            (aimed(right, left, shift), right.bottom()),
            (0.0, 1.0),
        )
    } else {
        let y = left.y.max(right.y) + left.height.min(right.height) / 2.0 + shift;
        if left.x < right.x {
            ((left.right(), y), (1.0, 0.0), (right.x, y), (-1.0, 0.0))
        } else {
            ((left.x, y), (-1.0, 0.0), (right.right(), y), (1.0, 0.0))
        }
    };
    let reach = ((end.0 - start.0).hypot(end.1 - start.1) * 0.4).clamp(24.0, 160.0);
    let first = (start.0 + start_way.0 * reach, start.1 + start_way.1 * reach);
    let second = (end.0 + end_way.0 * reach, end.1 + end_way.1 * reach);
    // The line stops where a triangle or diamond begins.
    let from = step(start, start_way, end_length(relation.left_end));
    let to = step(end, end_way, end_length(relation.right_end));
    let mut stroke = outline(LINE_COLOR, 1.4);
    if relation.dashed {
        stroke.dash_array = vec![6.0, 4.0];
    }
    path(
        page,
        format!(
            "M {:.2} {:.2} C {:.2} {:.2} {:.2} {:.2} {:.2} {:.2}",
            from.0, from.1, first.0, first.1, second.0, second.1, to.0, to.1
        ),
        Paint::None,
        stroke,
        &id,
    );
    draw_end(page, relation.left_end, start, start_way, &id);
    draw_end(page, relation.right_end, end, end_way, &id);
    for (note, at, way) in [
        (&relation.left_note, start, start_way),
        (&relation.right_note, end, end_way),
    ] {
        if let Some(note) = note {
            let beside = step(at, way, 18.0);
            let place = if way.0 == 0.0 {
                (beside.0 + 7.0, beside.1 + 4.0)
            } else {
                (beside.0 - 6.0, beside.1 - 6.0)
            };
            text(page, note, place, TextAnchor::Start, TEXT_SIZE, false, &id);
        }
    }
    if let Some(label) = &relation.label {
        // The middle of the curve.
        let middle = (
            (from.0 + 3.0 * first.0 + 3.0 * second.0 + to.0) / 8.0,
            (from.1 + 3.0 * first.1 + 3.0 * second.1 + to.1) / 8.0,
        );
        let half = text_width(label, TEXT_SIZE) / 2.0;
        path(
            page,
            rectangle(
                middle.0 - half - 3.0,
                middle.1 - 8.0,
                half * 2.0 + 6.0,
                16.0,
            ),
            Paint::Solid {
                color: "#ffffff".into(),
                opacity: 0.85,
            },
            Stroke::default(),
            &id,
        );
        text(
            page,
            label,
            (middle.0, middle.1 + 4.0),
            TextAnchor::Middle,
            TEXT_SIZE,
            false,
            &id,
        );
    }
}

/// Where along the edge of `from` a line to `to` leaves: towards the other
/// box, but well inside its own.
fn aimed(from: Frame, to: Frame, shift: f64) -> f64 {
    let room = from.width * 0.35;
    from.center_x() + ((to.center_x() - from.center_x()) * 0.25).clamp(-room, room) + shift
}

fn step(from: (f64, f64), way: (f64, f64), length: f64) -> (f64, f64) {
    (from.0 + way.0 * length, from.1 + way.1 * length)
}

fn end_length(end: End) -> f64 {
    match end {
        End::Triangle => 13.0,
        End::Diamond | End::HollowDiamond => 18.0,
        End::Circle => 10.0,
        End::None | End::Arrow | End::Crow { .. } => 0.0,
    }
}

/// Draws an end that touches the box at `at`, on a line leaving it in
/// direction `way`.
fn draw_end(page: &mut Page, end: End, at: (f64, f64), way: (f64, f64), id: &str) {
    let point = |along: f64, across: f64| {
        format!(
            "{:.2} {:.2}",
            at.0 + way.0 * along - way.1 * across,
            at.1 + way.1 * along + way.0 * across
        )
    };
    let stroke = outline(LINE_COLOR, 1.4);
    let white = || Paint::solid("#ffffff");
    let (d, fill) = match end {
        End::None => return,
        End::Triangle => (
            format!(
                "M {} L {} L {} Z",
                point(0.0, 0.0),
                point(13.0, 7.0),
                point(13.0, -7.0)
            ),
            white(),
        ),
        End::Diamond | End::HollowDiamond => (
            format!(
                "M {} L {} L {} L {} Z",
                point(0.0, 0.0),
                point(9.0, 5.5),
                point(18.0, 0.0),
                point(9.0, -5.5)
            ),
            if end == End::Diamond {
                Paint::solid(LINE_COLOR)
            } else {
                white()
            },
        ),
        End::Arrow => (
            format!(
                "M {} L {} L {}",
                point(10.0, 5.0),
                point(0.0, 0.0),
                point(10.0, -5.0)
            ),
            Paint::None,
        ),
        End::Circle => (circle(step(at, way, 5.0), 5.0), white()),
        End::Crow { at_least_one, many } => {
            let mut d = if many {
                format!(
                    "M {} L {} L {}",
                    point(0.0, 6.0),
                    point(11.0, 0.0),
                    point(0.0, -6.0)
                )
            } else {
                format!("M {} L {}", point(7.0, 6.0), point(7.0, -6.0))
            };
            if at_least_one {
                d.push_str(&format!(" M {} L {}", point(14.0, 6.0), point(14.0, -6.0)));
            }
            path(page, d, Paint::None, stroke.clone(), id);
            if at_least_one {
                return;
            }
            (circle(step(at, way, 16.0), 4.5), white())
        }
    };
    path(page, d, fill, stroke, id);
}

fn circle((x, y): (f64, f64), radius: f64) -> String {
    format!(
        "M {:.2} {y:.2} A {radius} {radius} 0 1 0 {:.2} {y:.2} A {radius} {radius} 0 1 0 {:.2} {y:.2} Z",
        x - radius,
        x + radius,
        x - radius
    )
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> String {
    format!(
        "M {x:.2} {y:.2} H {:.2} V {:.2} H {x:.2} Z",
        x + width,
        y + height
    )
}

fn outline(color: &str, width: f64) -> Stroke {
    Stroke {
        paint: Paint::solid(color),
        width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..Stroke::default()
    }
}

fn path(page: &mut Page, d: String, fill: Paint, stroke: Stroke, source_id: &str) {
    page.nodes.push(Node::Path {
        id: String::new(),
        d,
        fill_rule: String::new(),
        fill,
        stroke,
        transform: IDENTITY,
        clip_id: None,
        meta: meta(source_id),
    });
}

fn text(
    page: &mut Page,
    value: &str,
    (x, y): (f64, f64),
    anchor: TextAnchor,
    font_size: f64,
    bold: bool,
    source_id: &str,
) {
    page.nodes.push(Node::Text {
        id: String::new(),
        x,
        y,
        runs: vec![TextRun {
            text: value.to_owned(),
            font_size,
            font_family: FONT.into(),
            bold,
            fill: Paint::solid("#1e293b"),
            ..TextRun::default()
        }],
        anchor,
        transform: IDENTITY,
        opacity: 1.0,
        stroke: Stroke::default(),
        clip_id: None,
        meta: meta(source_id),
    });
}

fn meta(source_id: &str) -> SourceMeta {
    SourceMeta {
        source_id: source_id.to_owned(),
        ..SourceMeta::default()
    }
}
