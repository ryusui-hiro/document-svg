//! draw.io's flowchart library (`shape=mxgraph.flowchart.*`).
//!
//! These shapes are stencils in draw.io: outlines drawn in a unit box and
//! stretched to the cell, so each is written here as fractions of its box, as
//! draw.io itself draws them. Most are not the core shapes their names suggest:
//! `terminator` is a stadium rather than an ellipse, `process` has no side bars,
//! `manual_operation` narrows downward and `or` crosses its circle diagonally.
//!
//! Each part is filled or only stroked. A path is `M`, `L`, `C` and `Z` on unit
//! coordinates; `R x y w h r` is a rounded rectangle whose corner radius is a
//! fraction of the box's shorter side; `E cx cy rx ry` is an ellipse.

use super::*;

/// The flowchart shapes draw.io draws differently from the core shape their
/// name matches, in the order draw.io paints their parts.
const FLOWCHART: &[(&str, &[(bool, &str)])] = &[
    (
        "mxgraph.flowchart.annotation_1",
        &[(false, "M 1 0 L 0 0 L 0 1 L 1 1")],
    ),
    (
        "mxgraph.flowchart.annotation_2",
        &[
            (false, "M 1 0 L 0.5 0 L 0.5 1 L 1 1"),
            (false, "M 0 0.5 L 0.5 0.5"),
        ],
    ),
    (
        "mxgraph.flowchart.card",
        &[(
            true,
            "M 0.19388 0 L 0.94898 0 C 0.96251 0 0.97549 0.00878 0.98506 0.02441 C 0.99462 0.04004 1 0.06123 1 0.08333 L 1 0.91667 C 1 0.93877 0.99462 0.95996 0.98506 0.97559 C 0.97549 0.99122 0.96251 1 0.94898 1 L 0.05102 1 C 0.03749 1 0.02451 0.99122 0.01494 0.97559 C 0.00538 0.95996 0 0.93877 0 0.91667 L 0 0.33333 L 0.19388 0 Z",
        )],
    ),
    (
        "mxgraph.flowchart.collate",
        &[(
            true,
            "M 0.95445 0 C 0.97313 0.00023 0.98785 0.00637 0.994 0.0165 C 1.00015 0.02662 0.99696 0.03948 0.98544 0.05102 L 0.01456 0.94898 C 0.00304 0.96052 -0.00015 0.97338 0.006 0.9835 C 0.01215 0.99363 0.02687 0.99977 0.04555 1 L 0.95445 1 C 0.97313 0.99977 0.98785 0.99363 0.994 0.9835 C 1.00015 0.97338 0.99696 0.96052 0.98544 0.94898 L 0.01456 0.05102 C 0.00304 0.03948 -0.00015 0.02662 0.006 0.0165 C 0.01215 0.00637 0.02687 0.00023 0.04555 0 L 0.95445 0 Z",
        )],
    ),
    (
        "mxgraph.flowchart.data",
        &[(
            true,
            "M 0.19611 0.08499 C 0.20779 0.03166 0.22672 0.00062 0.24673 0.00199 L 0.94533 0.00199 C 0.96126 0.00133 0.97651 0.01055 0.98647 0.02688 C 0.99643 0.04321 0.99994 0.06474 0.99595 0.08499 L 0.80358 0.91501 C 0.79191 0.96834 0.77298 0.99938 0.75296 0.99801 L 0.04424 0.99801 C 0.03012 0.99492 0.01766 0.98412 0.00994 0.96831 C 0.00222 0.95249 -0.00003 0.93312 0.00375 0.91501 Z",
        )],
    ),
    (
        "mxgraph.flowchart.delay",
        &[(
            true,
            "M 0 0.08333 C 0 0.03731 0.02278 0 0.05089 0 L 0.80407 0 C 0.92347 0.0896 1.00002 0.28493 1.00002 0.5 C 1.00002 0.71507 0.92347 0.9104 0.80407 1 L 0.05089 1 C 0.02278 1 0 0.96269 0 0.91667 L 0 0.08333 Z",
        )],
    ),
    (
        "mxgraph.flowchart.direct_data",
        &[
            (
                true,
                "M 0.09184 0 L 0.90816 0 C 0.94097 0 0.97129 0.0953 0.9877 0.25 C 1.0041 0.4047 1.0041 0.5953 0.9877 0.75 C 0.97129 0.9047 0.94097 1 0.90816 1 L 0.09184 1 C 0.05903 1 0.02871 0.9047 0.0123 0.75 C -0.0041 0.5953 -0.0041 0.4047 0.0123 0.25 C 0.02871 0.0953 0.05903 0 0.09184 0 Z",
            ),
            (
                false,
                "M 0.90816 0 C 0.87535 0 0.84504 0.0953 0.82863 0.25 C 0.81223 0.4047 0.81223 0.5953 0.82863 0.75 C 0.84504 0.9047 0.87535 1 0.90816 1",
            ),
        ],
    ),
    (
        "mxgraph.flowchart.display",
        &[(
            true,
            "M 0 0.5 C 0.08258 0.24807 0.22706 0.06608 0.39695 0 L 0.80407 0 C 0.92347 0.0896 1.00002 0.28493 1.00002 0.5 C 1.00002 0.71507 0.92347 0.9104 0.80407 1 L 0.39695 1 C 0.22706 0.93392 0.08258 0.75193 0 0.5 Z",
        )],
    ),
    (
        "mxgraph.flowchart.document",
        &[(
            true,
            "M 0 0.0821 C 0 0.06033 0.00538 0.03944 0.01494 0.02405 C 0.02451 0.00865 0.03749 0 0.05102 0 L 0.94898 0 C 0.96251 0 0.97549 0.00865 0.98506 0.02405 C 0.99462 0.03944 1 0.06033 1 0.0821 L 1 0.90312 C 0.83878 0.80618 0.66122 0.80618 0.5 0.90312 C 0.33878 1.00006 0.16122 1.00006 0 0.90312 Z",
        )],
    ),
    (
        "mxgraph.flowchart.extract_or_measurement",
        &[(
            true,
            "M 0.03684 1 L 0.96306 1 C 0.97538 0.99912 0.98661 0.98865 0.99296 0.97213 C 0.9993 0.95561 0.99993 0.93522 0.99463 0.91782 L 0.521 0.01381 C 0.50835 0.00005 0.49155 0.00005 0.4789 0.01381 L 0.00526 0.91782 C -0.00004 0.93522 0.00059 0.95561 0.00694 0.97213 C 0.01329 0.98865 0.02451 0.99912 0.03684 1 Z",
        )],
    ),
    (
        "mxgraph.flowchart.internal_storage",
        &[
            (true, "R 0 0 1 1 0.07143"),
            (false, "M 0 0.21429 L 1 0.21429"),
            (false, "M 0.21429 0 L 0.21429 1"),
        ],
    ),
    (
        "mxgraph.flowchart.loop_limit",
        &[(
            true,
            "M 0.19388 0 L 0.80612 0 L 1 0.33333 L 1 0.91667 C 1 0.93877 0.99462 0.95996 0.98506 0.97559 C 0.97549 0.99122 0.96251 1 0.94898 1 L 0.05102 1 C 0.03749 1 0.02451 0.99122 0.01494 0.97559 C 0.00538 0.95996 0 0.93877 0 0.91667 L 0 0.33333 L 0.19388 0 Z",
        )],
    ),
    (
        "mxgraph.flowchart.manual_input",
        &[(
            true,
            "M 0 0.47883 C 0.00045 0.44176 0.01583 0.40963 0.03774 0.4 L 0.93524 0.00283 C 0.95056 -0.00391 0.96693 0.00139 0.97952 0.01717 C 0.99212 0.03294 0.9995 0.0574 0.99949 0.08333 L 0.99949 0.91667 C 0.99999 0.9569 0.98282 0.99196 0.95869 1 L 0.05099 1 C 0.02283 1 0 0.96269 0 0.91667 L 0 0.47883 Z",
        )],
    ),
    (
        "mxgraph.flowchart.manual_operation",
        &[(
            true,
            "M 0.00395 0.08394 C -0.00005 0.06363 0.00347 0.04202 0.01342 0.02564 C 0.02338 0.00925 0.03863 0 0.05456 0.00067 L 0.94534 0.00067 C 0.96127 0 0.97652 0.00925 0.98647 0.02564 C 0.99643 0.04202 0.99994 0.06363 0.99595 0.08394 L 0.80362 0.91672 C 0.79821 0.95847 0.77839 0.99109 0.75301 1 L 0.24689 1 C 0.22151 0.99109 0.20169 0.95847 0.19627 0.91672 L 0.00395 0.08394 Z",
        )],
    ),
    (
        "mxgraph.flowchart.merge_or_storage",
        &[(
            true,
            "M 0.03684 0 L 0.96306 0 C 0.97538 0.00088 0.98661 0.01135 0.99296 0.02787 C 0.9993 0.04439 0.99993 0.06478 0.99463 0.08218 L 0.521 0.98619 C 0.50835 0.99995 0.49155 0.99995 0.4789 0.98619 L 0.00526 0.08218 C -0.00004 0.06478 0.00059 0.04439 0.00694 0.02787 C 0.01329 0.01135 0.02451 0.00088 0.03684 0 Z",
        )],
    ),
    (
        "mxgraph.flowchart.multi-document",
        &[
            (
                true,
                "M 0.11364 0.08295 C 0.11364 0.03714 0.13907 0 0.17045 0 L 0.94318 0 C 0.97456 0 1 0.03714 1 0.08295 L 1 0.74652 C 0.85836 0.65894 0.69846 0.65894 0.55682 0.74652 C 0.41518 0.83409 0.25527 0.83409 0.11364 0.74652 Z",
            ),
            (
                true,
                "M 0.05682 0.16589 C 0.05682 0.14389 0.0628 0.1228 0.07346 0.10724 C 0.08412 0.09169 0.09857 0.08295 0.11364 0.08295 L 0.88636 0.08295 C 0.90143 0.08295 0.91588 0.09169 0.92654 0.10724 C 0.9372 0.1228 0.94318 0.14389 0.94318 0.16589 L 0.94318 0.82946 C 0.80154 0.74189 0.64164 0.74189 0.5 0.82946 C 0.35836 0.91704 0.19846 0.91704 0.05682 0.82946 Z",
            ),
            (
                true,
                "M 0 0.24884 C 0 0.20303 0.02544 0.16589 0.05682 0.16589 L 0.82955 0.16589 C 0.86093 0.16589 0.88636 0.20303 0.88636 0.24884 L 0.88636 0.91241 C 0.74473 0.82483 0.58482 0.82483 0.44318 0.91241 C 0.30154 0.99998 0.14164 0.99998 0 0.91241 Z",
            ),
        ],
    ),
    (
        "mxgraph.flowchart.off-page_reference",
        &[(true, "M 0 0 L 1 0 L 1 0.5 L 0.5 1 L 0 0.5 Z")],
    ),
    (
        "mxgraph.flowchart.or",
        &[
            (true, "E 0.5 0.5 0.5 0.5"),
            (false, "M 0.14286 0.85714 L 0.85714 0.14286"),
            (false, "M 0.14286 0.14286 L 0.85714 0.85714"),
        ],
    ),
    (
        "mxgraph.flowchart.paper_tape",
        &[(
            true,
            "M 0 0.09545 C 0.16122 0.19096 0.33878 0.19096 0.5 0.09545 C 0.66122 -0.00005 0.83878 -0.00005 1 0.09545 L 1 0.90438 C 0.83878 0.80888 0.66122 0.80888 0.5 0.90438 C 0.33878 0.99989 0.16122 0.99989 0 0.90438 L 0 0.09545 Z",
        )],
    ),
    (
        "mxgraph.flowchart.preparation",
        &[(
            true,
            "M 0.21172 0.08333 C 0.24059 0.03108 0.28169 0.00085 0.32499 0 L 0.67511 0 C 0.71842 0.00085 0.75951 0.03108 0.78838 0.08333 L 0.99434 0.46667 C 1.00007 0.48792 1.00007 0.51208 0.99434 0.53333 L 0.78838 0.91667 C 0.75951 0.96892 0.71842 0.99915 0.67511 1 L 0.32499 1 C 0.28169 0.99915 0.24059 0.96892 0.21172 0.91667 L 0.00577 0.53333 C 0.00004 0.51208 0.00004 0.48792 0.00577 0.46667 L 0.21172 0.08333 Z",
        )],
    ),
    (
        "mxgraph.flowchart.predefined_process",
        &[
            (true, "R 0 0 1 1 0.06718"),
            (false, "M 0.14286 0 L 0.14286 1"),
            (false, "M 0.85714 0 L 0.85714 1"),
        ],
    ),
    ("mxgraph.flowchart.process", &[(true, "R 0 0 1 1 0.06")]),
    (
        "mxgraph.flowchart.sequential_data",
        &[(true, "E 0.5 0.5 0.5 0.5"), (false, "M 0.5 1 L 1 1")],
    ),
    (
        "mxgraph.flowchart.sort",
        &[
            (
                true,
                "M 0.52041 0.0102 L 0.9898 0.47959 C 0.99622 0.48441 1 0.49197 1 0.5 C 1 0.50803 0.99622 0.51559 0.9898 0.52041 L 0.52041 0.9898 C 0.51559 0.99622 0.50803 1 0.5 1 C 0.49197 1 0.48441 0.99622 0.47959 0.9898 L 0.0102 0.52041 C 0.00378 0.51559 0 0.50803 0 0.5 C 0 0.49197 0.00378 0.48441 0.0102 0.47959 L 0.47959 0.0102 C 0.48441 0.00378 0.49197 0 0.5 0 C 0.50803 0 0.51559 0.00378 0.52041 0.0102 Z",
            ),
            (false, "M 0 0.5 L 1 0.5"),
        ],
    ),
    (
        "mxgraph.flowchart.stored_data",
        &[(
            true,
            "M 0.10362 0 L 0.99472 0 C 0.99999 0.00949 0.99999 0.02384 0.99472 0.03333 C 0.9547 0.10761 0.9283 0.29312 0.9283 0.5 C 0.9283 0.70688 0.9547 0.89239 0.99472 0.96667 C 0.99999 0.97616 0.99999 0.99051 0.99472 1 L 0.10362 1 C 0.04639 1 0 0.77614 0 0.5 C 0 0.22386 0.04639 0 0.10362 0 Z",
        )],
    ),
    (
        "mxgraph.flowchart.summing_function",
        &[
            (true, "E 0.5 0.5 0.5 0.5"),
            (false, "M 0 0.5 L 1 0.5"),
            (false, "M 0.5 0 L 0.5 1"),
        ],
    ),
    (
        "mxgraph.flowchart.terminator",
        &[(
            true,
            "M 0.30612 0 L 0.69388 0 C 0.86294 0 1 0.22386 1 0.5 C 1 0.77614 0.86294 1 0.69388 1 L 0.30612 1 C 0.13706 1 0 0.77614 0 0.5 C 0 0.22386 0.13706 0 0.30612 0 Z",
        )],
    ),
];

/// The name `canonical_shape` resolves a flowchart library shape to, when
/// this module draws it.
pub(super) fn flowchart_shape(name: &str) -> Option<&'static str> {
    FLOWCHART
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(known, _)| *known)
}

/// A flowchart library shape's geometry in `rect`. Filled parts before the
/// last one are sheets behind it, drawn first; stroked-only parts go on top.
pub(super) fn flowchart_paths(name: &str, rect: Rect) -> Option<Paths> {
    let (_, parts) = FLOWCHART.iter().find(|(known, _)| *known == name)?;
    let mut filled: Vec<String> = Vec::new();
    let mut stroked = Vec::new();
    for (fill, part) in parts.iter() {
        let d = unit_path(part, rect);
        if *fill {
            filled.push(d);
        } else {
            stroked.push(d);
        }
    }
    let outline = filled.pop().unwrap_or_default();
    let mut paths = Paths::with(outline, stroked);
    paths.underlays = filled;
    Some(paths)
}

/// A part's path, with its unit coordinates stretched over `rect`.
fn unit_path(part: &str, rect: Rect) -> String {
    let at = |fx: f64, fy: f64| (rect.x + fx * rect.width, rect.y + fy * rect.height);
    let numbers = |tokens: &[&str]| -> Vec<f64> {
        tokens
            .iter()
            .map(|token| token.parse().unwrap_or(0.0))
            .collect()
    };
    let tokens: Vec<&str> = part.split_whitespace().collect();
    match tokens.first() {
        Some(&"R") => {
            let v = numbers(&tokens[1..]);
            let (x, y) = at(v[0], v[1]);
            let box_rect = Rect {
                x,
                y,
                width: v[2] * rect.width,
                height: v[3] * rect.height,
            };
            rounded_rect_path(box_rect, v[4] * rect.width.min(rect.height))
        }
        Some(&"E") => {
            let v = numbers(&tokens[1..]);
            let (cx, cy) = at(v[0], v[1]);
            let (rx, ry) = (v[2] * rect.width, v[3] * rect.height);
            ellipse_path(Rect {
                x: cx - rx,
                y: cy - ry,
                width: rx * 2.0,
                height: ry * 2.0,
            })
        }
        _ => {
            let mut out = Vec::with_capacity(tokens.len());
            let mut pending: Option<f64> = None;
            for token in tokens {
                match token.parse::<f64>() {
                    Ok(value) => match pending.take() {
                        None => pending = Some(value),
                        Some(fx) => {
                            let (x, y) = at(fx, value);
                            out.push(format!("{} {}", n(x), n(y)));
                        }
                    },
                    Err(_) => out.push(token.to_owned()),
                }
            }
            out.join(" ")
        }
    }
}
