//! Preset shapes written the way ECMA-376 defines them: guides computed from
//! the shape's size and its adjust handles, and a path through them. They are
//! drawn by the same code as a custom geometry.
//!
//! `guides` lists `name=formula`, separated by `;`. A guide the shape's own
//! `<a:avLst>` sets keeps the shape's value. In `path`, `@W,H` starts a path
//! with coordinates of its own size, and `M`, `L`, `C`, `A` and `Z` are
//! `moveTo`, `lnTo`, `cubicBezTo`, `arcTo` (radii, start, sweep) and `close`.

use super::geometry::custom_geometry_path;
use super::{CustomGeometryCommand, CustomGeometryPath, Shape};

struct Preset {
    name: &'static str,
    guides: &'static str,
    path: &'static str,
}

const fn preset(name: &'static str, guides: &'static str, path: &'static str) -> Preset {
    Preset { name, guides, path }
}

const CLOUD: &str = "@43200,43200 M 3900 14370 \
    A 6753 9190 -11429249 7426832 A 5333 7267 -8646143 5396714 \
    A 4365 5945 -8748475 5983381 A 4857 6595 -7859164 7034504 \
    A 5333 7273 -4722533 6541615 A 6775 9220 -2776035 7816140 \
    A 5785 7867 37501 6842000 A 6752 9215 1347096 6910353 \
    A 7720 10543 3974558 4542661 A 4360 5918 -16496525 8804134 \
    A 4345 5945 -14809710 9151131 Z";

const PRESETS: &[Preset] = &[
    // Arrows and process steps
    preset(
        "homePlate",
        "adj=val 50000;m=*/ 100000 w ss;a=pin 0 adj m;d=*/ ss a 100000;x1=+- r 0 d",
        "M l t L x1 t L r vc L x1 b L l b Z",
    ),
    preset(
        "chevron",
        "adj=val 50000;m=*/ 100000 w ss;a=pin 0 adj m;x1=*/ ss a 100000;x2=+- r 0 x1",
        "M l t L x2 t L r vc L x2 b L l b L x1 vc Z",
    ),
    preset(
        "rightArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 100000 w ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         dx=*/ ss a2 100000;x1=+- r 0 dx;dy=*/ h a1 200000;y1=+- vc 0 dy;y2=+- vc dy 0",
        "M l y1 L x1 y1 L x1 t L r vc L x1 b L x1 y2 L l y2 Z",
    ),
    preset(
        "leftArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 100000 w ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         x1=*/ ss a2 100000;dy=*/ h a1 200000;y1=+- vc 0 dy;y2=+- vc dy 0",
        "M l vc L x1 t L x1 y1 L r y1 L r y2 L x1 y2 L x1 b Z",
    ),
    preset(
        "downArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 100000 h ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         dy=*/ ss a2 100000;y1=+- b 0 dy;dx=*/ w a1 200000;x1=+- hc 0 dx;x2=+- hc dx 0",
        "M l y1 L x1 y1 L x1 t L x2 t L x2 y1 L r y1 L hc b Z",
    ),
    preset(
        "upArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 100000 h ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         y1=*/ ss a2 100000;dx=*/ w a1 200000;x1=+- hc 0 dx;x2=+- hc dx 0",
        "M l y1 L hc t L r y1 L x2 y1 L x2 b L x1 b L x1 y1 Z",
    ),
    preset(
        "stripedRightArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 84375 w ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         x4=*/ ss 5 32;dx=*/ ss a2 100000;x5=+- r 0 dx;dy=*/ h a1 200000;y1=+- vc 0 dy;\
         y2=+- vc dy 0",
        "M l y1 L ssd32 y1 L ssd32 y2 L l y2 Z M ssd16 y1 L ssd8 y1 L ssd8 y2 L ssd16 y2 Z \
         M x4 y1 L x5 y1 L x5 t L r vc L x5 b L x5 y2 L x4 y2 Z",
    ),
    preset(
        "notchedRightArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 100000 w ss;a1=pin 0 adj1 100000;a2=pin 0 adj2 m;\
         dx=*/ ss a2 100000;x2=+- r 0 dx;dy=*/ h a1 200000;y1=+- vc 0 dy;y2=+- vc dy 0;\
         x1=*/ dy dx hd2",
        "M l y1 L x2 y1 L x2 t L r vc L x2 b L x2 y2 L l y2 L x1 vc Z",
    ),
    preset(
        "triangle",
        "adj=val 50000;a=pin 0 adj 100000;x2=*/ w a 100000",
        "M l b L x2 t L r b Z",
    ),
    preset(
        "parallelogram",
        "adj=val 25000;m=*/ 100000 w ss;a=pin 0 adj m;x2=*/ ss a 100000;x5=+- r 0 x2",
        "M l b L x2 t L r t L x5 b Z",
    ),
    preset(
        "trapezoid",
        "adj=val 25000;m=*/ 50000 w ss;a=pin 0 adj m;x2=*/ ss a 100000;x3=+- r 0 x2",
        "M l b L x2 t L x3 t L r b Z",
    ),
    preset(
        "hexagon",
        "adj=val 25000;vf=val 115470;m=*/ 50000 w ss;a=pin 0 adj m;shd2=*/ hd2 vf 100000;\
         x1=*/ ss a 100000;x2=+- r 0 x1;dy=sin shd2 3600000;y1=+- vc 0 dy;y2=+- vc dy 0",
        "M l vc L x1 y1 L x2 y1 L r vc L x2 y2 L x1 y2 Z",
    ),
    preset(
        "plus",
        "adj=val 25000;a=pin 0 adj 50000;x1=*/ ss a 100000;x2=+- r 0 x1;y2=+- b 0 x1",
        "M l x1 L x1 x1 L x1 t L x2 t L x2 x1 L r x1 L r y2 L x2 y2 L x2 b L x1 b L x1 y2 L l y2 Z",
    ),
    preset(
        "snip1Rect",
        "adj=val 16667;a=pin 0 adj 50000;d=*/ ss a 100000;x1=+- r 0 d",
        "M l t L x1 t L r d L r b L l b Z",
    ),
    preset(
        "snip2DiagRect",
        "adj1=val 0;adj2=val 16667;a1=pin 0 adj1 50000;a2=pin 0 adj2 50000;l1=*/ ss a1 100000;\
         l2=+- r 0 l1;l3=+- b 0 l1;r1=*/ ss a2 100000;r2=+- r 0 r1;r3=+- b 0 r1",
        "M l1 t L r2 t L r r1 L r l3 L l2 b L r1 b L l r3 L l l1 Z",
    ),
    preset(
        "foldedCorner",
        "adj=val 16667;a=pin 0 adj 50000;d2=*/ ss a 100000;d1=*/ d2 1 5;x1=+- r 0 d2;\
         x2=+- x1 d1 0;y2=+- b 0 d2;y1=+- y2 d1 0",
        "M l t L r t L r y2 L x1 b L l b Z M x1 b L x2 y1 L r y2",
    ),
    preset(
        "frame",
        "adj1=val 12500;a1=pin 0 adj1 50000;x1=*/ ss a1 100000;x4=+- r 0 x1;y4=+- b 0 x1",
        "M l t L r t L r b L l b Z M x1 x1 L x1 y4 L x4 y4 L x4 x1 Z",
    ),
    preset(
        "donut",
        "adj=val 25000;a=pin 0 adj 50000;dr=*/ ss a 100000;iw=+- wd2 0 dr;ih=+- hd2 0 dr",
        "M l vc A wd2 hd2 cd2 21600000 Z M dr vc A iw ih cd2 -21600000 Z",
    ),
    preset(
        "blockArc",
        "adj1=val 10800000;adj2=val 0;adj3=val 25000;st=pin 0 adj1 21599999;\
         ist=pin 0 adj2 21599999;a3=pin 0 adj3 50000;s1=+- ist 0 st;s2=+- s1 21600000 0;\
         sw=?: s1 s1 s2;isw=+- 0 0 sw;wt1=sin wd2 st;ht1=cos hd2 st;dx1=cat2 wd2 ht1 wt1;\
         dy1=sat2 hd2 ht1 wt1;x1=+- hc dx1 0;y1=+- vc dy1 0;dr=*/ ss a3 100000;iw=+- wd2 0 dr;\
         ih=+- hd2 0 dr;wt2=sin iw ist;ht2=cos ih ist;dx2=cat2 iw ht2 wt2;dy2=sat2 ih ht2 wt2;\
         x2=+- hc dx2 0;y2=+- vc dy2 0",
        "M x1 y1 A wd2 hd2 st sw L x2 y2 A iw ih ist isw Z",
    ),
    preset(
        "pie",
        "adj1=val 0;adj2=val 16200000;st=pin 0 adj1 21599999;en=pin 0 adj2 21599999;\
         s1=+- en 0 st;s2=+- s1 21600000 0;sw=?: s1 s1 s2;wt=sin wd2 st;ht=cos hd2 st;\
         dx=cat2 wd2 ht wt;dy=sat2 hd2 ht wt;x1=+- hc dx 0;y1=+- vc dy 0",
        "M x1 y1 A wd2 hd2 st sw L hc vc Z",
    ),
    preset(
        "heart",
        "d1=*/ w 49 48;d2=*/ w 10 48;x1=+- hc 0 d1;x2=+- hc 0 d2;x3=+- hc d2 0;x4=+- hc d1 0;\
         y1=+- t 0 hd3",
        "M hc hd4 C x3 y1 x4 hd4 hc b C x1 hd4 x2 y1 hc hd4 Z",
    ),
    preset(
        "star4",
        "adj=val 12500;a=pin 0 adj 50000;iw=*/ wd2 a 50000;ih=*/ hd2 a 50000;\
         dx=cos iw 2700000;dy=sin ih 2700000;x1=+- hc 0 dx;x2=+- hc dx 0;y1=+- vc 0 dy;\
         y2=+- vc dy 0",
        "M l vc L x1 y1 L hc t L x2 y1 L r vc L x2 y2 L hc b L x1 y2 Z",
    ),
    preset("cloud", "", CLOUD),
    // The cloud, and three bubbles that lead to what it speaks of.
    preset(
        "cloudCallout",
        "adj1=val -20833;adj2=val 62500;dxPos=*/ w adj1 100000;dyPos=*/ h adj2 100000;\
         xPos=+- hc dxPos 0;yPos=+- vc dyPos 0;ht=cat2 hd2 dxPos dyPos;wt=sat2 wd2 dxPos dyPos;\
         g2=cat2 wd2 ht wt;g3=sat2 hd2 ht wt;g4=+- hc g2 0;g5=+- vc g3 0;g6=+- g4 0 xPos;\
         g7=+- g5 0 yPos;g8=mod g6 g7 0;g9=*/ ss 6600 21600;g10=+- g8 0 g9;g11=*/ g10 1 3;\
         g12=*/ ss 1800 21600;g13=+- g11 g12 0;g14=*/ g13 g6 g8;g15=*/ g13 g7 g8;\
         g16=+- g14 xPos 0;g17=+- g15 yPos 0;g18=*/ ss 4800 21600;g19=*/ g11 2 1;\
         g20=+- g18 g19 0;g21=*/ g20 g6 g8;g22=*/ g20 g7 g8;g23=+- g21 xPos 0;\
         g24=+- g22 yPos 0;g25=*/ ss 1200 21600;g26=*/ ss 600 21600;x23=+- xPos g26 0;\
         x24=+- g16 g25 0;x25=+- g23 g12 0",
        "M x23 yPos A g26 g26 0 21600000 Z M x24 g17 A g25 g25 0 21600000 Z \
         M x25 g24 A g12 g12 0 21600000 Z",
    ),
    // Signs
    preset(
        "mathPlus",
        "adj1=val 23520;a1=pin 0 adj1 73490;dx1=*/ w 73490 200000;dy1=*/ h 73490 200000;\
         d2=*/ ss a1 200000;x1=+- hc 0 dx1;x2=+- hc 0 d2;x3=+- hc d2 0;x4=+- hc dx1 0;\
         y1=+- vc 0 dy1;y2=+- vc 0 d2;y3=+- vc d2 0;y4=+- vc dy1 0",
        "M x1 y2 L x2 y2 L x2 y1 L x3 y1 L x3 y2 L x4 y2 L x4 y3 L x3 y3 L x3 y4 L x2 y4 \
         L x2 y3 L x1 y3 Z",
    ),
    preset(
        "mathMinus",
        "adj1=val 23520;a1=pin 0 adj1 100000;dy=*/ h a1 200000;dx=*/ w 73490 200000;\
         x1=+- hc 0 dx;x2=+- hc dx 0;y1=+- vc 0 dy;y2=+- vc dy 0",
        "M x1 y1 L x2 y1 L x2 y2 L x1 y2 Z",
    ),
    preset(
        "mathEqual",
        "adj1=val 23520;adj2=val 11760;a1=pin 0 adj1 36745;d1=*/ a1 2 1;m2=+- 100000 0 d1;\
         a2=pin 0 adj2 m2;dy1=*/ h a1 100000;dy2=*/ h a2 200000;dx=*/ w 73490 200000;\
         x1=+- hc 0 dx;x2=+- hc dx 0;y2=+- vc 0 dy2;y3=+- vc dy2 0;y1=+- y2 0 dy1;y4=+- y3 dy1 0",
        "M x1 y1 L x2 y1 L x2 y2 L x1 y2 Z M x1 y3 L x2 y3 L x2 y4 L x1 y4 Z",
    ),
    preset(
        "mathMultiply",
        "adj1=val 23520;a1=pin 0 adj1 51965;th=*/ ss a1 100000;a=at2 w h;sa=sin 1 a;ca=cos 1 a;\
         ta=tan 1 a;dl=mod w h 0;rw=*/ dl 51965 100000;lM=+- dl 0 rw;xM=*/ ca lM 2;\
         yM=*/ sa lM 2;dxAM=*/ sa th 2;dyAM=*/ ca th 2;xA=+- xM 0 dxAM;yA=+- yM dyAM 0;\
         xB=+- xM dxAM 0;yB=+- yM 0 dyAM;xBC=+- hc 0 xB;yBC=*/ xBC ta 1;yC=+- yBC yB 0;\
         xD=+- r 0 xB;xE=+- r 0 xA;yFE=+- vc 0 yA;xFE=*/ yFE 1 ta;xF=+- xE 0 xFE;\
         xL=+- xA xFE 0;yG=+- b 0 yA;yH=+- b 0 yB;yI=+- b 0 yC",
        "M xA yA L xB yB L hc yC L xD yB L xE yA L xF vc L xE yG L xD yH L hc yI L xB yH \
         L xA yG L xL vc Z",
    ),
    // Flowcharts
    preset(
        "flowChartAlternateProcess",
        "x2=+- r 0 ssd6;y2=+- b 0 ssd6",
        "M l ssd6 A ssd6 ssd6 cd2 cd4 L x2 t A ssd6 ssd6 3cd4 cd4 L r y2 A ssd6 ssd6 0 cd4 \
         L ssd6 b A ssd6 ssd6 cd4 cd4 Z",
    ),
    preset("flowChartInputOutput", "", "@5,5 M 0 5 L 1 0 L 5 0 L 4 5 Z"),
    preset(
        "flowChartPredefinedProcess",
        "",
        "@8,8 M 0 0 L 8 0 L 8 8 L 0 8 Z M 1 0 L 1 8 M 7 0 L 7 8",
    ),
    preset(
        "flowChartInternalStorage",
        "",
        "@8,8 M 0 0 L 8 0 L 8 8 L 0 8 Z M 1 0 L 1 8 M 0 1 L 8 1",
    ),
    preset(
        "flowChartDocument",
        "",
        "@21600,21600 M 0 0 L 21600 0 L 21600 17322 C 10800 17322 10800 23922 0 20172 Z",
    ),
    preset(
        "flowChartMultidocument",
        "",
        "@21600,21600 M 0 20782 C 9298 23542 9298 18022 18595 18022 L 18595 3675 L 0 3675 Z \
         M 1532 3675 L 1532 1815 L 20000 1815 L 20000 16252 C 19298 16252 18595 16352 18595 16352 \
         L 18595 3675 Z M 2972 1815 L 2972 0 L 21600 0 L 21600 14392 C 20800 14392 20000 14467 \
         20000 14467 L 20000 1815 Z",
    ),
    preset(
        "flowChartTerminator",
        "",
        "@21600,21600 M 3475 0 L 18125 0 A 3475 10800 3cd4 cd2 L 3475 21600 \
         A 3475 10800 cd4 cd2 Z",
    ),
    preset(
        "flowChartPreparation",
        "",
        "@10,10 M 0 5 L 2 0 L 8 0 L 10 5 L 8 10 L 2 10 Z",
    ),
    preset(
        "flowChartManualOperation",
        "",
        "@5,5 M 0 0 L 5 0 L 4 5 L 1 5 Z",
    ),
    preset("flowChartMerge", "", "@2,2 M 0 0 L 2 0 L 1 2 Z"),
    preset(
        "flowChartOffpageConnector",
        "",
        "@10,10 M 0 0 L 10 0 L 10 8 L 5 10 L 0 8 Z",
    ),
    preset(
        "flowChartPunchedCard",
        "",
        "@5,5 M 0 1 L 1 0 L 5 0 L 5 5 L 0 5 Z",
    ),
    preset(
        "flowChartPunchedTape",
        "",
        "@20,20 M 0 2 A 5 2 cd2 -10800000 A 5 2 cd2 cd2 L 20 18 A 5 2 0 -10800000 \
         A 5 2 0 cd2 Z",
    ),
    preset(
        "flowChartSummingJunction",
        "dx=cos wd2 2700000;dy=sin hd2 2700000;x1=+- hc 0 dx;x2=+- hc dx 0;y1=+- vc 0 dy;\
         y2=+- vc dy 0",
        "M l vc A wd2 hd2 cd2 21600000 Z M x1 y1 L x2 y2 M x2 y1 L x1 y2",
    ),
    preset(
        "flowChartOr",
        "",
        "M l vc A wd2 hd2 cd2 21600000 Z M hc t L hc b M l vc L r vc",
    ),
    preset(
        "flowChartSort",
        "",
        "@2,2 M 0 1 L 1 0 L 2 1 L 1 2 Z M 0 1 L 2 1",
    ),
    preset(
        "flowChartOnlineStorage",
        "",
        "@6,6 M 1 0 L 6 0 A 1 3 3cd4 -10800000 L 1 6 A 1 3 cd4 cd2 Z",
    ),
    preset(
        "flowChartMagneticDisk",
        "",
        "@6,6 M 0 1 A 3 1 cd2 cd2 L 6 5 A 3 1 0 cd2 Z M 6 1 A 3 1 0 cd2",
    ),
    preset(
        "flowChartMagneticDrum",
        "",
        "@6,6 M 1 0 L 5 0 A 1 3 3cd4 cd2 L 1 6 A 1 3 cd4 cd2 Z M 5 6 A 1 3 cd4 cd2",
    ),
    preset(
        "flowChartMagneticTape",
        "dy=sin hd2 2700000;ib=+- vc dy 0;ang=at2 w h",
        "M hc b A wd2 hd2 cd4 cd4 A wd2 hd2 cd2 cd4 A wd2 hd2 3cd4 cd4 A wd2 hd2 0 ang \
         L r ib L r b Z",
    ),
    preset(
        "flowChartDisplay",
        "",
        "@6,6 M 0 3 L 1 0 L 5 0 A 1 3 3cd4 cd2 L 1 6 Z",
    ),
];

/// The outline of `shape` when its preset is one of [`PRESETS`].
pub(super) fn defined_preset_path(shape: &Shape) -> Option<String> {
    let preset = PRESETS.iter().find(|preset| preset.name == shape.preset)?;
    let mut custom_guides = preset
        .guides
        .split(';')
        .filter_map(|guide| guide.split_once('='))
        .map(|(name, formula)| (name.trim().to_owned(), formula.to_owned()))
        .collect::<std::collections::HashMap<_, _>>();
    for (name, value) in &shape.preset_adjustments {
        // A shape with one handle may name it `adj` or `adj1`.
        let other = match name.as_str() {
            "adj" => "adj1",
            "adj1" => "adj",
            name => name,
        };
        if let Some(name) = [name.as_str(), other]
            .into_iter()
            .find(|name| name.starts_with("adj") && custom_guides.contains_key(*name))
        {
            custom_guides.insert(name.to_owned(), format!("val {value}"));
        }
    }
    let mut custom_paths = parse_path(preset.path);
    if shape.preset == "cloudCallout" {
        custom_paths.splice(0..0, parse_path(CLOUD));
    }
    custom_geometry_path(&Shape {
        x: shape.x,
        y: shape.y,
        width: shape.width,
        height: shape.height,
        custom_guides,
        custom_paths,
        ..Shape::default()
    })
}

fn parse_path(source: &str) -> Vec<CustomGeometryPath> {
    let mut path = CustomGeometryPath {
        width: 0.0,
        height: 0.0,
        commands: Vec::new(),
    };
    let mut tokens = source.split_whitespace().map(str::to_owned);
    let mut next = || tokens.next();
    while let Some(token) = next() {
        let mut point = || Some((next()?, next()?));
        let command = match token.as_str() {
            "M" => point().map(|to| CustomGeometryCommand::Move(vec![to])),
            "L" => point().map(|to| CustomGeometryCommand::Line(vec![to])),
            "C" => (|| {
                Some(CustomGeometryCommand::Cubic(vec![
                    point()?,
                    point()?,
                    point()?,
                ]))
            })(),
            "A" => (|| {
                let (width_radius, height_radius) = point()?;
                let (start_angle, sweep_angle) = point()?;
                Some(CustomGeometryCommand::Arc {
                    width_radius,
                    height_radius,
                    start_angle,
                    sweep_angle,
                })
            })(),
            "Z" => Some(CustomGeometryCommand::Close),
            size => {
                let mut sides = size.trim_start_matches('@').split(',');
                let mut side = || sides.next().and_then(|side| side.parse().ok());
                path.width = side().unwrap_or(0.0);
                path.height = side().unwrap_or(0.0);
                None
            }
        };
        path.commands.extend(command);
    }
    vec![path]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(preset: &str, width: f64, height: f64, adjustments: &[(&str, f64)]) -> String {
        defined_preset_path(&Shape {
            preset: preset.into(),
            width,
            height,
            preset_adjustments: adjustments
                .iter()
                .map(|(name, value)| ((*name).to_owned(), *value))
                .collect(),
            ..Shape::default()
        })
        .unwrap_or_else(|| panic!("{preset} has no outline"))
    }

    #[test]
    fn every_preset_resolves_all_of_its_guides() {
        for preset in PRESETS {
            for (width, height) in [(120.0, 60.0), (40.0, 90.0)] {
                let path = outline(preset.name, width, height, &[]);
                assert!(path.starts_with('M'), "{}: {path}", preset.name);
                assert!(!path.contains("NaN") && !path.contains("inf"), "{path}");
            }
        }
    }

    #[test]
    fn the_point_of_a_process_arrow_depends_on_its_height() {
        // Half the shorter side by default, whatever the width.
        assert_eq!(
            outline("homePlate", 200.0, 40.0, &[]),
            "M 0 0 L 180 0 L 200 20 L 180 40 L 0 40 Z"
        );
        assert_eq!(
            outline("chevron", 200.0, 40.0, &[("adj", 25_000.0)]),
            "M 0 0 L 190 0 L 200 20 L 190 40 L 0 40 L 10 20 Z"
        );
        assert_eq!(
            outline("rightArrow", 100.0, 40.0, &[("adj1", 100_000.0)]),
            "M 0 0 L 80 0 L 80 0 L 100 20 L 80 40 L 80 40 L 0 40 Z"
        );
    }

    #[test]
    fn a_flowchart_document_has_a_wavy_foot() {
        let path = outline("flowChartDocument", 216.0, 216.0, &[]);
        assert_eq!(
            path,
            "M 0 0 L 216 0 L 216 173.22 C 108 173.22 108 239.22 0 201.72 Z"
        );
    }
}
