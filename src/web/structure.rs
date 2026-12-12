//! Turns the positioned elements of a page into headings, paragraphs, lists,
//! figures, panels and actions, places links on them, and lays them out in
//! rows of columns in reading order.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ir::{Node, Page, Paint, TextAnchor};

use super::scene::{Leaf, TextInfo, char_width, is_wide, round2, text_info};
use super::types::{
    ActionBehavior, AltText, BehaviorSpec, Block, Certainty, Column, Inline, ItemRole, LinkOrigin,
    Rect, Row, SceneLink, TextStyle, Theme, Unimplemented, Unresolved, WebPage,
};

/// Page padding, column gap and space between blocks of the generated CSS,
/// in CSS pixels. The layout check uses the same numbers.
pub(crate) const PAGE_PADDING: f64 = 16.0;
pub(crate) const COLUMN_GAP: f64 = 24.0;
pub(crate) const BLOCK_GAP: f64 = 12.0;
pub(crate) const ROW_GAP: f64 = 24.0;
/// The narrowest a column of text may be before its row stacks.
pub(crate) const MIN_TEXT_COLUMN: f64 = 240.0;
/// CSS pixels per point.
pub(crate) const PX_PER_PT: f64 = 96.0 / 72.0;

/// A figure of the page and the elements its asset is drawn from.
pub(crate) struct FigurePlan {
    pub id: String,
    pub path: String,
    pub leaves: Vec<usize>,
    pub bbox: Rect,
    pub raster: bool,
}

pub(crate) struct Analysis {
    pub page: WebPage,
    pub figures: Vec<FigurePlan>,
    pub links: Vec<SceneLink>,
    pub unresolved: Vec<Unresolved>,
    pub warnings: Vec<String>,
    /// Scene item id → (role, block or asset it went into).
    pub roles: HashMap<String, (ItemRole, Option<String>)>,
    pub heading_levels: HashMap<String, u8>,
    pub background: Option<String>,
}

pub(crate) struct StructureOptions<'a> {
    pub title: Option<&'a str>,
    pub lang: Option<&'a str>,
    pub fallback_title: &'a str,
    pub behavior: &'a BehaviorSpec,
}

struct Line {
    leaf: usize,
    info: TextInfo,
    bbox: Rect,
    runs: Vec<Piece>,
    source_id: String,
    paragraph_key: Option<(String, usize)>,
    align: Option<String>,
    semantic_heading: Option<u8>,
}

#[derive(Clone, Debug, PartialEq)]
struct Piece {
    text: String,
    bold: bool,
    italic: bool,
}

struct Paragraph {
    lines: Vec<usize>,
    bbox: Rect,
    container: Option<usize>,
    list: Option<bool>,
    heading: Option<u8>,
    certainty: Certainty,
    /// Character ranges of the paragraph text that link somewhere.
    links: Vec<(usize, usize, String, LinkOrigin)>,
}

struct Container {
    leaf: usize,
    bbox: Rect,
    fill: String,
    lines: Vec<usize>,
    action: bool,
}

struct ActionDraft {
    container: usize,
    label: String,
    behavior: Option<ActionBehavior>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Unit {
    Paragraphs(usize, usize),
    Figure(usize),
    Action(usize),
    Panel(usize),
}

pub(crate) fn analyze(
    page: &Page,
    leaves: &[Leaf<'_>],
    options: &StructureOptions<'_>,
) -> Analysis {
    let mut builder = Builder {
        page,
        leaves,
        lines: Vec::new(),
        bullets: Vec::new(),
        containers: Vec::new(),
        figures: Vec::new(),
        paragraphs: Vec::new(),
        actions: Vec::new(),
        roles: HashMap::new(),
        links: Vec::new(),
        unresolved: Vec::new(),
        warnings: Vec::new(),
        background: None,
        figure_text: HashMap::new(),
    };
    builder.classify();
    builder.build_paragraphs();
    builder.assign_headings();
    builder.place_links(options.behavior);
    builder.resolve_actions(options.behavior);
    builder.finish(options)
}

struct Builder<'a, 'p> {
    page: &'p Page,
    leaves: &'a [Leaf<'p>],
    lines: Vec<Line>,
    bullets: Vec<(Rect, String)>,
    containers: Vec<Container>,
    figures: Vec<(Vec<usize>, Rect)>,
    paragraphs: Vec<Paragraph>,
    actions: Vec<ActionDraft>,
    roles: HashMap<String, (ItemRole, Option<String>)>,
    links: Vec<SceneLink>,
    unresolved: Vec<Unresolved>,
    warnings: Vec<String>,
    background: Option<String>,
    /// Figure index → text lines drawn inside it.
    figure_text: HashMap<usize, Vec<usize>>,
}

impl Builder<'_, '_> {
    fn page_area(&self) -> f64 {
        self.page.width * self.page.height
    }

    fn role(&mut self, leaf: usize, role: ItemRole) {
        self.roles
            .insert(self.leaves[leaf].id().to_owned(), (role, None));
    }

    /// Sorts the page's elements into text lines, backgrounds, panels and
    /// button-like shapes, and figures.
    fn classify(&mut self) {
        let page_rect = Rect {
            x: 0.0,
            y: 0.0,
            width: self.page.width,
            height: self.page.height,
        };
        let mut shapes = Vec::new();
        let mut pictures = Vec::new();
        for (index, leaf) in self.leaves.iter().enumerate() {
            let visible = leaf
                .bbox
                .intersection(&page_rect)
                .is_some_and(|rect| rect.area() > 0.0)
                || leaf.bbox.width == 0.0
                || leaf.bbox.height == 0.0;
            match leaf.node {
                Node::Text { .. } => {
                    let Some(info) = text_info(leaf) else {
                        continue;
                    };
                    if info.text.trim().is_empty() || !visible {
                        self.role(index, ItemRole::Container);
                        continue;
                    }
                    if leaf.meta().kind == "bullet" {
                        self.bullets
                            .push((leaf.bbox, leaf.meta().source_id.clone()));
                        self.role(index, ItemRole::Bullet);
                        continue;
                    }
                    self.lines.push(line(index, leaf, info, self.page));
                }
                Node::Path { fill, stroke, .. } => {
                    let paints = !matches!(fill, Paint::None)
                        || (!matches!(stroke.paint, Paint::None) && stroke.width > 0.0);
                    if !paints || !visible || leaf.bbox.area() <= 0.0 && stroke.width <= 0.0 {
                        self.role(index, ItemRole::Container);
                        continue;
                    }
                    let covers_page = leaf
                        .bbox
                        .intersection(&page_rect)
                        .is_some_and(|rect| rect.area() >= self.page_area() * 0.9);
                    if covers_page || leaf.meta().kind == "background" {
                        if self.background.is_none() {
                            self.background = fill_color(fill);
                        }
                        self.role(index, ItemRole::Background);
                        continue;
                    }
                    shapes.push(index);
                }
                Node::Image { .. } => {
                    let covers_page = leaf
                        .bbox
                        .intersection(&page_rect)
                        .is_some_and(|rect| rect.area() >= self.page_area() * 0.9);
                    if covers_page || leaf.meta().kind == "background" {
                        self.role(index, ItemRole::Background);
                        self.warnings.push(format!(
                            "background picture {} was left out of the web page",
                            leaf.id()
                        ));
                        continue;
                    }
                    if !visible {
                        self.role(index, ItemRole::Container);
                        continue;
                    }
                    pictures.push(index);
                }
                Node::Group { .. } => {}
            }
        }
        // Filled shapes with text above them hold that text: a panel, or a
        // button-like shape when the text is one short label.
        let mut owner: HashMap<usize, usize> = HashMap::new();
        for &shape in &shapes {
            let leaf = &self.leaves[shape];
            let Node::Path { fill, .. } = leaf.node else {
                continue;
            };
            let Some(color) = fill_color(fill) else {
                continue;
            };
            let inside = self
                .lines
                .iter()
                .enumerate()
                .filter(|(_, line)| {
                    let (x, y) = line.bbox.center();
                    self.leaves[line.leaf].z > leaf.z && leaf.bbox.contains_point(x, y)
                })
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            if inside.is_empty() {
                continue;
            }
            let container = self.containers.len();
            for line in inside {
                let smaller = owner
                    .get(&line)
                    .is_none_or(|&current| self.containers[current].bbox.area() > leaf.bbox.area());
                if smaller {
                    owner.insert(line, container);
                }
            }
            self.containers.push(Container {
                leaf: shape,
                bbox: leaf.bbox,
                fill: color,
                lines: Vec::new(),
                action: false,
            });
        }
        for (line, container) in owner {
            self.containers[container].lines.push(line);
        }
        // Shapes that ended up holding nothing go back to the figures.
        self.containers.retain_mut(|container| {
            container.lines.sort_unstable();
            !container.lines.is_empty()
        });
        let held = self
            .containers
            .iter()
            .map(|container| container.leaf)
            .collect::<HashSet<_>>();
        for index in 0..self.containers.len() {
            let action = self.is_action(index);
            self.containers[index].action = action;
            let leaf = self.containers[index].leaf;
            self.role(
                leaf,
                if action {
                    ItemRole::Action
                } else {
                    ItemRole::Panel
                },
            );
        }
        let mut loose = shapes
            .into_iter()
            .filter(|shape| !held.contains(shape))
            .chain(pictures)
            .collect::<Vec<_>>();
        loose.sort_unstable();
        // Thin rules and specks are decoration, not figures.
        loose.retain(|&index| {
            let rect = self.leaves[index].bbox;
            let keep = matches!(self.leaves[index].node, Node::Image { .. })
                || (rect.width >= 2.0 && rect.height >= 2.0 && rect.area() >= 16.0);
            if !keep {
                self.roles.insert(
                    self.leaves[index].id().to_owned(),
                    (ItemRole::Container, None),
                );
            }
            keep
        });
        // Elements that touch or nearly touch make one figure.
        let mut parent = (0..loose.len()).collect::<Vec<_>>();
        fn find(parent: &mut [usize], mut index: usize) -> usize {
            while parent[index] != index {
                parent[index] = parent[parent[index]];
                index = parent[index];
            }
            index
        }
        for a in 0..loose.len() {
            for b in a + 1..loose.len() {
                if self.leaves[loose[a]]
                    .bbox
                    .near(&self.leaves[loose[b]].bbox, 4.0)
                {
                    let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
                    if ra != rb {
                        parent[rb.max(ra)] = rb.min(ra);
                    }
                }
            }
        }
        let mut clusters: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for (index, &leaf) in loose.iter().enumerate() {
            let root = find(&mut parent, index);
            clusters.entry(root).or_default().push(leaf);
        }
        let body = self.body_size_estimate();
        let held_lines = self
            .containers
            .iter()
            .flat_map(|container| container.lines.iter().copied())
            .collect::<HashSet<_>>();
        let mut taken_lines = HashSet::new();
        for (_, members) in clusters {
            let bbox = members
                .iter()
                .map(|&index| self.leaves[index].bbox)
                .reduce(|a, b| a.union(&b))
                .unwrap_or_default();
            let figure = self.figures.len();
            let vectors = members
                .iter()
                .filter(|&&index| matches!(self.leaves[index].node, Node::Path { .. }))
                .count();
            // A drawing of several shapes keeps the small labels drawn on it.
            if vectors >= 2 && bbox.area() < self.page_area() * 0.5 {
                let grown = Rect {
                    x: bbox.x - 2.0,
                    y: bbox.y - 2.0,
                    width: bbox.width + 4.0,
                    height: bbox.height + 4.0,
                };
                let labels = self
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(index, line)| {
                        !held_lines.contains(index)
                            && !taken_lines.contains(index)
                            && line.info.size <= body * 1.1
                            && grown.intersection(&line.bbox).map(|r| r.area())
                                >= Some(line.bbox.area() * 0.95)
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                if !labels.is_empty() {
                    taken_lines.extend(labels.iter().copied());
                    self.figure_text.insert(figure, labels);
                }
            }
            self.figures.push((members, bbox));
        }
        let texts = self
            .figure_text
            .values()
            .flatten()
            .map(|&line| self.lines[line].leaf)
            .collect::<Vec<_>>();
        for leaf in texts {
            self.role(leaf, ItemRole::FigureText);
        }
    }

    /// The size most characters are set in, before any block is built.
    fn body_size_estimate(&self) -> f64 {
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        for line in &self.lines {
            *counts
                .entry((line.info.size * 10.0).round() as i64)
                .or_default() += line
                .info
                .text
                .chars()
                .filter(|c| !c.is_whitespace())
                .count();
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map_or(12.0, |(size, _)| size as f64 / 10.0)
    }

    fn is_action(&self, index: usize) -> bool {
        let container = &self.containers[index];
        let lines = &container.lines;
        let text = lines
            .iter()
            .map(|&line| self.lines[line].info.text.trim())
            .collect::<Vec<_>>()
            .join(" ");
        let size = lines
            .iter()
            .map(|&line| self.lines[line].info.size)
            .fold(0.0, f64::max);
        lines.len() == 1
            && text.chars().count() <= 40
            && text.split_whitespace().count() <= 6
            && container.bbox.height <= size * 4.0
            && container.bbox.width <= self.page.width * 0.5
    }

    /// Joins lines into paragraphs and list entries, per container.
    fn build_paragraphs(&mut self) {
        let mut line_owner: HashMap<usize, Option<usize>> = HashMap::new();
        for (index, container) in self.containers.iter().enumerate() {
            for &line in &container.lines {
                line_owner.insert(line, Some(index));
            }
        }
        let in_figure = self
            .figure_text
            .values()
            .flatten()
            .copied()
            .collect::<HashSet<_>>();
        let mut groups: BTreeMap<Option<usize>, Vec<usize>> = BTreeMap::new();
        for index in 0..self.lines.len() {
            if in_figure.contains(&index) {
                continue;
            }
            let owner = line_owner.get(&index).copied().flatten();
            groups.entry(owner).or_default().push(index);
        }
        for (container, mut members) in groups {
            if container.is_some_and(|index| self.containers[index].action) {
                let label = members
                    .iter()
                    .map(|&line| self.lines[line].info.text.trim().to_owned())
                    .collect::<Vec<_>>()
                    .join(" ");
                let index = container.unwrap();
                self.actions.push(ActionDraft {
                    container: index,
                    label,
                    behavior: None,
                });
                for line in members {
                    let leaf = self.lines[line].leaf;
                    self.role(leaf, ItemRole::Action);
                }
                continue;
            }
            members.sort_by(|&a, &b| {
                let (la, lb) = (&self.lines[a], &self.lines[b]);
                let band = la.info.size.min(lb.info.size) * 0.3;
                if (la.bbox.bottom() - lb.bbox.bottom()).abs() <= band {
                    la.bbox.x.total_cmp(&lb.bbox.x)
                } else {
                    la.bbox.y.total_cmp(&lb.bbox.y)
                }
            });
            let mut current: Option<Paragraph> = None;
            for line in members {
                if let Some(paragraph) = current.as_mut()
                    && let Some(certainty) = self.continues(paragraph, line)
                {
                    paragraph.lines.push(line);
                    paragraph.bbox = paragraph.bbox.union(&self.lines[line].bbox);
                    if certainty != Certainty::Exact {
                        paragraph.certainty = certainty;
                    }
                    continue;
                }
                if let Some(done) = current.take() {
                    self.paragraphs.push(done);
                }
                let list = self.list_marker(line);
                current = Some(Paragraph {
                    lines: vec![line],
                    bbox: self.lines[line].bbox,
                    container,
                    list,
                    heading: None,
                    certainty: Certainty::Exact,
                    links: Vec::new(),
                });
            }
            if let Some(done) = current {
                self.paragraphs.push(done);
            }
        }
    }

    /// Whether `line` continues `paragraph`, and how sure that is.
    fn continues(&self, paragraph: &Paragraph, line: usize) -> Option<Certainty> {
        let last = &self.lines[*paragraph.lines.last().unwrap()];
        let next = &self.lines[line];
        if let (Some(a), Some(b)) = (&last.paragraph_key, &next.paragraph_key) {
            return (a == b).then_some(Certainty::Exact);
        }
        if last.source_id != next.source_id
            || (last.info.size - next.info.size).abs() > 0.5
            || last.info.bold != next.info.bold
            || self.list_marker(line).is_some()
        {
            return None;
        }
        let step = next.bbox.bottom() - last.bbox.bottom();
        if step <= last.info.size * 0.3 || step > last.info.size * 1.7 {
            return None;
        }
        let aligned = (next.bbox.x - last.bbox.x).abs() <= last.info.size * 0.6
            || (next.bbox.center().0 - last.bbox.center().0).abs() <= 2.0;
        if !aligned {
            return None;
        }
        let previous = last.info.text.trim_end();
        let following = next.info.text.trim_start();
        let ends_sentence = previous.ends_with(['.', '!', '?', ':', '。', '！', '？', '」', '：']);
        let hyphen = previous.ends_with('-') && !previous.ends_with(" -");
        let lower = following.chars().next().is_some_and(char::is_lowercase);
        let wide = previous.chars().last().is_some_and(is_wide)
            && following.chars().next().is_some_and(is_wide);
        let full = last.bbox.width >= next.bbox.width * 0.9;
        ((hyphen || lower || (wide && full)) && !ends_sentence).then_some(Certainty::Estimated)
    }

    /// Some(ordered) when the line starts a list entry.
    fn list_marker(&self, line: usize) -> Option<bool> {
        let line = &self.lines[line];
        let has_bullet = self.bullets.iter().any(|(rect, source)| {
            *source == line.source_id
                && (rect.bottom() - line.bbox.bottom()).abs() <= line.info.size * 0.4
                && rect.x < line.bbox.x
                && line.bbox.x - rect.right() <= line.info.size * 3.0
        });
        if has_bullet {
            return Some(false);
        }
        let text = line.info.text.trim_start();
        let mut chars = text.chars();
        if let Some(first) = chars.next()
            && "•·▪●◦‣∙・■□◆◇–-*".contains(first)
            && chars.next().is_some_and(char::is_whitespace)
        {
            return Some(false);
        }
        let digits = text.chars().take_while(char::is_ascii_digit).count();
        if (1..=3).contains(&digits) {
            let rest = &text[digits..];
            if (rest.starts_with(". ") || rest.starts_with(") ")) && rest.len() > 2 {
                return Some(true);
            }
        }
        None
    }

    fn paragraph_text(&self, paragraph: &Paragraph) -> String {
        self.paragraph_pieces(paragraph)
            .iter()
            .map(|piece| piece.text.as_str())
            .collect()
    }

    /// The paragraph's text as runs of one style, lines joined with a space
    /// (none between East Asian characters or after a hyphen).
    fn paragraph_pieces(&self, paragraph: &Paragraph) -> Vec<Piece> {
        let mut pieces: Vec<Piece> = Vec::new();
        for (position, &line) in paragraph.lines.iter().enumerate() {
            let line = &self.lines[line];
            let mut runs = line.runs.clone();
            if position == 0 && paragraph.list == Some(false) {
                strip_marker(&mut runs);
            }
            if position > 0 {
                let previous = pieces
                    .iter()
                    .map(|piece| piece.text.as_str())
                    .collect::<String>();
                let next = runs
                    .iter()
                    .map(|piece| piece.text.as_str())
                    .collect::<String>();
                let joint = joiner(&previous, &next);
                if let Some(last) = pieces.last_mut() {
                    let trimmed = last.text.trim_end().len();
                    last.text.truncate(trimmed);
                    last.text.push_str(joint);
                }
                if let Some(first) = runs.first_mut() {
                    first.text = first.text.trim_start().to_owned();
                }
            }
            for run in runs {
                if let Some(last) = pieces.last_mut()
                    && last.bold == run.bold
                    && last.italic == run.italic
                {
                    last.text.push_str(&run.text);
                } else if !run.text.is_empty() {
                    pieces.push(run);
                }
            }
        }
        if let Some(first) = pieces.first_mut() {
            first.text = first.text.trim_start().to_owned();
        }
        if let Some(last) = pieces.last_mut() {
            let trimmed = last.text.trim_end().len();
            last.text.truncate(trimmed);
        }
        pieces.retain(|piece| !piece.text.is_empty());
        pieces
    }

    fn paragraph_size(&self, paragraph: &Paragraph) -> f64 {
        paragraph
            .lines
            .iter()
            .map(|&line| self.lines[line].info.size)
            .fold(0.0, f64::max)
    }

    fn body_size(&self) -> f64 {
        let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
        for paragraph in &self.paragraphs {
            for &line in &paragraph.lines {
                let line = &self.lines[line];
                *counts
                    .entry((line.info.size * 10.0).round() as i64)
                    .or_default() += line
                    .info
                    .text
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .count();
            }
        }
        counts
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map_or(12.0, |(size, _)| size as f64 / 10.0)
    }

    /// Larger and bold short paragraphs become headings, ranked by size.
    fn assign_headings(&mut self) {
        let body = self.body_size();
        let mut sizes = Vec::new();
        for index in 0..self.paragraphs.len() {
            let paragraph = &self.paragraphs[index];
            let first = &self.lines[paragraph.lines[0]];
            if let Some(level) = first.semantic_heading {
                self.paragraphs[index].heading = Some(level);
                continue;
            }
            if paragraph.list.is_some() || paragraph.lines.len() > 3 {
                continue;
            }
            let size = self.paragraph_size(paragraph);
            let text = self.paragraph_text(paragraph);
            let bold = paragraph
                .lines
                .iter()
                .all(|&line| self.lines[line].info.bold);
            let short = text.chars().count() <= 120 && !text.trim_end().ends_with(['.', '。']);
            if short && (size >= body * 1.5 || (bold && size >= body * 1.15)) {
                sizes.push((index, size));
            }
        }
        let mut distinct = sizes
            .iter()
            .map(|(_, size)| (size * 10.0).round() as i64)
            .collect::<Vec<_>>();
        distinct.sort_unstable_by(|a, b| b.cmp(a));
        distinct.dedup();
        for (index, size) in sizes {
            let rank = distinct
                .iter()
                .position(|value| *value == (size * 10.0).round() as i64)
                .unwrap_or(0);
            self.paragraphs[index].heading = Some((rank + 1).min(6) as u8);
            self.paragraphs[index].certainty = Certainty::Estimated;
        }
    }

    /// Places the source's links, addresses written in the text and links of
    /// the behaviour specification on the paragraphs, figures and actions.
    fn place_links(&mut self, behavior: &BehaviorSpec) {
        let page_links = self.page.links.clone();
        for link in page_links {
            let safe = safe_href(&link.href);
            let mut record = SceneLink {
                href: link.href.clone(),
                text: link.text.clone(),
                source_id: link.source_id.clone(),
                rect: link.rect.map(|[x, y, width, height]| Rect {
                    x: round2(x),
                    y: round2(y),
                    width: round2(width),
                    height: round2(height),
                }),
                origin: LinkOrigin::Source,
                certainty: Certainty::Exact,
                placed_in: None,
                safe,
            };
            if !safe {
                self.warnings.push(format!(
                    "link to {} was kept as text: only http, https, mailto and tel links are written",
                    link.href
                ));
                self.links.push(record);
                continue;
            }
            // A link on a button-like shape, or covering its whole label.
            if let Some(action) = self.actions.iter().position(|action| {
                let leaf = self.containers[action.container].leaf;
                let source = &self.leaves[leaf].meta().source_id;
                (!link.source_id.is_empty() && *source == link.source_id)
                    || (!link.text.is_empty() && same_text(&action.label, &link.text))
                    || link.rect.is_some_and(|[x, y, w, h]| {
                        let (cx, cy) = self.containers[action.container].bbox.center();
                        Rect {
                            x,
                            y,
                            width: w,
                            height: h,
                        }
                        .contains_point(cx, cy)
                    })
            }) {
                if self.actions[action].behavior.is_none() {
                    self.actions[action].behavior = Some(ActionBehavior::Link {
                        href: link.href.clone(),
                        origin: LinkOrigin::Source,
                    });
                }
                record.placed_in = Some(format!("action:{action}"));
                self.links.push(record);
                continue;
            }
            // A linked picture.
            if link.text.is_empty()
                && !link.source_id.is_empty()
                && let Some(figure) = self.figures.iter().position(|(members, _)| {
                    members
                        .iter()
                        .any(|&leaf| self.leaves[leaf].meta().source_id == link.source_id)
                })
            {
                record.placed_in = Some(format!("figure:{figure}"));
                self.links.push(record);
                continue;
            }
            // An area link: the lines it covers.
            let mut text = link.text.clone();
            let mut candidates = Vec::new();
            if let Some([x, y, width, height]) = link.rect {
                let area = Rect {
                    x: x - 2.0,
                    y: y - 2.0,
                    width: width + 4.0,
                    height: height + 4.0,
                };
                let covered = self
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| {
                        let (cx, cy) = line.bbox.center();
                        area.contains_point(cx, cy)
                    })
                    .map(|(index, _)| index)
                    .collect::<Vec<_>>();
                if text.is_empty() {
                    text = covered
                        .iter()
                        .map(|&line| self.lines[line].info.text.trim().to_owned())
                        .collect::<Vec<_>>()
                        .join(" ");
                    record.text = text.clone();
                }
                record.certainty = Certainty::Approximate;
                candidates = covered;
            } else if !link.source_id.is_empty() {
                candidates = self
                    .lines
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.source_id == link.source_id)
                    .map(|(index, _)| index)
                    .collect();
            }
            let placed = (!text.trim().is_empty())
                .then(|| self.link_text(&candidates, &text, &link.href, LinkOrigin::Source))
                .flatten();
            if let Some(paragraph) = placed {
                record.placed_in = Some(format!("paragraph:{paragraph}"));
            } else {
                self.unresolved.push(Unresolved {
                    kind: "link".into(),
                    target: link.href.clone(),
                    message: format!(
                        "the source links {:?} to {} but the text was not found on the page; the link is listed here only",
                        text, link.href
                    ),
                });
            }
            self.links.push(record);
        }
        // Links given by the behaviour specification on text that is not a
        // button-like shape.
        for action in &behavior.actions {
            let ActionBehavior::Link { href, .. } = &action.behavior else {
                continue;
            };
            if self.action_target(&action.target).is_some() || !safe_href(href) {
                continue;
            }
            let all = (0..self.lines.len()).collect::<Vec<_>>();
            if let Some(paragraph) =
                self.link_text(&all, &action.target, href, LinkOrigin::Behavior)
            {
                self.links.push(SceneLink {
                    href: href.clone(),
                    text: action.target.clone(),
                    source_id: String::new(),
                    rect: None,
                    origin: LinkOrigin::Behavior,
                    certainty: Certainty::Exact,
                    placed_in: Some(format!("paragraph:{paragraph}")),
                    safe: true,
                });
            }
        }
        // Addresses written in the text.
        for index in 0..self.paragraphs.len() {
            let text = self.paragraph_text(&self.paragraphs[index]);
            for (start, end, href) in detect_addresses(&text) {
                let taken = self.paragraphs[index]
                    .links
                    .iter()
                    .any(|(a, b, _, _)| start < *b && *a < end);
                if taken {
                    continue;
                }
                let link_text = text
                    .chars()
                    .skip(start)
                    .take(end - start)
                    .collect::<String>();
                self.paragraphs[index]
                    .links
                    .push((start, end, href.clone(), LinkOrigin::Detected));
                self.links.push(SceneLink {
                    href,
                    text: link_text,
                    source_id: String::new(),
                    rect: None,
                    origin: LinkOrigin::Detected,
                    certainty: Certainty::Estimated,
                    placed_in: Some(format!("paragraph:{index}")),
                    safe: true,
                });
            }
        }
    }

    /// Marks `text` as a link in the first paragraph holding one of `lines`
    /// that contains it, returning that paragraph.
    fn link_text(
        &mut self,
        lines: &[usize],
        text: &str,
        href: &str,
        origin: LinkOrigin,
    ) -> Option<usize> {
        let wanted = collapse(text);
        if wanted.is_empty() {
            return None;
        }
        let set = lines.iter().copied().collect::<HashSet<_>>();
        for index in 0..self.paragraphs.len() {
            if !self.paragraphs[index]
                .lines
                .iter()
                .any(|line| set.contains(line))
            {
                continue;
            }
            let full = self.paragraph_text(&self.paragraphs[index]);
            let Some(start) = find_chars(&full, &wanted) else {
                continue;
            };
            let end = start + wanted.chars().count();
            let paragraph = &mut self.paragraphs[index];
            if paragraph
                .links
                .iter()
                .any(|(a, b, _, _)| start < *b && *a < end)
            {
                continue;
            }
            paragraph.links.push((start, end, href.to_owned(), origin));
            return Some(index);
        }
        None
    }

    fn action_target(&self, target: &str) -> Option<usize> {
        self.actions.iter().position(|action| {
            let container = &self.containers[action.container];
            let leaf = &self.leaves[container.leaf];
            same_text(&action.label, target)
                || leaf.meta().source_id == target
                || leaf.id() == target
                || container
                    .lines
                    .iter()
                    .any(|&line| self.leaves[self.lines[line].leaf].id() == target)
        })
    }

    fn resolve_actions(&mut self, behavior: &BehaviorSpec) {
        for action in &behavior.actions {
            if matches!(action.behavior, ActionBehavior::Unimplemented) {
                continue;
            }
            match self.action_target(&action.target) {
                Some(index) => {
                    let mut given = action.behavior.clone();
                    if let ActionBehavior::Link { href, origin } = &mut given {
                        if !safe_href(href) {
                            self.warnings.push(format!(
                                "behaviour for {:?} links to {href}; only http, https, mailto and tel links are written",
                                action.target
                            ));
                            continue;
                        }
                        *origin = LinkOrigin::Behavior;
                    }
                    if let ActionBehavior::Form { action: target, .. } = &given
                        && !safe_href(target)
                    {
                        self.warnings.push(format!(
                            "behaviour for {:?} sends a form to {target}; only http and https targets are written",
                            action.target
                        ));
                        continue;
                    }
                    self.actions[index].behavior = Some(given);
                }
                None => {
                    let is_text_link = matches!(action.behavior, ActionBehavior::Link { .. })
                        && self.links.iter().any(|link| {
                            link.origin == LinkOrigin::Behavior && link.text == action.target
                        });
                    if !is_text_link {
                        self.unresolved.push(Unresolved {
                            kind: "behavior".into(),
                            target: action.target.clone(),
                            message: format!(
                                "the behaviour specification names {:?}, which is not a button-like part or text of the page",
                                action.target
                            ),
                        });
                    }
                }
            }
        }
    }

    /// Orders everything into rows of columns and writes the page.
    fn finish(mut self, options: &StructureOptions<'_>) -> Analysis {
        let mut units: Vec<(Unit, Rect)> = Vec::new();
        // Paragraphs by container; panels hold theirs.
        for (index, container) in self.containers.iter().enumerate() {
            if !container.action {
                units.push((Unit::Panel(index), container.bbox));
            }
        }
        let mut run_start = 0;
        while run_start < self.paragraphs.len() {
            // Consecutive list entries of one container are one list.
            let mut run_end = run_start + 1;
            if let Some(ordered) = self.paragraphs[run_start].list {
                while run_end < self.paragraphs.len()
                    && self.paragraphs[run_end].list == Some(ordered)
                    && self.paragraphs[run_end].container == self.paragraphs[run_start].container
                {
                    run_end += 1;
                }
            }
            let bbox = self.paragraphs[run_start..run_end]
                .iter()
                .map(|paragraph| paragraph.bbox)
                .reduce(|a, b| a.union(&b))
                .unwrap_or_default();
            units.push((Unit::Paragraphs(run_start, run_end), bbox));
            run_start = run_end;
        }
        for (index, (_, bbox)) in self.figures.iter().enumerate() {
            units.push((Unit::Figure(index), *bbox));
        }
        for (index, action) in self.actions.iter().enumerate() {
            units.push((Unit::Action(index), self.containers[action.container].bbox));
        }
        // Units go into the smallest panel around their centre.
        let panels = units
            .iter()
            .enumerate()
            .filter_map(|(position, (unit, rect))| match unit {
                Unit::Panel(container) => Some((position, *container, *rect)),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut parent: HashMap<usize, usize> = HashMap::new();
        for (position, (unit, rect)) in units.iter().enumerate() {
            let own_container = match unit {
                Unit::Paragraphs(start, _) => self.paragraphs[*start].container,
                _ => None,
            };
            let (cx, cy) = rect.center();
            let best = panels
                .iter()
                .filter(|(panel_position, container, panel_rect)| {
                    *panel_position != position
                        && (own_container == Some(*container)
                            || (own_container.is_none()
                                && panel_rect.contains_point(cx, cy)
                                && panel_rect.area() > rect.area()))
                })
                .min_by(|a, b| a.2.area().total_cmp(&b.2.area()));
            if let Some((panel_position, _, _)) = best {
                parent.insert(position, *panel_position);
            }
        }
        let mut counters = Counters::default();
        let top = (0..units.len())
            .filter(|position| !parent.contains_key(position))
            .collect::<Vec<_>>();
        let rows = self.rows(&units, &top, &parent, &mut counters);
        let body = self.body_size();
        let mut page = WebPage {
            title: String::new(),
            lang: String::new(),
            lang_certainty: Certainty::Exact,
            theme: self.theme(body),
            rows,
            unimplemented: Vec::new(),
        };
        normalize_headings(&mut page);
        // Every page gets one level-one heading.
        let has_h1 =
            page_blocks(&page).any(|block| matches!(block, Block::Heading { level: 1, .. }));
        let first_h1 = page_blocks(&page).find_map(|block| match block {
            Block::Heading {
                level: 1, inlines, ..
            } => Some(inlines.iter().map(Inline::text).collect::<String>()),
            _ => None,
        });
        page.title = options
            .title
            .map(str::to_owned)
            .filter(|title| !title.trim().is_empty())
            .or_else(|| {
                (!self.page.title.trim().is_empty()).then(|| self.page.title.trim().to_owned())
            })
            .or(first_h1)
            .unwrap_or_else(|| options.fallback_title.to_owned());
        if !has_h1 {
            self.warnings.push(
                "no text stood out as the page heading; a level-one heading with the page title was added for screen readers only".into(),
            );
        }
        let all_text = self
            .lines
            .iter()
            .map(|line| line.info.text.as_str())
            .collect::<String>();
        match options.lang {
            Some(lang) => page.lang = lang.to_owned(),
            None => {
                page.lang = detect_lang(&all_text).into();
                page.lang_certainty = Certainty::Estimated;
            }
        }
        // Alternative text from the behaviour specification.
        for AltText { target, alt } in &options.behavior.alt {
            let mut found = false;
            for block in page_blocks_mut(&mut page) {
                if let Block::Figure {
                    id,
                    alt: current,
                    items,
                    ..
                } = block
                    && (id == target
                        || items.iter().any(|item| item == target)
                        || self.leaves.iter().any(|leaf| {
                            leaf.meta().source_id == *target
                                && items.iter().any(|item| item == leaf.id())
                        }))
                {
                    current.clone_from(alt);
                    found = true;
                }
            }
            if !found {
                self.unresolved.push(Unresolved {
                    kind: "alt-text".into(),
                    target: target.clone(),
                    message: format!("the behaviour specification gives alt text for {target:?}, which is not a figure of the page"),
                });
            }
        }
        let mut unimplemented = Vec::new();
        for block in page_blocks(&page) {
            match block {
                Block::Figure { id, alt, link, .. } if alt.trim().is_empty() => {
                    self.unresolved.push(Unresolved {
                        kind: "alt-text".into(),
                        target: id.clone(),
                        message: if link.is_some() {
                            format!("{id} is a link with no text alternative; give one in the behaviour specification (alt)")
                        } else {
                            format!("{id} has no text alternative and is treated as decoration; give one in the behaviour specification (alt) if it carries meaning")
                        },
                    });
                }
                Block::Action {
                    id,
                    label,
                    behavior: ActionBehavior::Unimplemented,
                    items,
                    ..
                } => {
                    unimplemented.push(Unimplemented {
                        id: id.clone(),
                        label: label.clone(),
                        items: items.clone(),
                        reason: "the source does not say what it does and the behaviour specification does not give it; shown as text, not as a control".into(),
                    });
                    self.unresolved.push(Unresolved {
                        kind: "behavior".into(),
                        target: id.clone(),
                        message: format!("{label:?} looks like a button but has no behaviour"),
                    });
                }
                Block::Action {
                    id,
                    label,
                    behavior: ActionBehavior::Button { event },
                    ..
                } => {
                    self.unresolved.push(Unresolved {
                        kind: "behavior".into(),
                        target: id.clone(),
                        message: format!(
                            "{label:?} is a button that sends the event {event:?}; the page has no script, so the application using it must handle the event"
                        ),
                    });
                }
                _ => {}
            }
        }
        page.unimplemented = unimplemented;
        // Record which block each element went into.
        let mut used = Vec::new();
        for block in page_blocks(&page) {
            if let Block::Panel { .. } = block {
                continue;
            }
            for item in block.items() {
                used.push((item.clone(), block.id().to_owned()));
            }
        }
        for block in page_blocks(&page) {
            if let Block::Panel { id, items, .. } = block {
                for item in items {
                    used.push((item.clone(), id.clone()));
                }
            }
        }
        for (item, block) in used {
            self.roles
                .entry(item)
                .and_modify(|entry| entry.1 = Some(block.clone()))
                .or_insert((ItemRole::Body, Some(block)));
        }
        let mut heading_levels = HashMap::new();
        for block in page_blocks(&page) {
            if let Block::Heading { level, items, .. } = block {
                for item in items {
                    heading_levels.insert(item.clone(), *level);
                    self.roles
                        .entry(item.clone())
                        .and_modify(|entry| entry.0 = ItemRole::Heading);
                }
            }
        }
        // Links by the block they went into.
        let link_blocks = counters.link_targets;
        for link in &mut self.links {
            if let Some(placed) = &link.placed_in {
                link.placed_in = link_blocks.get(placed).cloned();
            }
        }
        for link in &self.links {
            if let Some(block) = &link.placed_in
                && let Some(paragraph) = counters.paragraph_items.get(block)
            {
                for item in paragraph {
                    if self
                        .roles
                        .get(item)
                        .is_some_and(|role| role.0 == ItemRole::Body)
                    {
                        let lines_with_link = self.lines.iter().any(|line| {
                            self.leaves[line.leaf].id() == item
                                && collapse(&line.info.text).contains(&collapse(&link.text))
                        });
                        if lines_with_link {
                            self.roles
                                .entry(item.clone())
                                .and_modify(|entry| entry.0 = ItemRole::Link);
                        }
                    }
                }
            }
        }
        let figures = std::mem::take(&mut counters.figures);
        Analysis {
            page,
            figures,
            links: self.links,
            unresolved: self.unresolved,
            warnings: self.warnings,
            roles: self.roles,
            heading_levels,
            background: self.background,
        }
    }

    fn theme(&self, body: f64) -> Theme {
        let mut colors: BTreeMap<String, usize> = BTreeMap::new();
        for paragraph in &self.paragraphs {
            if paragraph.container.is_some() {
                continue;
            }
            for &line in &paragraph.lines {
                if let Some(color) = &self.lines[line].info.color {
                    *colors.entry(color.clone()).or_default() +=
                        self.lines[line].info.text.chars().count();
                }
            }
        }
        let text_color = colors
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map_or_else(|| "#1A1A1A".to_owned(), |(color, _)| color);
        let link_color = self.link_colors().unwrap_or_else(|| "#0563C1".to_owned());
        let mut families: BTreeMap<String, usize> = BTreeMap::new();
        for line in &self.lines {
            *families.entry(line.info.family.clone()).or_default() +=
                line.info.text.chars().count();
        }
        let family = families
            .into_iter()
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
            .map(|(family, _)| family)
            .unwrap_or_default();
        Theme {
            background: self.background.clone().unwrap_or_else(|| "#FFFFFF".into()),
            text_color,
            link_color,
            font_family: css_font_stack(&family),
            body_size_pt: round2(body),
            max_width_px: (self.page.width * PX_PER_PT).clamp(640.0, 1200.0).round(),
        }
    }

    /// The colour of linked runs that differs from their line's colour, or
    /// of a line that is all link.
    fn link_colors(&self) -> Option<String> {
        if let Some(color) = self.paragraphs.iter().find_map(|paragraph| {
            let text_length = self.paragraph_text(paragraph).chars().count();
            paragraph
                .links
                .iter()
                .any(|link| link.3 == LinkOrigin::Source && link.0 == 0 && link.1 >= text_length)
                .then(|| self.lines[paragraph.lines[0]].info.color.clone())
                .flatten()
        }) {
            return Some(color);
        }
        let linked = self.paragraphs.iter().filter(|paragraph| {
            paragraph
                .links
                .iter()
                .any(|link| link.3 == LinkOrigin::Source)
        });
        for paragraph in linked {
            for &line in &paragraph.lines {
                let Node::Text { runs, .. } = self.leaves[self.lines[line].leaf].node else {
                    continue;
                };
                for run in runs {
                    if let Some(color) = super::scene::solid_color(&run.fill)
                        && Some(&color) != self.lines[line].info.color.as_ref()
                    {
                        return Some(color);
                    }
                }
            }
        }
        None
    }

    /// Rows of columns, in reading order.
    fn rows(
        &mut self,
        units: &[(Unit, Rect)],
        top: &[usize],
        parent: &HashMap<usize, usize>,
        counters: &mut Counters,
    ) -> Vec<Row> {
        let mut order = top.to_vec();
        order.sort_by(|&a, &b| {
            units[a]
                .1
                .y
                .total_cmp(&units[b].1.y)
                .then(units[a].1.x.total_cmp(&units[b].1.x))
        });
        // Units whose heights overlap share a row.
        let mut bands: Vec<(Vec<usize>, f64, f64)> = Vec::new();
        for position in order {
            let rect = units[position].1;
            if let Some(band) = bands.last_mut()
                && rect.y < band.2 - 2.0_f64.min(rect.height / 2.0)
            {
                band.0.push(position);
                band.2 = band.2.max(rect.bottom());
                continue;
            }
            bands.push((vec![position], rect.y, rect.bottom()));
        }
        let mut rows: Vec<(Vec<Vec<usize>>, Vec<f64>)> = Vec::new();
        for (members, _, _) in bands {
            // Units whose widths overlap share a column.
            let mut columns: Vec<(Vec<usize>, f64, f64)> = Vec::new();
            let mut by_left = members.clone();
            by_left.sort_by(|&a, &b| units[a].1.x.total_cmp(&units[b].1.x));
            for position in by_left {
                let rect = units[position].1;
                if let Some(column) = columns
                    .iter_mut()
                    .find(|column| rect.x < column.2 - 1.0 && column.1 < rect.right() - 1.0)
                {
                    column.0.push(position);
                    column.1 = column.1.min(rect.x);
                    column.2 = column.2.max(rect.right());
                    continue;
                }
                columns.push((vec![position], rect.x, rect.right()));
            }
            // Buttons side by side in one band read as one group of actions.
            let all_actions = columns.len() > 1
                && columns.iter().all(|column| {
                    column
                        .0
                        .iter()
                        .all(|&p| matches!(units[p].0, Unit::Action(_)))
                });
            if all_actions {
                let merged = columns.iter().flat_map(|column| column.0.clone()).collect();
                let left = columns.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
                let right = columns
                    .iter()
                    .map(|c| c.2)
                    .fold(f64::NEG_INFINITY, f64::max);
                columns = vec![(merged, left, right)];
            }
            let weights: Vec<f64> = columns.iter().map(|column| column.2 - column.1).collect();
            let mut members = columns
                .into_iter()
                .map(|column| column.0)
                .collect::<Vec<_>>();
            for column in &mut members {
                column.sort_by(|&a, &b| {
                    let (ra, rb) = (units[a].1, units[b].1);
                    if (ra.y - rb.y).abs() <= 2.0 || (ra.bottom() - rb.bottom()).abs() <= 2.0 {
                        ra.x.total_cmp(&rb.x)
                    } else {
                        ra.y.total_cmp(&rb.y)
                    }
                });
            }
            // One-column rows in a row merge, so the page flows as one.
            if members.len() == 1
                && let Some(previous) = rows.last_mut()
                && previous.0.len() == 1
            {
                previous.0[0].extend(members.remove(0));
                previous.1[0] = previous.1[0].max(weights[0]);
                continue;
            }
            rows.push((members, weights));
        }
        let max_width = (self.page.width * PX_PER_PT).clamp(640.0, 1200.0).round();
        let mut out = Vec::new();
        for (columns, weights) in rows {
            counters.row += 1;
            let row_id = format!("row-{}", counters.row);
            let mut built = Vec::new();
            for (index, column) in columns.iter().enumerate() {
                let blocks = self.blocks(units, column, parent, counters);
                let figure_only = blocks
                    .iter()
                    .all(|block| matches!(block, Block::Figure { .. }));
                let min_width_px = if figure_only {
                    blocks
                        .iter()
                        .map(|block| match block {
                            Block::Figure { width_pt, .. } => (width_pt * PX_PER_PT).round(),
                            _ => 0.0,
                        })
                        .fold(0.0, f64::max)
                        .min(MIN_TEXT_COLUMN)
                } else {
                    MIN_TEXT_COLUMN
                };
                built.push(Column {
                    id: format!("{row_id}-column-{}", index + 1),
                    weight: round2(weights[index].max(1.0)),
                    min_width_px,
                    blocks,
                });
            }
            let min_width_px = (built.len() > 1).then(|| {
                let total = built.iter().map(|column| column.weight).sum::<f64>();
                let needed = built
                    .iter()
                    .map(|column| column.min_width_px * total / column.weight)
                    .fold(0.0, f64::max);
                (needed + COLUMN_GAP * (built.len() - 1) as f64 + PAGE_PADDING * 2.0).ceil()
            });
            // Columns that never fit side by side stack at every width.
            let min_width_px = min_width_px.filter(|width| *width <= max_width);
            out.push(Row {
                id: row_id,
                columns: built,
                min_width_px,
            });
        }
        out
    }

    fn blocks(
        &mut self,
        units: &[(Unit, Rect)],
        members: &[usize],
        parent: &HashMap<usize, usize>,
        counters: &mut Counters,
    ) -> Vec<Block> {
        let mut out = Vec::new();
        for &position in members {
            match units[position].0 {
                Unit::Paragraphs(start, end) => {
                    out.push(self.text_block(start, end, counters));
                }
                Unit::Figure(index) => out.push(self.figure_block(index, counters)),
                Unit::Action(index) => out.push(self.action_block(index, counters)),
                Unit::Panel(container) => {
                    let mut children = parent
                        .iter()
                        .filter(|(_, panel)| **panel == position)
                        .map(|(child, _)| *child)
                        .collect::<Vec<_>>();
                    children.sort_by(|&a, &b| {
                        let (ra, rb) = (units[a].1, units[b].1);
                        if (ra.y - rb.y).abs() <= 2.0 {
                            ra.x.total_cmp(&rb.x)
                        } else {
                            ra.y.total_cmp(&rb.y)
                        }
                    });
                    counters.panel += 1;
                    let id = format!("panel-{}", counters.panel);
                    let blocks = self.blocks(units, &children, parent, counters);
                    let leaf = self.containers[container].leaf;
                    out.push(Block::Panel {
                        id,
                        background: self.containers[container].fill.clone(),
                        blocks,
                        items: vec![self.leaves[leaf].id().to_owned()],
                    });
                }
            }
        }
        out
    }

    fn style(&self, lines: &[usize]) -> TextStyle {
        let main = lines
            .iter()
            .max_by_key(|&&line| self.lines[line].info.text.chars().count())
            .map(|&line| &self.lines[line]);
        let Some(main) = main else {
            return TextStyle::default();
        };
        TextStyle {
            color: main.info.color.clone(),
            size_pt: lines
                .iter()
                .map(|&line| self.lines[line].info.size)
                .fold(0.0, f64::max),
            bold: lines.iter().all(|&line| self.lines[line].info.bold),
            italic: lines.iter().all(|&line| self.lines[line].info.italic),
            align: main.align.clone(),
        }
    }

    fn inlines(&self, paragraph: &Paragraph) -> Vec<Inline> {
        let pieces = self.paragraph_pieces(paragraph);
        let mut links = paragraph.links.clone();
        links.sort_by_key(|link| link.0);
        let mut out = Vec::new();
        let mut offset = 0usize;
        for piece in pieces {
            let length = piece.text.chars().count();
            let mut cursor = 0usize;
            while cursor < length {
                let at = offset + cursor;
                let link = links
                    .iter()
                    .find(|(start, end, _, _)| *start <= at && at < *end);
                let stop = match link {
                    Some((_, end, _, _)) => (*end - offset).min(length),
                    None => links
                        .iter()
                        .filter(|(start, _, _, _)| *start > at)
                        .map(|(start, _, _, _)| *start - offset)
                        .min()
                        .unwrap_or(length)
                        .min(length),
                };
                let text = piece
                    .text
                    .chars()
                    .skip(cursor)
                    .take(stop - cursor)
                    .collect::<String>();
                let inline = match link {
                    Some((_, _, href, origin)) => Inline::Link {
                        text,
                        href: href.clone(),
                        origin: *origin,
                        bold: piece.bold,
                        italic: piece.italic,
                    },
                    None => Inline::Text {
                        text,
                        bold: piece.bold,
                        italic: piece.italic,
                    },
                };
                push_inline(&mut out, inline);
                cursor = stop;
            }
            offset += length;
        }
        // A whole paragraph in the block's own weight is not marked again.
        out
    }

    fn text_block(&mut self, start: usize, end: usize, counters: &mut Counters) -> Block {
        let lines = self.paragraphs[start..end]
            .iter()
            .flat_map(|paragraph| paragraph.lines.iter().copied())
            .collect::<Vec<_>>();
        let style = self.style(&lines);
        let items = lines
            .iter()
            .map(|&line| self.leaves[self.lines[line].leaf].id().to_owned())
            .collect::<Vec<_>>();
        let certainty = self.paragraphs[start..end]
            .iter()
            .map(|paragraph| paragraph.certainty)
            .find(|certainty| *certainty != Certainty::Exact)
            .unwrap_or(Certainty::Exact);
        let strip = |mut inlines: Vec<Inline>| {
            // The block already carries its weight and slant.
            for inline in &mut inlines {
                match inline {
                    Inline::Text { bold, italic, .. } | Inline::Link { bold, italic, .. } => {
                        if style.bold {
                            *bold = false;
                        }
                        if style.italic {
                            *italic = false;
                        }
                    }
                }
            }
            inlines
        };
        if let Some(ordered) = self.paragraphs[start].list {
            counters.list += 1;
            let id = format!("list-{}", counters.list);
            let entries = self.paragraphs[start..end]
                .iter()
                .map(|paragraph| strip(self.inlines(paragraph)))
                .collect();
            for index in start..end {
                counters
                    .link_targets
                    .insert(format!("paragraph:{index}"), id.clone());
            }
            counters.paragraph_items.insert(id.clone(), items.clone());
            Block::List {
                id,
                ordered,
                entries,
                style,
                items,
                certainty,
            }
        } else if let Some(level) = self.paragraphs[start].heading {
            counters.heading += 1;
            let id = format!("heading-{}", counters.heading);
            counters
                .link_targets
                .insert(format!("paragraph:{start}"), id.clone());
            counters.paragraph_items.insert(id.clone(), items.clone());
            Block::Heading {
                id,
                level,
                inlines: strip(self.inlines(&self.paragraphs[start])),
                style,
                items,
                certainty,
            }
        } else {
            counters.paragraph += 1;
            let id = format!("paragraph-{}", counters.paragraph);
            counters
                .link_targets
                .insert(format!("paragraph:{start}"), id.clone());
            counters.paragraph_items.insert(id.clone(), items.clone());
            Block::Paragraph {
                id,
                inlines: strip(self.inlines(&self.paragraphs[start])),
                style,
                items,
                certainty,
            }
        }
    }

    fn figure_block(&mut self, index: usize, counters: &mut Counters) -> Block {
        counters.figure += 1;
        let id = format!("figure-{}", counters.figure);
        let (members, bbox) = &self.figures[index];
        let text_lines = self.figure_text.get(&index).cloned().unwrap_or_default();
        let mut leaves = members.clone();
        leaves.extend(text_lines.iter().map(|&line| self.lines[line].leaf));
        leaves.sort_unstable();
        let raster = members.len() == 1 && raster_candidate(&self.leaves[members[0]]);
        let path = if raster {
            let Node::Image { href, .. } = self.leaves[members[0]].node else {
                unreachable!("a raster figure is one picture")
            };
            let (media, _) = super::scene::image_source(href);
            format!("assets/{id}.{}", raster_extension(&media))
        } else {
            format!("assets/{id}.svg")
        };
        let alt = members
            .iter()
            .map(|&leaf| self.leaves[leaf].meta().alt_text.trim().to_owned())
            .filter(|alt| !alt.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        let text = text_lines
            .iter()
            .map(|&line| self.lines[line].info.text.trim().to_owned())
            .collect::<Vec<_>>();
        let alt = if alt.is_empty() && !text.is_empty() {
            text.join(" ")
        } else {
            alt
        };
        let mut items = leaves
            .iter()
            .map(|&leaf| self.leaves[leaf].id().to_owned())
            .collect::<Vec<_>>();
        items.dedup();
        counters
            .link_targets
            .insert(format!("figure:{index}"), id.clone());
        let link = self.links.iter().find_map(|link| {
            (link.placed_in.as_deref() == Some(&format!("figure:{index}")))
                .then(|| link.href.clone())
        });
        let missing = members.iter().any(|&leaf| {
            matches!(self.leaves[leaf].node, Node::Image { href, .. } if !href.starts_with("data:"))
        });
        counters.figures.push(FigurePlan {
            id: id.clone(),
            path: path.clone(),
            leaves,
            bbox: *bbox,
            raster,
        });
        for &leaf in members {
            self.roles
                .insert(self.leaves[leaf].id().to_owned(), (ItemRole::Figure, None));
        }
        Block::Figure {
            id,
            asset: path,
            alt,
            // An SVG asset keeps a point around the drawing for its strokes.
            width_pt: round2(bbox.width + if raster { 0.0 } else { 2.0 }),
            height_pt: round2(bbox.height + if raster { 0.0 } else { 2.0 }),
            link,
            text,
            items,
            certainty: if missing {
                Certainty::Missing
            } else {
                Certainty::Exact
            },
        }
    }

    fn action_block(&mut self, index: usize, counters: &mut Counters) -> Block {
        counters.action += 1;
        let id = format!("action-{}", counters.action);
        counters
            .link_targets
            .insert(format!("action:{index}"), id.clone());
        let action = &self.actions[index];
        let container = &self.containers[action.container];
        let mut lines = container.lines.clone();
        lines.sort_unstable();
        let mut style = self.style(&lines);
        style.align = None;
        let mut items = vec![self.leaves[container.leaf].id().to_owned()];
        items.extend(
            lines
                .iter()
                .map(|&line| self.leaves[self.lines[line].leaf].id().to_owned()),
        );
        Block::Action {
            id,
            label: action.label.clone(),
            style,
            background: Some(container.fill.clone()),
            behavior: action
                .behavior
                .clone()
                .unwrap_or(ActionBehavior::Unimplemented),
            items,
            certainty: Certainty::Estimated,
        }
    }
}

#[derive(Default)]
struct Counters {
    row: usize,
    heading: usize,
    paragraph: usize,
    list: usize,
    figure: usize,
    action: usize,
    panel: usize,
    /// `paragraph:N`, `figure:N`, `action:N` → block id.
    link_targets: HashMap<String, String>,
    paragraph_items: HashMap<String, Vec<String>>,
    figures: Vec<FigurePlan>,
}

fn line(index: usize, leaf: &Leaf<'_>, info: TextInfo, page: &Page) -> Line {
    let Node::Text {
        runs, anchor, id, ..
    } = leaf.node
    else {
        unreachable!("only text nodes are lines")
    };
    let runs = runs
        .iter()
        .map(|run| Piece {
            text: run.text.clone(),
            bold: run.bold,
            italic: run.italic,
        })
        .collect();
    let meta = leaf.meta();
    let semantic_heading = meta
        .semantic_role
        .strip_prefix("heading-")
        .and_then(|level| level.parse::<u8>().ok())
        .filter(|level| (1..=6).contains(level));
    Line {
        leaf: index,
        bbox: leaf.bbox,
        runs,
        source_id: meta.source_id.clone(),
        paragraph_key: paragraph_key(id, &page.source_format),
        align: match anchor {
            TextAnchor::Start => None,
            TextAnchor::Middle => Some("center".into()),
            TextAnchor::End => Some("right".into()),
        },
        semantic_heading,
        info,
    }
}

/// The shape and paragraph a PowerPoint text line comes from: its id ends in
/// `-text-<paragraph>-<line>`.
fn paragraph_key(id: &str, format: &str) -> Option<(String, usize)> {
    if format != "pptx" {
        return None;
    }
    let (prefix, rest) = id.rsplit_once("-text-")?;
    let (paragraph, line) = rest.split_once('-')?;
    line.parse::<usize>().ok()?;
    Some((prefix.to_owned(), paragraph.parse().ok()?))
}

fn strip_marker(runs: &mut [Piece]) {
    if let Some(first) = runs.iter_mut().find(|run| !run.text.trim().is_empty()) {
        let text = first.text.trim_start();
        let mut chars = text.chars();
        if let Some(marker) = chars.next()
            && "•·▪●◦‣∙・■□◆◇–-*".contains(marker)
        {
            first.text = chars.as_str().trim_start().to_owned();
        }
    }
}

fn joiner(previous: &str, next: &str) -> &'static str {
    let last = previous.trim_end().chars().last();
    let first = next.trim_start().chars().next();
    match (last, first) {
        (Some('-'), _) => "",
        (Some(a), Some(b)) if is_wide(a) && is_wide(b) => "",
        _ => " ",
    }
}

fn push_inline(out: &mut Vec<Inline>, inline: Inline) {
    if inline.text().is_empty() {
        return;
    }
    if let (
        Some(Inline::Text { text, bold, italic }),
        Inline::Text {
            text: more,
            bold: next_bold,
            italic: next_italic,
        },
    ) = (out.last_mut(), &inline)
        && bold == next_bold
        && italic == next_italic
    {
        text.push_str(more);
        return;
    }
    if let (
        Some(Inline::Link { text, href, .. }),
        Inline::Link {
            text: more,
            href: next_href,
            ..
        },
    ) = (out.last_mut(), &inline)
        && href == next_href
    {
        text.push_str(more);
        return;
    }
    out.push(inline);
}

fn fill_color(fill: &Paint) -> Option<String> {
    match fill {
        Paint::Solid { .. } => super::scene::solid_color(fill),
        Paint::LinearGradient(gradient) => gradient
            .stops
            .first()
            .map(|stop| super::scene::normalize_color(&stop.color)),
        Paint::RadialGradient(gradient) => gradient
            .stops
            .first()
            .map(|stop| super::scene::normalize_color(&stop.color)),
        _ => None,
    }
}

/// A picture the page can show as it is: embedded PNG, JPEG, GIF or WebP,
/// not clipped, masked, faded, recoloured, rotated or skewed.
fn raster_candidate(leaf: &Leaf<'_>) -> bool {
    let Node::Image { href, opacity, .. } = leaf.node else {
        return false;
    };
    let (media, embedded) = super::scene::image_source(href);
    let [a, b, c, d, _, _] = leaf.matrix;
    embedded
        && matches!(
            media.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
        )
        && b.abs() < 1e-9
        && c.abs() < 1e-9
        && a > 0.0
        && d > 0.0
        && *opacity >= 1.0
        && super::scene::node_clip(leaf.node).is_none()
        && leaf.ancestors.iter().all(|group| {
            super::scene::node_clip(group).is_none()
                && super::scene::node_meta(group).mask_id.is_empty()
                && matches!(group, Node::Group { opacity, .. } if *opacity >= 1.0)
        })
        && leaf.meta().mask_id.is_empty()
        && leaf.meta().image_effects.is_empty()
}

pub(crate) fn raster_extension(media: &str) -> &'static str {
    match media {
        "image/jpeg" | "image/jpg" => "jpg",
        "image/gif" => "gif",
        "image/webp" => "webp",
        _ => "png",
    }
}

/// Levels that do not skip and a single level-one heading.
fn normalize_headings(page: &mut WebPage) {
    let mut previous = 0u8;
    let mut seen_h1 = false;
    for block in page_blocks_mut(page) {
        if let Block::Heading { level, .. } = block {
            let mut wanted = (*level).min(previous + 1).max(1);
            if wanted == 1 && seen_h1 {
                wanted = 2;
            }
            seen_h1 |= wanted == 1;
            *level = wanted;
            previous = wanted;
        }
    }
}

/// Every block of the page in reading order, panels before their contents.
pub(crate) fn page_blocks(page: &WebPage) -> impl Iterator<Item = &Block> {
    fn walk<'a>(blocks: &'a [Block], out: &mut Vec<&'a Block>) {
        for block in blocks {
            out.push(block);
            if let Block::Panel { blocks, .. } = block {
                walk(blocks, out);
            }
        }
    }
    let mut out = Vec::new();
    for row in &page.rows {
        for column in &row.columns {
            walk(&column.blocks, &mut out);
        }
    }
    out.into_iter()
}

/// Every block of the page in reading order except panels, whose contents
/// are listed instead.
pub(crate) fn page_blocks_mut(page: &mut WebPage) -> Vec<&mut Block> {
    fn walk<'a>(blocks: &'a mut [Block], out: &mut Vec<&'a mut Block>) {
        for block in blocks {
            match block {
                Block::Panel { blocks, .. } => walk(blocks, out),
                other => out.push(other),
            }
        }
    }
    let mut out = Vec::new();
    for row in &mut page.rows {
        for column in &mut row.columns {
            walk(&mut column.blocks, &mut out);
        }
    }
    out
}

/// A link target the page may carry: http, https, mailto or tel.
pub(crate) fn safe_href(href: &str) -> bool {
    let trimmed = href.trim();
    if trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    ["http://", "https://", "mailto:", "tel:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme) && lower.len() > scheme.len())
}

fn same_text(a: &str, b: &str) -> bool {
    collapse(a).to_lowercase() == collapse(b).to_lowercase()
}

pub(crate) fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The character offset of `needle` in `haystack`.
fn find_chars(haystack: &str, needle: &str) -> Option<usize> {
    let byte = haystack.find(needle)?;
    Some(haystack[..byte].chars().count())
}

/// Web and e-mail addresses written in the text, as character ranges with
/// the link target.
fn detect_addresses(text: &str) -> Vec<(usize, usize, String)> {
    let chars = text.chars().collect::<Vec<_>>();
    let mut out = Vec::new();
    let mut index = 0;
    let is_token = |c: char| !c.is_whitespace() && !"<>\"'()[]{}「」（）、。".contains(c);
    while index < chars.len() {
        if !is_token(chars[index]) || (index > 0 && is_token(chars[index - 1])) {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < chars.len() && is_token(chars[end]) {
            end += 1;
        }
        // Trailing punctuation is not part of an address.
        while end > index && ".,;:!?".contains(chars[end - 1]) {
            end -= 1;
        }
        let token = chars[index..end].iter().collect::<String>();
        let lower = token.to_ascii_lowercase();
        let href =
            if (lower.starts_with("https://") || lower.starts_with("http://")) && token.len() > 8 {
                Some(token.clone())
            } else if lower.starts_with("www.") && token[4..].contains('.') {
                Some(format!("https://{token}"))
            } else if let Some((user, domain)) = token.split_once('@')
                && !user.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._%+-@".contains(c))
            {
                Some(format!("mailto:{token}"))
            } else {
                None
            };
        if let Some(href) = href {
            out.push((index, end, href));
        }
        index = end.max(index + 1);
    }
    out
}

/// A language tag from the scripts the text is written in.
fn detect_lang(text: &str) -> &'static str {
    let (mut kana, mut hangul, mut han, mut latin) = (0, 0, 0, 0);
    for c in text.chars() {
        match c as u32 {
            0x3040..=0x30FF => kana += 1,
            0xAC00..=0xD7A3 => hangul += 1,
            0x4E00..=0x9FFF => han += 1,
            _ if c.is_ascii_alphabetic() => latin += 1,
            _ => {}
        }
    }
    if kana > 0 {
        "ja"
    } else if hangul > han && hangul > 0 {
        "ko"
    } else if han > 0 && han * 4 >= latin {
        "zh"
    } else {
        "en"
    }
}

/// A CSS font stack: the family, then the generic family it resembles.
pub(crate) fn css_font_stack(family: &str) -> String {
    let lower = family.to_ascii_lowercase();
    let generic = if ["mono", "courier", "consolas", "menlo", "code"]
        .iter()
        .any(|word| lower.contains(word))
    {
        "monospace"
    } else if [
        "serif", "times", "georgia", "garamond", "mincho", "明朝", "song", "batang",
    ]
    .iter()
    .any(|word| lower.contains(word))
        && !lower.contains("sans")
    {
        "serif"
    } else {
        "sans-serif"
    };
    let family = family.trim();
    if family.is_empty() || ["sans-serif", "serif", "monospace"].contains(&lower.as_str()) {
        return generic.to_owned();
    }
    let quoted = if family
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        family.to_owned()
    } else {
        format!(
            "\"{}\"",
            family.replace(['"', '\\', ';', '{', '}', '<', '>'], "")
        )
    };
    format!("{quoted}, {generic}")
}

/// Estimated width of text in CSS pixels at `size_px`.
pub(crate) fn text_width_px(text: &str, size_px: f64) -> f64 {
    text.chars().map(|c| char_width(c) * size_px).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_web_and_mail_addresses() {
        let found =
            detect_addresses("Mail sales@example.com or see www.example.com/a, https://x.org/b.");
        assert_eq!(
            found.iter().map(|f| f.2.as_str()).collect::<Vec<_>>(),
            [
                "mailto:sales@example.com",
                "https://www.example.com/a",
                "https://x.org/b"
            ]
        );
    }

    #[test]
    fn only_safe_schemes_are_links() {
        assert!(safe_href("https://example.com"));
        assert!(safe_href("mailto:a@b.c"));
        assert!(!safe_href("javascript:alert(1)"));
        assert!(!safe_href("data:text/html,x"));
        assert!(!safe_href("https://exa\u{0}mple.com"));
        assert!(!safe_href("https://"));
    }

    #[test]
    fn headings_do_not_skip_and_there_is_one_h1() {
        let heading = |level| Block::Heading {
            id: String::new(),
            level,
            inlines: Vec::new(),
            style: TextStyle::default(),
            items: Vec::new(),
            certainty: Certainty::Exact,
        };
        let mut page = WebPage {
            rows: vec![Row {
                id: "r".into(),
                columns: vec![Column {
                    id: "c".into(),
                    weight: 1.0,
                    min_width_px: 240.0,
                    blocks: vec![heading(3), heading(1), heading(1), heading(4)],
                }],
                min_width_px: None,
            }],
            ..WebPage::default()
        };
        normalize_headings(&mut page);
        let levels = page_blocks(&page)
            .map(|block| match block {
                Block::Heading { level, .. } => *level,
                _ => 0,
            })
            .collect::<Vec<_>>();
        assert_eq!(levels, [1, 2, 2, 3]);
    }

    #[test]
    fn languages_follow_the_script() {
        assert_eq!(detect_lang("新製品のご案内"), "ja");
        assert_eq!(detect_lang("新产品介绍"), "zh");
        assert_eq!(detect_lang("Product launch"), "en");
    }
}
