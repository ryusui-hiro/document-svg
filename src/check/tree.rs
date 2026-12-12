//! The elements of an SVG kept in order, so [`super::check_svg`] can look up
//! what a `<use>` draws: the shape, group, symbol or nested `<svg>` it refers
//! to, at the coordinates of that element and the use, under the transforms
//! of the use and its ancestors.

use std::collections::HashMap;

use quick_xml::Reader;
use quick_xml::events::{BytesStart, Event};

use super::{Bounds, shape_bounds};
use crate::prompt::attribute;
use crate::svg::geometry::{Point2D, Transform2D, parse_transform, parse_view_box};

/// Most elements visited while following `<use>` references in one file.
const MAX_INSTANCE_WORK: usize = 200_000;
/// Deepest chain of `<use>` followed.
const MAX_INSTANCE_DEPTH: usize = 32;

pub(super) struct Node {
    pub(super) element: BytesStart<'static>,
    pub(super) parent: Option<usize>,
    children: Vec<usize>,
}

/// Every element of a file, numbered in document order as `check_svg`
/// counts them.
pub(super) struct Tree {
    pub(super) nodes: Vec<Node>,
    ids: HashMap<String, usize>,
    /// The text of every `<style>` element.
    sheet: String,
}

/// Which elements `display: none` keeps from being drawn, by element number.
pub(super) struct Hidden {
    /// Hidden by its own `display`: a `<use>` of it draws nothing.
    pub(super) own: Vec<bool>,
    /// Hidden by its own `display` or an ancestor's.
    pub(super) effective: Vec<bool>,
}

impl Tree {
    /// Read `svg` up to the end or the first markup error.
    pub(super) fn read(svg: &str) -> Self {
        let mut reader = Reader::from_str(svg);
        let mut nodes: Vec<Node> = Vec::new();
        let mut ids = HashMap::new();
        let mut open: Vec<usize> = Vec::new();
        let mut sheet = String::new();
        let in_style = |nodes: &[Node], open: &[usize]| {
            open.last()
                .is_some_and(|&at| nodes[at].element.local_name().as_ref() == b"style")
        };
        loop {
            let (element, empty) = match reader.read_event() {
                Ok(Event::Start(element)) => (element.into_owned(), false),
                Ok(Event::Empty(element)) => (element.into_owned(), true),
                Ok(Event::End(_)) => {
                    open.pop();
                    continue;
                }
                Ok(Event::Text(text)) if in_style(&nodes, &open) => {
                    sheet.push_str(&String::from_utf8_lossy(&text));
                    continue;
                }
                Ok(Event::CData(text)) if in_style(&nodes, &open) => {
                    sheet.push_str(&String::from_utf8_lossy(&text));
                    continue;
                }
                Ok(Event::Eof) | Err(_) => break,
                Ok(_) => continue,
            };
            let index = nodes.len();
            if let Some(id) = attribute(&element, b"id") {
                // The first element with an id is the one a link reaches.
                ids.entry(id.trim().to_string()).or_insert(index);
            }
            let parent = open.last().copied();
            if let Some(parent) = parent {
                nodes[parent].children.push(index);
            }
            nodes.push(Node {
                element,
                parent,
                children: Vec::new(),
            });
            if !empty {
                open.push(index);
            }
        }
        Self { nodes, ids, sheet }
    }

    /// Which elements `display: none` hides, as far as that is decided
    /// without a full CSS cascade. Only an explicit `display` counts: an
    /// inline style, or a `display` attribute when no style sheet sets
    /// `display` (its rules come before presentation attributes). An inline
    /// style loses to an `!important` rule in a style sheet, and an element
    /// whose `display` is animated may be shown, so neither is taken as
    /// hidden.
    pub(super) fn hidden(&self) -> Hidden {
        let sheet = self.sheet.to_ascii_lowercase();
        let sheet_sets = sheet.contains("display");
        let sheet_important = sheet_sets && sheet.contains("!important");
        let mut animated = vec![false; self.nodes.len()];
        for (index, node) in self.nodes.iter().enumerate() {
            if !matches!(self.name(index), b"set" | b"animate")
                || attribute(&node.element, b"attributeName")
                    .is_none_or(|name| name.trim() != "display")
            {
                continue;
            }
            let target = match attribute(&node.element, b"href") {
                Some(href) => href
                    .trim()
                    .strip_prefix('#')
                    .and_then(|id| self.ids.get(id).copied()),
                None => node.parent,
            };
            if let Some(target) = target {
                animated[target] = true;
            }
        }
        let mut own = vec![false; self.nodes.len()];
        let mut effective = vec![false; self.nodes.len()];
        for (index, node) in self.nodes.iter().enumerate() {
            own[index] = !animated[index]
                && match inline_display(&node.element) {
                    Some((value, important)) => (important || !sheet_important) && value == "none",
                    None => {
                        !sheet_sets
                            && attribute(&node.element, b"display")
                                .is_some_and(|value| value.trim().eq_ignore_ascii_case("none"))
                    }
                };
            effective[index] = own[index] || node.parent.is_some_and(|parent| effective[parent]);
        }
        Hidden { own, effective }
    }

    pub(super) fn name(&self, index: usize) -> &[u8] {
        self.nodes[index].element.local_name().into_inner()
    }

    fn is_ancestor_or_self(&self, ancestor: usize, index: usize) -> bool {
        let mut current = Some(index);
        while let Some(at) = current {
            if at == ancestor {
                return true;
            }
            current = self.nodes[at].parent;
        }
        false
    }
}

/// What a `<use>` draws, in page units.
#[derive(Clone, Copy, Debug)]
pub(super) struct Extent {
    pub(super) bounds: Bounds,
    /// Part of it, such as text, has a size that is not known here, so the
    /// bounds may be too small.
    pub(super) partial: bool,
}

impl Extent {
    fn nothing() -> Self {
        Self {
            bounds: Bounds::empty(),
            partial: false,
        }
    }

    fn unknown() -> Self {
        Self {
            bounds: Bounds::empty(),
            partial: true,
        }
    }

    fn join(&mut self, other: Extent) {
        self.partial |= other.partial;
        if !other.bounds.is_empty() {
            self.bounds
                .add(Point2D::new(other.bounds.left, other.bounds.top));
            self.bounds
                .add(Point2D::new(other.bounds.right, other.bounds.bottom));
        }
    }
}

/// Why a `<use>` draws nothing.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Broken {
    /// The id it names is not in the file.
    Missing(String),
    /// It refers, directly or through other uses, to itself or to an
    /// element that contains it.
    Circular(String),
}

/// Follows `<use>` references through a [`Tree`].
pub(super) struct Instances<'a> {
    tree: &'a Tree,
    /// Elements whose own `display` hides them and what they contain.
    hidden: &'a [bool],
    /// The page size, for percentages and a use of a symbol with no size.
    page: (f64, f64),
    work: usize,
    /// Uses reached inside other uses that name an id not in the file.
    pub(super) nested: Vec<(usize, Broken)>,
}

impl<'a> Instances<'a> {
    pub(super) fn new(tree: &'a Tree, hidden: &'a [bool], page: (f64, f64)) -> Self {
        Self {
            tree,
            hidden,
            page,
            work: 0,
            nested: Vec::new(),
        }
    }

    /// What the `<use>` at `index` draws. `transform` is the use's own
    /// transform under its ancestors'.
    pub(super) fn of_use(
        &mut self,
        index: usize,
        transform: Transform2D,
    ) -> Result<Extent, Broken> {
        self.follow(index, transform, &mut Vec::new())
    }

    fn follow(
        &mut self,
        index: usize,
        transform: Transform2D,
        path: &mut Vec<usize>,
    ) -> Result<Extent, Broken> {
        let element = &self.tree.nodes[index].element;
        let Some(href) = attribute(element, b"href") else {
            return Ok(Extent::nothing());
        };
        let href = href.trim().to_string();
        let Some(id) = href.strip_prefix('#') else {
            // Another file: reported as an external reference and not
            // fetched, so where it draws is not known.
            return Ok(Extent::unknown());
        };
        let Some(&target) = self.tree.ids.get(id) else {
            return Err(Broken::Missing(href));
        };
        if path.contains(&index) || self.tree.is_ancestor_or_self(target, index) {
            return Err(Broken::Circular(href));
        }
        if path.len() >= MAX_INSTANCE_DEPTH {
            return Ok(Extent::unknown());
        }
        let x = length(element, b"x", self.page.0).unwrap_or(0.0);
        let y = length(element, b"y", self.page.1).unwrap_or(0.0);
        let size = (
            length(element, b"width", self.page.0),
            length(element, b"height", self.page.1),
        );
        let placed = transform.multiply(&Transform2D::translate(x, y));
        path.push(index);
        let drawn = self.draw(target, placed, Some(size), path);
        path.pop();
        drawn
    }

    /// What the element at `index` draws under `parent`, the transform of
    /// what holds it. `size` is the width and height of the use that refers
    /// to it directly, when it does.
    fn draw(
        &mut self,
        index: usize,
        parent: Transform2D,
        size: Option<(Option<f64>, Option<f64>)>,
        path: &mut Vec<usize>,
    ) -> Result<Extent, Broken> {
        self.work += 1;
        if self.work > MAX_INSTANCE_WORK {
            return Ok(Extent::unknown());
        }
        if self.hidden.get(index).copied().unwrap_or(false) {
            return Ok(Extent::nothing());
        }
        let tree = self.tree;
        let element = &tree.nodes[index].element;
        let transform = attribute(element, b"transform")
            .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
        match tree.name(index) {
            b"g" | b"a" | b"switch" => {
                let mut extent = Extent::nothing();
                for &child in &tree.nodes[index].children {
                    extent.join(self.draw(child, transform, None, path)?);
                }
                Ok(extent)
            }
            b"use" => match self.follow(index, transform, path) {
                Err(Broken::Missing(href)) => {
                    self.nested.push((index, Broken::Missing(href)));
                    Ok(Extent::nothing())
                }
                other => other,
            },
            // A symbol is drawn only where a use refers to it.
            b"symbol" if size.is_some() => self.viewport(index, parent, size, path),
            b"svg" => self.viewport(index, transform, size, path),
            b"text" | b"foreignObject" => Ok(Extent::unknown()),
            name => Ok(Extent {
                bounds: shape_bounds(name, element, transform).unwrap_or_else(Bounds::empty),
                partial: false,
            }),
        }
    }

    /// A symbol or nested `<svg>`: its content fitted from its view box into
    /// its viewport, and clipped to it unless its overflow is visible.
    fn viewport(
        &mut self,
        index: usize,
        transform: Transform2D,
        size: Option<(Option<f64>, Option<f64>)>,
        path: &mut Vec<usize>,
    ) -> Result<Extent, Broken> {
        let tree = self.tree;
        let element = &tree.nodes[index].element;
        let (use_width, use_height) = size.unwrap_or((None, None));
        let x = length(element, b"x", self.page.0).unwrap_or(0.0);
        let y = length(element, b"y", self.page.1).unwrap_or(0.0);
        let width = use_width
            .or_else(|| length(element, b"width", self.page.0))
            .unwrap_or(self.page.0);
        let height = use_height
            .or_else(|| length(element, b"height", self.page.1))
            .unwrap_or(self.page.1);
        if width <= 0.0 || height <= 0.0 {
            return Ok(Extent::nothing());
        }
        let inner = match attribute(element, b"viewBox")
            .as_deref()
            .and_then(parse_view_box)
        {
            Some(view_box) => fit(
                view_box,
                [x, y, width, height],
                attribute(element, b"preserveAspectRatio").as_deref(),
            ),
            None => Transform2D::translate(x, y),
        };
        // Content is measured in the viewport's own frame, so the clip is a
        // plain box, and then carried to the page.
        let mut content = Extent::nothing();
        for &child in &tree.nodes[index].children {
            content.join(self.draw(child, inner, None, path)?);
        }
        if !overflows(element) && !content.bounds.is_empty() {
            content.bounds = content.bounds.intersection(&Bounds {
                left: x,
                top: y,
                right: x + width,
                bottom: y + height,
            });
        }
        if content.bounds.is_empty() {
            content.bounds = Bounds::empty();
            return Ok(content);
        }
        let mut bounds = Bounds::empty();
        let b = content.bounds;
        for (px, py) in [
            (b.left, b.top),
            (b.right, b.top),
            (b.left, b.bottom),
            (b.right, b.bottom),
        ] {
            bounds.add(transform.apply(Point2D::new(px, py)));
        }
        Ok(Extent {
            bounds,
            partial: content.partial,
        })
    }
}

/// A length attribute in user units, a percentage taken of `full`. `None`
/// when it is absent or not a length.
fn length(element: &BytesStart<'_>, name: &[u8], full: f64) -> Option<f64> {
    let value = attribute(element, name)?;
    let value = value.trim();
    if let Some(percent) = value.strip_suffix('%') {
        return percent
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|p| p.is_finite())
            .map(|p| p / 100.0 * full);
    }
    value
        .trim_end_matches(|c: char| c.is_ascii_alphabetic())
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

/// The last `display` in an element's `style`, lower case, and whether it is
/// `!important`.
fn inline_display(element: &BytesStart<'_>) -> Option<(String, bool)> {
    let style = attribute(element, b"style")?;
    style.split(';').rev().find_map(|declaration| {
        let (property, value) = declaration.split_once(':')?;
        if !property.trim().eq_ignore_ascii_case("display") {
            return None;
        }
        let value = value.trim().to_ascii_lowercase();
        let (value, important) = match value.strip_suffix("!important") {
            Some(value) => (value.trim().to_string(), true),
            None => (value, false),
        };
        Some((value, important))
    })
}

/// The content of a symbol or `<svg>` shows outside its viewport only when
/// its `overflow` is `visible` or `auto`.
fn overflows(element: &BytesStart<'_>) -> bool {
    let inline = attribute(element, b"style").and_then(|style| {
        style.split(';').rev().find_map(|declaration| {
            let (property, value) = declaration.split_once(':')?;
            (property.trim().eq_ignore_ascii_case("overflow")).then(|| value.trim().to_string())
        })
    });
    inline
        .or_else(|| attribute(element, b"overflow"))
        .is_some_and(|value| {
            let value = value
                .trim_end_matches("!important")
                .trim()
                .to_ascii_lowercase();
            value == "visible" || value == "auto"
        })
}

/// The transform that fits `view_box` into `viewport` as
/// `preserveAspectRatio` says (by default centred, whole).
fn fit(view_box: [f64; 4], viewport: [f64; 4], aspect: Option<&str>) -> Transform2D {
    let [bx, by, bw, bh] = view_box;
    let [vx, vy, vw, vh] = viewport;
    let mut words = aspect.unwrap_or("").split_whitespace();
    let mut align = words.next().unwrap_or("xMidYMid");
    if align == "defer" {
        align = words.next().unwrap_or("xMidYMid");
    }
    let slice = words.next() == Some("slice");
    let (sx, sy) = (vw / bw, vh / bh);
    if align == "none" {
        return Transform2D::translate(vx, vy)
            .multiply(&Transform2D::scale(sx, sy))
            .multiply(&Transform2D::translate(-bx, -by));
    }
    let scale = if slice { sx.max(sy) } else { sx.min(sy) };
    let place = |key: &str, room: f64| {
        if align.contains(&format!("{key}Mid")) {
            room / 2.0
        } else if align.contains(&format!("{key}Max")) {
            room
        } else {
            0.0
        }
    };
    let dx = place("x", vw - bw * scale);
    let dy = place("Y", vh - bh * scale);
    Transform2D::translate(vx + dx, vy + dy)
        .multiply(&Transform2D::scale(scale, scale))
        .multiply(&Transform2D::translate(-bx, -by))
}
