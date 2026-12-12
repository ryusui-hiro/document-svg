//! Checking a spec before anything is drawn, with a reason for every finding.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{Display, Formatter};

use serde::{Deserialize, Serialize};

use super::assets::pointer_token;
use super::model::{Element, ElementKind, SPEC_VERSION, ShapeKind, Style, Theme, VisualSpec};
use super::theme::ResolvedTheme;

/// More elements than this are refused: a one-page diagram does not need them.
pub const MAX_ELEMENTS: usize = 5_000;
/// Groups nested deeper than this are refused.
pub const MAX_DEPTH: usize = 32;
/// The longest text one element may carry.
pub const MAX_TEXT_CHARS: usize = 10_000;
/// The largest canvas side, in points (200 inches).
pub const MAX_CANVAS_POINTS: f64 = 14_400.0;
/// Coordinates further than this from the origin, in points, are refused.
pub const MAX_COORDINATE_POINTS: f64 = 1_000_000.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Nothing is drawn until it is fixed.
    Error,
    /// Drawn, but the result may not be what was meant.
    Warning,
}

/// One finding about a spec.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    pub severity: Severity,
    /// A stable name for the kind of finding, such as `undefined-id`.
    pub code: &'static str,
    /// Where in the document, as a JSON Pointer (`/elements/2/children/0`),
    /// or `line L column C` for text that does not parse.
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element: Option<String>,
    pub message: String,
    /// What to do about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Display for Diagnostic {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let severity = match self.severity {
            Severity::Error => "error",
            Severity::Warning => "warning",
        };
        write!(
            formatter,
            "{severity} {} at {}: {}",
            self.code, self.path, self.message
        )?;
        if let Some(hint) = &self.hint {
            write!(formatter, " ({hint})")?;
        }
        Ok(())
    }
}

/// Whether any of `diagnostics` stops the spec from being drawn.
#[must_use]
pub fn has_errors(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
}

/// The spec could not be drawn; the diagnostics say why.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejected {
    pub diagnostics: Vec<Diagnostic>,
}

impl Display for Rejected {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> std::fmt::Result {
        let errors = self
            .diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .collect::<Vec<_>>();
        write!(formatter, "the visual spec has {} error(s)", errors.len())?;
        for diagnostic in errors {
            write!(formatter, "\n- {diagnostic}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Rejected {}

impl From<Rejected> for crate::Error {
    fn from(value: Rejected) -> Self {
        Self::InvalidInput(value.to_string())
    }
}

pub(crate) fn diagnostic(
    severity: Severity,
    code: &'static str,
    path: impl Into<String>,
    element: Option<&str>,
    message: impl Into<String>,
    hint: Option<&str>,
) -> Diagnostic {
    Diagnostic {
        severity,
        code,
        path: path.into(),
        element: element.map(str::to_owned),
        message: message.into(),
        hint: hint.map(str::to_owned),
    }
}

/// Reads a spec from JSON text, turning a parse failure into a diagnostic.
///
/// A fenced code block around the JSON (```` ```json ````), as language
/// models often write, is taken off first.
pub fn parse_spec(text: &str) -> Result<VisualSpec, Vec<Diagnostic>> {
    let trimmed = strip_fence(text);
    serde_json::from_str::<VisualSpec>(trimmed).map_err(|problem| {
        vec![diagnostic(
            Severity::Error,
            "schema",
            format!("line {} column {}", problem.line(), problem.column()),
            None,
            problem.to_string(),
            Some("the document must follow schemas/visual-spec-1.0.schema.json"),
        )]
    })
}

fn strip_fence(text: &str) -> &str {
    let trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("```")
        && let Some(body) = rest.strip_suffix("```")
    {
        let body = body.trim_start_matches(|character: char| character.is_ascii_alphanumeric());
        return body.trim();
    }
    trimmed
}

/// Whether `id` may name an element, relation or asset: 1 to 128 letters
/// (any script), digits, `_` or `-`.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    let count = id.chars().count();
    (1..=128).contains(&count)
        && id
            .chars()
            .all(|character| character.is_alphanumeric() || character == '_' || character == '-')
}

/// Every problem the spec has that can be seen without laying it out.
///
/// Asset loading is checked by [`super::compose`], which has a resolver;
/// layout findings (text that does not fit, elements off the canvas) come
/// from there too.
#[must_use]
pub fn validate_structure(spec: &VisualSpec) -> Vec<Diagnostic> {
    let mut checker = Checker {
        spec,
        theme: ResolvedTheme::new(&spec.theme, spec.units),
        diagnostics: Vec::new(),
        kinds: HashMap::new(),
    };
    checker.run();
    checker.diagnostics
}

struct Checker<'a> {
    spec: &'a VisualSpec,
    theme: ResolvedTheme,
    diagnostics: Vec<Diagnostic>,
    kinds: HashMap<&'a str, ElementKind>,
}

impl<'a> Checker<'a> {
    fn error(
        &mut self,
        code: &'static str,
        path: impl Into<String>,
        element: Option<&str>,
        message: impl Into<String>,
        hint: Option<&str>,
    ) {
        self.diagnostics.push(diagnostic(
            Severity::Error,
            code,
            path,
            element,
            message,
            hint,
        ));
    }

    fn warn(
        &mut self,
        code: &'static str,
        path: impl Into<String>,
        element: Option<&str>,
        message: impl Into<String>,
        hint: Option<&str>,
    ) {
        self.diagnostics.push(diagnostic(
            Severity::Warning,
            code,
            path,
            element,
            message,
            hint,
        ));
    }

    fn run(&mut self) {
        let spec = self.spec;
        if spec.version != SPEC_VERSION {
            self.error(
                "unsupported-version",
                "/version",
                None,
                format!("version {:?} is not one this docsvg reads", spec.version),
                Some("use \"1.0\""),
            );
        }
        self.check_canvas();
        self.check_theme(&spec.theme);
        for id in spec.assets.keys() {
            if !valid_id(id) {
                self.error(
                    "invalid-id",
                    format!("/assets/{}", pointer_token(id)),
                    None,
                    format!("asset id {id:?} is not a valid id"),
                    Some("use 1 to 128 letters, digits, _ or -"),
                );
            }
        }
        let mut seen = HashSet::new();
        let mut count = 0usize;
        self.collect(&spec.elements, "/elements", None, 1, &mut seen, &mut count);
        if count > MAX_ELEMENTS {
            self.error(
                "limit",
                "/elements",
                None,
                format!("the spec has {count} elements; at most {MAX_ELEMENTS} are drawn"),
                Some("split the diagram into several specs"),
            );
        }
        for (index, relation) in spec.relations.iter().enumerate() {
            let path = format!("/relations/{index}");
            if !valid_id(&relation.id) {
                self.error(
                    "invalid-id",
                    format!("{path}/id"),
                    None,
                    format!("relation id {:?} is not a valid id", relation.id),
                    Some("use 1 to 128 letters, digits, _ or -"),
                );
            } else if !seen.insert(relation.id.clone()) {
                self.error(
                    "duplicate-id",
                    format!("{path}/id"),
                    Some(&relation.id),
                    format!("the id {:?} is used more than once", relation.id),
                    Some("elements and relations share one set of ids"),
                );
            }
            for (end, target) in [("from", &relation.from), ("to", &relation.to)] {
                self.endpoint(&format!("{path}/{end}"), &relation.id, target, "relation");
            }
        }
        self.check_elements(&spec.elements, "/elements");
        self.check_placement();
    }

    fn check_canvas(&mut self) {
        let unit = self.spec.units.points();
        let canvas = &self.spec.canvas;
        for (name, value) in [("width", canvas.width), ("height", canvas.height)] {
            let points = value * unit;
            if !(value.is_finite() && value > 0.0) {
                self.error(
                    "invalid-canvas",
                    format!("/canvas/{name}"),
                    None,
                    format!("canvas {name} {value} is not a positive number"),
                    None,
                );
            } else if points > MAX_CANVAS_POINTS {
                self.error(
                    "invalid-canvas",
                    format!("/canvas/{name}"),
                    None,
                    format!(
                        "canvas {name} is {points:.0} points; the largest page is {MAX_CANVAS_POINTS} points (200 inches)"
                    ),
                    None,
                );
            }
        }
        if let Some(background) = &canvas.background {
            self.color("/canvas/background", None, background);
        }
    }

    fn color(&mut self, path: &str, element: Option<&str>, value: &str) {
        if !self.theme.knows(value) {
            let names = self
                .theme
                .colors
                .keys()
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            self.error(
                "invalid-color",
                path,
                element,
                format!("{value:?} is not a colour"),
                Some(&format!(
                    "use #RRGGBB, #RGB, none, or a theme colour: {names}"
                )),
            );
        }
    }

    fn check_theme(&mut self, theme: &Theme) {
        for (name, value) in &theme.colors {
            if super::theme::hex_color(value).is_none() {
                self.error(
                    "invalid-color",
                    format!("/theme/colors/{}", pointer_token(name)),
                    None,
                    format!("theme colour {name} is {value:?}, not #RRGGBB or #RGB"),
                    None,
                );
            }
        }
        for (name, value, minimum, maximum) in [
            ("font_size", theme.font_size, f64::MIN_POSITIVE, 1_000.0),
            ("line_height", theme.line_height, 0.8, 4.0),
            ("corner_radius", theme.corner_radius, 0.0, 1_000.0),
            ("stroke_width", theme.stroke_width, 0.0, 100.0),
            ("padding", theme.padding, 0.0, 1_000.0),
        ] {
            if let Some(value) = value
                && !(value.is_finite() && value >= minimum && value <= maximum)
            {
                self.error(
                    "invalid-style",
                    format!("/theme/{name}"),
                    None,
                    format!("theme {name} {value} is outside {minimum} to {maximum}"),
                    None,
                );
            }
        }
    }

    fn collect(
        &mut self,
        elements: &'a [Element],
        path: &str,
        parent: Option<&'a str>,
        depth: usize,
        seen: &mut HashSet<String>,
        count: &mut usize,
    ) {
        if depth > MAX_DEPTH {
            self.error(
                "limit",
                path,
                parent,
                format!("groups are nested more than {MAX_DEPTH} deep"),
                None,
            );
            return;
        }
        for (index, element) in elements.iter().enumerate() {
            *count += 1;
            let here = format!("{path}/{index}");
            if !valid_id(&element.id) {
                self.error(
                    "invalid-id",
                    format!("{here}/id"),
                    None,
                    format!("element id {:?} is not a valid id", element.id),
                    Some(
                        "use 1 to 128 letters, digits, _ or -; ids name the parts of every output",
                    ),
                );
            } else if !seen.insert(element.id.clone()) {
                self.error(
                    "duplicate-id",
                    format!("{here}/id"),
                    Some(&element.id),
                    format!("the id {:?} is used more than once", element.id),
                    Some("every element needs its own id"),
                );
            } else {
                self.kinds.insert(&element.id, element.kind);
            }
            self.collect(
                &element.children,
                &format!("{here}/children"),
                Some(&element.id),
                depth + 1,
                seen,
                count,
            );
        }
    }

    /// `target` must name an element that is not a connector.
    fn endpoint(&mut self, path: &str, owner: &str, target: &str, what: &str) {
        match self.kinds.get(target) {
            None => self.error(
                "undefined-id",
                path,
                Some(owner),
                format!("{what} {owner:?} points at {target:?}, which no element has as its id"),
                Some("use the id of an element in elements"),
            ),
            Some(ElementKind::Connector) => self.error(
                "invalid-endpoint",
                path,
                Some(owner),
                format!("{what} {owner:?} points at {target:?}, which is a connector"),
                Some("connectors and relations join elements that are not connectors"),
            ),
            Some(_) => {}
        }
    }

    fn check_elements(&mut self, elements: &'a [Element], path: &str) {
        for (index, element) in elements.iter().enumerate() {
            let here = format!("{path}/{index}");
            self.check_element(element, &here);
            self.check_elements(&element.children, &format!("{here}/children"));
        }
    }

    fn ignored(&mut self, element: &Element, here: &str, field: &str) {
        self.warn(
            "ignored-field",
            format!("{here}/{field}"),
            Some(&element.id),
            format!(
                "{field} does not apply to a {} element and is ignored",
                element.kind.name()
            ),
            None,
        );
    }

    fn check_element(&mut self, element: &'a Element, here: &str) {
        let id = element.id.as_str();
        let kind = element.kind;
        if let Some(text) = &element.text
            && text.chars().count() > MAX_TEXT_CHARS
        {
            self.error(
                "limit",
                format!("{here}/text"),
                Some(id),
                format!("the text is longer than {MAX_TEXT_CHARS} characters"),
                None,
            );
        }
        if kind != ElementKind::Group && !element.children.is_empty() {
            self.error(
                "invalid-field",
                format!("{here}/children"),
                Some(id),
                format!("a {} element cannot have children", kind.name()),
                Some("put the elements in a group instead"),
            );
        }
        if kind != ElementKind::Shape {
            if element.shape.is_some() {
                self.ignored(element, here, "shape");
            }
            if element.path.is_some() {
                self.ignored(element, here, "path");
            }
        }
        if kind != ElementKind::Image {
            if element.asset.is_some() {
                self.ignored(element, here, "asset");
            }
            if element.fit.is_some() {
                self.ignored(element, here, "fit");
            }
        }
        if kind != ElementKind::Connector {
            for (field, set) in [
                ("from", element.from.is_some()),
                ("to", element.to.is_some()),
                ("relation", element.relation.is_some()),
                ("routing", element.routing.is_some()),
                ("arrow", element.arrow.is_some()),
            ] {
                if set {
                    self.ignored(element, here, field);
                }
            }
        }
        match kind {
            ElementKind::Text => {
                if element
                    .text
                    .as_deref()
                    .is_none_or(|text| text.trim().is_empty())
                {
                    self.error(
                        "missing-text",
                        format!("{here}/text"),
                        Some(id),
                        "a text element needs text",
                        None,
                    );
                }
            }
            ElementKind::Shape => {
                if element.shape == Some(ShapeKind::Path) {
                    match element.path.as_deref() {
                        None => self.error(
                            "missing-path",
                            format!("{here}/path"),
                            Some(id),
                            "a shape with shape \"path\" needs path data",
                            None,
                        ),
                        Some(data) => {
                            if let Err(problem) = check_path_data(data) {
                                self.error(
                                    "invalid-path",
                                    format!("{here}/path"),
                                    Some(id),
                                    format!("the path data cannot be read: {problem}"),
                                    Some("use SVG path data such as \"M0 0 L40 0 L20 30 Z\""),
                                );
                            }
                        }
                    }
                } else if element.path.is_some() {
                    self.warn(
                        "ignored-field",
                        format!("{here}/path"),
                        Some(id),
                        "path is drawn only for shape \"path\" and is ignored",
                        None,
                    );
                }
            }
            ElementKind::Image => match element.asset.as_deref() {
                None => self.error(
                    "missing-asset",
                    format!("{here}/asset"),
                    Some(id),
                    "an image element needs the id of an asset",
                    None,
                ),
                Some(asset) if !self.spec.assets.contains_key(asset) => {
                    let known = self.spec.assets.keys().cloned().collect::<Vec<_>>();
                    self.error(
                        "undefined-asset",
                        format!("{here}/asset"),
                        Some(id),
                        format!("image {id:?} shows asset {asset:?}, which assets does not define"),
                        Some(&if known.is_empty() {
                            "add it to assets with a src".to_owned()
                        } else {
                            format!("defined assets: {}", known.join(", "))
                        }),
                    );
                }
                Some(_) => {}
            },
            ElementKind::Group => {}
            ElementKind::Connector => self.check_connector(element, here),
        }
        self.check_style(&element.style, &format!("{here}/style"), id);
    }

    fn check_connector(&mut self, element: &'a Element, here: &str) {
        let id = element.id.as_str();
        let relation = match element.relation.as_deref() {
            Some(name) => match self
                .spec
                .relations
                .iter()
                .find(|relation| relation.id == name)
            {
                Some(relation) => Some(relation),
                None => {
                    self.error(
                        "undefined-id",
                        format!("{here}/relation"),
                        Some(id),
                        format!("connector {id:?} draws relation {name:?}, which relations does not define"),
                        Some("add the relation, or give the connector from and to"),
                    );
                    None
                }
            },
            None => None,
        };
        let from = element
            .from
            .as_ref()
            .map(|endpoint| endpoint.element().to_owned())
            .or_else(|| relation.map(|relation| relation.from.clone()));
        let to = element
            .to
            .as_ref()
            .map(|endpoint| endpoint.element().to_owned())
            .or_else(|| relation.map(|relation| relation.to.clone()));
        if let (Some(relation), Some(own_from), Some(own_to)) =
            (relation, &element.from, &element.to)
            && (own_from.element() != relation.from || own_to.element() != relation.to)
        {
            self.error(
                "relation-mismatch",
                format!("{here}/relation"),
                Some(id),
                format!(
                    "connector {id:?} joins {:?} to {:?}, but relation {:?} joins {:?} to {:?}",
                    own_from.element(),
                    own_to.element(),
                    relation.id,
                    relation.from,
                    relation.to
                ),
                Some("leave out from and to to take them from the relation"),
            );
        }
        match (&from, &to) {
            (Some(from), Some(to)) => {
                self.endpoint(&format!("{here}/from"), id, from, "connector");
                self.endpoint(&format!("{here}/to"), id, to, "connector");
                if from == to {
                    self.error(
                        "invalid-endpoint",
                        format!("{here}/to"),
                        Some(id),
                        format!("connector {id:?} starts and ends at {from:?}"),
                        Some("a connector joins two different elements"),
                    );
                }
            }
            _ => self.error(
                "missing-endpoint",
                here.to_owned(),
                Some(id),
                format!("connector {id:?} needs from and to, or a relation that has them"),
                None,
            ),
        }
        if self.spec.placement.contains_key(id) {
            self.warn(
                "ignored-field",
                format!("/placement/{}", pointer_token(id)),
                Some(id),
                "a connector is placed by its ends; its placement is ignored",
                None,
            );
        }
    }

    fn check_style(&mut self, style: &Style, path: &str, id: &str) {
        for (field, value) in [
            ("fill", &style.fill),
            ("stroke", &style.stroke),
            ("text_color", &style.text_color),
        ] {
            if let Some(value) = value {
                self.color(&format!("{path}/{field}"), Some(id), value);
            }
        }
        for (field, value, minimum, maximum) in [
            ("stroke_width", style.stroke_width, 0.0, 100.0),
            ("font_size", style.font_size, f64::MIN_POSITIVE, 1_000.0),
            ("corner_radius", style.corner_radius, 0.0, 10_000.0),
            ("padding", style.padding, 0.0, 10_000.0),
            ("opacity", style.opacity, 0.0, 1.0),
        ] {
            if let Some(value) = value
                && !(value.is_finite() && value >= minimum && value <= maximum)
            {
                self.error(
                    "invalid-style",
                    format!("{path}/{field}"),
                    Some(id),
                    format!("{field} {value} is outside {minimum} to {maximum}"),
                    None,
                );
            }
        }
        if let Some(dash) = &style.stroke_dash
            && (dash
                .iter()
                .any(|value| !(value.is_finite() && *value >= 0.0))
                || (!dash.is_empty() && dash.iter().all(|value| *value == 0.0)))
        {
            self.error(
                "invalid-style",
                format!("{path}/stroke_dash"),
                Some(id),
                "stroke_dash needs non-negative lengths, not all zero",
                None,
            );
        }
    }

    fn check_placement(&mut self) {
        let spec = self.spec;
        let unit = spec.units.points();
        let mut by_id: BTreeMap<&str, &super::model::Placement> = BTreeMap::new();
        for (id, placement) in &spec.placement {
            let path = format!("/placement/{}", pointer_token(id));
            let Some(kind) = self.kinds.get(id.as_str()).copied() else {
                self.error(
                    "undefined-id",
                    path,
                    None,
                    format!("placement is given for {id:?}, which no element has as its id"),
                    Some("remove it, or fix the id"),
                );
                continue;
            };
            by_id.insert(id, placement);
            for (field, value) in [
                ("x", placement.x),
                ("y", placement.y),
                ("width", placement.width),
                ("height", placement.height),
            ] {
                let Some(value) = value else { continue };
                if !(value.is_finite() && (value * unit).abs() <= MAX_COORDINATE_POINTS) {
                    self.error(
                        "invalid-coordinate",
                        format!("{path}/{field}"),
                        Some(id),
                        format!("{field} {value} of {id:?} is not a usable coordinate"),
                        Some(
                            "coordinates are finite numbers within a million points of the origin",
                        ),
                    );
                } else if matches!(field, "width" | "height") && value <= 0.0 {
                    self.error(
                        "invalid-coordinate",
                        format!("{path}/{field}"),
                        Some(id),
                        format!("{field} of {id:?} is {value}; sizes must be greater than 0"),
                        None,
                    );
                }
            }
            if placement.x.is_some() != placement.y.is_some() {
                self.error(
                    "invalid-coordinate",
                    path.clone(),
                    Some(id),
                    format!("{id:?} has only one of x and y"),
                    Some("give both, or neither inside a group that lays out its children"),
                );
            }
            if let Some(layout) = &placement.layout {
                if kind != ElementKind::Group {
                    self.warn(
                        "ignored-field",
                        format!("{path}/layout"),
                        Some(id),
                        format!("layout applies to groups; {id:?} is a {}", kind.name()),
                        None,
                    );
                }
                for (field, value) in [("gap", layout.gap), ("padding", layout.padding)] {
                    if let Some(value) = value
                        && !(value.is_finite()
                            && value >= 0.0
                            && value * unit <= MAX_COORDINATE_POINTS)
                    {
                        self.error(
                            "invalid-coordinate",
                            format!("{path}/layout/{field}"),
                            Some(id),
                            format!("layout {field} {value} is not a usable length"),
                            None,
                        );
                    }
                }
                if layout.columns == Some(0) {
                    self.error(
                        "invalid-coordinate",
                        format!("{path}/layout/columns"),
                        Some(id),
                        "columns must be at least 1",
                        None,
                    );
                }
            }
        }
        // Every element that is drawn somewhere needs a position, unless the
        // group it is in lays it out.
        for (element, parent) in spec.walk() {
            if element.kind == ElementKind::Connector || !valid_id(&element.id) {
                continue;
            }
            let positioned = by_id
                .get(element.id.as_str())
                .is_some_and(|placement| placement.x.is_some() && placement.y.is_some());
            let laid_out_by_parent = parent.is_some_and(|parent| {
                by_id
                    .get(parent)
                    .is_some_and(|placement| placement.layout.is_some())
            });
            if !positioned && !laid_out_by_parent {
                let path = format!("/placement/{}", pointer_token(&element.id));
                let hint = if parent.is_some() {
                    "give x and y relative to the group, or give the group a layout"
                } else {
                    "give x and y, or put it in a group whose placement has a layout"
                };
                self.error(
                    "missing-placement",
                    path,
                    Some(&element.id),
                    format!("{:?} has no position", element.id),
                    Some(hint),
                );
            }
        }
    }
}

fn check_path_data(data: &str) -> Result<(), String> {
    let mut segments = 0usize;
    for segment in svgtypes::PathParser::from(data) {
        segment.map_err(|problem| problem.to_string())?;
        segments += 1;
    }
    if segments == 0 {
        return Err("it has no segments".into());
    }
    Ok(())
}
