//! The part of a preset shape that holds its text (`<a:rect>` in ECMA-376's
//! preset definitions): inside the corners of a rounded rectangle, inside
//! the shaft of an arrow, below the lid of a can.

use std::collections::HashSet;

use super::geometry::custom_geometry_value;
use super::presets::{preset_guides, resolved_guides};
use super::{EMU_PER_POINT, Shape};

const ELLIPSE: &str = "dx=cos wd2 2700000;dy=sin hd2 2700000;il=+- hc 0 dx;it=+- vc 0 dy;\
     ir=+- hc dx 0;ib=+- vc dy 0";
const QUARTERS: &str = "il=*/ w 1 4;it=*/ h 1 4;ir=*/ w 3 4;ib=*/ h 3 4";
const FIFTHS: &str = "il=*/ w 1 5;it=*/ h 1 5;ir=*/ w 4 5;ib=*/ h 4 5";
const SIXTHS: &str = "il=*/ w 1 6;ir=*/ w 5 6";
/// Inside round corners of radius `x1`.
const ROUND: &str = "il=*/ x1 29289 100000;ir=+- r 0 il;ib=+- b 0 il";
const INSET: &str = "adj=val 12500;a=pin 0 adj 50000;il=*/ ss a 100000;ir=+- r 0 il;ib=+- b 0 il";
const CLOUD: &str = "il=*/ w 2977 21600;it=*/ h 3262 21600;ir=*/ w 17087 21600;ib=*/ h 17337 21600";

/// Preset names, the guides that `rect` needs beside those of the outline,
/// and `rect`: left, top, right and bottom.
const RECTANGLES: &[(&[&str], &[&str], &str)] = &[
    (
        &["roundRect"],
        &["adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000", ROUND],
        "il il ir ib",
    ),
    (
        &["flowChartAlternateProcess"],
        &["x1=*/ ss 1 6", ROUND],
        "il il ir ib",
    ),
    (
        &["wedgeRoundRectCallout"],
        &["adj3=val 16667;x1=*/ ss adj3 100000", ROUND],
        "il il ir ib",
    ),
    (
        &["bracketPair"],
        &["adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000", ROUND],
        "il il ir ib",
    ),
    (
        &["bracePair"],
        &[
            "adj=val 8333;a=pin 0 adj 25000;x1=*/ ss a 100000;d=*/ x1 29289 100000;il=+- x1 d 0;\
           ir=+- r 0 il;ib=+- b 0 il",
        ],
        "il il ir ib",
    ),
    (
        &["round1Rect"],
        &["adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000;d=*/ x1 29289 100000;ir=+- r 0 d"],
        "l t ir b",
    ),
    (
        &["round2SameRect"],
        &[
            "adj1=val 16667;adj2=val 0;a1=pin 0 adj1 50000;a2=pin 0 adj2 50000;\
           d1=*/ ss a1 100000;d2=*/ ss a2 100000;it=*/ d1 29289 100000;e=*/ d2 29289 100000;\
           il=max it e;ir=+- r 0 il;ib=+- b 0 e",
        ],
        "il it ir ib",
    ),
    (
        &["round2DiagRect"],
        &[
            "adj1=val 16667;adj2=val 0;a=max adj1 adj2;x1=*/ ss a 100000",
            ROUND,
        ],
        "il il ir ib",
    ),
    (
        &["plaque"],
        &[
            "adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000;il=*/ x1 70711 100000;\
           ir=+- r 0 il;ib=+- b 0 il",
        ],
        "il il ir ib",
    ),
    (
        &["snip1Rect"],
        &["d=*/ ss a 100000;it=*/ d 1 2;ir=+- r 0 it"],
        "l it ir b",
    ),
    (
        &["snip2SameRect"],
        &[
            "adj1=val 16667;adj2=val 0;a1=pin 0 adj1 50000;a2=pin 0 adj2 50000;\
           it=*/ ss a1 200000;e=*/ ss a2 200000;il=max it e;ir=+- r 0 il;ib=+- b 0 e",
        ],
        "il it ir ib",
    ),
    (
        &[
            "ellipse",
            "flowChartConnector",
            "flowChartOr",
            "flowChartSummingJunction",
            "donut",
            "smileyFace",
            "wedgeEllipseCallout",
            "blockArc",
            "noSmoking",
        ],
        &[ELLIPSE],
        "il it ir ib",
    ),
    (
        &[
            "diamond",
            "flowChartDecision",
            "flowChartCollate",
            "flowChartSort",
        ],
        &[QUARTERS],
        "il it ir ib",
    ),
    (
        &["triangle"],
        &["x1=*/ w a 200000;x3=+- x1 wd2 0"],
        "x1 vc x3 b",
    ),
    (
        &["rtTriangle"],
        &["il=*/ w 1 12;it=*/ h 7 12;ir=*/ w 7 12;ib=*/ h 11 12"],
        "il it ir ib",
    ),
    (
        &["parallelogram"],
        &["q1=*/ 5 a m;q2=+/ 1 q1 12;il=*/ q2 w 1;it=*/ q2 h 1;ir=+- r 0 il;ib=+- b 0 it"],
        "il it ir ib",
    ),
    (
        &["trapezoid"],
        &["w3=*/ w 1 3;h3=*/ h 1 3;il=*/ w3 a m;it=*/ h3 a m;ir=+- r 0 il"],
        "il it ir b",
    ),
    (
        &["hexagon"],
        &[
            "q1=*/ m -1 2;q2=+- a q1 0;q3=?: q2 4 2;q4=?: q2 3 2;q5=?: q2 q1 0;q6=+/ a q5 q1;\
           q7=*/ q6 q4 -1;q8=+- q3 q7 0;il=*/ w q8 24;it=*/ h q8 24;ir=+- r 0 il;ib=+- b 0 it",
        ],
        "il it ir ib",
    ),
    (
        &["octagon"],
        &["adj=val 29289;a=pin 0 adj 50000;il=*/ ss a 200000;ir=+- r 0 il;ib=+- b 0 il"],
        "il il ir ib",
    ),
    (&["homePlate"], &["ir=+/ x1 r 2"], "l t ir b"),
    (
        &["chevron"],
        &["dx=+- x2 0 x1;il=?: dx x1 l;ir=?: dx x2 r"],
        "il t ir b",
    ),
    (
        &["rightArrow"],
        &["e=*/ y1 dx hd2;ir=+- x1 e 0"],
        "l y1 ir y2",
    ),
    (
        &["notchedRightArrow"],
        &["e=*/ y1 dx hd2;ir=+- x2 e 0"],
        "x1 y1 ir y2",
    ),
    (
        &["leftArrow"],
        &["e=*/ y1 x1 hd2;il=+- x1 0 e"],
        "il y1 r y2",
    ),
    (
        &["downArrow"],
        &["e=*/ x1 dy wd2;ib=+- y1 e 0"],
        "x1 t x2 ib",
    ),
    (&["upArrow"], &["e=*/ x1 y1 wd2;it=+- y1 0 e"], "x1 it x2 b"),
    (
        &["leftRightArrow"],
        &[
            "adj1=val 50000;adj2=val 50000;m=*/ 50000 w ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
           x2=*/ ss a2 100000;dy=*/ h a1 200000;y1=+- vc 0 dy;y2=+- vc dy 0;e=*/ y1 x2 hd2;\
           il=+- x2 0 e;ir=+- r 0 il",
        ],
        "il y1 ir y2",
    ),
    (
        &["upDownArrow"],
        &[
            "adj1=val 50000;adj2=val 50000;m=*/ 50000 h ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
           y2=*/ ss a2 100000;dx=*/ w a1 200000;x1=+- hc 0 dx;x2=+- hc dx 0;e=*/ x1 y2 wd2;\
           it=+- y2 0 e;ib=+- b 0 it",
        ],
        "x1 it x2 ib",
    ),
    (
        &["can"],
        &[
            "adj=val 25000;m=*/ 50000 h ss;a=pin 0 adj m;y1=*/ ss a 200000;it=+- y1 y1 0;\
           ib=+- b 0 y1",
        ],
        "l it r ib",
    ),
    (
        &["cube"],
        &["adj=val 25000;a=pin 0 adj 100000;it=*/ ss a 100000;ir=+- r 0 it"],
        "l it ir b",
    ),
    (&["bevel", "frame"], &[INSET], "il il ir ib"),
    (
        &["foldedCorner"],
        &["adj=val 16667;a=pin 0 adj 50000;d=*/ ss a 100000;ib=+- b 0 d"],
        "l t r ib",
    ),
    (&["cloud", "cloudCallout"], &[CLOUD], "il it ir ib"),
    (
        &["wave"],
        &["adj1=val 12500;a1=pin 0 adj1 20000;it=*/ h a1 50000;ib=+- b 0 it"],
        "l it r ib",
    ),
    (
        &["heart"],
        &["il=*/ w 1 6;it=*/ h 1 4;ir=*/ w 5 6;ib=*/ h 2 3"],
        "il it ir ib",
    ),
    (
        &["flowChartPredefinedProcess"],
        &["il=*/ w 1 8;ir=*/ w 7 8"],
        "il t ir b",
    ),
    (
        &["flowChartInternalStorage"],
        &["il=*/ w 1 8;it=*/ h 1 8"],
        "il it r b",
    ),
    (
        &[
            "flowChartInputOutput",
            "flowChartPreparation",
            "flowChartManualOperation",
        ],
        &[FIFTHS],
        "il t ir b",
    ),
    (
        &["flowChartManualInput", "flowChartPunchedCard"],
        &[FIFTHS],
        "l it r b",
    ),
    (&["flowChartPunchedTape"], &[FIFTHS], "l it r ib"),
    (&["flowChartOffpageConnector"], &[FIFTHS], "l t r ib"),
    (&["flowChartDocument"], &["ib=*/ h 17322 21600"], "l t r ib"),
    (
        &["flowChartMultidocument"],
        &["it=*/ h 3675 21600;ir=*/ w 18595 21600;ib=*/ h 18022 21600"],
        "l it ir ib",
    ),
    (
        &["flowChartTerminator"],
        &["il=*/ w 1018 21600;it=*/ h 3163 21600;ir=*/ w 20582 21600;ib=*/ h 18437 21600"],
        "il it ir ib",
    ),
    (
        &["flowChartExtract"],
        &["il=*/ w 1 4;ir=*/ w 3 4"],
        "il vc ir b",
    ),
    (
        &["flowChartMerge"],
        &["il=*/ w 1 4;ir=*/ w 3 4"],
        "il t ir vc",
    ),
    (
        &["flowChartOnlineStorage", "flowChartDisplay"],
        &[SIXTHS],
        "il t ir b",
    ),
    (
        &["flowChartMagneticDrum"],
        &["il=*/ w 1 6;ir=*/ w 2 3"],
        "il t ir b",
    ),
    (
        &["flowChartMagneticDisk"],
        &["it=*/ h 1 3;ib=*/ h 5 6"],
        "l it r ib",
    ),
    (&["flowChartDelay"], &[ELLIPSE], "l it ir ib"),
];

/// Where `shape` holds its text, in points from its upper left corner:
/// left, top, right and bottom. `None` for the whole of the shape.
pub(super) fn text_rectangle(shape: &Shape) -> Option<(f64, f64, f64, f64)> {
    if shape.custom_geometry || shape.width <= 0.0 || shape.height <= 0.0 {
        return None;
    }
    let (_, guides, sides) = RECTANGLES
        .iter()
        .find(|(names, _, _)| names.contains(&shape.preset.as_str()))?;
    let source = std::iter::once(preset_guides(&shape.preset))
        .chain(guides.iter().copied())
        .collect::<Vec<_>>()
        .join(";");
    let guides = resolved_guides(&source, shape);
    let (width, height) = (shape.width * EMU_PER_POINT, shape.height * EMU_PER_POINT);
    let mut values = sides.split_whitespace().map(|side| {
        custom_geometry_value(side, width, height, &guides, &mut HashSet::new(), 0)
            .filter(|value| value.is_finite())
            .map(|value| value / EMU_PER_POINT)
    });
    let mut side = || values.next().flatten();
    let (left, top, right, bottom) = (side()?, side()?, side()?, side()?);
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rectangle(preset: &str, width: f64, height: f64) -> [f64; 4] {
        let (left, top, right, bottom) = text_rectangle(&Shape {
            preset: preset.into(),
            width,
            height,
            ..Shape::default()
        })
        .unwrap_or_else(|| panic!("{preset} has no text rectangle"));
        [left, top, right, bottom].map(|value| (value * 100.0).round() / 100.0)
    }

    #[test]
    fn every_text_rectangle_resolves_inside_its_shape() {
        for name in RECTANGLES.iter().flat_map(|(names, _, _)| *names) {
            for (width, height) in [(120.0, 60.0), (60.0, 90.0)] {
                let [left, top, right, bottom] = rectangle(name, width, height);
                assert!(
                    left >= 0.0 && top >= 0.0 && right <= width && bottom <= height,
                    "{name}: {left} {top} {right} {bottom}"
                );
            }
        }
    }

    #[test]
    fn text_keeps_out_of_corners_and_tips() {
        assert_eq!(
            rectangle("roundRect", 200.0, 100.0),
            [4.88, 4.88, 195.12, 95.12]
        );
        assert_eq!(
            rectangle("ellipse", 100.0, 40.0),
            [14.64, 5.86, 85.36, 34.14]
        );
        assert_eq!(rectangle("homePlate", 200.0, 40.0), [0.0, 0.0, 190.0, 40.0]);
        assert_eq!(
            rectangle("rightArrow", 100.0, 40.0),
            [0.0, 10.0, 90.0, 30.0]
        );
        assert_eq!(rectangle("can", 100.0, 100.0), [0.0, 25.0, 100.0, 87.5]);
    }
}
