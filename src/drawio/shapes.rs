//! What a style's shape name draws.
//!
//! `canonical_shape` resolves the name draw.io writes onto one this module
//! draws, and `shape_paths` builds that shape's geometry in its own box.
//!
//! Many shapes follow the drawing code of mxGraph and draw.io (Apache-2.0)
//! closely: their settings, defaults, proportions and the order of their lines.
//! The half circle and the pointed oval are modelled on draw.io's stencil library,
//! which has terms of its own.
//! See `THIRD_PARTY_NOTICES.md`.

use super::*;

/// Whether draw.io registers a shape under this name without a library prefix.
///
/// draw.io matches shape names exactly, so `umlLifeline` draws a lifeline while
/// `umllifeline`, a flowchart stencil's short name such as `terminator` or
/// `pie`, and an invented one such as `diamond` all draw its default
/// rectangle. The list is what draw.io itself draws, checked name by name
/// against its export; `ext`, `image`, `label`, `text` and `group` are
/// rectangles there too and are resolved further by their own style settings,
/// and `flexArrow` and `filledEdge` are connector shapes.
pub(super) fn registered_bare_shape(name: &str) -> bool {
    matches!(
        name,
        "actor"
            | "arrow"
            | "associativeEntity"
            | "callout"
            | "card"
            | "cloud"
            | "collate"
            | "component"
            | "connector"
            | "corner"
            | "cross"
            | "crossbar"
            | "cube"
            | "curlyBracket"
            | "cylinder"
            | "cylinder2"
            | "cylinder3"
            | "dataStorage"
            | "datastore"
            | "delay"
            | "dimension"
            | "display"
            | "document"
            | "doubleArrow"
            | "doubleEllipse"
            | "ellipse"
            | "endState"
            | "folder"
            | "hexagon"
            | "internalStorage"
            | "isoCube"
            | "isoCube2"
            | "isoRectangle"
            | "line"
            | "lineEllipse"
            | "link"
            | "lollipop"
            | "loopLimit"
            | "manualInput"
            | "message"
            | "module"
            | "note"
            | "note2"
            | "offPageConnector"
            | "or"
            | "orEllipse"
            | "parallelMarker"
            | "parallelogram"
            | "partialRectangle"
            | "pipe"
            | "plus"
            | "process"
            | "process2"
            | "providedRequiredInterface"
            | "requiredInterface"
            | "requires"
            | "rhombus"
            | "singleArrow"
            | "sortShape"
            | "startState"
            | "step"
            | "sumEllipse"
            | "swimlane"
            | "switch"
            | "table"
            | "tableRow"
            | "tape"
            | "tapeData"
            | "tee"
            | "transparent"
            | "trapezoid"
            | "triangle"
            | "umlActor"
            | "umlBoundary"
            | "umlControl"
            | "umlDestroy"
            | "umlEntity"
            | "umlFrame"
            | "umlLifeline"
            | "umlState"
            | "waypoint"
            | "wire"
            | "xor"
            | "flexArrow"
            | "filledEdge"
            | "ext"
            | "image"
            | "label"
            | "text"
            | "group"
            | "rect"
            | "rectangle"
            | ""
    )
}

/// Resolve draw.io's shape aliases onto the small set this module draws.
///
/// Shape-library names (`shape=mxgraph.<library>.<name>`) are matched on their
/// last segment where the library is one whose shapes are plain flowchart or
/// basic geometry; everything else falls through to the caller's placeholder.
pub(super) fn canonical_shape(name: &str) -> Option<&'static str> {
    // draw.io draws these basic shapes in code under their library names only;
    // the short names are not registered and fall back to a rectangle there.
    match name {
        "mxgraph.basic.half_circle" => return Some("basicHalfCircle"),
        "mxgraph.basic.plaque_frame" => return Some("basicPlaqueFrame"),
        "mxgraph.basic.pyramid" => return Some("basicPyramid"),
        // Connector shapes, which draw nothing on a vertex.
        "mxgraph.arrows2.wedgearrow"
        | "mxgraph.arrows2.wedgearrowdashed"
        | "mxgraph.arrows2.wedgearrowdashed2" => return Some("edgeShape"),
        "mxgraph.basic.rect" => return Some("basicRect"),
        "mxgraph.basic.donut" => return Some("basicDonut"),
        "mxgraph.basic.pointed_oval" => return Some("basicPointedOval"),
        "mxgraph.basic.octagon2" => return Some("basicOctagon"),
        "mxgraph.basic.diag_snip_rect" => return Some("basicDiagSnipRect"),
        "mxgraph.basic.diag_round_rect" => return Some("basicDiagRoundRect"),
        "mxgraph.basic.three_corner_round_rect" => return Some("basicThreeCornerRoundRect"),
        "mxgraph.basic.corner_round_rect" => return Some("basicCornerRoundRect"),
        "mxgraph.basic.plaque" => return Some("basicPlaque"),
        "mxgraph.basic.cross2" => return Some("basicCross"),
        "mxgraph.basic.frame" => return Some("basicFrame"),
        "mxgraph.basic.layered_rect" => return Some("basicLayeredRect"),
        "mxgraph.basic.acute_triangle" => return Some("basicAcuteTriangle"),
        "mxgraph.basic.rounded_frame" => return Some("basicRoundedFrame"),
        "mxgraph.basic.frame_corner" => return Some("basicFrameCorner"),
        "mxgraph.basic.diag_stripe" => return Some("basicDiagStripe"),
        "mxgraph.basic.4_point_star_2" => return Some("basicFourPointStar"),
        "mxgraph.basic.wave2" => return Some("basicWave"),
        "mxgraph.basic.cone2" => return Some("basicCone"),
        "mxgraph.basic.shaded_button" => return Some("basicShadedButton"),
        "mxgraph.flowchart.document2" => return Some("flowchartDocument2"),
        "mxgraph.basic.patternfillrect" => return Some("patternFillRect"),
        // The basic library's isometric cube is draw.io's isoCube2, not a cube.
        "mxgraph.basic.isocube" => return Some("isoCube2"),
        "mxgraph.arrows2.quadarrow" => return Some("quadArrow"),
        "mxgraph.arrows2.calloutarrow" => return Some("calloutArrow"),
        "mxgraph.arrows2.calloutdoublearrow" => return Some("calloutDoubleArrow"),
        "mxgraph.arrows2.calloutquadarrow" => return Some("calloutQuadArrow"),
        "mxgraph.arrows2.sharparrow" => return Some("sharpArrow"),
        "mxgraph.arrows2.stripedarrow" => return Some("stripedArrow"),
        "mxgraph.arrows2.sharparrow2" => return Some("sharpArrow2"),
        "mxgraph.arrows2.bendarrow" => return Some("bendArrow"),
        "mxgraph.arrows2.tailedarrow" => return Some("tailedArrow"),
        "mxgraph.arrows2.tailednotchedarrow" => return Some("tailedNotchedArrow"),
        "mxgraph.arrows2.triadarrow" => return Some("triadArrow"),
        "mxgraph.arrows2.benddoublearrow" => return Some("bendDoubleArrow"),
        "mxgraph.arrows2.calloutdouble90arrow" => return Some("calloutDouble90Arrow"),
        _ => {}
    }
    if let Some(stencil) = flowchart_shape(name) {
        return Some(stencil);
    }
    let tail = name.rsplit('.').next().unwrap_or(name);
    let library_shape = name.starts_with("mxgraph.flowchart.")
        || name.starts_with("mxgraph.basic.")
        || name.starts_with("mxgraph.arrows.")
        || name.starts_with("mxgraph.floorplan.");
    let candidate = if library_shape { tail } else { name };
    Some(match candidate {
        // draw.io's `arrow` and `connector` are connector shapes that draw
        // nothing on a vertex; the flowchart library's connector is a circle.
        "arrow" | "connector" if !library_shape => "edgeShape",
        "" | "rect" | "rectangle" | "box" | "rounded_rectangle" | "rounded_rectangle_2" => {
            "rectangle"
        }
        "ellipse" | "oval" | "circle" | "start_1" | "start_2" | "terminator"
        | "on-page_reference" | "connector" => "ellipse",
        "doubleellipse" | "double_ellipse" => "doubleEllipse",
        "rhombus" | "diamond" | "decision" | "sort" => "rhombus",
        "triangle" | "isometric_triangle" => "triangle",
        "hexagon" | "preparation" => "hexagon",
        "parallelogram" | "data" | "input_output" => "parallelogram",
        "trapezoid" | "manual_operation" => "trapezoid",
        "step" | "sequential_data" => "step",
        "process" | "process2" | "predefined_process" | "subprocess" => "process",
        // draw.io's own `cylinder` is its older shape, whose caps are a fifth
        // of its height; `cylinder3` and the rest take `size`.
        "cylinder" if !library_shape => "mxCylinder",
        "datastore" if !library_shape => "dataStore",
        "cylinder" | "cylinder2" | "cylinder3" | "datastore" | "database" | "direct_data"
        | "stored_data" => "cylinder",
        "cloud" | "cloud_1" | "cloud_2" => "cloud",
        "document" | "document_1" | "document_2" => "document",
        "multidocument" | "multi-document" | "multipledocuments" => "multiDocument",
        "note" | "note2" | "annotation_1" | "annotation_2" => "note",
        "card" | "punched_card" => "card",
        "internalstorage" | "internal_storage" => "internalStorage",
        "isocube" if !library_shape => "isoCube",
        "cube" | "isocube" => "cube",
        "tape" | "paper_tape" | "sequential_access_storage" => "tape",
        "actor" | "user" => "actor",
        "umlactor" => "umlActor",
        "or" | "summing_junction_2" => "or",
        "xor" => "xor",
        "datastorage" | "storage" | "direct_access_storage" => "dataStorage",
        "delay" => "delay",
        "display" => "display",
        "manualinput" | "manual_input" => "manualInput",
        "offpageconnector" | "off-page_reference" => "offPageConnector",
        "looplimit" | "loop_limit" => "loopLimit",
        "collate" | "collate_1" => "collate",
        "extract" | "extract_1" | "extract_or_measurement" => "extract",
        "merge" | "merge_1" | "merge_or_storage" => "merge",
        "cross" => "cross",
        "singlearrow" | "arrow" => "singleArrow",
        "doublearrow" => "doubleArrow",
        "swimlane" => "swimlane",
        // `group` is a named style (no fill, no stroke), not a shape: draw.io
        // has no shape by that name and draws its default rectangle, so a
        // group given a stroke colour shows its border.
        "group" => "rectangle",
        "umllifeline" | "lifeline" => "umlLifeline",
        "umlframe" | "frame" => "umlFrame",
        "message" | "envelope" => "message",
        "callout" => "callout",
        "text" => "text",
        // mxLabel is a rectangle that carries an icon beside its text, not a
        // bare label: it draws its fill and border like any other shape.
        "label" => "rectangle",
        "image" => "image",
        "line" | "hline" => "line",
        "waypoint" => "waypoint",
        // Floor plan walls and openings are geometry rather than stencils, so
        // draw.io implements them in code and this module can too.
        "wall" => "wall",
        "wallcorner" => "wallCorner",
        "window" => "window",
        "doorleft" => "doorLeft",
        "doorright" => "doorRight",
        "doordouble" => "doorDouble",
        "wallu" => "wallU",
        // A cloud service tile is a plain box; the glyph it carries is named
        // separately by the style and drawn on top of it.
        "mxgraph.aws4.resourceicon" | "mxgraph.aws4.producticon" | "mxgraph.aws4.group" => {
            "rectangle"
        }
        "mxgraph.gcp2.doublerect" => "doubleRect",
        // A BPMN activity is a box whose corner style and size the style names
        // itself rather than through `rounded`.
        "mxgraph.bpmn.task"
        | "mxgraph.bpmn.task2"
        | "mxgraph.bpmn.activity"
        | "mxgraph.bpmn2.task" => "bpmnTask",
        "mxgraph.bpmn.conversation" | "mxgraph.bpmn.conversation2" => "bpmnConversation",
        // A BPMN 2.0 pool is a swimlane that can carry a collection's bars.
        "mxgraph.bpmn.swimlane" => "swimlane",
        "mxgraph.arrows2.arrow" => "arrows2Arrow",
        "startstate" => "startState",
        "component" => "component",
        // Plain style names draw.io registers without a library prefix.
        "umldestroy" => "umlDestroy",
        "lollipop" => "lollipop",
        "requiredinterface" => "requiredInterface",
        "corner" => "corner",
        "switch" => "switch",
        "module" => "module",
        "crossbar" => "crossbar",
        "dimension" => "dimension",
        "partconcellipse" => "partConcEllipse",
        "umlboundary" => "umlBoundary",
        "umlentity" => "umlEntity",
        "umlcontrol" => "umlControl",
        "sortshape" => "sortShape",
        "lineellipse" => "lineEllipse",
        "parallelmarker" => "parallelMarker",
        "tee" => "tee",
        // Connector shapes put on a vertex: draw.io draws them along an edge's
        // points, so on a vertex only the label shows.
        "flexarrow" | "link" | "fillededge" | "arrow_connector" | "pipe" | "wire" => "edgeShape",
        // A box with neither fill nor border, which draw.io uses as a handle.
        "transparent" => "edgeShape",
        "associativeentity" => "associativeEntity",
        "sumellipse" => "sumEllipse",
        "orellipse" => "orEllipse",
        "tapedata" => "tapeData",
        "providedrequiredinterface" => "providedRequiredInterface",
        "requires" => "requires",
        // The AWS 3D set's flat connectors, which lie on the ground rather than
        // standing on a box.
        "mxgraph.aws3d.dashedarrowlessedge" => "isometricDashedEdge",
        "mxgraph.aws3d.dashededge" => "isometricDashedEdgeOne",
        "mxgraph.aws3d.dashededgedouble" => "isometricDashedEdgeTwo",
        "mxgraph.aws3d.arrowne" => "isometricArrowNE",
        "mxgraph.aws3d.arrowse" => "isometricArrowSE",
        "mxgraph.aws3d.arrowsw" => "isometricArrowSW",
        "mxgraph.aws3d.arrownw" => "isometricArrowNW",
        "mxgraph.aws3d.arrowlessne" => "isometricArrowlessNE",
        "arc" => "basicArc",
        "pie" => "pie",
        "drop" => "drop",
        "obtuse_triangle" => "obtuseTriangle",
        "polygon" => "polyShape",
        "mxgraph.mockup.markup.line" => "mockupLine",
        "mxgraph.mockup.buttons.button" => "mockupButton",
        "mxgraph.mockup.forms.checkbox" => "mockupCheckbox",
        "mxgraph.bootstrap.x" => "crossLines",
        "mxgraph.er.entity" => "erEntity",
        "mxgraph.er.has" => "erHas",
        "mxgraph.arrows2.twowayarrow" => "twoWayArrow",
        "mxgraph.arrows2.jumpinarrow" => "jumpInArrow",
        "mxgraph.arrows2.stylisedarrow" => "stylisedArrow",
        "mxgraph.dfd.datastoreid" => "dataStoreId",
        "mxgraph.sysml.accevent" => "sysmlAcceptEvent",
        "mxgraph.sysml.callbehact" => "sysmlCallBehaviour",
        "umlstate" => "umlState",
        "mxgraph.bpmn.data" | "mxgraph.bpmn.data2" => "bpmnData",
        // A composite shape with no sub-shapes named is the rectangle it
        // stands on, which is how draw.io's own templates use it.
        "ext" => "rectangle",
        "mxgraph.aws4.groupcenter" => "rectangle",
        "mxgraph.sysml.compstate" => "sysmlCompositeState",
        "mxgraph.mockup.text.callout" => "mockupTextCallout",
        "mxgraph.sysml.actparamnode" => "sysmlParameterNode",
        "mxgraph.sysml.itemflow" => "sysmlItemFlow",
        "mxgraph.pid2misc.column" => "pidColumn",
        "mxgraph.pid2valves.valve" => "pidValve",
        "mxgraph.lean_mapping.timeline" => "leanTimeBar",
        // SysML draws its activity and flow nodes in code rather than as
        // stencils. Each is a rounded body with square ports let into it.
        "mxgraph.sysml.package" => "sysmlPackage",
        "mxgraph.sysml.flowfinal" => "sysmlFlowFinal",
        "mxgraph.sysml.iscontrol" => "sysmlIsControl",
        "mxgraph.sysml.objflowl" => "sysmlObjectFlowLeft",
        "mxgraph.sysml.objflowr" => "sysmlObjectFlowRight",
        "mxgraph.sysml.itemflowleft" => "sysmlItemFlowLeft",
        "mxgraph.sysml.itemflowright" => "sysmlItemFlowRight",
        "mxgraph.sysml.paramdgm" => "sysmlParametricDiagram",
        "mxgraph.sysml.port1" => "sysmlPort",
        "isorectangle" => "isoRectangle",
        "isocube2" => "isoCube2",
        "curlybracket" => "curlyBracket",
        "mxgraph.infographic.ribbonsimple" => "ribbonSimple",
        "mxgraph.infographic.barcallout" => "barCallout",
        "rectcallout" => "rectCallout",
        "roundrectcallout" => "roundRectCallout",
        "mxgraph.infographic.cylinder" => "infographicCylinder",
        "mxgraph.infographic.shadedcube" => "shadedCube",
        "mxgraph.mockup.markup.curlybrace" => "curlyBrace",
        "mxgraph.arrows2.uturnarrow" => "uTurnArrow",
        "stairs" => "stairs",
        "stairsrest" => "stairsRest",
        "room" => "room",
        "doorbypass" => "doorBypass",
        "mxgraph.bootstrap.rrect" => "bootstrapRoundRect",
        "mxgraph.bootstrap.checkbox" => "bootstrapCheckbox",
        "mxgraph.bootstrap.horlines" => "horLines",
        // A button rounded on one edge only, so that a row or column of them
        // reads as one control. Every library draws these the same way.
        "mxgraph.bootstrap.topbutton" | "mxgraph.mockup.containers.topbutton" => "topButton",
        "mxgraph.bootstrap.bottombutton" | "mxgraph.mockup.containers.bottombutton" => {
            "bottomButton"
        }
        "mxgraph.bootstrap.leftbutton"
        | "mxgraph.mockup.leftbutton"
        | "mxgraph.mockup.containers.leftbutton" => "leftButton",
        "mxgraph.bootstrap.rightbutton"
        | "mxgraph.mockup.rightbutton"
        | "mxgraph.mockup.containers.rightbutton" => "rightButton",
        "mxgraph.mockup.rrect"
        | "mxgraph.mockup.misc.rrect"
        | "mxgraph.mockup.forms.rrect"
        | "mxgraph.mockup.containers.rrect" => "bootstrapRoundRect",
        // A rectangle inset from its own box by the margins the style names.
        "mxgraph.mockup.containers.marginrect" => "marginRoundRect",
        "mxgraph.mockup.containers.marginrect2" | "mxgraph.gmdl.marginrect" => "marginRect",
        // A box open along the bottom, for the top of a form field.
        "mxgraph.mockup.forms.urect" => "uRect",
        // An anchor is a handle to draw connectors from; it has no outline of
        // its own, which is why draw.io paints nothing for one.
        "mxgraph.bootstrap.anchor"
        | "mxgraph.mockup.anchor"
        | "mxgraph.mockup.misc.anchor"
        | "mxgraph.mockup.forms.anchor"
        | "mxgraph.mockup.containers.anchor"
        | "mxgraph.ios7ui.anchor"
        | "mxgraph.android.anchor" => "group",
        "mxgraph.mockup.forms.searchbox" => "searchBox",
        "mxgraph.mockup.forms.combobox" => "comboBox",
        "mxgraph.mockup.graphics.simpleicon" => "simpleIcon",
        "mxgraph.mockup.graphics.icongrid" => "iconGrid",
        "mxgraph.lean_mapping.outside_sources" => "outsideSources",
        "mxgraph.lean_mapping.manufacturing_process" => "manufacturingProcess",
        "mxgraph.lean_mapping.schedule" => "rectangle",
        "mxgraph.lean_mapping.data_box" => "dataBox",
        "mxgraph.lean_mapping.push_arrow" => "pushArrow",
        "mxgraph.lean_mapping.physical_pull" => "physicalPull",
        "mxgraph.lean_mapping.inventory_box" => "inventoryBox",
        "mxgraph.lean_mapping.timeline2" => "leanTimeline",
        "mxgraph.lean_mapping.fifo_lane" => "fifoLane",
        "mxgraph.ios7ui.horlines" => "horLines",
        "mxgraph.ios7ui.phone" => "iosPhone",
        "mxgraph.ios7ui.icongrid" => "iosIconGrid",
        "mxgraph.rackgeneral.container" | "mxgraph.rack.general.1u_rack_unit" => "rackContainer",
        "mxgraph.rackgeneral.horcableduct" => "rackCableDuct",
        "mxgraph.rackgeneral.shelf" => "rackShelf",
        // draw.io's `plus` is a box with a cross drawn inside it. The basic
        // library has no shape by that name, so there it is a rectangle.
        "plus" if !library_shape => "plus",
        "folder" | "umlpackage" | "package" => "folder",
        "endstate" => "endState",
        "partialrectangle" => "partialRectangle",
        // A table is a swimlane: a title band over the rows it holds, and each
        // row is one too, with no band of its own.
        "table" | "tablerow" => "swimlane",
        _ => return None,
    })
}

/// Build the geometry for one shape in its own upright bounding box.
///
/// Returns `None` for a name this module does not draw, which the caller turns
/// into a placeholder rectangle plus a warning.
pub(super) fn shape_paths(name: &str, rect: Rect, style: &Style) -> Option<Paths> {
    let Rect { x, y, .. } = rect;
    let (width, height) = (rect.width, rect.height);
    let (right, bottom) = (rect.right(), rect.bottom());
    let (cx, cy) = rect.center();
    Some(match name {
        "rectangle" | "image" | "swimlane" => {
            if style.flag("rounded") {
                Paths::new(rounded_rect_path(rect, corner_radius(rect, style)))
            } else {
                Paths::new(rectangle_path(rect))
            }
        }
        "text" => Paths::new(rectangle_path(rect)),
        "ellipse" => Paths::new(ellipse_path(rect)),
        "doubleEllipse" => {
            // The ring is `margin` wide, or three units plus the stroke, as in
            // draw.io.
            let inset = style.number(
                "margin",
                (width / 5.0)
                    .min(height / 5.0)
                    .min(3.0 + style.number("strokewidth", 1.0).max(0.0)),
            );
            if inset * 2.0 >= width.min(height) {
                return Some(Paths::new(ellipse_path(rect)));
            }
            Paths::with(ellipse_path(rect), vec![ellipse_path(rect.grow(-inset))])
        }
        "rhombus" => Paths::new(corner_path(
            style,
            &[(cx, y), (right, cy), (cx, bottom), (x, cy)],
        )),
        "triangle" => Paths::new(corner_path(style, &[(x, y), (right, cy), (x, bottom)])),
        "hexagon" => {
            let dx = inset_size(style, width, 0.25, 0.5);
            Paths::new(corner_path(
                style,
                &[
                    (x + dx, y),
                    (right - dx, y),
                    (right, cy),
                    (right - dx, bottom),
                    (x + dx, bottom),
                    (x, cy),
                ],
            ))
        }
        "parallelogram" => {
            let dx = inset_size(style, width, 0.2, 1.0);
            Paths::new(corner_path(
                style,
                &[(x, bottom), (x + dx, y), (right, y), (right - dx, bottom)],
            ))
        }
        "trapezoid" => {
            let dx = inset_size(style, width, 0.2, 0.5);
            Paths::new(corner_path(
                style,
                &[(x, bottom), (x + dx, y), (right - dx, y), (right, bottom)],
            ))
        }
        "step" => {
            let dx = inset_size(style, width, 0.2, 1.0);
            Paths::new(corner_path(
                style,
                &[
                    (x, y),
                    (right - dx, y),
                    (right, cy),
                    (right - dx, bottom),
                    (x, bottom),
                    (x + dx, cy),
                ],
            ))
        }
        "process" => {
            let mut dx = if style.flag("fixedsize") {
                style.number("size", 0.1).clamp(0.0, width)
            } else {
                width * style.number("size", 0.1).clamp(0.0, 1.0)
            };
            if style.flag("rounded") {
                // The bars keep clear of the rounded corners.
                let arc = style.number("arcsize", 15.0) / 100.0;
                dx = dx.max(width.min(height) * arc);
            }
            let dx = dx.round();
            let outline = if style.flag("rounded") {
                rounded_rect_path(rect, corner_radius(rect, style))
            } else {
                rectangle_path(rect)
            };
            Paths::with(
                outline,
                vec![
                    line_path((x + dx, y), (x + dx, bottom)),
                    line_path((right - dx, y), (right - dx, bottom)),
                ],
            )
        }
        "cylinder" => {
            let dy = style.number("size", 15.0).min(height / 2.0).max(0.0);
            if dy == 0.0 {
                // draw.io draws a plain box then.
                return Some(Paths::new(rectangle_path(rect)));
            }
            let rx = width / 2.0;
            let arc = |sweep: u8, to_x: f64, to_y: f64| {
                format!("A {} {} 0 0 {sweep} {} {}", n(rx), n(dy), n(to_x), n(to_y))
            };
            let low = bottom - dy;
            let body = format!("L {} {} {} Z", n(right), n(low), arc(1, x, low));
            if style.get("lid") == Some("0") {
                // Without its lid the cylinder is open: the top edge dips.
                let rim = arc(0, right, y);
                return Some(Paths::new(format!("M {} {} {rim} {body}", n(x), n(y))));
            }
            let top = y + dy;
            let rim = arc(1, right, top);
            let outline = format!("M {} {} {rim} {body}", n(x), n(top));
            // From the right, as draw.io has it, which a sketch shows.
            let lid = format!("M {} {} {}", n(right), n(top), arc(1, x, top));
            Paths::with(outline, vec![lid])
        }
        // mxCylinder: caps `min(40, round(h / 5))` deep, curved by control
        // points a third of that beyond the box, and a lid curve below the top.
        // A data store is the same with two more lids, half a cap apart, and a
        // cap of an eighth of the height plus the stroke beyond one.
        // The cross stops short of the border by a fifth of the shorter side,
        // and one more unit.
        "plus" => {
            let border = (width / 5.0).min(height / 5.0) + 1.0;
            Paths::with(
                rectangle_path(rect),
                vec![format!(
                    "M {} {} L {} {} M {} {} L {} {}",
                    n(cx),
                    n(y + border),
                    n(cx),
                    n(bottom - border),
                    n(x + border),
                    n(cy),
                    n(right - border),
                    n(cy)
                )],
            )
        }
        "mxCylinder" | "dataStore" => {
            let dy = if name == "dataStore" {
                (height / 2.0)
                    .min((height / 8.0 + 0.5).floor() + style.number("strokewidth", 1.0) - 1.0)
            } else {
                40.0f64.min((height / 5.0 + 0.5).floor())
            };
            let lid = |top: f64| {
                format!(
                    "M {} {} C {} {} {} {} {} {}",
                    n(x),
                    n(top + dy),
                    n(x),
                    n(top + 2.0 * dy),
                    n(right),
                    n(top + 2.0 * dy),
                    n(right),
                    n(top + dy)
                )
            };
            let lids = if name == "dataStore" {
                vec![format!("{} {} {}", lid(y), lid(y + dy / 2.0), lid(y + dy))]
            } else {
                vec![lid(y)]
            };
            Paths::with(
                format!(
                    "M {} {} C {} {} {} {} {} {} L {} {} C {} {} {} {} {} {} Z",
                    n(x),
                    n(y + dy),
                    n(x),
                    n(y - dy / 3.0),
                    n(right),
                    n(y - dy / 3.0),
                    n(right),
                    n(y + dy),
                    n(right),
                    n(bottom - dy),
                    n(right),
                    n(bottom + dy / 3.0),
                    n(x),
                    n(bottom + dy / 3.0),
                    n(x),
                    n(bottom - dy)
                ),
                lids,
            )
        }
        "cloud" => Paths::new(format!(
            "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} Z",
            n(x + 0.25 * width),
            n(y + 0.25 * height),
            n(x + 0.05 * width),
            n(y + 0.25 * height),
            n(x),
            n(y + 0.5 * height),
            n(x + 0.16 * width),
            n(y + 0.55 * height),
            n(x),
            n(y + 0.66 * height),
            n(x + 0.18 * width),
            n(y + 0.9 * height),
            n(x + 0.31 * width),
            n(y + 0.8 * height),
            n(x + 0.4 * width),
            n(bottom),
            n(x + 0.7 * width),
            n(bottom),
            n(x + 0.8 * width),
            n(y + 0.8 * height),
            n(right),
            n(y + 0.8 * height),
            n(right),
            n(y + 0.6 * height),
            n(x + 0.875 * width),
            n(y + 0.5 * height),
            n(right),
            n(y + 0.3 * height),
            n(x + 0.8 * width),
            n(y + 0.1 * height),
            n(x + 0.625 * width),
            n(y + 0.2 * height),
            n(x + 0.5 * width),
            n(y + 0.05 * height),
            n(x + 0.3 * width),
            n(y + 0.05 * height),
            n(x + 0.25 * width),
            n(y + 0.25 * height)
        )),
        "document" => {
            let dy = height * style.number("size", 0.3).clamp(0.0, 1.0);
            Paths::new(format!(
                "M {} {} L {} {} L {} {} Q {} {} {} {} Q {} {} {} {} L {} {} Z",
                n(x),
                n(y),
                n(right),
                n(y),
                n(right),
                n(bottom - dy / 2.0),
                n(x + width * 0.75),
                n(bottom - dy * 1.4),
                n(cx),
                n(bottom - dy / 2.0),
                n(x + width * 0.25),
                n(bottom + dy * 0.4),
                n(x),
                n(bottom - dy / 2.0),
                // draw.io stops here on its way up, which a sketch shows.
                n(x),
                n(y + dy / 2.0)
            ))
        }
        "multiDocument" => {
            let offset = (width.min(height) * 0.1).min(8.0);
            let front = Rect {
                x,
                y: y + offset * 2.0,
                width: width - offset * 2.0,
                height: height - offset * 2.0,
            };
            // Only the top and right edges of the sheets behind are visible, so
            // they are open polylines: closing them would draw a diagonal
            // across the front sheet.
            Paths::with(
                rectangle_path(front),
                vec![
                    polyline_path(&[
                        (x + offset, front.y),
                        (x + offset, y + offset),
                        (right - offset, y + offset),
                        (right - offset, front.bottom()),
                    ]),
                    polyline_path(&[
                        (x + offset * 2.0, y + offset),
                        (x + offset * 2.0, y),
                        (right, y),
                        (right, bottom - offset * 2.0),
                    ]),
                ],
            )
        }
        "note" => {
            let size = style.number("size", 30.0).min(width).min(height).max(0.0);
            let mut paths = Paths::with(
                polygon_path(&[
                    (x, y),
                    (right - size, y),
                    (right, y + size),
                    (right, bottom),
                    (x, bottom),
                ]),
                vec![format!(
                    "M {} {} L {} {} L {} {}",
                    n(right - size),
                    n(y),
                    n(right - size),
                    n(y + size),
                    n(right),
                    n(y + size)
                )],
            );
            // `darkOpacity` tints the turned-down corner.
            paths.shades.push((
                polygon_path(&[
                    (right - size, y),
                    (right - size, y + size),
                    (right, y + size),
                ]),
                style.number("darkopacity", 0.0),
            ));
            paths
        }
        "card" => {
            let size = style.number("size", 30.0).min(width).min(height).max(0.0);
            Paths::new(corner_path(
                style,
                &[
                    (x + size, y),
                    (right, y),
                    (right, bottom),
                    (x, bottom),
                    (x, y + size),
                ],
            ))
        }
        "internalStorage" => {
            // The lines keep clear of rounded corners.
            let arc = if style.flag("rounded") {
                width.min(height) * style.number("arcsize", 15.0) / 100.0
            } else {
                0.0
            };
            let dx = style.number("dx", 20.0).min(width).max(arc);
            let dy = style.number("dy", 20.0).min(height).max(arc);
            Paths::with(
                if style.flag("rounded") {
                    rounded_rect_path(rect, corner_radius(rect, style))
                } else {
                    rectangle_path(rect)
                },
                vec![
                    line_path((x + dx, y), (x + dx, bottom)),
                    line_path((x, y + dy), (right, y + dy)),
                ],
            )
        }
        "cube" => {
            // draw.io's cube shows its front face at the bottom right, with
            // the top and left faces behind it.
            let size = style.number("size", 20.0).min(width).min(height).max(0.0);
            // `darkOpacity` tints the top face and `darkOpacity2` the left.
            let shades = [
                (
                    "darkopacity",
                    [(x, y), (right - size, y), (right, y + size)],
                ),
                (
                    "darkopacity2",
                    [(x, y), (x, bottom - size), (x + size, bottom)],
                ),
            ]
            .into_iter()
            .map(|(key, [a, b, c])| {
                let face = polygon_path(&[a, b, c, (x + size, y + size)]);
                (face, style.number(key, 0.0))
            })
            .collect();
            let mut paths = Paths::with(
                polygon_path(&[
                    (x, y),
                    (right - size, y),
                    (right, y + size),
                    (right, bottom),
                    (x + size, bottom),
                    (x, bottom - size),
                ]),
                vec![
                    format!(
                        "M {} {} L {} {} L {} {}",
                        n(x + size),
                        n(bottom),
                        n(x + size),
                        n(y + size),
                        n(x),
                        n(y)
                    ),
                    line_path((x + size, y + size), (right, y + size)),
                ],
            );
            paths.shades = shades;
            paths
        }
        "tape" => {
            let dy = height * style.number("size", 0.4).clamp(0.0, 1.0);
            Paths::new(format!(
                "M {} {} Q {} {} {} {} Q {} {} {} {} L {} {} Q {} {} {} {} Q {} {} {} {} Z",
                n(x),
                n(y + dy / 2.0),
                n(x + width * 0.25),
                n(y + dy * 1.4),
                n(cx),
                n(y + dy / 2.0),
                n(x + width * 0.75),
                n(y - dy * 0.4),
                n(right),
                n(y + dy / 2.0),
                n(right),
                n(bottom - dy / 2.0),
                n(x + width * 0.75),
                n(bottom - dy * 1.4),
                n(cx),
                n(bottom - dy / 2.0),
                n(x + width * 0.25),
                n(bottom + dy * 0.4),
                n(x),
                n(bottom - dy / 2.0)
            ))
        }
        // UML's stick figure: a filled head over a body, arms and legs drawn
        // as lines, as draw.io's umlActor is.
        "umlActor" => Paths::with(
            ellipse_path(Rect {
                x: x + width / 4.0,
                y,
                width: width / 2.0,
                height: height / 4.0,
            }),
            vec![
                line_path((cx, y + height / 4.0), (cx, y + height * 2.0 / 3.0)),
                // Each arm and leg is drawn outwards from the body.
                [x, right]
                    .map(|hand| line_path((cx, y + height / 3.0), (hand, y + height / 3.0)))
                    .join(" "),
                [x, right]
                    .map(|foot| line_path((cx, y + height * 2.0 / 3.0), (foot, bottom)))
                    .join(" "),
            ],
        ),
        "actor" => {
            let arm = width * 2.0 / 6.0;
            Paths::new(format!(
                "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} Z",
                n(x),
                n(bottom),
                n(x),
                n(y + 0.6 * height),
                n(x),
                n(y + 0.4 * height),
                n(cx),
                n(y + 0.4 * height),
                n(cx - arm),
                n(y + 0.4 * height),
                n(cx - arm),
                n(y),
                n(cx),
                n(y),
                n(cx + arm),
                n(y),
                n(cx + arm),
                n(y + 0.4 * height),
                n(cx),
                n(y + 0.4 * height),
                n(right),
                n(y + 0.4 * height),
                n(right),
                n(y + 0.6 * height),
                n(right),
                n(bottom)
            ))
        }
        "or" => Paths::new(format!(
            "M {} {} Q {} {} {} {} Q {} {} {} {} Z",
            n(x),
            n(y),
            n(right),
            n(y),
            n(right),
            n(cy),
            n(right),
            n(bottom),
            n(x),
            n(bottom)
        )),
        "xor" => Paths::new(format!(
            "M {} {} Q {} {} {} {} Q {} {} {} {} Q {} {} {} {} Z",
            n(x),
            n(y),
            n(right),
            n(y),
            n(right),
            n(cy),
            n(right),
            n(bottom),
            n(x),
            n(bottom),
            n(cx),
            n(cy),
            n(x),
            n(y)
        )),
        "dataStorage" => {
            let size = inset_size(style, width, 0.1, 1.0);
            Paths::new(format!(
                "M {} {} L {} {} Q {} {} {} {} L {} {} Q {} {} {} {} Z",
                n(x + size),
                n(y),
                n(right),
                n(y),
                n(right - size * 2.0),
                n(cy),
                n(right),
                n(bottom),
                n(x + size),
                n(bottom),
                n(x - size),
                n(cy),
                n(x + size),
                n(y)
            ))
        }
        // draw.io rounds the right end with two quadratic curves that start
        // half the height in from the edge.
        "delay" => {
            let start = right - width.min(height / 2.0);
            Paths::new(format!(
                "M {} {} L {} {} Q {} {} {} {} Q {} {} {} {} L {} {} Z",
                n(x),
                n(y),
                n(start),
                n(y),
                n(right),
                n(y),
                n(right),
                n(cy),
                n(right),
                n(bottom),
                n(start),
                n(bottom),
                n(x),
                n(bottom)
            ))
        }
        // draw.io rounds the right end with two quadratic curves half the
        // height deep, and the point never reaches into them.
        "display" => {
            let curve = width.min(height / 2.0);
            let dx = (width * style.number("size", 0.25).max(0.0)).min(width - curve);
            Paths::new(format!(
                "M {} {} L {} {} L {} {} Q {} {} {} {} Q {} {} {} {} L {} {} Z",
                n(x),
                n(cy),
                n(x + dx),
                n(y),
                n(right - curve),
                n(y),
                n(right),
                n(y),
                n(right),
                n(cy),
                n(right),
                n(bottom),
                n(right - curve),
                n(bottom),
                n(x + dx),
                n(bottom)
            ))
        }
        "manualInput" => {
            let size = style.number("size", 30.0).min(height).max(0.0);
            Paths::new(corner_path(
                style,
                &[(x, bottom), (x, y + size), (right, y), (right, bottom)],
            ))
        }
        "offPageConnector" => {
            let size = height * style.number("size", 0.375).clamp(0.0, 1.0);
            Paths::new(corner_path(
                style,
                &[
                    (x, y),
                    (right, y),
                    (right, bottom - size),
                    (cx, bottom),
                    (x, bottom - size),
                ],
            ))
        }
        "loopLimit" => {
            // Cut `size` in from each side and four fifths of that down.
            let size = style
                .number("size", 20.0)
                .min(width / 2.0)
                .min(height)
                .max(0.0);
            Paths::new(corner_path(
                style,
                &[
                    (x + size, y),
                    (right - size, y),
                    (right, y + size * 0.8),
                    (right, bottom),
                    (x, bottom),
                    (x, y + size * 0.8),
                ],
            ))
        }
        "collate" => {
            // draw.io fills and strokes the two halves one after the other.
            let half = |edge: f64| polygon_path(&[(x, edge), (right, edge), (cx, cy)]);
            Paths {
                layers: vec![(half(bottom), true)],
                ..Paths::new(half(y))
            }
        }
        "extract" => Paths::new(polygon_path(&[(cx, y), (right, bottom), (x, bottom)])),
        "merge" => Paths::new(polygon_path(&[(x, y), (right, y), (cx, bottom)])),
        "cross" => {
            // `size` is the thickness of each bar, as a fraction of the
            // shorter side; `arm` is half of it.
            let arm = width.min(height) * style.number("size", 0.2).clamp(0.0, 1.0) / 2.0;
            Paths::new(polygon_path(&[
                (x, cy - arm),
                (cx - arm, cy - arm),
                (cx - arm, y),
                (cx + arm, y),
                (cx + arm, cy - arm),
                (right, cy - arm),
                (right, cy + arm),
                (cx + arm, cy + arm),
                (cx + arm, bottom),
                (cx - arm, bottom),
                (cx - arm, cy + arm),
                (x, cy + arm),
            ]))
        }
        // draw.io's own arrows: the head takes `arrowSize` of the width and the
        // shaft `arrowWidth` of the height, 0.2 and 0.3 unless the style says.
        "singleArrow" => {
            let head = width * style.number("arrowsize", 0.2).clamp(0.0, 1.0);
            let shaft = height * style.number("arrowwidth", 0.3).clamp(0.0, 1.0) / 2.0;
            Paths::new(corner_path(
                style,
                &[
                    (x, cy - shaft),
                    (right - head, cy - shaft),
                    (right - head, y),
                    (right, cy),
                    (right - head, bottom),
                    (right - head, cy + shaft),
                    (x, cy + shaft),
                ],
            ))
        }
        // Both heads take the full `arrowSize`, so past one half they cross.
        "doubleArrow" => {
            let head = width * style.number("arrowsize", 0.2).clamp(0.0, 1.0);
            let shaft = height * style.number("arrowwidth", 0.3).clamp(0.0, 1.0) / 2.0;
            Paths::new(corner_path(
                style,
                &[
                    (x, cy),
                    (x + head, y),
                    (x + head, cy - shaft),
                    (right - head, cy - shaft),
                    (right - head, y),
                    (right, cy),
                    (right - head, bottom),
                    (right - head, cy + shaft),
                    (x + head, cy + shaft),
                    (x + head, bottom),
                ],
            ))
        }
        "line" => Paths::with(String::new(), vec![line_path((x, cy), (right, cy))]),
        "wallU" => {
            let thickness = style
                .number("wallthickness", 10.0)
                .clamp(0.0, (width / 2.0).min(height));
            Paths::new(polygon_path(&[
                (x, bottom),
                (x, y),
                (right, y),
                (right, bottom),
                (right - thickness, bottom),
                (right - thickness, y + thickness),
                (x + thickness, y + thickness),
                (x + thickness, bottom),
            ]))
        }
        "doubleRect" => {
            // Two boxes offset by a fixed eight units, the back one first.
            let offset = 8.0_f64.min(width / 2.0).min(height / 2.0);
            let front = Rect {
                x,
                y,
                width: width - offset,
                height: height - offset,
            };
            Paths::with(
                rounded_rect_path(front, 1.0),
                vec![rounded_rect_path(
                    Rect {
                        x: x + offset,
                        y: y + offset,
                        ..front
                    },
                    1.0,
                )],
            )
        }
        // A BPMN activity is the basic library's rectangle, whose corners the
        // style names one by one. Its marks are drawn after it.
        "bpmnTask" => return shape_paths("basicRect", rect, style),
        "bpmnConversation" => Paths::new(polygon_path(&[
            (x, cy),
            (x + 0.25 * width, y),
            (x + 0.75 * width, y),
            (right, cy),
            (x + 0.75 * width, bottom),
            (x + 0.25 * width, bottom),
        ])),
        // A UML component is a box with two sockets on its left edge.
        "component" => {
            let jetty_width = style.number("jettywidth", 32.0).clamp(0.0, width);
            let jetty_height = style.number("jettyheight", 12.0).clamp(0.0, height);
            let (x0, x1) = (x + jetty_width / 2.0, x + jetty_width);
            let y0 = y + 0.3 * height - jetty_height / 2.0;
            let y1 = y + 0.7 * height - jetty_height / 2.0;
            Paths::with(
                polygon_path(&[
                    (x0, y),
                    (right, y),
                    (right, bottom),
                    (x0, bottom),
                    (x0, y1 + jetty_height),
                    (x, y1 + jetty_height),
                    (x, y1),
                    (x0, y1),
                    (x0, y0 + jetty_height),
                    (x, y0 + jetty_height),
                    (x, y0),
                    (x0, y0),
                ]),
                vec![
                    polyline_path(&[
                        (x0, y0),
                        (x1, y0),
                        (x1, y0 + jetty_height),
                        (x0, y0 + jetty_height),
                    ]),
                    polyline_path(&[
                        (x0, y1),
                        (x1, y1),
                        (x1, y1 + jetty_height),
                        (x0, y1 + jetty_height),
                    ]),
                ],
            )
        }
        // A folder, which is also how UML draws a package: a tab over a box.
        "folder" => {
            let tab = folder_tab(rect, style);
            let top = tab.bottom();
            let left = style.get("tabposition") == Some("left");
            // The tab stands open on the box, whose top edge closes it.
            let mut path = Paths::new(format!(
                "{} {}",
                polyline_path(&[
                    (tab.x, top),
                    (tab.x, y),
                    (tab.right(), y),
                    (tab.right(), top)
                ]),
                polygon_path(&[(x, top), (right, top), (right, bottom), (x, bottom)])
            ));
            if style.flag("rounded") {
                // The box below the tab is rounded, and the tab stands clear of
                // its corner. `arcSize` is the radius itself here, or a share of
                // the shorter side.
                let arc = shape_arc(style, rect)
                    .min(width / 2.0)
                    .min((bottom - top) / 2.0);
                let reach = tab.width.max(arc).min(width - arc);
                let (from, to) = if left {
                    (x + arc, x + reach)
                } else {
                    (right - reach, right - arc)
                };
                let corner = |to: (f64, f64)| {
                    format!("A {} {} 0 0 1 {} {}", n(arc), n(arc), n(to.0), n(to.1))
                };
                path.outline = format!(
                    "{} M {} {} {} L {} {} {} L {} {} {} L {} {} {} Z",
                    polyline_path(&[(from, top), (from, y), (to, y), (to, top)]),
                    n(x),
                    n(top + arc),
                    corner((x + arc, top)),
                    n(right - arc),
                    n(top),
                    corner((right, top + arc)),
                    n(right),
                    n(bottom - arc),
                    corner((right - arc, bottom)),
                    n(x + arc),
                    n(bottom),
                    corner((x, bottom - arc))
                );
            }
            if style.get("foldersymbol") == Some("triangle") {
                path.decorations.push(format!(
                    "M {} {} L {} {} L {} {} Z",
                    n(right - 30.0),
                    n(top + 20.0),
                    n(right - 20.0),
                    n(top + 10.0),
                    n(right - 10.0),
                    n(top + 20.0)
                ));
            }
            path
        }
        // A segment of a ring, between two angles measured from the top.
        "partConcEllipse" => {
            let start = style.number("startangle", 0.25).clamp(0.0, 1.0) * 2.0 * PI;
            let end = style.number("endangle", 0.75).clamp(0.0, 1.0) * 2.0 * PI;
            let inner = 1.0 - style.number("arcwidth", 0.5).clamp(0.0, 1.0);
            let (rx, ry) = (width / 2.0, height / 2.0);
            let (rx2, ry2) = (rx * inner, ry * inner);
            let mut span = end - start;
            if span < 0.0 {
                span += 2.0 * PI;
            }
            let large = u8::from(span >= PI);
            let outer_at = |angle: f64| (x + rx + angle.sin() * rx, y + ry - angle.cos() * ry);
            let inner_at = |angle: f64| (x + rx + angle.sin() * rx2, y + ry - angle.cos() * ry2);
            Paths::new(format!(
                "M {} {} A {} {} 0 {large} 1 {} {} L {} {} A {} {} 0 {large} 0 {} {} Z",
                n(outer_at(start).0),
                n(outer_at(start).1),
                n(rx),
                n(ry),
                n(outer_at(end).0),
                n(outer_at(end).1),
                n(inner_at(end).0),
                n(inner_at(end).1),
                n(rx2),
                n(ry2),
                n(inner_at(start).0),
                n(inner_at(start).1)
            ))
        }
        // An activity parameter node: two open frames with the parameter boxes
        // let into their sides.
        "sysmlPackage" => {
            // The name stands in a tab with its lower corner cut off, `labelX`
            // wide and 20 high.
            let tab = style.number("labelx", 90.0).trunc().min(width);
            let mut lines = Vec::new();
            if tab > 20.0 {
                lines.push(polyline_path(&[
                    (x, y + 20.0),
                    (x + tab - 10.0, y + 20.0),
                    (x + tab, y + 10.0),
                    (x + tab, y),
                ]));
            }
            Paths::with(rectangle_path(rect), lines)
        }
        "sysmlParameterNode" => {
            let near = (width * 0.35).max(70.0);
            let far = (width * 0.65).min(width - 10.0);
            let port = |at: f64, share: f64| {
                rectangle_path(Rect {
                    x: at,
                    y: y + height * share - 10.0,
                    width: 20.0,
                    height: 20.0,
                })
            };
            let mut ports = format!(
                "{} {} {}",
                port(x, 0.35),
                port(x, 0.65),
                port(right - 20.0, 0.5)
            );
            // The name band across the top, when there is room for one.
            let banner = 50.0_f64.min(width);
            if banner > 20.0 {
                ports.push(' ');
                ports.push_str(&polygon_path(&[
                    (x + 10.0, y + 20.0),
                    (x + banner - 10.0, y + 20.0),
                    (x + banner, y + 10.0),
                    (x + banner, y),
                    (x + 10.0, y),
                ]));
            }
            Paths::with(
                ports,
                vec![
                    polyline_path(&[
                        (x + near, bottom),
                        (x + 10.0, bottom),
                        (x + 10.0, y),
                        (x + near, y),
                    ]),
                    polyline_path(&[
                        (x + far, bottom),
                        (right - 10.0, bottom),
                        (right - 10.0, y),
                        (x + far, y),
                    ]),
                ],
            )
        }
        // An item flow: a box with a port let into whichever side the flow
        // enters by.
        "sysmlItemFlow" => {
            let direction = style.text("flowdir", "none");
            let port = |at: f64, top: f64| {
                rectangle_path(Rect {
                    x: at,
                    y: top,
                    width: 20.0,
                    height: 20.0,
                })
            };
            let (body, socket) = match direction.as_str() {
                "n" => (
                    Rect {
                        y: y + 10.0,
                        height: height - 10.0,
                        ..rect
                    },
                    Some(port(cx - 10.0, y)),
                ),
                "s" => (
                    Rect {
                        height: height - 10.0,
                        ..rect
                    },
                    Some(port(cx - 10.0, bottom - 20.0)),
                ),
                "w" => (
                    Rect {
                        x: x + 10.0,
                        width: width - 10.0,
                        ..rect
                    },
                    Some(port(x, cy - 10.0)),
                ),
                "e" => (
                    Rect {
                        width: width - 10.0,
                        ..rect
                    },
                    Some(port(right - 20.0, cy - 10.0)),
                ),
                _ => (rect, None),
            };
            Paths::new(match socket {
                Some(socket) => format!("{} {}", rectangle_path(body), socket),
                None => rectangle_path(body),
            })
        }
        // A process column: a vessel with a domed end at each side, and the
        // internals its type asks for stacked up the middle.
        "pidColumn" => {
            let height = height.max(30.0);
            let bottom = y + height;
            let shell = format!(
                "M {} {} A {} 15 0 0 1 {} {} L {} {} A {} 15 0 0 1 {} {} Z",
                n(x),
                n(y + 15.0),
                n(width * 0.5),
                n(right),
                n(y + 15.0),
                n(right),
                n(bottom - 15.0),
                n(width * 0.5),
                n(x),
                n(bottom - 15.0)
            );
            let range = height - 50.0;
            let mut internals = Vec::new();
            let column_type = style.text("columntype", "common");
            // The internals repeat up the middle of the vessel, centred in
            // whatever room is left between its two domed ends.
            let step = match column_type.as_str() {
                "fixed" => width * 1.2,
                "tray" => width * 0.2,
                _ => 0.0,
            };
            if step > 0.0 && range > 0.0 {
                let offset = (range % step) * 0.5 + 25.0;
                let mut at = 0.0;
                while at <= range - step && internals.len() < 512 {
                    let top = y + at + offset;
                    if column_type == "tray" {
                        internals.push(line_path((x, top), (right, top)));
                    } else {
                        let (near, far) = (top + step * 0.1, top + step * 0.9);
                        internals.push(line_path((x, near), (right, near)));
                        internals.push(line_path((x, far), (right, far)));
                        internals.push(line_path((x, near), (right, far)));
                        internals.push(line_path((x, far), (right, near)));
                    }
                    at += step;
                }
            }
            Paths::with(shell, internals)
        }
        // A valve: two triangles meeting at their points.
        "pidValve" => Paths::new(format!(
            "{} {}",
            polygon_path(&[(x, y), (cx, cy), (x, bottom)]),
            polygon_path(&[(right, y), (cx, cy), (right, bottom)])
        )),
        // A lead time bar: the wave a value stream map draws its times along,
        // stepping up and down once per time the style lists.
        "leanTimeBar" => {
            let spec = style.text("maintext", "20,Time 1,50,Time 2,30,Time 3");
            let times = spec
                .split(',')
                .step_by(2)
                .filter_map(|part| part.trim().parse::<f64>().ok())
                .filter(|value| value.is_finite() && *value > 0.0)
                .take(256)
                .collect::<Vec<_>>();
            let total = times.iter().sum::<f64>();
            if times.is_empty() || total <= 0.0 {
                return Some(Paths::new(String::new()));
            }
            let band = style.number("fontsize", 12.0) * 1.5;
            let mut points = vec![(x, bottom)];
            let mut at = x;
            for (index, time) in times.iter().enumerate() {
                at += time / total * width;
                // The times alternate between the low and the high rail.
                let (from, to) = if index % 2 == 0 {
                    (bottom, y + band)
                } else {
                    (y + band, bottom)
                };
                points.push((at, from));
                points.push((at, to));
            }
            Paths::fill_only(String::new(), vec![polyline_path(&points)])
        }
        // A composite state: a rounded box with a band across the top for its
        // name, and the regions inside it divided by a dashed line.
        "sysmlCompositeState" => {
            let band = (style.number("fontsize", 12.0) * 1.5).min(height);
            Paths::with(
                rounded_rect_path(rect, 10.0),
                vec![line_path((x, y + band), (right, y + band))],
            )
        }
        // A label on a leader line, pointing back at whatever it names.
        "mockupTextCallout" => {
            let font = style.number("textsize", 17.0).max(1.0);
            let band = font * 1.5;
            // draw.io sizes the label box to the text it carries; the same
            // measurement is used here so the leader starts in the same place.
            let text = style.text("linktext", "Callout");
            let span = text
                .chars()
                .map(|character| font * text_advance_factor(character))
                .sum::<f64>()
                * 1.2;
            let span = if span <= 0.0 { 70.0 } else { span.min(width) };
            let north = !style.text("calldir", "NW").starts_with('S');
            let west = style.text("calldir", "NW").ends_with('W');
            let (near, far) = if west {
                (x, x + span)
            } else {
                (right - span, right)
            };
            let (band_top, tail_y) = if north {
                (y, y + band)
            } else {
                (bottom - band, bottom - band)
            };
            let point = (if west { right } else { x }, if north { bottom } else { y });
            let label = Rect {
                x: near,
                y: band_top,
                width: span,
                height: band,
            };
            match style.text("callstyle", "line").as_str() {
                "rect" | "roundRect" => Paths::with(
                    if style.text("callstyle", "line") == "rect" {
                        rectangle_path(label)
                    } else {
                        rounded_rect_path(label, band * 0.25)
                    },
                    vec![line_path(((near + far) * 0.5, tail_y), point)],
                ),
                _ => Paths::fill_only(
                    String::new(),
                    vec![polyline_path(&[(near, tail_y), (far, tail_y), point])],
                ),
            }
        }
        // An arrow with a head at each end, its shaft `dy` of the height thick.
        // The arrows library's arrow: `dy` is the gap above and below the shaft
        // as a fraction of the height, `dx` the head length and `notch` how far
        // the tail is cut in, both in units.
        "arrows2Arrow" => {
            let thick = height * 0.5 * style.number("dy", 0.5).clamp(0.0, 1.0);
            let head = style.number("dx", 0.5).clamp(0.0, width);
            let notch = style.number("notch", 0.0).clamp(0.0, width);
            Paths::new(polygon_path(&[
                (x, y + thick),
                (right - head, y + thick),
                (right - head, y),
                (right, cy),
                (right - head, bottom),
                (right - head, bottom - thick),
                (x, bottom - thick),
                (x + notch, cy),
            ]))
        }
        "twoWayArrow" => {
            let thick = height * 0.5 * style.number("dy", 0.5).clamp(0.0, 1.0);
            let head = style.number("dx", 0.5).clamp(0.0, width);
            Paths::new(polygon_path(&[
                (x + head, y + thick),
                (right - head, y + thick),
                (right - head, y),
                (right, cy),
                (right - head, bottom),
                (right - head, bottom - thick),
                (x + head, bottom - thick),
                (x + head, bottom),
                (x, cy),
                (x + head, y),
            ]))
        }
        // An arrow that loops back on itself and points into its own tail.
        "jumpInArrow" => {
            let dy = style.number("dy", 0.5).clamp(0.0, height);
            let dx = style.number("dx", 0.5).clamp(0.0, width);
            let head = style.number("arrowhead", 40.0).clamp(0.0, height);
            let (back, tip) = (right - dx, y + head);
            Paths::new(format!(
                "M {} {} L {} {} L {} {} L {} {} A {} {} 0 0 0 {} {} A {} {} 0 0 1 {} {} Z",
                n(back),
                n(y),
                n(right),
                n(y + head * 0.5),
                n(back),
                n(tip),
                n(back),
                n(y + head / 2.0 + dy),
                n(width - dx),
                n(height - head / 2.0 - dy),
                n(x),
                n(bottom),
                n(width - dx),
                n(height - head / 2.0 + dy),
                n(back),
                n(y + head / 2.0 - dy)
            ))
        }
        // An arrow with a feathered tail and a notch cut into its back.
        "stylisedArrow" => {
            let thick = height * 0.5 * style.number("dy", 0.5).clamp(0.0, 1.0);
            let head = style.number("dx", 0.5).clamp(0.0, width);
            let notch = style.number("notch", 0.0).clamp(0.0, width);
            let feather = height * 0.5 * style.number("feather", 0.5).clamp(0.0, 1.0);
            Paths::new(polygon_path(&[
                (x, y + feather),
                (right - head, y + thick),
                (right - head - 10.0, y),
                (right, cy),
                (right - head - 10.0, bottom),
                (right - head, bottom - thick),
                (x, bottom - feather),
                (x + notch, cy),
            ]))
        }
        // A data store with a band down its left side for its identifier.
        "dataStoreId" => Paths::fill_only(
            polyline_path(&[(right, bottom), (x, bottom), (x, y), (right, y)]),
            vec![
                polyline_path(&[(right, bottom), (x, bottom), (x, y), (right, y)]),
                line_path(
                    (x + 30.0_f64.min(width), y),
                    (x + 30.0_f64.min(width), bottom),
                ),
            ],
        ),
        // A box notched on its left side: an activity waiting for an event.
        "sysmlAcceptEvent" => Paths::new(polygon_path(&[
            (x, y),
            (right, y),
            (right, bottom),
            (x, bottom),
            (x + height * 0.3, cy),
        ])),
        // A rounded box with the rake that marks a call to another behaviour.
        "sysmlCallBehaviour" => Paths::with(
            rounded_rect_path(rect, 10.0),
            if height > 30.0 && width > 40.0 {
                let (at, down) = (right - 30.0, bottom - 30.0);
                vec![
                    line_path((at + 10.0, down), (at + 10.0, down + 20.0)),
                    polyline_path(&[
                        (at, down + 20.0),
                        (at, down + 10.0),
                        (at + 20.0, down + 10.0),
                        (at + 20.0, down + 20.0),
                    ]),
                ]
            } else {
                Vec::new()
            },
        ),
        // A UML state: a rounded box, indented on the left when it carries a
        // connection point reference.
        "umlState" => {
            let indent = if style.get("umlstateconnection").is_some() {
                10.0
            } else {
                0.0
            };
            let body = Rect {
                x: x + indent,
                width: (width - indent).max(0.0),
                ..rect
            };
            let mut paths = Paths::new(if style.flag("rounded") {
                let arc = shape_arc(style, rect).min(width / 2.0).min(height / 2.0);
                rounded_rect_path(body, arc)
            } else {
                rectangle_path(body)
            });
            // A state with states inside carries two small linked states.
            if style.get("umlstatesymbol") == Some("collapseState") {
                for left in [right - 40.0, right - 20.0] {
                    paths.decorations.push(rounded_rect_path(
                        Rect {
                            x: left,
                            y: bottom - 20.0,
                            width: 10.0,
                            height: 10.0,
                        },
                        3.0,
                    ));
                }
                paths.decorations.push(line_path(
                    (right - 30.0, bottom - 15.0),
                    (right - 20.0, bottom - 15.0),
                ));
            }
            // An entry or exit point sits on the left border; an exit is crossed.
            if let Some(point @ ("connPointRefEntry" | "connPointRefExit")) =
                style.get("umlstateconnection")
            {
                paths.layers.push((
                    ellipse_path(Rect {
                        x,
                        y: cy - 10.0,
                        width: 20.0,
                        height: 20.0,
                    }),
                    true,
                ));
                if point == "connPointRefExit" {
                    for (from, to) in [(-5.0, 5.0), (5.0, -5.0)] {
                        paths
                            .decorations
                            .push(line_path((x + 5.0, cy + from), (x + 15.0, cy + to)));
                    }
                }
            }
            paths
        }
        // BPMN's data object is a note with a smaller fold; what it carries is
        // drawn after it.
        "bpmnData" => {
            let size = style.number("size", 30.0).min(width).min(height).max(0.0);
            Paths::with(
                polygon_path(&[
                    (x, y),
                    (right - size, y),
                    (right, y + size),
                    (right, bottom),
                    (x, bottom),
                ]),
                vec![polyline_path(&[
                    (right - size, y),
                    (right - size, y + size),
                    (right, y + size),
                ])],
            )
        }
        // An entity and a relationship, each of which can be drawn with a second
        // frame inside it to say it is weak.
        "erEntity" | "erHas" => {
            let double = style.text("buttonstyle", "") == "dblFrame";
            let inset = width.min(height) * 0.1;
            if name == "erHas" {
                let diamond = |by: f64| {
                    polygon_path(&[
                        (x + width * by, cy),
                        (cx, y + height * by),
                        (right - width * by, cy),
                        (cx, bottom - height * by),
                    ])
                };
                Paths::with(
                    diamond(0.0),
                    if double {
                        vec![diamond(0.1)]
                    } else {
                        Vec::new()
                    },
                )
            } else if double || style.text("buttonstyle", "round") == "rect" {
                Paths::with(
                    rectangle_path(rect),
                    if double {
                        vec![rectangle_path(Rect {
                            x: x + inset,
                            y: y + inset,
                            width: width - 2.0 * inset,
                            height: height - 2.0 * inset,
                        })]
                    } else {
                        Vec::new()
                    },
                )
            } else {
                Paths::new(rounded_rect_path(rect, 10.0))
            }
        }
        // A cable duct: a bay every thirty three pixels across the unit.
        "rackCableDuct" => {
            let bays = ((width - 20.0) / 33.0).floor();
            let mut ducts = Vec::new();
            if (0.0..1024.0).contains(&bays) {
                let mut at = x + 10.0 + ((width - 20.0 - bays * 33.0) / 2.0).floor();
                for _ in 0..=(bays as u32) {
                    ducts.push(rectangle_path(Rect {
                        x: at,
                        y,
                        width: 3.0,
                        height: 7.0,
                    }));
                    ducts.push(rectangle_path(Rect {
                        x: at,
                        y: y + 7.0,
                        width: 3.0,
                        height: 7.8,
                    }));
                    at += 33.0;
                }
            }
            Paths::with(rectangle_path(rect), ducts)
        }
        // A shelf, drawn as the bracket that holds it rather than as a box.
        "rackShelf" => Paths::fill_only(
            String::new(),
            vec![polyline_path(&[
                (x + 1.0, y),
                (x + 1.0, bottom - 1.0),
                (right - 1.0, bottom - 1.0),
                (right - 1.0, y + 1.0),
            ])],
        ),
        // A rule drawn across the middle of its own box.
        "mockupLine" => Paths::fill_only(String::new(), vec![line_path((x, cy), (right, cy))]),
        // A cross, for the close control on a mock-up window.
        "crossLines" => Paths::fill_only(
            String::new(),
            vec![
                line_path((x, y), (right, bottom)),
                line_path((right, y), (x, bottom)),
            ],
        ),
        // A mock-up button: rounded, or drawn as a chevron pointing right.
        "mockupButton" => {
            if style.text("buttonstyle", "round") == "chevron" {
                Paths::new(format!(
                    "M {} {} A {} {} 0 0 1 {} {} L {} {} A {} {} 0 0 1 {} {} L {} {} \
                     A {} {} 0 0 1 {} {} L {} {} A {} {} 0 0 1 {} {} L {} {} \
                     A {} {} 0 0 1 {} {} Z",
                    n(x),
                    n(y + height * 0.1),
                    n(width * 0.0372),
                    n(height * 0.1111),
                    n(x + width * 0.0334),
                    n(y),
                    n(x + width * 0.768),
                    n(y),
                    n(width * 0.0722),
                    n(height * 0.216),
                    n(x + width * 0.8014),
                    n(y + height * 0.0399),
                    n(x + width * 0.99),
                    n(y + height * 0.4585),
                    n(width * 0.09),
                    n(height * 0.1),
                    n(x + width * 0.99),
                    n(y + height * 0.5415),
                    n(x + width * 0.8014),
                    n(y + height * 0.9568),
                    n(width * 0.0722),
                    n(height * 0.216),
                    n(x + width * 0.768),
                    n(bottom),
                    n(x + width * 0.0334),
                    n(bottom),
                    n(width * 0.0372),
                    n(height * 0.1111),
                    n(x),
                    n(bottom - height * 0.1),
                ))
            } else {
                Paths::new(rounded_rect_path(rect, 10.0))
            }
        }
        // A square checkbox with a tick drawn across it.
        "mockupCheckbox" => Paths::with(
            rectangle_path(rect),
            vec![polyline_path(&[
                (x + width * 0.8, y + height * 0.2),
                (x + width * 0.4, y + height * 0.8),
                (x + width * 0.25, y + height * 0.6),
            ])],
        ),
        // A drop: a circle at the bottom, tapering to a point at the top.
        "drop" => {
            let radius = width.min(height) * 0.5;
            let fall = height - radius;
            let reach = (fall * fall - radius * radius).max(0.0).sqrt();
            let angle = reach.atan2(radius);
            let (dx, dy) = (radius * angle.sin(), radius * angle.cos());
            let waist = bottom - radius - dy;
            Paths::new(format!(
                "M {} {} L {} {} A {r} {r} 0 0 1 {} {} A {r} {r} 0 0 1 {} {} \
                 A {r} {r} 0 0 1 {} {} A {r} {r} 0 0 1 {} {} Z",
                n(cx),
                n(y),
                n(cx + dx),
                n(waist),
                n(cx + radius),
                n(bottom - radius),
                n(cx),
                n(bottom),
                n(cx - radius),
                n(bottom - radius),
                n(cx - dx),
                n(waist),
                r = n(radius),
            ))
        }
        // A triangle whose apex slides along the top edge.
        "obtuseTriangle" => {
            let apex = x + width * style.number("dx", 0.5).clamp(0.0, 1.0);
            Paths::new(polygon_path(&[(apex, bottom), (x, y), (right, bottom)]))
        }
        // A polygon the style spells out, as fractions of its own box. A side
        // may be curved, in which case its control point is given separately.
        "polyShape" => {
            let corners = numbers(&style.text("polycoords", ""))
                .chunks_exact(2)
                .map(|pair| (x + pair[0] * width, y + pair[1] * height))
                .collect::<Vec<_>>();
            if corners.len() < 2 {
                return Some(Paths::new(String::new()));
            }
            let curves = curve_controls(&style.text("polycurves", ""));
            let control = |side: usize| {
                curves
                    .get(side)
                    .copied()
                    .flatten()
                    .map(|(at, down)| (x + at * width, y + down * height))
            };
            let mut path = format!("M {} {}", n(corners[0].0), n(corners[0].1));
            let step = |path: &mut String, side: usize, to: (f64, f64)| match control(side) {
                Some((cx, cy)) => {
                    path.push_str(&format!(" Q {} {} {} {}", n(cx), n(cy), n(to.0), n(to.1)));
                }
                None => path.push_str(&format!(" L {} {}", n(to.0), n(to.1))),
            };
            for (side, corner) in corners.iter().enumerate().skip(1) {
                step(&mut path, side - 1, *corner);
            }
            if style.flag("polyline") {
                return Some(Paths::fill_only(String::new(), vec![path]));
            }
            // Closing the path draws the last side, so it only needs writing
            // out when it is curved.
            if control(corners.len() - 1).is_some() {
                step(&mut path, corners.len() - 1, corners[0]);
            }
            path.push_str(" Z");
            Paths::new(path)
        }
        // A lead time ladder: a square wave whose corners the style pins one by
        // one, each step naming where it turns and whether it turns up or down.
        "leanTimeline" => {
            let level = |step: usize| {
                if style.number(&format!("dy{step}"), 0.0) <= 0.5 {
                    y
                } else {
                    bottom
                }
            };
            let mut at = level(1);
            let mut points = vec![(x, at)];
            for step in 2..=6 {
                let turn = if step == 6 {
                    right
                } else {
                    x + style.number(&format!("dx{step}"), 0.0)
                };
                let next = level(step);
                if next != at {
                    points.push((turn, at));
                    at = next;
                }
                points.push((turn, at));
            }
            Paths::fill_only(String::new(), vec![polyline_path(&points)])
        }
        // A first-in first-out lane: a band with a box, a circle and a triangle
        // queued along it in the order they will be taken.
        "fifoLane" => {
            let band = (style.number("fontsize", 8.0) * 1.5).min(height);
            let (top, tall) = (y + band + 4.0, (height - band - 8.0).max(0.0));
            Paths::with(
                format!(
                    "{} {} {}",
                    rectangle_path(Rect {
                        x: x + width * 0.02,
                        y: top,
                        width: width * 0.26,
                        height: tall,
                    }),
                    ellipse_path(Rect {
                        x: x + width * 0.35,
                        y: top,
                        width: width * 0.26,
                        height: tall,
                    }),
                    polygon_path(&[
                        (x + width * 0.69, top),
                        (x + width * 0.98, top),
                        (x + width * 0.835, bottom - 4.0),
                    ])
                ),
                vec![
                    line_path((x, y + band), (right, y + band)),
                    line_path((x, bottom), (right, bottom)),
                ],
            )
        }
        // A phone: a rounded case with the screen, the earpiece and the home
        // button drawn on it as outlines.
        "iosPhone" => Paths::with(
            rounded_rect_path(rect, 25.0),
            vec![
                rectangle_path(Rect {
                    x: x + width * 0.0625,
                    y: y + height * 0.15,
                    width: width * 0.875,
                    height: height * 0.7,
                }),
                ellipse_path(Rect {
                    x: x + width * 0.4875,
                    y: y + height * 0.04125,
                    width: width * 0.025,
                    height: height * 0.0125,
                }),
                oval_rect_path(
                    Rect {
                        x: x + width * 0.375,
                        y: y + height * 0.075,
                        width: width * 0.25,
                        height: height * 0.01875,
                    },
                    width * 0.02,
                    height * 0.01,
                ),
                ellipse_path(Rect {
                    x: x + width * 0.4,
                    y: y + height * 0.875,
                    width: width * 0.2,
                    height: height * 0.1,
                }),
                oval_rect_path(
                    Rect {
                        x: x + width * 0.4575,
                        y: y + height * 0.905,
                        width: width * 0.085,
                        height: height * 0.04375,
                    },
                    height * 0.00625,
                    height * 0.00625,
                ),
            ],
        ),
        // A home screen: a grid of app tiles, each a tenth of its own width
        // clear of the next.
        "iosIconGrid" => {
            let (columns, rows) = grid_size(style, "4,7");
            let cell = |count: f64, span: f64| span / (count + (count - 1.0) * 0.1);
            let (tile_w, tile_h) = (cell(columns, width), cell(rows, height));
            let mut path = String::new();
            for column in 0..columns as u32 {
                for row in 0..rows as u32 {
                    if !path.is_empty() {
                        path.push(' ');
                    }
                    path.push_str(&rectangle_path(Rect {
                        x: x + tile_w * 1.1 * f64::from(column),
                        y: y + tile_h * 1.1 * f64::from(row),
                        width: tile_w,
                        height: tile_h,
                    }));
                }
            }
            Paths::fill_only(path, Vec::new())
        }
        // A room is four walls: the inside is wound the other way round, which
        // makes it a hole rather than a second filled box.
        "room" => {
            let wall = style.number("wallthickness", 10.0).max(0.0);
            Paths::new(format!(
                "{} {}",
                polygon_path(&[(x, bottom), (x, y), (right, y), (right, bottom)]),
                polygon_path(&[
                    (x + wall, y + wall),
                    (x + wall, bottom - wall),
                    (right - wall, bottom - wall),
                    (right - wall, y + wall),
                ])
            ))
        }
        // A flight of stairs with a landing: treads every twenty five pixels,
        // and an arrow across the landing saying which way they go up.
        "stairsRest" => {
            // draw.io lays these out over at least fifty pixels of width.
            let span = width.max(50.0).max(height);
            let (right, half) = (x + span, y + height * 0.5);
            let mut treads = Vec::new();
            let mut at = 25.0;
            while at < span - height * 0.5 {
                treads.push(line_path((x + at, y), (x + at, bottom)));
                at += 25.0;
            }
            treads.push(line_path((x, half), (right, half)));
            treads.push(polyline_path(&[
                (right, y),
                (right - height * 0.5, half),
                (right, bottom),
            ]));
            treads.push(line_path(
                (right - height * 0.5, y),
                (right - height * 0.5, bottom),
            ));
            Paths::with(
                rectangle_path(Rect {
                    x,
                    y,
                    width: span,
                    height,
                }),
                treads,
            )
        }
        // A sliding door: two panels that pass each other between two jambs.
        "doorBypass" => {
            let slide = width * style.number("dx", 0.5).clamp(0.0, 1.0);
            let jamb = |at: f64| {
                rectangle_path(Rect {
                    x: at,
                    y: cy - 5.0,
                    width: 5.0,
                    height: 10.0,
                })
            };
            let panel = |at: f64, top: f64| {
                rectangle_path(Rect {
                    x: at,
                    y: top,
                    width: width * 0.5,
                    height: 5.0,
                })
            };
            Paths::new(format!(
                "{} {} {} {}",
                jamb(x),
                jamb(right - 5.0),
                panel(x, cy),
                panel(x + slide, cy - 5.0)
            ))
        }
        // An end that stops one flow rather than the whole activity.
        "sysmlFlowFinal" => Paths::with(
            ellipse_path(rect),
            vec![
                line_path(
                    (x + width * 0.145, y + height * 0.145),
                    (x + width * 0.855, y + height * 0.855),
                ),
                line_path(
                    (x + width * 0.855, y + height * 0.145),
                    (x + width * 0.145, y + height * 0.855),
                ),
            ],
        ),
        // A rounded body with a square port let into one or both ends. Every
        // part is filled and stroked alike, so they are drawn as one path.
        "sysmlIsControl" | "sysmlObjectFlowLeft" | "sysmlObjectFlowRight" => {
            let port = |at: f64| {
                rectangle_path(Rect {
                    x: at,
                    y: cy - 10.0,
                    width: 10.0,
                    height: 20.0,
                })
            };
            // draw.io lets the body of a one-ended flow run past its own box.
            let body = |left: f64, width: f64| {
                rounded_rect_path(
                    Rect {
                        x: left,
                        y,
                        width,
                        height,
                    },
                    10.0,
                )
            };
            Paths::new(match name {
                "sysmlIsControl" => format!(
                    "{} {} {}",
                    port(x),
                    body(x + 10.0, width - 20.0),
                    port(right - 10.0)
                ),
                "sysmlObjectFlowLeft" => format!("{} {}", port(x), body(x + 10.0, width - 10.0)),
                _ => format!("{} {}", body(x, width - 10.0), port(right - 10.0)),
            })
        }
        // A flow carrying three items, each with its own port.
        "sysmlItemFlowLeft" | "sysmlItemFlowRight" => {
            let left = if name == "sysmlItemFlowLeft" {
                x
            } else {
                right - 20.0
            };
            let body = if name == "sysmlItemFlowLeft" {
                Rect {
                    x: x + 10.0,
                    y,
                    width: width - 10.0,
                    height,
                }
            } else {
                Rect {
                    x,
                    y,
                    width: width - 10.0,
                    height,
                }
            };
            let mut path = rectangle_path(body);
            for share in [0.25, 0.5, 0.75] {
                path.push(' ');
                path.push_str(&rectangle_path(Rect {
                    x: left,
                    y: y + height * share - 10.0,
                    width: 20.0,
                    height: 20.0,
                }));
            }
            Paths::new(path)
        }
        // A parametric diagram frame, with a port let into each side.
        "sysmlParametricDiagram" => Paths::with(
            rounded_rect_path(rect, 10.0),
            if height > 60.0 {
                [0.25, 0.75]
                    .into_iter()
                    .map(|share| {
                        rectangle_path(Rect {
                            x,
                            y: y + height * share - 10.0,
                            width: 20.0,
                            height: 20.0,
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            },
        ),
        // A port is drawn inset from the sides of the box it is given.
        "sysmlPort" => Paths::new(rectangle_path(Rect {
            x: x + width * 0.05,
            y,
            width: width * 0.9,
            height,
        })),
        // A slice of a circle, from one turn fraction round to another.
        "pie" => {
            let start = style.number("startangle", 0.25).clamp(0.0, 1.0);
            let end = style.number("endangle", 0.75).clamp(0.0, 1.0);
            let (rx, ry) = (width / 2.0, height / 2.0);
            let at = |turns: f64| {
                let angle = turns * 2.0 * PI;
                (cx + angle.sin() * rx, cy - angle.cos() * ry)
            };
            let mut span = end - start;
            if span < 0.0 {
                span += 1.0;
            }
            // A half turn is drawn as two quarters, because one arc of exactly
            // half an ellipse leaves its direction undefined.
            let arcs = if span >= 0.5 {
                let middle = at(start + span * 0.5);
                format!(
                    "A {} {} 0 0 1 {} {} A {} {} 0 0 1 {} {}",
                    n(rx),
                    n(ry),
                    n(middle.0),
                    n(middle.1),
                    n(rx),
                    n(ry),
                    n(at(end).0),
                    n(at(end).1)
                )
            } else {
                format!(
                    "A {} {} 0 0 1 {} {}",
                    n(rx),
                    n(ry),
                    n(at(end).0),
                    n(at(end).1)
                )
            };
            Paths::new(format!(
                "M {} {} L {} {} {arcs} Z",
                n(cx),
                n(cy),
                n(at(start).0),
                n(at(start).1)
            ))
        }
        // The top face of an isometric box, drawn on a thirty degree grid.
        "isoRectangle" => {
            let side = width.min(height / (PI / 6.0).tan());
            let (ox, oy) = (
                x + (width - side) / 2.0,
                y + (height - side) / 2.0 + side / 4.0,
            );
            // draw.io measures the near and far corners from the same offset.
            let dip = (0.5 - (PI / 6.0).tan()) / 2.0;
            Paths::new(polygon_path(&[
                (ox, oy + 0.25 * side),
                (ox + 0.5 * side, oy + dip * side),
                (ox + side, oy + 0.25 * side),
                (ox + 0.5 * side, oy + (0.5 - dip) * side),
            ]))
        }
        // An isometric cube, its three faces divided by a Y.
        "isoCube2" => {
            let angle = style.number("isoangle", 15.0).clamp(0.01, 94.0) * PI / 200.0;
            let iso = (width * angle.tan()).min(height * 0.5);
            Paths::with(
                polygon_path(&[
                    (cx, y),
                    (right, y + iso),
                    (right, bottom - iso),
                    (cx, bottom),
                    (x, bottom - iso),
                    (x, y + iso),
                ]),
                vec![
                    polyline_path(&[(x, y + iso), (cx, y + 2.0 * iso), (right, y + iso)]),
                    line_path((cx, y + 2.0 * iso), (cx, bottom)),
                ],
            )
        }
        // A brace drawn open, with no fill of its own.
        "curlyBracket" => {
            let reach = width * style.number("size", 0.5).clamp(0.0, 1.0);
            Paths::fill_only(
                String::new(),
                vec![open_corner_path(
                    style,
                    &[
                        (right, y),
                        (x + reach, y),
                        (x + reach, cy),
                        (x, cy),
                        (x + reach, cy),
                        (x + reach, bottom),
                        (right, bottom),
                    ],
                )],
            )
        }
        // The basic library's cut and rounded boxes. Their corner is twice the
        // style's `dx`, measured against draw.io, and at most half the shorter
        // side; draw.io's default `dx` is half a unit.
        "basicOctagon"
        | "basicDiagSnipRect"
        | "basicDiagRoundRect"
        | "basicThreeCornerRoundRect"
        | "basicCornerRoundRect"
        | "basicPlaque" => {
            let c = (style.number("dx", 0.5) * 2.0)
                .min(width / 2.0)
                .min(height / 2.0)
                .max(0.0);
            // A quarter turn of radius `c` to `to`, bulging out (`1`) or in (`0`).
            let arc = |sweep: u8, to: (f64, f64)| {
                format!("A {} {} 0 0 {sweep} {} {}", n(c), n(c), n(to.0), n(to.1))
            };
            let line = |to: (f64, f64)| format!("L {} {}", n(to.0), n(to.1));
            let start = |at: (f64, f64)| format!("M {} {}", n(at.0), n(at.1));
            let segments: Vec<String> = match name {
                "basicOctagon" => vec![
                    start((x + c, y)),
                    line((right - c, y)),
                    line((right, y + c)),
                    line((right, bottom - c)),
                    line((right - c, bottom)),
                    line((x + c, bottom)),
                    line((x, bottom - c)),
                    line((x, y + c)),
                ],
                "basicDiagSnipRect" => vec![
                    start((x + c, y)),
                    line((right, y)),
                    line((right, bottom - c)),
                    line((right - c, bottom)),
                    line((x, bottom)),
                    line((x, y + c)),
                ],
                "basicDiagRoundRect" => vec![
                    start((x + c, y)),
                    line((right, y)),
                    line((right, bottom - c)),
                    arc(1, (right - c, bottom)),
                    line((x, bottom)),
                    line((x, y + c)),
                    arc(1, (x + c, y)),
                ],
                "basicThreeCornerRoundRect" => vec![
                    start((x + c, y)),
                    line((right - c, y)),
                    arc(1, (right, y + c)),
                    line((right, bottom - c)),
                    arc(1, (right - c, bottom)),
                    line((x, bottom)),
                    line((x, y + c)),
                    arc(1, (x + c, y)),
                ],
                "basicCornerRoundRect" => vec![
                    start((x + c, y)),
                    line((right, y)),
                    line((right, bottom)),
                    line((x, bottom)),
                    line((x, y + c)),
                    arc(1, (x + c, y)),
                ],
                _ => vec![
                    start((right - c, y)),
                    arc(0, (right, y + c)),
                    line((right, bottom - c)),
                    arc(0, (right - c, bottom)),
                    line((x + c, bottom)),
                    arc(0, (x, bottom - c)),
                    line((x, y + c)),
                    arc(0, (x + c, y)),
                ],
            };
            Paths::new(format!("{} Z", segments.join(" ")))
        }
        // A plus whose arms are twice `dx` thick.
        "basicCross" => {
            let t = style
                .number("dx", 0.5)
                .min(width / 2.0)
                .min(height / 2.0)
                .max(0.0);
            Paths::new(polygon_path(&[
                (cx + t, y),
                (cx + t, cy - t),
                (right, cy - t),
                (right, cy + t),
                (cx + t, cy + t),
                (cx + t, bottom),
                (cx - t, bottom),
                (cx - t, cy + t),
                (x, cy + t),
                (x, cy - t),
                (cx - t, cy - t),
                (cx - t, y),
            ]))
        }
        // A border `dx` wide: the inner edge runs against the outer one, so
        // the middle stays empty.
        "basicFrame" => {
            let d = style
                .number("dx", 0.5)
                .min(width / 2.0)
                .min(height / 2.0)
                .max(0.0);
            Paths::new(format!(
                "{} {}",
                polygon_path(&[(right, y), (right, bottom), (x, bottom), (x, y)]),
                polygon_path(&[
                    (x + d, y + d),
                    (x + d, bottom - d),
                    (right - d, bottom - d),
                    (right - d, y + d),
                ])
            ))
        }
        // Three sheets, each `dx / 2` above and left of the one behind it.
        "basicLayeredRect" => {
            let d = style.number("dx", 0.5).min(width).min(height).max(0.0);
            let sheet = |offset: f64| {
                rectangle_path(Rect {
                    x: x + offset,
                    y: y + offset,
                    width: width - d,
                    height: height - d,
                })
            };
            let mut paths = Paths::new(sheet(d));
            paths.layers = vec![(sheet(d / 2.0), true), (sheet(0.0), true)];
            paths
        }
        // A rounded border: the outer corners are twice `dx` (at most half
        // the shorter side), and the hole is inset by half that, rounded to
        // match, running against the outline so it stays empty.
        "basicRoundedFrame" => {
            let r = (style.number("dx", 0.5) * 2.0)
                .min(width / 2.0)
                .min(height / 2.0)
                .max(0.0);
            let inset = r / 2.0;
            let inner = Rect {
                x: x + inset,
                y: y + inset,
                width: width - r,
                height: height - r,
            };
            let ir = r - inset;
            Paths::new(format!(
                "{} M {} {} A {ir} {ir} 0 0 0 {} {} L {} {} A {ir} {ir} 0 0 0 {} {} L {} {} \
                 A {ir} {ir} 0 0 0 {} {} L {} {} A {ir} {ir} 0 0 0 {} {} Z",
                rounded_rect_path(rect, r),
                n(inner.x + ir),
                n(inner.y),
                n(inner.x),
                n(inner.y + ir),
                n(inner.x),
                n(inner.bottom() - ir),
                n(inner.x + ir),
                n(inner.bottom()),
                n(inner.right() - ir),
                n(inner.bottom()),
                n(inner.right()),
                n(inner.bottom() - ir),
                n(inner.right()),
                n(inner.y + ir),
                n(inner.right() - ir),
                n(inner.y),
                ir = n(ir),
            ))
        }
        // The top and left sides of a frame `dx` wide, mitred at the far ends.
        "basicFrameCorner" => {
            let d = style
                .number("dx", 0.5)
                .min(width / 2.0)
                .min(height / 2.0)
                .max(0.0);
            Paths::new(polygon_path(&[
                (x, y),
                (right, y),
                (right - d, y + d),
                (x + d, y + d),
                (x + d, bottom - d),
                (x, bottom),
            ]))
        }
        // A band along the diagonal, `dx` wide along the bottom edge.
        "basicDiagStripe" => {
            // draw.io takes `dx` as if the box were 100 units each way.
            let d = style.number("dx", 0.5).clamp(0.0, width.min(height));
            let (rise, run) = (
                (100.0 * d / width.max(f64::EPSILON)).min(height),
                (100.0 * d / height.max(f64::EPSILON)).min(width),
            );
            Paths::new(polygon_path(&[
                (x, bottom),
                (right, y),
                (right, y + rise),
                (x + run, bottom),
            ]))
        }
        // A four-point star whose waist is `dx` of the way in from the tips.
        "basicFourPointStar" => {
            let pinch = 1.0 - style.number("dx", 0.8);
            let (a, b) = (pinch * width / 2.0, pinch * height / 2.0);
            Paths::new(polygon_path(&[
                (x, cy),
                (cx - a, cy - b),
                (cx, y),
                (cx + a, cy - b),
                (right, cy),
                (cx + a, cy + b),
                (cx, bottom),
                (cx - a, cy + b),
            ]))
        }
        // A band with three wavy beats along its top and bottom edges, each
        // edge swinging `dy` of half the height.
        "basicWave" => {
            let a = style.number("dy", 0.5).clamp(0.0, 1.0) * height / 2.0;
            let swing = a * 1.8;
            let (top, low) = (y + a, bottom - a);
            let step = width / 6.0;
            Paths::new(format!(
                "M {} {} Q {} {} {} {} Q {} {} {} {} Q {} {} {} {} L {} {} \
                 Q {} {} {} {} Q {} {} {} {} Q {} {} {} {} Z",
                n(x),
                n(top),
                n(x + step),
                n(top - swing),
                n(x + 2.0 * step),
                n(top),
                n(x + 3.0 * step),
                n(top + swing),
                n(x + 4.0 * step),
                n(top),
                n(x + 5.0 * step),
                n(top - swing),
                n(right),
                n(top),
                n(right),
                n(low),
                n(x + 5.0 * step),
                n(low - swing),
                n(x + 4.0 * step),
                n(low),
                n(x + 3.0 * step),
                n(low + swing),
                n(x + 2.0 * step),
                n(low),
                n(x + step),
                n(low - swing),
                n(x),
                n(low)
            ))
        }
        // A cone: its apex `dx` of the way along the top, its rim the lower
        // half of an ellipse starting `dy` of the way down.
        // A rectangle whose border is painted over the hatching that fills it,
        // so it is filled here and stroked as a detail; `pattern_fill_lines`
        // draws the hatching between the two.
        "patternFillRect" => {
            let outline = polygon_path(&[(x, y), (right, y), (right, bottom), (x, bottom)]);
            Paths::fill_only(outline.clone(), vec![outline])
        }
        "basicCone" => {
            let apex = x + width * style.number("dx", 0.5);
            let rim = y + height * style.number("dy", 0.9).clamp(0.0, 1.0);
            let (rx, ry) = (width / 2.0, bottom - rim);
            Paths::new(format!(
                "M {} {} L {} {} A {} {} 0 0 1 {} {} A {} {} 0 0 1 {} {} Z",
                n(apex),
                n(y),
                n(right),
                n(rim),
                n(rx),
                n(ry),
                n(cx),
                n(bottom),
                n(rx),
                n(ry),
                n(x),
                n(rim)
            ))
        }
        // The arrows library's block arrows. `dy` is half the shaft's
        // thickness, `dx` a head's length, `arrowHead` how far a head reaches
        // past the shaft and `notch` half a callout box's width, all in units,
        // as draw.io's export measures them.
        "quadArrow" | "calloutArrow" | "calloutDoubleArrow" | "calloutQuadArrow" => {
            let short = width.min(height);
            let t = style.number("dy", 0.5).clamp(0.0, short / 2.0);
            let l = style.number("dx", 0.5).clamp(0.0, short / 2.0);
            let a = style.number("arrowhead", 0.0).max(0.0);
            let notch = style.number("notch", 0.0).max(0.0);
            // A head pointing right, up, left or down, from its base on one
            // side of the shaft round to the other.
            let right_head = [
                (right - l, cy - t),
                (right - l, cy - t - a),
                (right, cy),
                (right - l, cy + t + a),
                (right - l, cy + t),
            ];
            let down_head = [
                (cx + t, bottom - l),
                (cx + t + a, bottom - l),
                (cx, bottom),
                (cx - t - a, bottom - l),
                (cx - t, bottom - l),
            ];
            let left_head = [
                (x + l, cy + t),
                (x + l, cy + t + a),
                (x, cy),
                (x + l, cy - t - a),
                (x + l, cy - t),
            ];
            let up_head = [
                (cx - t, y + l),
                (cx - t - a, y + l),
                (cx, y),
                (cx + t + a, y + l),
                (cx + t, y + l),
            ];
            let mut points: Vec<(f64, f64)> = Vec::new();
            match name {
                "quadArrow" => {
                    points.push((cx + t, cy - t));
                    points.extend(right_head);
                    points.push((cx + t, cy + t));
                    points.extend(down_head);
                    points.push((cx - t, cy + t));
                    points.extend(left_head);
                    points.push((cx - t, cy - t));
                    points.extend(up_head);
                }
                "calloutArrow" => {
                    let edge = x + notch.min(width);
                    points.extend([(x, y), (edge, y), (edge, cy - t)]);
                    points.extend(right_head);
                    points.extend([(edge, cy + t), (edge, bottom), (x, bottom)]);
                }
                "calloutDoubleArrow" => {
                    let (left_edge, right_edge) = (cx - notch, cx + notch);
                    points.extend([(left_edge, y), (right_edge, y), (right_edge, cy - t)]);
                    points.extend(right_head);
                    points.extend([
                        (right_edge, cy + t),
                        (right_edge, bottom),
                        (left_edge, bottom),
                    ]);
                    points.push((left_edge, cy + t));
                    points.extend(left_head);
                    points.push((left_edge, cy - t));
                }
                _ => {
                    let n2 = notch;
                    points.extend([(cx + t, cy - n2), (cx + n2, cy - n2), (cx + n2, cy - t)]);
                    points.extend(right_head);
                    points.extend([(cx + n2, cy + t), (cx + n2, cy + n2), (cx + t, cy + n2)]);
                    points.extend(down_head);
                    points.extend([(cx - t, cy + n2), (cx - n2, cy + n2), (cx - n2, cy + t)]);
                    points.extend(left_head);
                    points.extend([(cx - n2, cy - t), (cx - n2, cy - n2), (cx - t, cy - n2)]);
                    points.extend(up_head);
                }
            }
            Paths::new(polygon_path(&points))
        }
        // An arrow with a barbed head: `dy1` sets the shaft's inset from the
        // top and bottom as a fraction of half the height, `dx1` the shaft's
        // distance from the tip, `dx2` the barbs' and `notch` the tail's cut.
        // A sharp arrow whose barbs are cut back to a point `dx3` from the tip
        // and `dy3` of half the height in from the edge.
        "sharpArrow2" => {
            let top = y + style.number("dy1", 0.5).clamp(0.0, 1.0) * height / 2.0;
            let low = bottom - (top - y);
            let shaft_end = right - style.number("dx1", 0.5).clamp(0.0, width);
            let barb = right - style.number("dx2", 0.5).clamp(0.0, width);
            let back = right - style.number("dx3", 0.5).clamp(0.0, width);
            let inset = style.number("dy3", 0.0).clamp(0.0, 1.0) * height / 2.0;
            let tail = x + style.number("notch", 0.0).clamp(0.0, width);
            Paths::new(polygon_path(&[
                (x, top),
                (shaft_end, top),
                (back, y + inset),
                (barb, y),
                (right, cy),
                (barb, bottom),
                (back, bottom - inset),
                (shaft_end, low),
                (x, low),
                (tail, cy),
            ]))
        }
        // An arrow bent at a right angle: up from the bottom left, then right
        // to a head `dx` long and `arrowHead` tall. The shaft is twice `dy`
        // thick and its foot is notched `notch` deep.
        "bendArrow" => {
            let t = style.number("dy", 15.0).clamp(0.0, width.min(height) / 2.0);
            let l = style.number("dx", 38.0).clamp(0.0, width);
            let head = style.number("arrowhead", 55.0).clamp(0.0, height);
            let notch = style.number("notch", 0.0).clamp(0.0, height);
            let mid = y + head / 2.0;
            let (upper, lower) = (mid - t, mid + t);
            let foot = x + 2.0 * t;
            let mut d = format!(
                "M {} {} L {} {} L {} {} L {} {}",
                n(right - l),
                n(y),
                n(right),
                n(mid),
                n(right - l),
                n(y + head),
                n(right - l),
                n(lower)
            );
            if style.flag("rounded") {
                // The bend's outer corner turns on a radius as wide as the
                // shaft, its inner corner on a tenth of that.
                let (outer, inner) = (2.0 * t, 0.2 * t);
                d.push_str(&format!(
                    " L {} {} A {inner} {inner} 0 0 0 {} {} L {} {} L {} {} L {} {} L {} {} \
                     A {outer} {outer} 0 0 1 {} {} L {} {} Z",
                    n(foot + inner),
                    n(lower),
                    n(foot),
                    n(lower + inner),
                    n(foot),
                    n(bottom),
                    n(x + t),
                    n(bottom - notch),
                    n(x),
                    n(bottom),
                    n(x),
                    n(lower),
                    n(foot),
                    n(upper),
                    n(right - l),
                    n(upper),
                    inner = n(inner),
                    outer = n(outer),
                ));
            } else {
                d.push_str(&format!(
                    " L {} {} L {} {} L {} {} L {} {} L {} {} L {} {} Z",
                    n(foot),
                    n(lower),
                    n(foot),
                    n(bottom),
                    n(x + t),
                    n(bottom - notch),
                    n(x),
                    n(bottom),
                    n(x),
                    n(upper),
                    n(right - l),
                    n(upper)
                ));
            }
            Paths::new(d)
        }
        // An elbow with a head at each end, both `dx` long and `arrowHead`
        // wide, its shaft twice `dy` thick and centred on the heads.
        "bendDoubleArrow" => {
            let t = style.number("dy", 15.0).clamp(0.0, width.min(height) / 2.0);
            let l = style.number("dx", 38.0).clamp(0.0, width.min(height));
            let head = style
                .number("arrowhead", 55.0)
                .clamp(0.0, width.min(height));
            let mid = head / 2.0;
            let (inner_x, inner_y) = (x + mid + t, y + mid + t);
            let (outer_x, outer_y) = (x + mid - t, y + mid - t);
            let start = format!(
                "M {} {} L {} {} L {} {} L {} {}",
                n(right - l),
                n(y),
                n(right),
                n(y + mid),
                n(right - l),
                n(y + head),
                n(right - l),
                n(inner_y)
            );
            let foot = format!(
                "L {} {} L {} {} L {} {} L {} {} L {} {}",
                n(inner_x),
                n(bottom - l),
                n(x + head),
                n(bottom - l),
                n(x + mid),
                n(bottom),
                n(x),
                n(bottom - l),
                n(outer_x),
                n(bottom - l)
            );
            let d = if style.flag("rounded") {
                let (outer, inner) = (2.0 * t, 0.2 * t);
                format!(
                    "{start} L {} {} A {inner} {inner} 0 0 0 {} {} {foot} L {} {} \
                     A {outer} {outer} 0 0 1 {} {} L {} {} Z",
                    n(inner_x + inner),
                    n(inner_y),
                    n(inner_x),
                    n(inner_y + inner),
                    n(outer_x),
                    n(outer_y + outer),
                    n(outer_x + outer),
                    n(outer_y),
                    n(right - l),
                    n(outer_y),
                    inner = n(inner),
                    outer = n(outer),
                )
            } else {
                format!(
                    "{start} L {} {} {foot} L {} {} L {} {} Z",
                    n(inner_x),
                    n(inner_y),
                    n(outer_x),
                    n(outer_y),
                    n(right - l),
                    n(outer_y)
                )
            };
            Paths::new(d)
        }
        // A box `dx2` by `dy2` in the top-left corner with arrows leaving its
        // right side and its bottom: shafts twice `dy1` thick, heads `dx1`
        // long reaching `arrowHead` past the shaft.
        "calloutDouble90Arrow" => {
            let t = style.number("dy1", 10.0).max(0.0);
            let l = style.number("dx1", 20.0).clamp(0.0, width.min(height));
            let box_w = style.number("dx2", 70.0).clamp(0.0, width);
            let box_h = style.number("dy2", 70.0).clamp(0.0, height);
            let a = style.number("arrowhead", 10.0).max(0.0);
            let (my, mx) = (y + box_h / 2.0, x + box_w / 2.0);
            Paths::new(polygon_path(&[
                (x, y),
                (x + box_w, y),
                (x + box_w, my - t),
                (right - l, my - t),
                (right - l, my - t - a),
                (right, my),
                (right - l, my + t + a),
                (right - l, my + t),
                (x + box_w, my + t),
                (x + box_w, y + box_h),
                (mx + t, y + box_h),
                (mx + t, bottom - l),
                (mx + t + a, bottom - l),
                (mx, bottom),
                (mx - t - a, bottom - l),
                (mx - t, bottom - l),
                (mx - t, y + box_h),
                (x, y + box_h),
            ]))
        }
        // An arrow with a flared tail: the shaft is twice `dy1` thick, the
        // head `dx1` long reaching `arrowHead` past the shaft, and the tail
        // `dx2` long and twice `dy2` tall, its end cut back `notch`. In the
        // notched variant the tail's inner edges follow the notch's slope.
        "tailedArrow" | "tailedNotchedArrow" => {
            let t = style.number("dy1", 10.0).clamp(0.0, height / 2.0);
            let l = style.number("dx1", 20.0).clamp(0.0, width);
            let a = style.number("arrowhead", 20.0).max(0.0);
            let tail = style.number("dx2", 25.0).clamp(0.0, width);
            let tail_half = style.number("dy2", 30.0).clamp(0.0, height / 2.0);
            let notch = style.number("notch", 0.0).clamp(0.0, width);
            let flare = if name == "tailedNotchedArrow" && tail_half > 0.0 {
                (tail_half - t) * notch / tail_half
            } else {
                tail_half - t
            };
            Paths::new(polygon_path(&[
                (x, cy - tail_half),
                (x + tail, cy - tail_half),
                (x + tail + flare, cy - t),
                (right - l, cy - t),
                (right - l, cy - t - a),
                (right, cy),
                (right - l, cy + t + a),
                (right - l, cy + t),
                (x + tail + flare, cy + t),
                (x + tail, cy + tail_half),
                (x, cy + tail_half),
                (x + notch, cy),
            ]))
        }
        // A bar along the bottom with heads at both ends and a third shaft
        // rising from its middle; heads are `dx` long and `arrowHead` wide.
        "triadArrow" => {
            let t = style.number("dy", 10.0).clamp(0.0, width.min(height) / 2.0);
            let l = style.number("dx", 20.0).clamp(0.0, width.min(height));
            let a = style.number("arrowhead", 40.0).clamp(0.0, height);
            let bar = bottom - a / 2.0;
            Paths::new(polygon_path(&[
                (cx + t, bar - t),
                (right - l, bar - t),
                (right - l, bottom - a),
                (right, bar),
                (right - l, bottom),
                (right - l, bar + t),
                (x + l, bar + t),
                (x + l, bottom),
                (x, bar),
                (x + l, bottom - a),
                (x + l, bar - t),
                (cx - t, bar - t),
                (cx - t, y + l),
                (cx - a / 2.0, y + l),
                (cx, y),
                (cx + a / 2.0, y + l),
                (cx + t, y + l),
            ]))
        }
        "sharpArrow" => {
            let top = y + style.number("dy1", 0.5).clamp(0.0, 1.0) * height / 2.0;
            let low = bottom - (top - y);
            let shaft_end = right - style.number("dx1", 0.5).clamp(0.0, width);
            let barb = right - style.number("dx2", 0.5).clamp(0.0, width);
            let slope = if height > 0.0 {
                (right - barb) / (height / 2.0)
            } else {
                0.0
            };
            let back = shaft_end - slope * (top - y);
            let tail = x + style.number("notch", 0.0).clamp(0.0, width);
            Paths::new(polygon_path(&[
                (x, top),
                (shaft_end, top),
                (back, y),
                (barb, y),
                (right, cy),
                (barb, bottom),
                (back, bottom),
                (shaft_end, low),
                (x, low),
                (tail, cy),
            ]))
        }
        // An arrow whose tail is cut into two stripes, the body starting
        // `notch` along; `dy` insets the shaft by that fraction of half the
        // height and `dx` is the head's length.
        "stripedArrow" => {
            let top = y + style.number("dy", 0.5).clamp(0.0, 1.0) * height / 2.0;
            let low = bottom - (top - y);
            let head = right - style.number("dx", 0.5).clamp(0.0, width);
            let notch = style.number("notch", 0.0).clamp(0.0, width);
            let body = polygon_path(&[
                (x + notch, top),
                (head, top),
                (head, y),
                (right, cy),
                (head, bottom),
                (head, low),
                (x + notch, low),
            ]);
            let stripe = |from: f64, to: f64| {
                polygon_path(&[
                    (x + notch * from, low),
                    (x + notch * to, low),
                    (x + notch * to, top),
                    (x + notch * from, top),
                ])
            };
            Paths::new(format!(
                "{body} {} {}",
                stripe(0.0, 0.16),
                stripe(0.32, 0.8)
            ))
        }
        // A triangle whose apex sits `dx` of the way along the top.
        "basicAcuteTriangle" => {
            let apex = x + width * style.number("dx", 0.5);
            Paths::new(polygon_path(&[(x, bottom), (apex, y), (right, bottom)]))
        }
        // Half an ellipse as tall as the box, hanging from its top edge.
        "basicHalfCircle" => Paths::new(format!(
            "M {} {} A {} {} 0 0 0 {} {} A {} {} 0 0 0 {} {} Z",
            n(x),
            n(y),
            n(width / 2.0),
            n(height),
            n(cx),
            n(bottom),
            n(width / 2.0),
            n(height),
            n(right),
            n(y)
        )),
        // A ring: the outline runs clockwise and the hole, inset by `dx`,
        // against it, so the hole stays unfilled.
        "basicDonut" => {
            let dx = style
                .number("dx", 0.5)
                .clamp(0.0, (width / 2.0).min(height / 2.0));
            let (rx, ry) = (width / 2.0, height / 2.0);
            let (ix, iy) = (rx - dx, ry - dx);
            Paths::new(format!(
                "M {} {} A {} {} 0 0 1 {} {} A {} {} 0 0 1 {} {} Z \
                 M {} {} A {} {} 0 0 0 {} {} A {} {} 0 0 0 {} {} Z",
                n(x),
                n(cy),
                n(rx),
                n(ry),
                n(right),
                n(cy),
                n(rx),
                n(ry),
                n(x),
                n(cy),
                n(x + dx),
                n(cy),
                n(ix),
                n(iy),
                n(right - dx),
                n(cy),
                n(ix),
                n(iy),
                n(x + dx),
                n(cy)
            ))
        }
        // A lens pointed at top and bottom, whatever the box's proportions:
        // two curves whose handles draw.io puts on the box's sides.
        "basicPointedOval" => {
            let (upper, lower) = (y + height * 0.2847, y + height * 0.7153);
            Paths::new(format!(
                "M {} {} C {} {} {} {} {} {} C {} {} {} {} {} {} Z",
                n(cx),
                n(y),
                n(x),
                n(upper),
                n(x),
                n(lower),
                n(cx),
                n(bottom),
                n(right),
                n(lower),
                n(right),
                n(upper),
                n(cx),
                n(y)
            ))
        }
        "basicArc" => Paths::with(String::new(), vec![basic_arc(rect, style).0]),
        // A box whose corners are each styled and whose sides can be left out.
        // `rectOutline` repeats the outline `indent` in, as a second line or as
        // the inside of a frame.
        "basicRect" => {
            let shorter = width.min(height);
            let length = |key: &str, default: f64| {
                let value = style.number(key, default).max(0.0);
                if style.get("absolutecornersize") == Some("0") {
                    value.min(50.0) * shorter / 100.0
                } else {
                    value
                }
            };
            let size = length("size", 10.0).min(shorter / 2.0);
            let sides = ["top", "right", "bottom", "left"]
                .map(|side| style.get(side).is_none_or(|value| value != "0"));
            let corners = [
                "topleftstyle",
                "toprightstyle",
                "bottomrightstyle",
                "bottomleftstyle",
            ]
            .map(|key| {
                style
                    .get(key)
                    .filter(|value| *value != "default")
                    .or_else(|| style.get("rectstyle"))
                    .unwrap_or("square")
            });
            let whole = sides.iter().all(|side| *side);
            let outer = styled_corners(rect, corners, sides, size);
            let mut paths = if whole {
                Paths::new(corners_path(&outer, false))
            } else {
                Paths::fill_only(corners_path(&outer, false), sides_path(&outer, sides))
            };
            let folds = [(x + size, y + size), (right - size, y + size)]
                .into_iter()
                .chain([(right - size, bottom - size), (x + size, bottom - size)]);
            for ((corner, fold), style) in outer.iter().zip(folds).zip(corners) {
                if style == "fold" && corner.from != corner.to {
                    paths
                        .decorations
                        .push(polyline_path(&[corner.from, fold, corner.to]));
                }
            }
            let outline = style.get("rectoutline").unwrap_or("single");
            let plain = !corners
                .iter()
                .any(|style| matches!(*style, "invRound" | "fold"));
            if plain && matches!(outline, "double" | "frame") {
                let indent = length("indent", 2.0).min(shorter / 2.0 - size);
                // The inner outline runs out to the edge where a side is left out.
                let [top, right_in, bottom_in, left] =
                    sides.map(|side| if side { indent } else { 0.0 });
                let inner = styled_corners(
                    Rect {
                        x: x + left,
                        y: y + top,
                        width: width - left - right_in,
                        height: height - top - bottom_in,
                    },
                    corners,
                    sides,
                    (size - indent / 2.0).max(0.0),
                );
                match (outline, whole) {
                    // Traced the other way round, it cuts the middle out.
                    ("frame", true) => {
                        paths.outline = format!("{} {}", paths.outline, corners_path(&inner, true));
                    }
                    // Each run of sides is a band of its own.
                    ("frame", false) => {
                        let bands = side_runs(sides)
                            .into_iter()
                            .map(|run| {
                                format!(
                                    "M {} L {} Z",
                                    run_path(&outer, run, false),
                                    run_path(&inner, run, true)
                                )
                            })
                            .collect::<Vec<_>>();
                        paths = Paths::new(bands.join(" "));
                    }
                    (_, true) => paths.decorations.push(corners_path(&inner, true)),
                    (_, false) => paths.decorations.extend(sides_path(&inner, sides)),
                }
            }
            paths
        }
        // A frame, `dx` wide, whose corners are scooped out on both edges.
        "basicPlaqueFrame" => {
            let d = style
                .number("dx", 0.5)
                .clamp(0.0, (width / 4.0).min(height / 4.0));
            let scoop = |radius: f64, sweep: u8, to: (f64, f64)| {
                format!(
                    "A {} {} 0 0 {sweep} {} {}",
                    n(radius),
                    n(radius),
                    n(to.0),
                    n(to.1)
                )
            };
            Paths::new(format!(
                "M {} {} {} L {} {} {} L {} {} {} L {} {} {} Z M {} {} {} L {} {} {} L {} {} {} L {} {} {} Z",
                n(right - d),
                n(y),
                scoop(d, 0, (right, y + d)),
                n(right),
                n(bottom - d),
                scoop(d, 0, (right - d, bottom)),
                n(x + d),
                n(bottom),
                scoop(d, 0, (x, bottom - d)),
                n(x),
                n(y + d),
                scoop(d, 0, (x + d, y)),
                n(x + 2.0 * d),
                n(y + d),
                scoop(2.0 * d, 1, (x + d, y + 2.0 * d)),
                n(x + d),
                n(bottom - 2.0 * d),
                scoop(2.0 * d, 1, (x + 2.0 * d, bottom - d)),
                n(right - 2.0 * d),
                n(bottom - d),
                scoop(2.0 * d, 1, (right - d, bottom - 2.0 * d)),
                n(right - d),
                n(y + 2.0 * d),
                scoop(2.0 * d, 1, (right - 2.0 * d, y + d))
            ))
        }
        // A pyramid seen from a corner: `dx1` and `dx2` place its tip and its
        // near foot, `dy1` and `dy2` its left and right feet.
        "basicPyramid" => {
            let share = |key: &str, default: f64| style.number(key, default).clamp(0.0, 1.0);
            let tip = (x + width * share("dx1", 0.5), y);
            let foot = (x + width * share("dx2", 0.6), bottom);
            Paths::with(
                polygon_path(&[
                    tip,
                    (right, y + height * share("dy2", 0.8)),
                    foot,
                    (x, y + height * share("dy1", 0.9)),
                ]),
                vec![line_path(tip, foot)],
            )
        }
        // A button whose bevel, `dx` wide, is lit from the top left. It has no
        // border.
        "basicShadedButton" => {
            let bevel = style
                .number("dx", 0.5)
                .clamp(0.0, (width / 2.0).min(height / 2.0));
            let outer = [(x, y), (right, y), (right, bottom), (x, bottom)];
            let inner = [
                (x + bevel, y + bevel),
                (right - bevel, y + bevel),
                (right - bevel, bottom - bevel),
                (x + bevel, bottom - bevel),
            ];
            let mut paths = Paths::fill_only(rectangle_path(rect), Vec::new());
            // The left, top, right and bottom sides.
            paths.shades = [(3, -0.25), (0, -0.5), (1, 0.25), (2, 0.5)]
                .into_iter()
                .map(|(from, strength)| {
                    let to = (from + 1) % 4;
                    let side = polygon_path(&[outer[from], outer[to], inner[to], inner[from]]);
                    (side, strength)
                })
                .collect();
            paths
        }
        // A document with small rounded corners at its top; `size` is the share
        // of its height the wave at the foot takes.
        "flowchartDocument2" => {
            let dy = height * style.number("size", 0.5).clamp(0.0, 1.0);
            Paths::new(format!(
                "M {} {} A 5 5 0 0 1 {} {} L {} {} Q {} {} {} {} Q {} {} {} {} L {} {} A 5 5 0 0 1 {} {} Z",
                n(right - 5.0),
                n(y),
                n(right),
                n(y + 5.0),
                n(right),
                n(bottom - dy / 2.0),
                n(x + width * 0.75),
                n(bottom - 1.4 * dy),
                n(cx),
                n(bottom - dy / 2.0),
                n(x + width * 0.25),
                n(bottom + 0.4 * dy),
                n(x),
                n(bottom - dy / 2.0),
                n(x),
                n(y + 5.0),
                n(x + 5.0),
                n(y)
            ))
        }
        "ribbonSimple" => {
            let notch1 = style.number("notch1", 20.0).clamp(0.0, width);
            let notch2 = style.number("notch2", 20.0).clamp(0.0, width);
            Paths::new(polygon_path(&[
                (x, bottom),
                (x + notch1, cy),
                (x, y),
                (right - notch2, y),
                (right, cy),
                (right - notch2, bottom),
            ]))
        }
        "infographicCylinder" => {
            let dy = 10.0_f64.min(height / 2.0);
            let rx = width / 2.0;
            Paths::with(
                format!(
                    "M {} {} A {} {} 0 0 1 {} {} L {} {} A {} {} 0 0 1 {} {} Z",
                    n(x),
                    n(y + dy),
                    n(rx),
                    n(dy),
                    n(right),
                    n(y + dy),
                    n(right),
                    n(bottom - dy),
                    n(rx),
                    n(dy),
                    n(x),
                    n(bottom - dy)
                ),
                vec![format!(
                    "M {} {} A {} {} 0 0 0 {} {}",
                    n(x),
                    n(y + dy),
                    n(rx),
                    n(dy),
                    n(right),
                    n(y + dy)
                )],
            )
        }
        "stairs" => {
            let step = 25.0;
            let mut treads = Vec::new();
            let mut at = step;
            while at < width && treads.len() < 400 {
                treads.push(line_path((x + at, y), (x + at, bottom)));
                at += step;
            }
            treads.push(line_path((x, cy), (right, cy)));
            treads.push(polyline_path(&[
                (right - step, y),
                (right, cy),
                (right - step, bottom),
            ]));
            Paths::with(rectangle_path(rect), treads)
        }
        "bootstrapRoundRect" => Paths::new(rounded_rect_path(
            rect,
            style
                .number("rsize", 10.0)
                .clamp(0.0, width.min(height) / 2.0),
        )),
        "searchBox" => {
            let radius = 5.0_f64.min(width / 4.0).min(height / 4.0);
            let centre = (right - 15.0 + radius, cy - 8.0 + radius);
            Paths::with(
                rectangle_path(rect),
                vec![
                    ellipse_path(Rect {
                        x: centre.0 - radius,
                        y: centre.1 - radius,
                        width: radius * 2.0,
                        height: radius * 2.0,
                    }),
                    line_path((right - 19.0, cy + 9.0), (right - 13.0, cy + 1.0)),
                ],
            )
        }
        "comboBox" => {
            let button = 30.0_f64.min(width);
            let arrow = (button * 0.3).min(height * 0.3);
            let centre = (right - button / 2.0, cy);
            Paths::with(
                rounded_rect_path(rect, 5.0_f64.min(width / 4.0).min(height / 4.0)),
                vec![
                    line_path((right - button, y), (right - button, bottom)),
                    polygon_path(&[
                        (centre.0 - arrow, centre.1 - arrow / 2.0),
                        (centre.0 + arrow, centre.1 - arrow / 2.0),
                        (centre.0, centre.1 + arrow / 2.0),
                    ]),
                ],
            )
        }
        "simpleIcon" => Paths::with(
            rectangle_path(rect),
            vec![
                line_path((x, y), (right, bottom)),
                line_path((x, bottom), (right, y)),
            ],
        ),
        "iconGrid" => {
            let (columns, rows) = grid_size(style, "3,3");
            let box_width = width / (columns + (columns - 1.0) * 0.5);
            let box_height = height / (rows + (rows - 1.0) * 0.5);
            let mut cells = String::new();
            for column in 0..columns as usize {
                for row in 0..rows as usize {
                    if !cells.is_empty() {
                        cells.push(' ');
                    }
                    cells.push_str(&rectangle_path(Rect {
                        x: x + box_width * 1.5 * column as f64,
                        y: y + box_height * 1.5 * row as f64,
                        width: box_width,
                        height: box_height,
                    }));
                }
            }
            Paths::new(cells)
        }
        // The saw-tooth roof lean mapping draws for a source outside the plant.
        "outsideSources" => Paths::new(polygon_path(&[
            (x, bottom),
            (x, y + height * 0.3),
            (x + width * 0.33, y + height * 0.02),
            (x + width * 0.33, y + height * 0.3),
            (x + width * 0.67, y + height * 0.02),
            (x + width * 0.67, y + height * 0.3),
            (right, y + height * 0.02),
            (right, bottom),
        ])),
        // A button rounded along one edge only.
        "topButton" | "bottomButton" | "leftButton" | "rightButton" => {
            let radius = style
                .number("rsize", 10.0)
                .clamp(0.0, width.min(height) / 2.0);
            let (near, far) = match name {
                "topButton" => ((x, y), (right, y)),
                "bottomButton" => ((right, bottom), (x, bottom)),
                "leftButton" => ((x, bottom), (x, y)),
                _ => ((right, y), (right, bottom)),
            };
            // The square corners are the two the rounded pair does not touch.
            let square = match name {
                "topButton" => [(right, bottom), (x, bottom)],
                "bottomButton" => [(x, y), (right, y)],
                "leftButton" => [(right, y), (right, bottom)],
                _ => [(x, bottom), (x, y)],
            };
            // Step in from each rounded corner towards the sides that meet it.
            let toward = |from: (f64, f64), to: (f64, f64)| {
                let (dx, dy) = (to.0 - from.0, to.1 - from.1);
                let length = dx.hypot(dy);
                if length <= 0.0 {
                    from
                } else {
                    (from.0 + dx / length * radius, from.1 + dy / length * radius)
                }
            };
            let (into_near, into_far) = (toward(near, square[1]), toward(far, square[0]));
            let (out_near, out_far) = (toward(near, far), toward(far, near));
            Paths::new(format!(
                "M {} {} A {r} {r} 0 0 1 {} {} L {} {} A {r} {r} 0 0 1 {} {} L {} {} L {} {} Z",
                n(into_near.0),
                n(into_near.1),
                n(out_near.0),
                n(out_near.1),
                n(out_far.0),
                n(out_far.1),
                n(into_far.0),
                n(into_far.1),
                n(square[0].0),
                n(square[0].1),
                n(square[1].0),
                n(square[1].1),
                r = n(radius),
            ))
        }
        // A rectangle inset by the margins the style names, rounded or not.
        "marginRect" | "marginRoundRect" => {
            let margin = style.number("rectmargin", 0.0);
            let inset = |side: &str| margin + style.number(side, 0.0);
            let inner = Rect {
                x: x + inset("rectmarginleft"),
                y: y + inset("rectmargintop"),
                width: width - inset("rectmarginleft") - inset("rectmarginright"),
                height: height - inset("rectmargintop") - inset("rectmarginbottom"),
            };
            if inner.width <= 0.0 || inner.height <= 0.0 {
                Paths::new(String::new())
            } else if name == "marginRect" {
                Paths::new(rectangle_path(inner))
            } else {
                Paths::new(rounded_rect_path(inner, 10.0))
            }
        }
        // Three sides of a box, open along the bottom.
        "uRect" => Paths::new(polyline_path(&[
            (x, bottom),
            (x, y),
            (right, y),
            (right, bottom),
        ])),
        // A ticked checkbox, rounded by three pixels whatever its size.
        "bootstrapCheckbox" => Paths::with(
            rounded_rect_path(rect, 3.0),
            vec![polyline_path(&[
                (x + width * 0.8, y + height * 0.2),
                (x + width * 0.4, y + height * 0.8),
                (x + width * 0.25, y + height * 0.6),
            ])],
        ),
        // A bar with a pointer hanging off its lower edge.
        "barCallout" => {
            let dx = style.number("dx", 0.5).clamp(0.0, width);
            let dy = style.number("dy", 0.5).clamp(0.0, height);
            let near = (dx - dy * 0.35).max(0.0);
            let far = (dx + dy * 0.35).min(width);
            Paths::new(polygon_path(&[
                (x, y),
                (right, y),
                (right, bottom - dy),
                (x + far, bottom - dy),
                (x + dx, bottom),
                (x + near, bottom - dy),
                (x, bottom - dy),
            ]))
        }
        // A speech box: the body sits above its tail, which hangs from `dx`.
        "rectCallout" => {
            let dx = style.number("dx", 0.5).clamp(0.0, width);
            let dy = style.number("dy", 0.5).clamp(0.0, height);
            Paths::new(polygon_path(&[
                (x + dx - dy * 0.5, bottom - dy),
                (x, bottom - dy),
                (x, y),
                (right, y),
                (right, bottom - dy),
                (x + dx + dy * 0.5, bottom - dy),
                (x + dx - dy, bottom),
            ]))
        }
        // The same box with rounded corners and a curved tail.
        "roundRectCallout" => {
            let dy = style.number("dy", 0.5).clamp(0.0, height);
            let radius = style
                .number("size", 10.0)
                .clamp(0.0, height)
                .min((height - dy) / 2.0)
                .min(width / 2.0)
                .max(0.0);
            let dx = style
                .number("dx", 0.5)
                .clamp(0.0, width)
                .max(radius + dy * 0.5)
                .min(width - radius - dy * 0.5);
            let waist = bottom - dy;
            Paths::new(format!(
                "M {} {} L {} {} A {r} {r} 0 0 1 {} {} L {} {} A {r} {r} 0 0 1 {} {} \
                 L {} {} A {r} {r} 0 0 1 {} {} L {} {} A {r} {r} 0 0 1 {} {} \
                 L {} {} A {} {} 0 0 1 {} {} A {} {} 0 0 0 {} {} Z",
                n(x + dx - dy * 0.5),
                n(waist),
                n(x + radius),
                n(waist),
                n(x),
                n(waist - radius),
                n(x),
                n(y + radius),
                n(x + radius),
                n(y),
                n(right - radius),
                n(y),
                n(right),
                n(y + radius),
                n(right),
                n(waist - radius),
                n(right - radius),
                n(waist),
                n(x + dx + dy * 0.5),
                n(waist),
                n(1.9 * dy),
                n(1.4 * dy),
                n(x + dx - dy),
                n(bottom),
                n(0.9 * dy),
                n(1.4 * dy),
                n(x + dx - dy * 0.5),
                n(waist),
                r = n(radius),
            ))
        }
        // A process box with a band across the top for its name.
        "manufacturingProcess" => {
            let band = (style.number("fontsize", 8.0) * 1.5).min(height);
            Paths::with(
                rectangle_path(rect),
                vec![line_path((x, y + band), (right, y + band))],
            )
        }
        // A data box: an open-topped box ruled into rows.
        "dataBox" => Paths::with(
            polyline_path(&[(x, bottom), (x, y), (right, y), (right, bottom)]),
            (1..5)
                .map(|row| {
                    let at = y + height * f64::from(row) * 0.2;
                    line_path((x, at), (right, at))
                })
                .collect(),
        ),
        // A striped arrow: material pushed downstream.
        "pushArrow" => Paths::with(
            polygon_path(&[
                (x, y + height * 0.17),
                (x + width * 0.75, y + height * 0.17),
                (x + width * 0.75, y),
                (right, cy),
                (x + width * 0.75, bottom),
                (x + width * 0.75, y + height * 0.83),
                (x, y + height * 0.83),
            ]),
            (0..3)
                .map(|stripe| {
                    let left = x + width * (0.12 * 2.0 * f64::from(stripe));
                    rectangle_path(Rect {
                        x: left,
                        y: y + height * 0.17,
                        width: width * 0.12,
                        height: height * 0.66,
                    })
                })
                .collect(),
        ),
        // A hooked arrow: material pulled by the next process.
        "physicalPull" => Paths::with(
            polygon_path(&[
                (x + width * 0.9071, y + height * 0.6191),
                (x + width * 0.9794, y + height * 0.4951),
                (right, y + height * 0.6438),
            ]),
            vec![format!(
                "M {} {} A {} {} 0 1 0 {} {}",
                n(x + width * 0.732),
                n(y + height * 0.0736),
                n(width * 0.4827),
                n(height * 0.4959),
                n(x + width * 0.9553),
                n(y + height * 0.6191)
            )],
        ),
        "inventoryBox" => Paths::with(
            polygon_path(&[(x, bottom), (cx, y), (right, bottom)]),
            vec![
                line_path(
                    (x + width * 0.4, y + height * 0.45),
                    (x + width * 0.6, y + height * 0.45),
                ),
                line_path((cx, y + height * 0.45), (cx, y + height * 0.85)),
                line_path(
                    (x + width * 0.4, y + height * 0.85),
                    (x + width * 0.6, y + height * 0.85),
                ),
            ],
        ),
        "horLines" => Paths::fill_only(
            rectangle_path(rect),
            vec![
                line_path((x, y), (right, y)),
                line_path((x, bottom), (right, bottom)),
            ],
        ),
        "rackContainer" => {
            // The numbered rail down the side is drawn as the band it occupies.
            let rail = if style
                .get("numberdisplay")
                .is_some_and(|value| value == "off")
            {
                0.0
            } else {
                24.0_f64.min(width / 2.0)
            };
            Paths::with(
                rectangle_path(Rect {
                    x: x + rail,
                    width: width - rail,
                    ..rect
                }),
                if rail > 0.0 {
                    vec![line_path((x + rail, y), (x + rail, bottom))]
                } else {
                    Vec::new()
                },
            )
        }
        // A dashed run across the ground, with a flat head at one or both ends.
        "isometricDashedEdge" | "isometricDashedEdgeOne" | "isometricDashedEdgeTwo" => {
            let mut heads = vec![line_path((x, y), (right, bottom))];
            if name != "isometricDashedEdge" {
                heads.push(polygon_path(&[
                    (right - 21.0, y + 5.5),
                    (right, y),
                    (right - 9.7, y + 12.2),
                ]));
            }
            if name == "isometricDashedEdgeTwo" {
                heads.push(polygon_path(&[
                    (x + 21.0, bottom - 5.5),
                    (x, bottom),
                    (x + 9.7, bottom - 12.2),
                ]));
            }
            Paths::fill_only(String::new(), heads)
        }
        "isometricArrowNE"
        | "isometricArrowSE"
        | "isometricArrowSW"
        | "isometricArrowNW"
        | "isometricArrowlessNE" => Paths::new(isometric_arrow_path(name, rect)),
        // A brace across the top half of the box, drawn as a line.
        "curlyBrace" => {
            let radius = (width * 0.125).min(height / 2.0);
            Paths::fill_only(
                String::new(),
                vec![format!(
                    "M {} {} A {} {} 0 0 1 {} {} L {} {} A {} {} 0 0 0 {} {} A {} {} 0 0 0 {} {} L {} {} A {} {} 0 0 1 {} {}",
                    n(x),
                    n(cy + radius),
                    n(radius),
                    n(radius),
                    n(x + radius),
                    n(cy),
                    n(cx - radius),
                    n(cy),
                    n(radius),
                    n(radius),
                    n(cx),
                    n(cy - radius),
                    n(radius),
                    n(radius),
                    n(cx + radius),
                    n(cy),
                    n(right - radius),
                    n(cy),
                    n(radius),
                    n(radius),
                    n(right),
                    n(cy + radius)
                )],
            )
        }
        "uTurnArrow" => {
            let head = style.number("arrowhead", 40.0).clamp(0.0, height);
            let dy = style.number("dy", 0.5).clamp(0.0, height);
            let dx = (height - head / 2.0 + dy) / 2.0;
            let dx2 = style.number("dx2", 20.0).max(0.0);
            let far = width.max(dx);
            Paths::new(format!(
                "M {} {} L {} {} L {} {} L {} {} A {} {} 0 0 0 {} {} L {} {} L {} {} L {} {} A {} {} 0 0 1 {} {} Z",
                n(x + dx),
                n(y),
                n(x + dx + dx2),
                n(y + head * 0.5),
                n(x + dx),
                n(y + head),
                n(x + dx),
                n(y + head / 2.0 + dy),
                n(dx - 2.0 * dy),
                n(dx - 2.0 * dy),
                n(x + dx),
                n(bottom - 2.0 * dy),
                n(x + far),
                n(bottom - 2.0 * dy),
                n(x + far),
                n(bottom),
                n(x + dx),
                n(bottom),
                n(dx),
                n(dx),
                n(x + dx),
                n(y + head / 2.0 - dy)
            ))
        }
        // The cross that ends a UML lifeline.
        "umlDestroy" => Paths::fill_only(
            String::new(),
            vec![
                line_path((right, y), (x, bottom)),
                line_path((x, y), (right, bottom)),
            ],
        ),
        // A provided interface: a circle on a stalk.
        "lollipop" => {
            let size = style.number("size", 10.0).clamp(0.0, height);
            Paths::with(
                ellipse_path(Rect {
                    x: cx - size / 2.0,
                    y,
                    width: size,
                    height: size,
                }),
                vec![line_path((cx, y + size), (cx, bottom))],
            )
        }
        // A required interface: the socket half of the same pair.
        "requiredInterface" => Paths::fill_only(
            String::new(),
            vec![format!(
                "M {} {} Q {} {} {} {} Q {} {} {} {}",
                n(x),
                n(y),
                n(right),
                n(y),
                n(right),
                n(cy),
                n(right),
                n(bottom),
                n(x),
                n(bottom)
            )],
        ),
        "corner" => {
            let dx = style.number("dx", 20.0).clamp(0.0, width);
            let dy = style.number("dy", 20.0).clamp(0.0, height);
            Paths::new(corner_path(
                style,
                &[
                    (x, y),
                    (right, y),
                    (right, y + dy),
                    (x + dx, y + dy),
                    (x + dx, bottom),
                    (x, bottom),
                ],
            ))
        }
        // Four quadratic curves that bow towards the centre.
        "switch" => Paths::new(format!(
            "M {} {} Q {} {} {} {} Q {} {} {} {} Q {} {} {} {} Q {} {} {} {} Z",
            n(x),
            n(y),
            n(cx),
            n(y + height * 0.5),
            n(right),
            n(y),
            n(x + width * 0.5),
            n(cy),
            n(right),
            n(bottom),
            n(cx),
            n(y + height * 0.5),
            n(x),
            n(bottom),
            n(x + width * 0.5),
            n(cy),
            n(x),
            n(y)
        )),
        // A module: a box with two tabs on its left edge.
        "module" => {
            let dx = style.number("jettywidth", 20.0).clamp(0.0, width);
            let dy = style.number("jettyheight", 10.0).clamp(0.0, height);
            let x0 = x + dx / 2.0;
            let x1 = x0 + dx / 2.0;
            let y0 = y + dy.min(height - dy).max(0.0);
            let y1 = (y0 + 2.0 * dy).min(bottom - dy).max(y0);
            Paths::with(
                polygon_path(&[
                    (x0, y),
                    (right, y),
                    (right, bottom),
                    (x0, bottom),
                    (x0, y1 + dy),
                    (x, y1 + dy),
                    (x, y1),
                    (x0, y1),
                    (x0, y0 + dy),
                    (x, y0 + dy),
                    (x, y0),
                    (x0, y0),
                ]),
                vec![
                    polyline_path(&[(x0, y0), (x1, y0), (x1, y0 + dy), (x0, y0 + dy)]),
                    polyline_path(&[(x0, y1), (x1, y1), (x1, y1 + dy), (x0, y1 + dy)]),
                ],
            )
        }
        "crossbar" => Paths::fill_only(
            String::new(),
            vec![
                line_path((x, y), (x, bottom)),
                line_path((right, y), (right, bottom)),
                line_path((x, cy), (right, cy)),
            ],
        ),
        // A measurement: two witness lines and a double-headed dimension line.
        "dimension" => {
            let stroke = style.number("strokewidth", 1.0).max(0.0) / 2.0;
            let arrow = 10.0 + 2.0 * stroke;
            let line = bottom - arrow / 2.0;
            // Each head is two lines out from its tip.
            let head = |tip: f64, back: f64| {
                [-arrow, arrow]
                    .map(|side| line_path((tip, line), (back, line + side / 2.0)))
                    .join(" ")
            };
            let (from, to) = (x + stroke, right - stroke);
            Paths::fill_only(
                String::new(),
                vec![
                    line_path((x, y), (x, bottom)),
                    head(from, from + arrow),
                    line_path((from, line), (to, line)),
                    line_path((right, y), (right, bottom)),
                    head(to, to - arrow),
                ],
            )
        }
        // A filled disc four units inside its box, or a fifth of a small one,
        // with an unfilled ring round it on an end state, as draw.io draws it.
        "startState" | "endState" => {
            let inset = 4.0f64.min(width / 5.0).min(height / 5.0);
            Paths::with(
                ellipse_path(rect.grow(-inset)),
                if name == "endState" {
                    vec![ellipse_path(rect)]
                } else {
                    Vec::new()
                },
            )
        }
        "wall" => {
            let thickness = style.number("wallthickness", 10.0).clamp(0.0, height);
            Paths::new(rectangle_path(Rect {
                x,
                y: cy - thickness / 2.0,
                width,
                height: thickness,
            }))
        }
        "wallCorner" => {
            let thickness = style
                .number("wallthickness", 10.0)
                .clamp(0.0, width.min(height));
            Paths::new(polygon_path(&[
                (x, bottom),
                (x, y),
                (right, y),
                (right, y + thickness),
                (x + thickness, y + thickness),
                (x + thickness, bottom),
            ]))
        }
        "window" => {
            let thickness = style.number("wallthickness", 10.0).clamp(0.0, height);
            Paths::with(
                rectangle_path(Rect {
                    x,
                    y: cy - thickness / 2.0,
                    width,
                    height: thickness,
                }),
                vec![line_path((x, cy), (right, cy))],
            )
        }
        // A door is a frame of a fixed five units, with the leaf's swing drawn
        // as a quarter circle of the opening's width.
        "doorLeft" | "doorRight" => {
            let frame = 5.0_f64.min(height);
            let sweep = u8::from(name == "doorLeft");
            let (from, to) = if name == "doorLeft" {
                ((right, y + frame), (x, y + frame + width))
            } else {
                ((x, y + frame), (right, y + frame + width))
            };
            Paths::with(
                rectangle_path(Rect {
                    x,
                    y,
                    width,
                    height: frame,
                }),
                vec![format!(
                    "M {} {} A {} {} 0 0 {sweep} {} {} L {} {}",
                    n(from.0),
                    n(from.1),
                    n(width),
                    n(width),
                    n(to.0),
                    n(to.1),
                    n(if name == "doorLeft" { x } else { right }),
                    n(y + frame)
                )],
            )
        }
        "doorDouble" => {
            let frame = 5.0_f64.min(height);
            let half = width / 2.0;
            Paths::with(
                rectangle_path(Rect {
                    x,
                    y,
                    width,
                    height: frame,
                }),
                vec![
                    line_path((cx, y), (cx, y + frame)),
                    format!(
                        "M {} {} A {} {} 0 0 1 {} {} L {} {}",
                        n(cx),
                        n(y + frame),
                        n(half),
                        n(half),
                        n(x),
                        n(y + frame + half),
                        n(x),
                        n(y + frame)
                    ),
                    format!(
                        "M {} {} A {} {} 0 0 0 {} {} L {} {}",
                        n(cx),
                        n(y + frame),
                        n(half),
                        n(half),
                        n(right),
                        n(y + frame + half),
                        n(right),
                        n(y + frame)
                    ),
                ],
            )
        }
        // A group only positions its children; draw.io gives it no outline. A
        // waypoint is the same idea for an edge: a point a route passes
        // through, with nothing drawn at it.
        "group" | "waypoint" => Paths::new(String::new()),
        "partialRectangle" => {
            // Table and lane cells draw only the sides they switch on.
            // The sides are one path, so a dash pattern runs on round the
            // corners as it does in draw.io.
            let mut sides = format!("M {} {}", n(x), n(y));
            let mut drawn = false;
            for (side, to_x, to_y) in [
                ("top", right, y),
                ("right", right, bottom),
                ("bottom", x, bottom),
                ("left", x, y),
            ] {
                let on = style.get(side).is_none_or(|value| value == "1");
                drawn |= on;
                sides.push_str(&format!(
                    " {} {} {}",
                    if on { "L" } else { "M" },
                    n(to_x),
                    n(to_y)
                ));
            }
            let sides = if drawn { vec![sides] } else { Vec::new() };
            Paths::fill_only(rectangle_path(rect), sides)
        }
        "umlLifeline" => {
            let head = style.number("size", 40.0).min(height).max(0.0);
            let head_rect = Rect {
                height: head,
                ..rect
            };
            // `participant` puts another shape at the head, such as an actor.
            let mut paths = match style.get("participant") {
                Some(participant) => Some(participant)
                    .filter(|value| *value != "umlLifeline" && registered_bare_shape(value))
                    .and_then(|value| canonical_shape(&value.to_ascii_lowercase()))
                    .filter(|value| *value != "umlLifeline")
                    .and_then(|value| shape_paths(value, head_rect, style))
                    .unwrap_or_else(|| Paths::new(String::new())),
                None if style.flag("rounded") => Paths::new(rounded_rect_path(
                    head_rect,
                    corner_radius(head_rect, style),
                )),
                None => Paths::new(rectangle_path(head_rect)),
            };
            // The line below is always the last part, which is drawn dashed.
            paths
                .decorations
                .push(line_path((cx, y + head), (cx, bottom)));
            paths
        }
        // The frame's name tab has its lower right corner cut off and takes the
        // fill; the frame itself takes only `swimlaneFillColor`.
        "umlFrame" => {
            let tab = umlframe_tab(rect, style);
            let (edge, foot) = (x + tab.width, y + tab.height);
            let mut paths = Paths::fill_only(
                rectangle_path(rect),
                vec![polyline_path(&[
                    (edge, y),
                    (right, y),
                    (right, bottom),
                    (x, bottom),
                    (x, foot),
                ])],
            );
            paths.layers = vec![(
                polygon_path(&[
                    (x, y),
                    (edge, y),
                    (edge, (foot - 15.0).max(y)),
                    ((edge - 10.0).max(x), foot),
                    (x, foot),
                ]),
                true,
            )];
            paths
        }
        // UML's analysis stereotypes, as draw.io draws them: a boundary is a
        // circle on a T laid on its side, an entity a circle on a line and a
        // control a circle with an arrowhead on top.
        "umlBoundary" => Paths::with(
            ellipse_path(Rect {
                x: x + width / 6.0,
                width: width * 5.0 / 6.0,
                ..rect
            }),
            vec![
                line_path((x, y + height / 4.0), (x, y + height * 3.0 / 4.0)),
                line_path((x, cy), (x + width / 6.0, cy)),
            ],
        ),
        "umlEntity" => Paths::with(
            ellipse_path(rect),
            vec![line_path(
                (x + width / 8.0, bottom),
                (x + width * 7.0 / 8.0, bottom),
            )],
        ),
        "umlControl" => Paths::with(
            ellipse_path(Rect {
                y: y + height / 8.0,
                height: height * 7.0 / 8.0,
                ..rect
            }),
            [y, y + height / 4.0]
                .map(|end| {
                    line_path(
                        (x + width * 3.0 / 8.0, y + height / 8.0 * 1.1),
                        (x + width * 5.0 / 8.0, end),
                    )
                })
                .to_vec(),
        ),
        // A flowchart sort: a diamond cut across the middle.
        "sortShape" => Paths::with(
            corner_path(style, &[(cx, y), (right, cy), (cx, bottom), (x, cy)]),
            vec![line_path((x, cy), (right, cy))],
        ),
        // An ellipse with a cross in it, upright or turned to a saltire.
        "orEllipse" => Paths::with(
            ellipse_path(rect),
            vec![
                line_path((x, cy), (right, cy)),
                line_path((cx, y), (cx, bottom)),
            ],
        ),
        "sumEllipse" => {
            let (near_x, far_x) = (x + 0.145 * width, x + 0.855 * width);
            let (near_y, far_y) = (y + 0.145 * height, y + 0.855 * height);
            Paths::with(
                ellipse_path(rect),
                vec![
                    line_path((near_x, near_y), (far_x, far_y)),
                    line_path((far_x, near_y), (near_x, far_y)),
                ],
            )
        }
        // A reel of tape: an ellipse with the tape running off its foot.
        "tapeData" => Paths::with(
            ellipse_path(rect),
            vec![line_path((cx, bottom), (right, bottom))],
        ),
        // An associative entity: a relationship's diamond inside an entity.
        "associativeEntity" => Paths::with(
            if style.flag("rounded") {
                rounded_rect_path(rect, corner_radius(rect, style))
            } else {
                rectangle_path(rect)
            },
            vec![corner_path(
                style,
                &[(cx, y), (right, cy), (cx, bottom), (x, cy)],
            )],
        ),
        // A provided interface's ball in a required interface's socket.
        "providedRequiredInterface" => {
            let inset = style.number("inset", 2.0) + style.number("strokewidth", 1.0);
            Paths::with(
                ellipse_path(Rect {
                    x,
                    y: y + inset,
                    width: (width - 2.0 * inset).max(0.0),
                    height: (height - 2.0 * inset).max(0.0),
                }),
                vec![format!(
                    "M {} {} Q {} {} {} {} Q {} {} {} {}",
                    n(cx),
                    n(y),
                    n(right),
                    n(y),
                    n(right),
                    n(cy),
                    n(right),
                    n(bottom),
                    n(cx),
                    n(bottom)
                )],
            )
        }
        // A required interface's socket, hanging from a line below it.
        "requires" => {
            let size = style.number("size", 10.0);
            let inset = style.number("inset", 2.0) + style.number("strokewidth", 1.0);
            let (reach, deep) = (size / 2.0 + inset, y + size + inset);
            Paths::fill_only(
                String::new(),
                vec![
                    line_path((cx, deep), (cx, bottom)),
                    format!(
                        "M {} {} Q {} {} {} {} Q {} {} {} {}",
                        n(cx - reach),
                        n(y + size / 2.0),
                        n(cx - reach),
                        n(deep),
                        n(cx),
                        n(deep),
                        n(cx + reach),
                        n(deep),
                        n(cx + reach),
                        n(y + size / 2.0)
                    ),
                ],
            )
        }
        // The older isometric cube: always at 30 degrees, and centred in its
        // box at its own proportions.
        "isoCube" => {
            let tan = (PI / 6.0).tan();
            let side = width.min(height / (0.5 + tan));
            let lift = side * (0.5 - tan) / 2.0;
            let (x, y) = (cx - side / 2.0, cy - side / 2.0);
            let (right, quarter) = (x + side, side / 4.0);
            let middle = y + side / 2.0 - lift;
            Paths::with(
                polygon_path(&[
                    (x, y + quarter),
                    (cx, y + lift),
                    (right, y + quarter),
                    (right, y + side - quarter),
                    (cx, y + side - lift),
                    (x, y + side - quarter),
                ]),
                vec![
                    polyline_path(&[(x, y + quarter), (cx, middle), (right, y + quarter)]),
                    line_path((cx, middle), (cx, y + side - lift)),
                ],
            )
        }
        // An ellipse with a line through it, across unless `line=vertical`.
        "lineEllipse" => Paths::with(
            ellipse_path(rect),
            vec![if style.get("line") == Some("vertical") {
                line_path((cx, y), (cx, bottom))
            } else {
                line_path((x, cy), (right, cy))
            }],
        ),
        // Three bars, each a fifth of the width, painted in the stroke colour.
        "parallelMarker" => {
            let bar = width / 5.0;
            Paths::new(
                [0.0, 2.0, 4.0]
                    .iter()
                    .map(|step| {
                        rectangle_path(Rect {
                            x: x + bar * step,
                            width: bar,
                            ..rect
                        })
                    })
                    .collect::<Vec<_>>()
                    .join(" "),
            )
        }
        // A T: a bar `dy` deep across the top over a stem `dx` wide.
        "tee" => {
            let dx = style.number("dx", 20.0).clamp(0.0, width);
            let dy = style.number("dy", 20.0).clamp(0.0, height);
            Paths::new(corner_path(
                style,
                &[
                    (x, y),
                    (right, y),
                    (right, y + dy),
                    (cx + dx / 2.0, y + dy),
                    (cx + dx / 2.0, bottom),
                    (cx - dx / 2.0, bottom),
                    (cx - dx / 2.0, y + dy),
                    (x, y + dy),
                ],
            ))
        }
        "edgeShape" => Paths::new(String::new()),
        "message" => Paths::with(
            rectangle_path(rect),
            vec![polyline_path(&[(x, y), (cx, cy), (right, y)])],
        ),
        // draw.io's callout: `size` is the tail's depth and `base` its width,
        // both in pixels; the tail's left side starts at `position` and its
        // tip is at `position2`, each a fraction of the width.
        "callout" => {
            let depth = style.number("size", 30.0).clamp(0.0, height);
            let position = width * style.number("position", 0.5).clamp(0.0, 1.0);
            let tip = width * style.number("position2", 0.5).clamp(0.0, 1.0);
            let base = style.number("base", 20.0).clamp(0.0, width);
            // draw.io keeps the tail's tip sharp when it rounds the rest.
            Paths::new(corner_path_except(
                style,
                &[
                    (x, y),
                    (right, y),
                    (right, bottom - depth),
                    (x + (position + base).min(width), bottom - depth),
                    (x + tip, bottom),
                    (x + position, bottom - depth),
                    (x, bottom - depth),
                ],
                &[4],
            ))
        }
        other => return flowchart_paths(other, rect),
    })
}

/// A corner of a box, from where the outline leaves one side to where it meets
/// the next, clockwise.
struct Corner {
    from: (f64, f64),
    to: (f64, f64),
    /// The radius and the clockwise sweep of a rounded corner; others are cut.
    arc: Option<(f64, bool)>,
}

/// The corners of `rect` clockwise from the top left, `size` deep where their
/// style is not square and both their sides are drawn.
fn styled_corners(rect: Rect, styles: [&str; 4], sides: [bool; 4], size: f64) -> [Corner; 4] {
    let (right, bottom) = (rect.right(), rect.bottom());
    // Each corner with the ways back along its first side and on along its next.
    let places = [
        ((rect.x, rect.y), (0.0, 1.0), (1.0, 0.0)),
        ((right, rect.y), (-1.0, 0.0), (0.0, 1.0)),
        ((right, bottom), (0.0, -1.0), (-1.0, 0.0)),
        ((rect.x, bottom), (1.0, 0.0), (0.0, -1.0)),
    ];
    std::array::from_fn(|index| {
        let (at, back, on) = places[index];
        let known = matches!(styles[index], "rounded" | "invRound" | "snip" | "fold");
        let cut = if known && sides[index] && sides[(index + 3) % 4] {
            size
        } else {
            0.0
        };
        Corner {
            from: (at.0 + back.0 * cut, at.1 + back.1 * cut),
            to: (at.0 + on.0 * cut, at.1 + on.1 * cut),
            arc: match styles[index] {
                "rounded" if cut > 0.0 => Some((cut, true)),
                "invRound" if cut > 0.0 => Some((cut, false)),
                _ => None,
            },
        }
    })
}

/// The outline round a corner, from the point before it.
fn corner_step(corner: &Corner, reversed: bool) -> String {
    let to = if reversed { corner.from } else { corner.to };
    if corner.from == corner.to {
        return String::new();
    }
    match corner.arc {
        Some((radius, clockwise)) => format!(
            " A {} {} 0 0 {} {} {}",
            n(radius),
            n(radius),
            u8::from(clockwise != reversed),
            n(to.0),
            n(to.1)
        ),
        None => format!(" L {} {}", n(to.0), n(to.1)),
    }
}

fn corners_path(corners: &[Corner; 4], reversed: bool) -> String {
    let order = if reversed { [3, 2, 1, 0] } else { [0, 1, 2, 3] };
    let mut path = String::new();
    for index in order {
        let corner = &corners[index];
        let from = if reversed { corner.to } else { corner.from };
        path.push_str(if path.is_empty() { "M" } else { " L" });
        path.push_str(&format!(" {} {}", n(from.0), n(from.1)));
        path.push_str(&corner_step(corner, reversed));
    }
    path.push_str(" Z");
    path
}

/// The drawn sides of a box in runs of neighbours, each its first side counted
/// clockwise from the top and how many follow on.
fn side_runs(sides: [bool; 4]) -> Vec<(usize, usize)> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    // Starting after a side that is left out keeps a run in one piece.
    let first = (0..4).find(|side| !sides[(side + 3) % 4]).unwrap_or(0);
    for side in first..first + 4 {
        if !sides[side % 4] {
            continue;
        }
        match runs.last_mut() {
            Some((from, length)) if *from + *length == side => *length += 1,
            _ => runs.push((side, 1)),
        }
    }
    runs
}

/// The line along a run of sides and round the corners inside it, without the
/// command that starts it.
fn run_path(corners: &[Corner; 4], (first, length): (usize, usize), reversed: bool) -> String {
    let corner = |index: usize| &corners[index % 4];
    let point = |at: (f64, f64)| format!("{} {}", n(at.0), n(at.1));
    let mut path = point(if reversed {
        corner(first + length).from
    } else {
        corner(first).to
    });
    for step in 1..=length {
        let index = if reversed {
            first + length - step
        } else {
            first + step
        };
        let (end, last) = (corner(index), step == length);
        path.push_str(" L ");
        path.push_str(&point(if reversed { end.to } else { end.from }));
        if !last {
            path.push_str(&corner_step(end, reversed));
        }
    }
    path
}

/// The sides of a box that are drawn, joined round the corners between them.
fn sides_path(corners: &[Corner; 4], sides: [bool; 4]) -> Vec<String> {
    side_runs(sides)
        .into_iter()
        .map(|run| format!("M {}", run_path(corners, run, false)))
        .collect()
}

/// The basic library's arc between two angles measured from the top, and the
/// arrowheads `startArrow` and `endArrow` put on it. Room is left for the heads
/// by drawing the arc half a head further in.
pub(super) fn basic_arc(rect: Rect, style: &Style) -> (String, Vec<(&'static str, Marker)>) {
    let start = style.number("startangle", 0.25).clamp(0.0, 1.0) * 2.0 * PI;
    let end = style.number("endangle", 0.75).clamp(0.0, 1.0) * 2.0 * PI;
    let width = style.number("strokewidth", 1.0).max(0.0);
    let heads = ["start", "end"].map(|end| {
        let kind = style.text(&format!("{end}arrow"), "none");
        let size = style.number(&format!("{end}size"), DEFAULT_MARKER_SIZE);
        (kind != "none").then_some((end, kind, size))
    });
    let room = heads
        .iter()
        .flatten()
        .map(|(_, _, size)| (size + width) / 2.0)
        .fold(0.0, f64::max);
    let (cx, cy) = rect.center();
    let rx = (rect.width / 2.0 - room).max(0.0);
    let ry = (rect.height / 2.0 - room).max(0.0);
    let mut span = end - start;
    if span < 0.0 {
        span += 2.0 * PI;
    }
    let large = u8::from(span > PI);
    let mut ends = [start, end].map(|angle| (cx + angle.sin() * rx, cy - angle.cos() * ry));
    let mut markers = Vec::new();
    for (index, head) in heads.into_iter().enumerate() {
        let Some((name, kind, size)) = head else {
            continue;
        };
        // A head points along the arc, out of its end.
        let (angle, way) = if index == 0 {
            (start, -1.0)
        } else {
            (end, 1.0)
        };
        let (dx, dy) = (way * rx * angle.cos(), way * ry * angle.sin());
        let length = (dx * dx + dy * dy).sqrt();
        if length <= 0.0 {
            continue;
        }
        let direction = (dx / length, dy / length);
        let tip = ends[index];
        let end_of = End {
            start: index == 0,
            filled: style.get(&format!("{name}fill")) != Some("0"),
        };
        if let Some(head) = marker(&kind, tip, direction, size, width, end_of) {
            ends[index] = (
                tip.0 - direction.0 * head.trim,
                tip.1 - direction.1 * head.trim,
            );
            markers.push((name, head));
        }
    }
    let path = format!(
        "M {} {} A {} {} 0 {large} 1 {} {}",
        n(ends[0].0),
        n(ends[0].1),
        n(rx),
        n(ry),
        n(ends[1].0),
        n(ends[1].1)
    );
    (path, markers)
}

/// The tab a UML frame carries in its top-left corner, which is also where the
/// frame's name goes.
pub(super) fn umlframe_tab(rect: Rect, style: &Style) -> Rect {
    Rect {
        width: style.number("width", 60.0).max(10.0).min(rect.width),
        height: style.number("height", 30.0).max(15.0).min(rect.height),
        ..rect
    }
}

/// The tab a folder carries, which a package also uses for its name.
/// The corner of a shape draw.io rounds with arcs of its own: `arcSize` is the
/// radius when absolute, and otherwise a plain share of the shorter side.
fn shape_arc(style: &Style, rect: Rect) -> f64 {
    let arc = style.number("arcsize", 0.1).max(0.0);
    if style.flag("absolutearcsize") {
        arc
    } else {
        arc * rect.width.min(rect.height)
    }
}

pub(super) fn folder_tab(rect: Rect, style: &Style) -> Rect {
    let width = style.number("tabwidth", 60.0).clamp(0.0, rect.width);
    let height = style.number("tabheight", 20.0).clamp(0.0, rect.height);
    let right = if style
        .get("tabposition")
        .is_some_and(|value| value == "left")
    {
        rect.x + width
    } else {
        rect.right()
    };
    Rect {
        x: right - width,
        y: rect.y,
        width,
        height,
    }
}

/// The columns and rows a mock-up icon grid is laid out in, from its
/// `gridSize="columns,rows"` style.
pub(super) fn grid_size(style: &Style, default: &str) -> (f64, f64) {
    let value = style.text("gridsize", default);
    let mut parts = value.split(',').map(|part| {
        part.trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .map_or(3.0, |value| value.clamp(1.0, 64.0).trunc())
    });
    (parts.next().unwrap_or(3.0), parts.next().unwrap_or(3.0))
}

/// One of the AWS 3D set's ground arrows: a shaft along the box's diagonal, a
/// flat head at one end and a rounded foot at the other.
pub(super) fn isometric_arrow_path(name: &str, rect: Rect) -> String {
    let Rect { x, y, .. } = rect;
    let (right, bottom) = (rect.right(), rect.bottom());
    // Each variant is the same drawing read from a different corner.
    let (head, foot, sweep) = match name {
        "isometricArrowNE" => ((right, y), (x, bottom), 1),
        "isometricArrowSE" => ((right, bottom), (x, y), 0),
        "isometricArrowSW" => ((x, bottom), (right, y), 1),
        _ => ((x, y), (right, bottom), 0),
    };
    let horizontal = if head.0 > foot.0 { -1.0 } else { 1.0 };
    let vertical = if head.1 > foot.1 { -1.0 } else { 1.0 };
    let head_point =
        |along: f64, across: f64| (head.0 + horizontal * along, head.1 + vertical * across);
    let foot_point =
        |along: f64, across: f64| (foot.0 - horizontal * along, foot.1 - vertical * across);
    if name == "isometricArrowlessNE" {
        let start = head_point(3.1, 0.0);
        let shaft = head_point(0.0, 1.8);
        let tip = foot_point(9.7, 3.5);
        return format!(
            "M {} {} L {} {} L {} {} A 6 3 0 0 {sweep} {} {} A 5.2 3 0 0 {sweep} {} {} A 6 2.8 0 0 {sweep} {} {} A 5 3 0 0 {sweep} {} {} Z",
            n(start.0),
            n(start.1),
            n(shaft.0),
            n(shaft.1),
            n(tip.0),
            n(tip.1),
            n(foot_point(9.0, 0.4).0),
            n(foot_point(9.0, 0.4).1),
            n(foot_point(1.0, 1.4).0),
            n(foot_point(1.0, 1.4).1),
            n(foot_point(3.0, 5.4).0),
            n(foot_point(3.0, 5.4).1),
            n(foot_point(6.7, 5.2).0),
            n(foot_point(6.7, 5.2).1)
        );
    }
    format!(
        "M {} {} L {} {} L {} {} L {} {} L {} {} L {} {} A 6 3 0 0 {sweep} {} {} A 5.2 3 0 0 {sweep} {} {} A 6 2.8 0 0 {sweep} {} {} A 5 3 0 0 {sweep} {} {} Z",
        n(head_point(17.0, 8.0).0),
        n(head_point(17.0, 8.0).1),
        n(head_point(21.0, 5.5).0),
        n(head_point(21.0, 5.5).1),
        n(head.0),
        n(head.1),
        n(head_point(9.7, 12.2).0),
        n(head_point(9.7, 12.2).1),
        n(head_point(13.9, 9.8).0),
        n(head_point(13.9, 9.8).1),
        n(foot_point(9.7, 3.5).0),
        n(foot_point(9.7, 3.5).1),
        n(foot_point(9.0, 0.4).0),
        n(foot_point(9.0, 0.4).1),
        n(foot_point(1.0, 1.4).0),
        n(foot_point(1.0, 1.4).1),
        n(foot_point(3.0, 5.4).0),
        n(foot_point(3.0, 5.4).1),
        n(foot_point(6.7, 5.2).0),
        n(foot_point(6.7, 5.2).1)
    )
}

/// The AWS 3D set's double-headed ground connector, whose head geometry is
/// fixed while its length follows the cell.
pub(super) fn isometric_double_edge_path(rect: Rect) -> String {
    let Rect { x, y, .. } = rect;
    let (right, bottom) = (rect.right(), rect.bottom());
    polygon_path(&[
        (x + 15.3, y + 61.9),
        (x + 30.8, y + 53.2),
        (x + 15.4, y + 44.2),
        (x, y + 53.2),
        (x + 15.4, y + 8.8),
        (x + 92.1, y),
        (x + 76.5, y + 8.8),
        (x + 92.1, y + 17.7),
        (x + 107.4, y + 8.8),
        (right - 15.3, bottom - 61.9),
        (right - 30.8, bottom - 53.2),
        (right - 15.4, bottom - 44.2),
        (right, bottom - 53.2),
        (right - 15.4, bottom - 8.8),
        (right - 92.1, bottom),
        (right - 76.5, bottom - 8.8),
        (right - 92.1, bottom - 17.7),
        (right - 107.4, bottom - 8.8),
    ])
}

/// Every finite number in a style value, in the order they are written.
///
/// draw.io stores a polygon's corners as a JSON array of pairs, which is the
/// only structured value a style carries; reading the numbers out in order is
/// enough to rebuild it without parsing JSON.
fn numbers(text: &str) -> Vec<f64> {
    let mut found = Vec::new();
    let mut token = String::new();
    for character in text.chars().chain(std::iter::once(' ')) {
        if character.is_ascii_digit() || matches!(character, '.' | '-' | '+' | 'e' | 'E') {
            token.push(character);
            continue;
        }
        if let Ok(value) = token.parse::<f64>()
            && value.is_finite()
        {
            found.push(value);
        }
        token.clear();
        if found.len() >= 512 {
            break;
        }
    }
    found
}

/// The control point of each side a `polyCurves` list bends.
///
/// draw.io writes one entry per side, either `null` for a straight one or
/// `["Q", x, y]` for a quadratic. The entries are read in order, so a straight
/// side has to keep its place in the list rather than be skipped.
fn curve_controls(text: &str) -> Vec<Option<(f64, f64)>> {
    let mut sides = Vec::new();
    let mut depth = 0usize;
    let mut item = String::new();
    for character in text.chars() {
        match character {
            '[' => {
                depth += 1;
                if depth > 1 {
                    item.push(character);
                }
            }
            ']' => {
                depth = depth.saturating_sub(1);
                if depth >= 1 {
                    item.push(character);
                } else {
                    break;
                }
            }
            ',' if depth == 1 => {
                sides.push(quadratic_control(&item));
                item.clear();
            }
            _ if depth >= 1 => item.push(character),
            _ => {}
        }
        if sides.len() >= 512 {
            break;
        }
    }
    if !item.trim().is_empty() {
        sides.push(quadratic_control(&item));
    }
    sides
}

fn quadratic_control(item: &str) -> Option<(f64, f64)> {
    if !item.contains('Q') {
        return None;
    }
    let values = numbers(item);
    match values[..] {
        [at, down, ..] => Some((at, down)),
        _ => None,
    }
}

/// How far a slanted or notched side reaches in: `size` as a fraction of
/// the width, or in pixels (20 unless set) when `fixedSize=1`, as draw.io's
/// hexagon, parallelogram, trapezoid and step take it. Either way it stops
/// at `max_fraction` of the width.
pub(super) fn inset_size(style: &Style, width: f64, fraction: f64, max_fraction: f64) -> f64 {
    let limit = (width * max_fraction).max(0.0);
    if style.flag("fixedsize") {
        style.number("size", 20.0).clamp(0.0, limit)
    } else {
        (width * style.number("size", fraction)).clamp(0.0, limit)
    }
}

/// The most lines `patternFillRect` hatches a shape with in one direction. A
/// `step` far below a pixel asks for more than any page can hold.
const MAX_PATTERN_LINES: f64 = 10_000.0;

/// The hatching `mxgraph.basic.patternFillRect` lays over its fill, one path a
/// direction: `fillStyle` picks `hor`, `vert`, `grid`, `diag`, `diagRev` or
/// `diagGrid`, and `step` the spacing, which draw.io stretches by 1.41 along
/// a diagonal so that the lines stay `step` apart. `None` when they would be
/// more than `MAX_PATTERN_LINES`.
pub(super) fn pattern_fill_lines(rect: Rect, style: &Style) -> Option<Vec<String>> {
    let Rect {
        x,
        y,
        width,
        height,
    } = rect;
    let step = style.number("step", 5.0);
    if step <= 0.0 || width <= 0.0 || height <= 0.0 {
        return Some(Vec::new());
    }
    let lines = |segments: Vec<((f64, f64), (f64, f64))>| {
        segments
            .into_iter()
            .map(|(from, to)| format!("M {} {} L {} {}", n(from.0), n(from.1), n(to.0), n(to.1)))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let offsets = |span: f64, spacing: f64| {
        let count = (span / spacing + 1e-9).floor() as usize;
        (0..=count).map(move |k| k as f64 * spacing)
    };
    let vertical = || {
        lines(
            offsets(width, step)
                .map(|dx| ((x + dx, y), (x + dx, y + height)))
                .collect(),
        )
    };
    let horizontal = || {
        lines(
            offsets(height, step)
                .map(|dy| ((x, y + dy), (x + width, y + dy)))
                .collect(),
        )
    };
    // Lines across the box at 45°, each starting on the left or bottom edge
    // and ending on the top or right one; `mirror` flips them left to right.
    let diagonal = |mirror: bool| {
        let flip = |px: f64| if mirror { 2.0 * x + width - px } else { px };
        lines(
            offsets(width + height, step * 1.41)
                .map(|c| {
                    let from = if c <= height {
                        (x, y + c)
                    } else {
                        (x + c - height, y + height)
                    };
                    let to = if c <= width {
                        (x + c, y)
                    } else {
                        (x + width, y + c - width)
                    };
                    ((flip(from.0), from.1), (flip(to.0), to.1))
                })
                .collect(),
        )
    };
    let pattern = style.get("fillstyle").unwrap_or("none");
    let lines_across = match pattern {
        "hor" => height / step,
        "vert" => width / step,
        "grid" => width.max(height) / step,
        "diag" | "diagRev" | "diagGrid" => (width + height) / (step * 1.41),
        _ => 0.0,
    };
    if lines_across > MAX_PATTERN_LINES {
        return None;
    }
    Some(match pattern {
        "hor" => vec![horizontal()],
        "vert" => vec![vertical()],
        "grid" => vec![vertical(), horizontal()],
        "diag" => vec![diagonal(false)],
        "diagRev" => vec![diagonal(true)],
        "diagGrid" => vec![diagonal(false), diagonal(true)],
        _ => Vec::new(),
    })
}
