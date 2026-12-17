//! The outline of an SVG: the elements that have an id, nested as in the
//! file, each with the box on the page around what it draws, so a person
//! or a model can name a part and see where it is.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use super::{Bounds, number, shape_bounds};
use crate::prompt::attribute;
use crate::svg::geometry::{Point2D, Transform2D, parse_transform};

/// One element of an [`outline`]: a part a person or a model can name.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OutlineItem {
    /// How many listed elements it is inside.
    pub depth: usize,
    pub element: String,
    pub id: String,
    /// Left, top, right and bottom on the page, around every shape inside,
    /// transforms applied. `None` when it holds no shape, such as text alone.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<[f64; 4]>,
    /// Shapes and `<text>` elements inside it, itself included.
    pub shapes: usize,
    pub texts: usize,
}

/// Most elements an [`outline`] lists.
pub const MAX_OUTLINE_ITEMS: usize = 400;

/// The parts of an SVG that have an id, nested as they are in the file, each
/// with the box on the page around what it draws. Groups named by part, as
/// Qwen-SVG writes them and docsvg's converters write shapes, make this a map
/// a model can edit by: "move `kite-tail` left" names one element and says
/// where it is, for a fraction of the SVG's tokens. Definitions, styles,
/// scripts, animation and audio elements are left out. The second value says
/// whether the list stopped at [`MAX_OUTLINE_ITEMS`].
pub fn outline(svg: &str) -> (Vec<OutlineItem>, bool) {
    let mut reader = Reader::from_str(svg);
    let mut items: Vec<OutlineItem> = Vec::new();
    // For each open element: its transform, whether it is listed, and
    // whether it starts a part that is not drawn.
    let mut stack: Vec<(Transform2D, Option<usize>, bool)> = Vec::new();
    let mut skip = 0usize;
    let mut truncated = false;
    let mut root_seen = false;
    loop {
        let (element, empty) = match reader.read_event() {
            Ok(Event::Start(element)) => (element, false),
            Ok(Event::Empty(element)) => (element, true),
            Ok(Event::End(_)) => {
                if let Some((_, _, skipped)) = stack.pop()
                    && skipped
                {
                    skip = skip.saturating_sub(1);
                }
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => continue,
        };
        let name = element.local_name().as_ref().to_vec();
        let parent = stack
            .last()
            .map(|(transform, _, _)| *transform)
            .unwrap_or_default();
        let transform = attribute(&element, b"transform")
            .map_or(parent, |value| parent.multiply(&parse_transform(&value)));
        let hidden = skip > 0
            || matches!(
                name.as_slice(),
                b"defs"
                    | b"clipPath"
                    | b"mask"
                    | b"pattern"
                    | b"marker"
                    | b"symbol"
                    | b"metadata"
                    | b"style"
                    | b"script"
                    | b"title"
                    | b"desc"
                    | b"animate"
                    | b"animateTransform"
                    | b"animateMotion"
                    | b"set"
                    | b"cosine"
                    | b"band"
                    | b"linearGradient"
                    | b"radialGradient"
                    | b"filter"
            );
        let starts_skip = hidden && skip == 0;
        let mut listed = None;
        if !hidden && root_seen {
            if let Some(id) = attribute(&element, b"id").filter(|id| !id.trim().is_empty()) {
                if items.len() < MAX_OUTLINE_ITEMS {
                    let depth = stack.iter().filter(|(_, index, _)| index.is_some()).count();
                    items.push(OutlineItem {
                        depth,
                        element: String::from_utf8_lossy(&name).into_owned(),
                        id: id.trim().to_string(),
                        bounds: None,
                        shapes: 0,
                        texts: 0,
                    });
                    listed = Some(items.len() - 1);
                } else {
                    truncated = true;
                }
            }
            let is_text = name == b"text";
            // Text is placed by the point it starts from: the box holds that
            // point, which is enough to find it on the page.
            let bounds = if is_text {
                let mut point = Bounds::empty();
                point.add(
                    transform.apply(Point2D::new(number(&element, b"x"), number(&element, b"y"))),
                );
                Some(point)
            } else {
                shape_bounds(&name, &element, transform)
            }
            .filter(|b| !b.is_empty());
            let owners: Vec<usize> = stack
                .iter()
                .filter_map(|(_, index, _)| *index)
                .chain(listed)
                .collect();
            for owner in owners {
                let item = &mut items[owner];
                if is_text {
                    item.texts += 1;
                }
                if let Some(bounds) = bounds {
                    if !is_text {
                        item.shapes += 1;
                    }
                    let [left, top, right, bottom] = item.bounds.unwrap_or([
                        f64::INFINITY,
                        f64::INFINITY,
                        f64::NEG_INFINITY,
                        f64::NEG_INFINITY,
                    ]);
                    item.bounds = Some([
                        left.min(bounds.left),
                        top.min(bounds.top),
                        right.max(bounds.right),
                        bottom.max(bounds.bottom),
                    ]);
                }
            }
        }
        root_seen = true;
        if !empty {
            if starts_skip {
                skip += 1;
            }
            stack.push((transform, listed, starts_skip));
        }
    }
    (items, truncated)
}
