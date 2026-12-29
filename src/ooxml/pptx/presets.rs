//! Preset shapes written the way ECMA-376 defines them: guides computed from
//! the shape's size and its adjust handles, and a path through them. They are
//! drawn by the same code as a custom geometry.
//!
//! `guides` lists `name=formula`, separated by `;`. A guide the shape's own
//! `<a:avLst>` sets keeps the shape's value. In `path`, `@W,H` starts a path
//! with coordinates of its own size, and `M`, `L`, `C`, `Q`, `A` and `Z` are
//! `moveTo`, `lnTo`, `cubicBezTo`, `quadBezTo`, `arcTo` (radii, start, sweep)
//! and `close`.

use std::collections::HashMap;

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
    // More arrows
    preset(
        "leftRightArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 50000 w ss;a1=pin 0 adj1 100000;\
         a2=pin 0 adj2 m;x2=*/ ss a2 100000;x3=+- r 0 x2;dy=*/ h a1 200000;y1=+- vc 0 dy;\
         y2=+- vc dy 0",
        "M l vc L x2 t L x2 y1 L x3 y1 L x3 t L r vc L x3 b L x3 y2 L x2 y2 L x2 b Z",
    ),
    preset(
        "upDownArrow",
        "adj1=val 50000;adj2=val 50000;m=*/ 50000 h ss;a1=pin 0 adj1 100000;\
         a2=pin 0 adj2 m;y2=*/ ss a2 100000;y3=+- b 0 y2;dx=*/ w a1 200000;x1=+- hc 0 dx;\
         x2=+- hc dx 0",
        "M l y2 L hc t L r y2 L x2 y2 L x2 y3 L r y3 L hc b L l y3 L x1 y3 L x1 y2 Z",
    ),
    preset(
        "quadArrow",
        "adj1=val 22500;adj2=val 22500;adj3=val 22500;a2=pin 0 adj2 50000;m1=*/ a2 2 1;\
         a1=pin 0 adj1 m1;q1=+- 100000 0 m1;m3=*/ q1 1 2;a3=pin 0 adj3 m3;\
         x1=*/ ss a3 100000;dx2=*/ ss a2 100000;x2=+- hc 0 dx2;x5=+- hc dx2 0;\
         dx3=*/ ss a1 200000;x3=+- hc 0 dx3;x4=+- hc dx3 0;x6=+- r 0 x1;y2=+- vc 0 dx2;\
         y5=+- vc dx2 0;y3=+- vc 0 dx3;y4=+- vc dx3 0;y6=+- b 0 x1",
        "M l vc L x1 y2 L x1 y3 L x3 y3 L x3 x1 L x2 x1 L hc t L x5 x1 L x4 x1 L x4 y3 \
         L x6 y3 L x6 y2 L r vc L x6 y5 L x6 y4 L x4 y4 L x4 y6 L x5 y6 L hc b L x2 y6 \
         L x3 y6 L x3 y4 L x1 y4 L x1 y5 Z",
    ),
    preset(
        "leftRightUpArrow",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;a2=pin 0 adj2 50000;m1=*/ a2 2 1;\
         a1=pin 0 adj1 m1;q1=+- 100000 0 m1;m3=*/ q1 1 2;a3=pin 0 adj3 m3;\
         x1=*/ ss a3 100000;dx2=*/ ss a2 100000;x2=+- hc 0 dx2;x5=+- hc dx2 0;\
         dx3=*/ ss a1 200000;x3=+- hc 0 dx3;x4=+- hc dx3 0;x6=+- r 0 x1;\
         dy2=*/ ss a2 50000;y2=+- b 0 dy2;y4=+- b 0 dx2;y3=+- y4 0 dx3;y5=+- y4 dx3 0",
        "M l y4 L x1 y2 L x1 y3 L x3 y3 L x3 x1 L x2 x1 L hc t L x5 x1 L x4 x1 L x4 y3 \
         L x6 y3 L x6 y2 L r y4 L x6 b L x6 y5 L x1 y5 L x1 b Z",
    ),
    preset(
        "leftUpArrow",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;a2=pin 0 adj2 50000;m1=*/ a2 2 1;\
         a1=pin 0 adj1 m1;m3=+- 100000 0 m1;a3=pin 0 adj3 m3;x1=*/ ss a3 100000;\
         dx2=*/ ss a2 50000;x2=+- r 0 dx2;y2=+- b 0 dx2;dx4=*/ ss a2 100000;\
         x4=+- r 0 dx4;y4=+- b 0 dx4;dx3=*/ ss a1 200000;x3=+- x4 0 dx3;x5=+- x4 dx3 0;\
         y3=+- y4 0 dx3;y5=+- y4 dx3 0",
        "M l y4 L x1 y2 L x1 y3 L x3 y3 L x3 x1 L x2 x1 L x4 t L r x1 L x5 x1 L x5 y5 \
         L x1 y5 L x1 b Z",
    ),
    preset(
        "bentUpArrow",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;a1=pin 0 adj1 50000;\
         a2=pin 0 adj2 50000;a3=pin 0 adj3 50000;y1=*/ ss a3 100000;dx1=*/ ss a2 50000;\
         x1=+- r 0 dx1;dx3=*/ ss a2 100000;x3=+- r 0 dx3;dx2=*/ ss a1 200000;\
         x2=+- x3 0 dx2;x4=+- x3 dx2 0;dy2=*/ ss a1 100000;y2=+- b 0 dy2",
        "M l y2 L x2 y2 L x2 y1 L x1 y1 L x3 t L r y1 L x4 y1 L x4 b L l b Z",
    ),
    preset(
        "bentArrow",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 43750;a2=pin 0 adj2 50000;\
         m1=*/ a2 2 1;a1=pin 0 adj1 m1;a3=pin 0 adj3 50000;th=*/ ss a1 100000;\
         aw2=*/ ss a2 100000;th2=*/ th 1 2;dh2=+- aw2 0 th2;ah=*/ ss a3 100000;\
         bw=+- r 0 ah;bh=+- b 0 dh2;bs=min bw bh;m4=*/ 100000 bs ss;a4=pin 0 adj4 m4;\
         bd=*/ ss a4 100000;bd3=+- bd 0 th;bd2=max bd3 0;x3=+- th bd2 0;x4=+- r 0 ah;\
         y3=+- dh2 th 0;y4=+- y3 dh2 0;y5=+- dh2 bd 0",
        "M l b L l y5 A bd bd cd2 cd4 L x4 dh2 L x4 t L r aw2 L x4 y4 L x4 y3 L x3 y3 \
         A bd2 bd2 3cd4 -5400000 L th b Z",
    ),
    preset(
        "uturnArrow",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 43750;adj5=val 75000;\
         a2=pin 0 adj2 25000;m1=*/ a2 2 1;a1=pin 0 adj1 m1;q2=*/ a1 ss h;\
         q3=+- 100000 0 q2;m3=*/ q3 h ss;a3=pin 0 adj3 m3;q1=+- a3 a1 0;m5=*/ q1 ss h;\
         a5=pin m5 adj5 100000;th=*/ ss a1 100000;aw2=*/ ss a2 100000;th2=*/ th 1 2;\
         dh2=+- aw2 0 th2;y5=*/ h a5 100000;ah=*/ ss a3 100000;y4=+- y5 0 ah;\
         x9=+- r 0 dh2;bw=*/ x9 1 2;bs=min bw y4;m4=*/ bs 100000 ss;a4=pin 0 adj4 m4;\
         bd=*/ ss a4 100000;bd3=+- bd 0 th;bd2=max bd3 0;x3=+- th bd2 0;x8=+- r 0 aw2;\
         x6=+- x8 0 aw2;x7=+- x6 dh2 0;x4=+- x9 0 bd",
        "M l b L l bd A bd bd cd2 cd4 L x4 t A bd bd 3cd4 cd4 L x9 y4 L r y4 L x8 y5 \
         L x6 y4 L x7 y4 L x7 x3 A bd2 bd2 0 -5400000 L x3 th A bd2 bd2 3cd4 -5400000 \
         L th b Z",
    ),
    preset(
        "rightArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 64977;m2=*/ 50000 h ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 100000 w ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss w;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dy1=*/ ss a2 100000;dy2=*/ ss a1 200000;y1=+- vc 0 dy1;y2=+- vc 0 dy2;\
         y3=+- vc dy2 0;y4=+- vc dy1 0;dx3=*/ ss a3 100000;x3=+- r 0 dx3;\
         x2=*/ w a4 100000",
        "M l t L x2 t L x2 y2 L x3 y2 L x3 y1 L r vc L x3 y4 L x3 y3 L x2 y3 L x2 b \
         L l b Z",
    ),
    preset(
        "leftArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 64977;m2=*/ 50000 h ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 100000 w ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss w;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dy1=*/ ss a2 100000;dy2=*/ ss a1 200000;y1=+- vc 0 dy1;y2=+- vc 0 dy2;\
         y3=+- vc dy2 0;y4=+- vc dy1 0;x1=*/ ss a3 100000;dx2=*/ w a4 100000;\
         x2=+- r 0 dx2",
        "M l vc L x1 y1 L x1 y2 L x2 y2 L x2 t L r t L r b L x2 b L x2 y3 L x1 y3 \
         L x1 y4 Z",
    ),
    preset(
        "downArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 64977;m2=*/ 50000 w ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 100000 h ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss h;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dx1=*/ ss a2 100000;dx2=*/ ss a1 200000;x1=+- hc 0 dx1;x2=+- hc 0 dx2;\
         x3=+- hc dx2 0;x4=+- hc dx1 0;dy3=*/ ss a3 100000;y3=+- b 0 dy3;\
         y2=*/ h a4 100000",
        "M l t L r t L r y2 L x3 y2 L x3 y3 L x4 y3 L hc b L x1 y3 L x2 y3 L x2 y2 \
         L l y2 Z",
    ),
    preset(
        "upArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 64977;m2=*/ 50000 w ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 100000 h ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss h;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dx1=*/ ss a2 100000;dx2=*/ ss a1 200000;x1=+- hc 0 dx1;x2=+- hc 0 dx2;\
         x3=+- hc dx2 0;x4=+- hc dx1 0;y1=*/ ss a3 100000;dy2=*/ h a4 100000;\
         y2=+- b 0 dy2",
        "M l y2 L x2 y2 L x2 y1 L x1 y1 L hc t L x4 y1 L x3 y1 L x3 y2 L r y2 L r b \
         L l b Z",
    ),
    preset(
        "upDownArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 48123;m2=*/ 50000 w ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 50000 h ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss hd2;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dx1=*/ ss a2 100000;dx2=*/ ss a1 200000;x1=+- hc 0 dx1;x2=+- hc 0 dx2;\
         x3=+- hc dx2 0;x4=+- hc dx1 0;y1=*/ ss a3 100000;y4=+- b 0 y1;\
         dy2=*/ h a4 200000;y2=+- vc 0 dy2;y3=+- vc dy2 0",
        "M l y2 L x2 y2 L x2 y1 L x1 y1 L hc t L x4 y1 L x3 y1 L x3 y2 L r y2 L r y3 \
         L x3 y3 L x3 y4 L x4 y4 L hc b L x1 y4 L x2 y4 L x2 y3 L l y3 Z",
    ),
    preset(
        "leftRightArrowCallout",
        "adj1=val 25000;adj2=val 25000;adj3=val 25000;adj4=val 48123;m2=*/ 50000 h ss;\
         a2=pin 0 adj2 m2;m1=*/ a2 2 1;a1=pin 0 adj1 m1;m3=*/ 50000 w ss;\
         a3=pin 0 adj3 m3;q2=*/ a3 ss wd2;m4=+- 100000 0 q2;a4=pin 0 adj4 m4;\
         dy1=*/ ss a2 100000;dy2=*/ ss a1 200000;y1=+- vc 0 dy1;y2=+- vc 0 dy2;\
         y3=+- vc dy2 0;y4=+- vc dy1 0;x1=*/ ss a3 100000;x4=+- r 0 x1;\
         dx2=*/ w a4 200000;x2=+- hc 0 dx2;x3=+- hc dx2 0",
        "M l vc L x1 y1 L x1 y2 L x2 y2 L x2 t L x3 t L x3 y2 L x4 y2 L x4 y1 L r vc \
         L x4 y4 L x4 y3 L x3 y3 L x3 b L x2 b L x2 y3 L x1 y3 L x1 y4 Z",
    ),
    // Connectors
    preset("curvedConnector2", "", "M l t C wd2 t r hd2 r b"),
    preset(
        "curvedConnector3",
        "adj1=val 50000;x2=*/ w adj1 100000;x1=+/ l x2 2;x3=+/ r x2 2;y3=*/ h 3 4",
        "M l t C x1 t x2 hd4 x2 vc C x2 y3 x3 b r b",
    ),
    preset(
        "curvedConnector4",
        "adj1=val 50000;adj2=val 50000;x2=*/ w adj1 100000;x1=+/ l x2 2;x3=+/ r x2 2;\
         x4=+/ x2 x3 2;x5=+/ x3 r 2;y4=*/ h adj2 100000;y1=+/ t y4 2;y2=+/ t y1 2;\
         y3=+/ y1 y4 2;y5=+/ b y4 2",
        "M l t C x1 t x2 y2 x2 y1 C x2 y3 x4 y4 x3 y4 C x5 y4 r y5 r b",
    ),
    preset(
        "curvedConnector5",
        "adj1=val 50000;adj2=val 50000;adj3=val 50000;x3=*/ w adj1 100000;\
         x6=*/ w adj3 100000;x1=+/ x3 x6 2;x2=+/ l x3 2;x4=+/ x3 x1 2;x5=+/ x6 x1 2;\
         x7=+/ x6 r 2;y4=*/ h adj2 100000;y1=+/ t y4 2;y2=+/ t y1 2;y3=+/ y1 y4 2;\
         y5=+/ b y4 2;y6=+/ y5 y4 2;y7=+/ y5 b 2",
        "M l t C x2 t x3 y2 x3 y1 C x3 y3 x4 y4 x1 y4 C x5 y4 x6 y6 x6 y5 \
         C x6 y7 x7 b r b",
    ),
    preset("bentConnector2", "", "M l t L r t L r b"),
    preset(
        "bentConnector3",
        "adj1=val 50000;x1=*/ w adj1 100000",
        "M l t L x1 t L x1 b L r b",
    ),
    preset(
        "bentConnector4",
        "adj1=val 50000;adj2=val 50000;x1=*/ w adj1 100000;y2=*/ h adj2 100000",
        "M l t L x1 t L x1 y2 L r y2 L r b",
    ),
    preset(
        "bentConnector5",
        "adj1=val 50000;adj2=val 50000;adj3=val 50000;x1=*/ w adj1 100000;\
         x3=*/ w adj3 100000;y2=*/ h adj2 100000",
        "M l t L x1 t L x1 y2 L x3 y2 L x3 b L r b",
    ),
    // Brackets
    preset(
        "leftBrace",
        "adj1=val 8333;adj2=val 50000;a2=pin 0 adj2 100000;q1=+- 100000 0 a2;\
         q2=min q1 a2;q3=*/ q2 1 2;m1=*/ q3 h ss;a1=pin 0 adj1 m1;y1=*/ ss a1 100000;\
         y3=*/ h a2 100000;y4=+- y3 y1 0",
        "M r b A wd2 y1 cd4 cd4 L hc y4 A wd2 y1 0 -5400000 A wd2 y1 cd4 -5400000 \
         L hc y1 A wd2 y1 cd2 cd4",
    ),
    preset(
        "rightBrace",
        "adj1=val 8333;adj2=val 50000;a2=pin 0 adj2 100000;q1=+- 100000 0 a2;\
         q2=min q1 a2;q3=*/ q2 1 2;m1=*/ q3 h ss;a1=pin 0 adj1 m1;y1=*/ ss a1 100000;\
         y3=*/ h a2 100000;y2=+- y3 0 y1;y4=+- b 0 y1",
        "M l t A wd2 y1 3cd4 cd4 L hc y2 A wd2 y1 cd2 -5400000 A wd2 y1 3cd4 -5400000 \
         L hc y4 A wd2 y1 0 cd4",
    ),
    preset(
        "leftBracket",
        "adj=val 8333;m=*/ 50000 h ss;a=pin 0 adj m;y1=*/ ss a 100000",
        "M r b A w y1 cd4 cd4 L l y1 A w y1 cd2 cd4",
    ),
    preset(
        "rightBracket",
        "adj=val 8333;m=*/ 50000 h ss;a=pin 0 adj m;y1=*/ ss a 100000;y2=+- b 0 y1",
        "M l t A w y1 3cd4 cd4 L r y2 A w y1 0 cd4",
    ),
    preset(
        "bracketPair",
        "adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000;x2=+- r 0 x1;y2=+- b 0 x1",
        "M x1 b A x1 x1 cd4 cd4 L l x1 A x1 x1 cd2 cd4 M x2 t A x1 x1 3cd4 cd4 L r y2 \
         A x1 x1 0 cd4",
    ),
    preset(
        "bracePair",
        "adj=val 8333;a=pin 0 adj 25000;x1=*/ ss a 100000;x2=*/ ss a 50000;x3=+- r 0 x2;\
         x4=+- r 0 x1;y2=+- vc 0 x1;y3=+- vc x1 0;y4=+- b 0 x1",
        "M x2 b A x1 x1 cd4 cd4 L x1 y3 A x1 x1 0 -5400000 A x1 x1 cd4 -5400000 L x1 x1 \
         A x1 x1 cd2 cd4 M x3 t A x1 x1 3cd4 cd4 L x4 y2 A x1 x1 cd2 -5400000 \
         A x1 x1 3cd4 -5400000 L x4 y4 A x1 x1 0 cd4",
    ),
    // Solids and basic shapes
    preset(
        "can",
        "adj=val 25000;m=*/ 50000 h ss;a=pin 0 adj m;y1=*/ ss a 200000;y3=+- b 0 y1",
        "M l y1 A wd2 y1 cd2 cd2 L r y3 A wd2 y1 0 cd2 Z M r y1 A wd2 y1 0 cd2",
    ),
    preset(
        "cube",
        "adj=val 25000;a=pin 0 adj 100000;y1=*/ ss a 100000;y4=+- b 0 y1;x4=+- r 0 y1",
        "M l y1 L y1 t L r t L r y4 L x4 b L l b Z M l y1 L x4 y1 L r t M x4 y1 L x4 b",
    ),
    preset(
        "bevel",
        "adj=val 12500;a=pin 0 adj 50000;x1=*/ ss a 100000;x2=+- r 0 x1;y2=+- b 0 x1",
        "M l t L r t L r b L l b Z M x1 x1 L x2 x1 L x2 y2 L x1 y2 Z M l t L x1 x1 M l b \
         L x1 y2 M r t L x2 x1 M r b L x2 y2",
    ),
    preset(
        "plaque",
        "adj=val 16667;a=pin 0 adj 50000;x1=*/ ss a 100000;x2=+- r 0 x1;y2=+- b 0 x1",
        "M l x1 A x1 x1 cd4 -5400000 L x2 t A x1 x1 cd2 -5400000 L r y2 \
         A x1 x1 3cd4 -5400000 L x1 b A x1 x1 0 -5400000 Z",
    ),
    preset(
        "halfFrame",
        "adj1=val 33333;adj2=val 33333;m2=*/ 100000 w ss;a2=pin 0 adj2 m2;\
         x1=*/ ss a2 100000;g1=*/ h x1 w;g2=+- h 0 g1;m1=*/ 100000 g2 ss;\
         a1=pin 0 adj1 m1;y1=*/ ss a1 100000;dx2=*/ y1 w h;x2=+- r 0 dx2;dy2=*/ x1 h w;\
         y2=+- b 0 dy2",
        "M l t L r t L x2 y1 L x1 y1 L x1 y2 L l b Z",
    ),
    preset(
        "diagStripe",
        "adj=val 50000;a=pin 0 adj 100000;x2=*/ w a 100000;y2=*/ h a 100000",
        "M l y2 L x2 t L r t L l b Z",
    ),
    preset(
        "teardrop",
        "adj=val 100000;a=pin 0 adj 200000;r2=sqrt 2;tw=*/ wd2 r2 1;th=*/ hd2 r2 1;\
         sw=*/ tw a 100000;sh=*/ th a 100000;dx1=cos sw 2700000;dy1=sin sh 2700000;\
         x1=+- hc dx1 0;y1=+- vc 0 dy1;x2=+/ hc x1 2;y2=+/ vc y1 2",
        "M l vc A wd2 hd2 cd2 cd4 Q x2 t x1 y1 Q r y2 r vc A wd2 hd2 0 cd4 \
         A wd2 hd2 cd4 cd4 Z",
    ),
    preset(
        "chord",
        "adj1=val 2700000;adj2=val 16200000;st=pin 0 adj1 21599999;\
         en=pin 0 adj2 21599999;sw1=+- en 0 st;sw2=+- sw1 21600000 0;sw=?: sw1 sw1 sw2;\
         wt=sin wd2 st;ht=cos hd2 st;dx=cat2 wd2 ht wt;dy=sat2 hd2 ht wt;x1=+- hc dx 0;\
         y1=+- vc dy 0",
        "M x1 y1 A wd2 hd2 st sw Z",
    ),
    preset(
        "noSmoking",
        "adj=val 18750;a=pin 0 adj 50000;dr=*/ ss a 100000;rw=+- wd2 0 dr;rh=+- hd2 0 dr;\
         ang=at2 w h;ct=cos rh ang;st=sin rw ang;m=mod ct st 0;n=*/ rw rh m;\
         dr2=*/ dr 1 2;dang=at2 n dr2;dang2=*/ dang 2 1;sw=+- -10800000 dang2 0;\
         s1=+- ang 0 dang;s2=+- s1 0 cd2;ct1=cos rh s1;st1=sin rw s1;m1=mod ct1 st1 0;\
         n1=*/ rw rh m1;dx=cos n1 s1;dy=sin n1 s1;x1=+- hc dx 0;y1=+- vc dy 0;\
         x2=+- hc 0 dx;y2=+- vc 0 dy",
        "M l vc A wd2 hd2 cd2 21600000 Z M x1 y1 A rw rh s1 sw Z M x2 y2 A rw rh s2 sw Z",
    ),
    preset(
        "lightningBolt",
        "",
        "@21600,21600 M 8472 0 L 12860 6080 L 11050 6797 L 16577 12007 L 14767 12877 \
         L 21600 21600 L 10012 14915 L 12222 13987 L 5022 9705 L 7602 8382 L 0 3890 Z",
    ),
    preset(
        "smileyFace",
        "adj=val 4653;a=pin -4653 adj 4653;x1=*/ w 4969 21699;x2=*/ w 6215 21600;\
         x3=*/ w 13135 21600;x4=*/ w 16640 21600;y1=*/ h 7570 21600;y3=*/ h 16515 21600;\
         dy2=*/ h a 100000;y2=+- y3 0 dy2;y4=+- y3 dy2 0;dy3=*/ h a 50000;y5=+- y4 dy3 0;\
         wr=*/ w 1125 21600;hr=*/ h 1125 21600",
        "M l vc A wd2 hd2 cd2 21600000 Z M x2 y1 A wr hr cd2 21600000 Z M x3 y1 \
         A wr hr cd2 21600000 Z M x1 y2 Q hc y5 x4 y2",
    ),
    preset(
        "sun",
        "adj=val 25000;a=pin 12500 adj 46875;g0=+- 50000 0 a;g1=*/ g0 30274 32768;\
         g2=*/ g0 12540 32768;g5=+- 50000 0 g1;g6=+- 50000 0 g2;g10=*/ g5 3 4;\
         g11=*/ g6 3 4;g12=+- g10 3662 0;g13=+- g11 3662 0;g14=+- g11 12500 0;\
         g15=+- 100000 0 g10;g16=+- 100000 0 g12;g17=+- 100000 0 g13;g18=+- 100000 0 g14;\
         ox1=*/ w 18436 21600;oy1=*/ h 3163 21600;ox2=*/ w 3163 21600;\
         oy2=*/ h 18436 21600;x10=*/ w g10 100000;x12=*/ w g12 100000;\
         x13=*/ w g13 100000;x14=*/ w g14 100000;x15=*/ w g15 100000;x16=*/ w g16 100000;\
         x17=*/ w g17 100000;x18=*/ w g18 100000;x19=*/ w a 100000;wr=*/ w g0 100000;\
         hr=*/ h g0 100000;y10=*/ h g10 100000;y12=*/ h g12 100000;y13=*/ h g13 100000;\
         y14=*/ h g14 100000;y15=*/ h g15 100000;y16=*/ h g16 100000;y17=*/ h g17 100000;\
         y18=*/ h g18 100000",
        "M r vc L x15 y18 L x15 y14 Z M ox1 oy1 L x16 y13 L x17 y12 Z M hc t L x18 y10 \
         L x14 y10 Z M ox2 oy1 L x13 y12 L x12 y13 Z M l vc L x10 y14 L x10 y18 Z \
         M ox2 oy2 L x12 y17 L x13 y16 Z M hc b L x14 y15 L x18 y15 Z M ox1 oy2 \
         L x17 y16 L x16 y17 Z M x19 vc A wr hr cd2 21600000 Z",
    ),
    preset(
        "wave",
        "adj1=val 12500;adj2=val 0;a1=pin 0 adj1 20000;a2=pin -10000 adj2 10000;\
         y1=*/ h a1 100000;dy2=*/ y1 10 3;y2=+- y1 0 dy2;y3=+- y1 dy2 0;y4=+- b 0 y1;\
         y5=+- y4 0 dy2;y6=+- y4 dy2 0;of2=*/ w a2 50000;dx2=?: of2 0 of2;x2=+- l 0 dx2;\
         dx5=?: of2 of2 0;x5=+- r 0 dx5;dx3=+/ dx2 x5 3;x3=+- x2 dx3 0;x4=+/ x3 x5 2;\
         x6=+- l dx5 0;x10=+- r dx2 0;x7=+- x6 dx3 0;x8=+/ x7 x10 2",
        "M x2 y1 C x3 y2 x4 y3 x5 y1 L x10 y4 C x8 y6 x7 y5 x6 y4 Z",
    ),
    preset(
        "doubleWave",
        "adj1=val 6250;adj2=val 0;a1=pin 0 adj1 12500;a2=pin -10000 adj2 10000;\
         y1=*/ h a1 100000;dy2=*/ y1 10 3;y2=+- y1 0 dy2;y3=+- y1 dy2 0;y4=+- b 0 y1;\
         y5=+- y4 0 dy2;y6=+- y4 dy2 0;of2=*/ w a2 50000;dx2=?: of2 0 of2;x2=+- l 0 dx2;\
         dx8=?: of2 of2 0;x8=+- r 0 dx8;dx3=+/ dx2 x8 6;x3=+- x2 dx3 0;dx4=+/ dx2 x8 3;\
         x4=+- x2 dx4 0;x5=+/ x2 x8 2;x6=+- x5 dx3 0;x7=+/ x6 x8 2;x9=+- l dx8 0;\
         x15=+- r dx2 0;x10=+- x9 dx3 0;x11=+- x9 dx4 0;x12=+/ x9 x15 2;x13=+- x12 dx3 0;\
         x14=+/ x13 x15 2",
        "M x2 y1 C x3 y2 x4 y3 x5 y1 C x6 y2 x7 y3 x8 y1 L x15 y4 C x14 y6 x13 y5 x12 y4 \
         C x11 y6 x10 y5 x9 y4 Z",
    ),
    preset(
        "mathDivide",
        "adj1=val 23520;adj2=val 5880;adj3=val 11760;a1=pin 1000 adj1 36745;\
         ma1=+- 0 0 a1;m3h=+/ 73490 ma1 4;m3w=*/ 36745 w h;m3=min m3h m3w;\
         a3=pin 1000 adj3 m3;m4=*/ -4 a3 1;m2=+- 73490 m4 a1;a2=pin 0 adj2 m2;\
         dy1=*/ h a1 200000;yg=*/ h a2 100000;rad=*/ h a3 100000;dx1=*/ w 73490 200000;\
         y3=+- vc 0 dy1;y4=+- vc dy1 0;q=+- yg rad 0;y2=+- y3 0 q;y1=+- y2 0 rad;\
         y5=+- b 0 y1;x1=+- hc 0 dx1;x3=+- hc dx1 0",
        "M hc y1 A rad rad 3cd4 21600000 Z M hc y5 A rad rad cd4 21600000 Z M x1 y3 \
         L x3 y3 L x3 y4 L x1 y4 Z",
    ),
    preset(
        "heptagon",
        "hf=val 102572;vf=val 105210;rw=*/ wd2 hf 100000;rh=*/ hd2 vf 100000;\
         cy=*/ vc vf 100000;d1=*/ rw 97493 100000;d2=*/ rw 78183 100000;\
         d3=*/ rw 43388 100000;e1=*/ rh 62349 100000;e2=*/ rh 22252 100000;\
         e3=*/ rh 90097 100000;x1=+- hc 0 d1;x2=+- hc 0 d2;x3=+- hc 0 d3;x4=+- hc d3 0;\
         x5=+- hc d2 0;x6=+- hc d1 0;y1=+- cy 0 e1;y2=+- cy e2 0;y3=+- cy e3 0",
        "M x1 y2 L x2 y1 L hc t L x5 y1 L x6 y2 L x4 y3 L x3 y3 Z",
    ),
    preset(
        "decagon",
        "vf=val 105146;rh=*/ hd2 vf 100000;d1=cos wd2 2160000;d2=cos wd2 4320000;\
         x1=+- hc 0 d1;x2=+- hc 0 d2;x3=+- hc d2 0;x4=+- hc d1 0;e1=sin rh 4320000;\
         e2=sin rh 2160000;y1=+- vc 0 e1;y2=+- vc 0 e2;y3=+- vc e2 0;y4=+- vc e1 0",
        "M l vc L x1 y2 L x2 y1 L x3 y1 L x4 y2 L r vc L x4 y3 L x3 y4 L x2 y4 L x1 y3 Z",
    ),
    preset(
        "dodecagon",
        "",
        "@21600,21600 M 0 7906 L 2894 2894 L 7906 0 L 13694 0 L 18706 2894 L 21600 7906 \
         L 21600 13694 L 18706 18706 L 13694 21600 L 7906 21600 L 2894 18706 L 0 13694 Z",
    ),
    // Banners
    preset(
        "horizontalScroll",
        "adj=val 12500;a=pin 0 adj 25000;ch=*/ ss a 100000;ch2=*/ ch 1 2;ch4=*/ ch 1 4;\
         y3=+- ch ch2 0;y4=+- ch ch 0;y6=+- b 0 ch;y7=+- b 0 ch2;y5=+- y6 0 ch2;\
         x3=+- r 0 ch;x4=+- r 0 ch2",
        "M l y3 A ch2 ch2 cd2 cd4 L x3 ch L x3 ch2 A ch2 ch2 cd2 cd2 L r y5 \
         A ch2 ch2 0 cd4 L ch y6 L ch y7 A ch2 ch2 0 cd2 Z M x3 ch L x4 ch \
         A ch2 ch2 cd4 -5400000 M x4 ch L x4 ch2 A ch4 ch4 0 cd2 M ch2 y4 L ch2 y3 \
         A ch4 ch4 cd2 cd2 A ch2 ch2 0 cd2 M ch y3 L ch y6",
    ),
    preset(
        "verticalScroll",
        "adj=val 12500;a=pin 0 adj 25000;ch=*/ ss a 100000;ch2=*/ ch 1 2;ch4=*/ ch 1 4;\
         x3=+- ch ch2 0;x4=+- ch ch 0;x6=+- r 0 ch;x7=+- r 0 ch2;x5=+- x6 0 ch2;\
         y3=+- b 0 ch;y4=+- b 0 ch2",
        "M ch y3 L ch ch2 A ch2 ch2 cd2 cd4 L x7 t A ch2 ch2 3cd4 cd2 L x6 ch L x6 y4 \
         A ch2 ch2 0 cd4 L ch2 b A ch2 ch2 cd4 cd2 Z M x3 t A ch2 ch2 3cd4 cd2 \
         A ch4 ch4 cd4 cd2 L x4 ch2 M x6 ch L x3 ch M ch2 y3 A ch4 ch4 3cd4 cd2 L ch y4 \
         M ch2 b A ch2 ch2 cd4 -5400000 L ch y3",
    ),
    preset(
        "ribbon",
        "adj1=val 16667;adj2=val 50000;a1=pin 0 adj1 33333;a2=pin 25000 adj2 75000;\
         wd32=*/ w 1 32;wd8=*/ w 1 8;x10=+- r 0 wd8;dx2=*/ w a2 200000;x2=+- hc 0 dx2;\
         x9=+- hc dx2 0;x3=+- x2 wd32 0;x8=+- x9 0 wd32;x5=+- x2 wd8 0;x6=+- x9 0 wd8;\
         x4=+- x5 0 wd32;x7=+- x6 wd32 0;y1=*/ h a1 200000;y2=*/ h a1 100000;\
         y4=+- b 0 y2;y3=*/ y4 1 2;hr=*/ h a1 400000;y5=+- b 0 hr;y6=+- y2 0 hr",
        "M l t L x4 t A wd32 hr 3cd4 cd2 L x3 y1 A wd32 hr 3cd4 -10800000 L x8 y2 \
         A wd32 hr cd4 -10800000 L x7 y1 A wd32 hr cd4 cd2 L r t L x10 y3 L r y4 L x9 y4 \
         L x9 y5 A wd32 hr 0 cd4 L x3 b A wd32 hr cd4 cd4 L x2 y4 L l y4 L wd8 y3 Z \
         M x5 hr L x5 y2 M x6 y2 L x6 hr M x2 y4 L x2 y6 M x9 y6 L x9 y4",
    ),
    preset(
        "ribbon2",
        "adj1=val 16667;adj2=val 50000;a1=pin 0 adj1 33333;a2=pin 25000 adj2 75000;\
         wd32=*/ w 1 32;wd8=*/ w 1 8;x10=+- r 0 wd8;dx2=*/ w a2 200000;x2=+- hc 0 dx2;\
         x9=+- hc dx2 0;x3=+- x2 wd32 0;x8=+- x9 0 wd32;x5=+- x2 wd8 0;x6=+- x9 0 wd8;\
         x4=+- x5 0 wd32;x7=+- x6 wd32 0;dy1=*/ h a1 200000;y1=+- b 0 dy1;\
         dy2=*/ h a1 100000;y2=+- b 0 dy2;y4=+- t dy2 0;y3=+/ y4 b 2;hr=*/ h a1 400000;\
         y6=+- b 0 hr;y7=+- y2 hr 0",
        "M l b L wd8 y3 L l y4 L x2 y4 L x2 hr A wd32 hr cd2 cd4 L x8 t \
         A wd32 hr 3cd4 cd4 L x9 y4 L r y4 L x10 y3 L r b L x7 b A wd32 hr cd4 cd2 \
         L x8 y1 A wd32 hr cd4 -10800000 L x3 y2 A wd32 hr 3cd4 -10800000 L x4 y1 \
         A wd32 hr 3cd4 cd2 Z M x5 y2 L x5 y6 M x6 y6 L x6 y2 M x2 y7 L x2 y4 M x9 y4 \
         L x9 y7",
    ),
    // Callouts
    preset(
        "borderCallout1",
        "adj1=val 18750;adj2=val -8333;adj3=val 112500;adj4=val -38333;\
         y1=*/ h adj1 100000;x1=*/ w adj2 100000;y2=*/ h adj3 100000;x2=*/ w adj4 100000",
        "M l t L r t L r b L l b Z M x1 y1 L x2 y2",
    ),
    preset(
        "borderCallout2",
        "adj1=val 18750;adj2=val -8333;adj3=val 18750;adj4=val -16667;adj5=val 112500;\
         adj6=val -46667;y1=*/ h adj1 100000;x1=*/ w adj2 100000;y2=*/ h adj3 100000;\
         x2=*/ w adj4 100000;y3=*/ h adj5 100000;x3=*/ w adj6 100000",
        "M l t L r t L r b L l b Z M x1 y1 L x2 y2 L x3 y3",
    ),
    preset(
        "borderCallout3",
        "adj1=val 18750;adj2=val -8333;adj3=val 18750;adj4=val -16667;adj5=val 100000;\
         adj6=val -16667;adj7=val 112963;adj8=val -8333;y1=*/ h adj1 100000;\
         x1=*/ w adj2 100000;y2=*/ h adj3 100000;x2=*/ w adj4 100000;y3=*/ h adj5 100000;\
         x3=*/ w adj6 100000;y4=*/ h adj7 100000;x4=*/ w adj8 100000",
        "M l t L r t L r b L l b Z M x1 y1 L x2 y2 L x3 y3 L x4 y4",
    ),
    preset(
        "accentBorderCallout1",
        "adj1=val 18750;adj2=val -8333;adj3=val 112500;adj4=val -38333;\
         y1=*/ h adj1 100000;x1=*/ w adj2 100000;y2=*/ h adj3 100000;x2=*/ w adj4 100000",
        "M l t L r t L r b L l b Z M x1 t L x1 b M x1 y1 L x2 y2",
    ),
    preset(
        "accentBorderCallout2",
        "adj1=val 18750;adj2=val -8333;adj3=val 18750;adj4=val -16667;adj5=val 112500;\
         adj6=val -46667;y1=*/ h adj1 100000;x1=*/ w adj2 100000;y2=*/ h adj3 100000;\
         x2=*/ w adj4 100000;y3=*/ h adj5 100000;x3=*/ w adj6 100000",
        "M l t L r t L r b L l b Z M x1 t L x1 b M x1 y1 L x2 y2 L x3 y3",
    ),
];

/// The outline of `shape` when its preset is one of [`PRESETS`].
/// The guides of a preset in PRESETS, or `""` for one drawn otherwise.
pub(super) fn preset_guides(name: &str) -> &'static str {
    PRESETS
        .iter()
        .find(|preset| preset.name == name)
        .map_or("", |preset| preset.guides)
}

/// `guides` by name, with the adjustments the shape makes itself.
pub(super) fn resolved_guides(guides: &str, shape: &Shape) -> HashMap<String, String> {
    let mut custom_guides = guides
        .split(';')
        .filter_map(|guide| guide.split_once('='))
        .map(|(name, formula)| (name.trim().to_owned(), formula.to_owned()))
        .collect::<HashMap<_, _>>();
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
    custom_guides
}

pub(super) fn defined_preset_path(shape: &Shape) -> Option<String> {
    let preset = PRESETS.iter().find(|preset| preset.name == shape.preset)?;
    let custom_guides = resolved_guides(preset.guides, shape);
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

/// The parts of a preset that are lighter or darker than its fill.
const SHADES: &[(&str, f64, &str)] = &[
    ("can", 0.4, "M l y1 A wd2 y1 cd2 21600000 Z"),
    ("cube", 0.2, "M l y1 L y1 t L r t L x4 y1 Z"),
    ("cube", -0.2, "M x4 y1 L r t L r y4 L x4 b Z"),
    ("bevel", 0.2, "M l t L r t L x2 x1 L x1 x1 Z"),
    ("bevel", -0.2, "M l b L x1 y2 L x2 y2 L r b Z"),
    ("bevel", 0.4, "M l t L x1 x1 L x1 y2 L l b Z"),
    ("bevel", -0.4, "M r t L r b L x2 y2 L x2 x1 Z"),
    ("foldedCorner", -0.2, "M x1 b L x2 y1 L r y2 Z"),
    (
        "smileyFace",
        -0.2,
        "M x2 y1 A wr hr cd2 21600000 Z M x3 y1 A wr hr cd2 21600000 Z",
    ),
];

/// A shape whose paths are not all filled and outlined alike.
#[derive(Default)]
pub(super) struct ShapeLayers {
    /// What is filled, and what is outlined, where that is not the whole.
    pub(super) filled: Option<String>,
    pub(super) outline: Option<String>,
    /// What is lighter or darker than the fill, and how much.
    pub(super) shades: Vec<(String, f64)>,
}

pub(super) fn shape_layers(shape: &Shape) -> ShapeLayers {
    if shape.custom_geometry {
        let paths = &shape.custom_paths;
        if paths
            .iter()
            .all(|path| !path.unfilled && !path.unstroked && path.shade == 0.0)
        {
            return ShapeLayers::default();
        }
        let outline = |paths: Vec<CustomGeometryPath>| {
            custom_geometry_path(&Shape {
                custom_paths: paths,
                custom_guides: shape.custom_guides.clone(),
                x: shape.x,
                y: shape.y,
                width: shape.width,
                height: shape.height,
                ..Shape::default()
            })
            .unwrap_or_default()
        };
        let those = |keep: &dyn Fn(&CustomGeometryPath) -> bool| {
            outline(paths.iter().filter(|path| keep(path)).cloned().collect())
        };
        return ShapeLayers {
            filled: Some(those(&|path| !path.unfilled)),
            outline: Some(those(&|path| !path.unstroked)),
            shades: paths
                .iter()
                .filter(|path| path.shade != 0.0)
                .map(|path| (outline(vec![path.clone()]), path.shade))
                .collect(),
        };
    }
    let guides = resolved_guides(preset_guides(&shape.preset), shape);
    let shades = SHADES
        .iter()
        .filter(|(name, ..)| *name == shape.preset)
        .filter_map(|(_, shade, path)| {
            let d = custom_geometry_path(&Shape {
                custom_paths: parse_path(path),
                custom_guides: guides.clone(),
                x: shape.x,
                y: shape.y,
                width: shape.width,
                height: shape.height,
                ..Shape::default()
            })?;
            Some((d, *shade))
        })
        .collect();
    ShapeLayers {
        shades,
        ..ShapeLayers::default()
    }
}

fn parse_path(source: &str) -> Vec<CustomGeometryPath> {
    let mut path = CustomGeometryPath {
        unfilled: false,
        unstroked: false,
        shade: 0.0,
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
            "Q" => (|| Some(CustomGeometryCommand::Quadratic(vec![point()?, point()?])))(),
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
