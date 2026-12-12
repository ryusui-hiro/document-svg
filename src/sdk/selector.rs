//! Selectors: how an annotation says what it is about.
//!
//! A selector is JSON with a `type`, as in the W3C Web Annotation model.
//! Geometric selectors carry a `space` ([`CoordinateSpace`], `page-pt` when
//! left out) and, for `pixel`, a `viewport`. Several selectors on one
//! target are **alternatives** for the same thing, in order of preference;
//! a [`MultiRegionSelector`] is one target made of several regions.
//!
//! `TimeRangeSelector` and `LayerSelector` are experimental: they address
//! moments and layers of SVG that moves and plays sound as code (Qwen-SVG
//! style) and are resolved by [`super::media`]. A selector of a type this
//! version does not know is kept as [`Selector::Extension`], so a sidecar
//! written by a newer client survives a round trip.

use serde::de::Error as _;
use serde::ser::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use super::geometry::{CoordinateSpace, Point, Viewport};

/// The coordinate space geometric selectors are written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Frame {
    #[serde(default)]
    pub space: CoordinateSpace,
    /// Required for `pixel`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub viewport: Option<Viewport>,
}

impl Frame {
    /// Page points.
    #[must_use]
    pub fn page() -> Self {
        Self::default()
    }

    /// `space` without a viewport.
    #[must_use]
    pub fn of(space: CoordinateSpace) -> Self {
        Self {
            space,
            viewport: None,
        }
    }
}

/// An element of the element index, and with it everything drawn inside it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementSelector {
    /// The `elementId`.
    pub id: String,
}

/// Every element whose reader recorded this source id: a draw.io cell, a
/// worksheet cell, a slide shape. Survives a new revision when the source
/// application kept the id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceSelector {
    pub source_id: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RectSelector {
    #[serde(flatten)]
    pub frame: Frame,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// A closed region.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolygonSelector {
    #[serde(flatten)]
    pub frame: Frame,
    pub points: Vec<Point>,
}

/// An open line, such as a leader or a marked dimension.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PolylineSelector {
    #[serde(flatten)]
    pub frame: Frame,
    pub points: Vec<Point>,
}

/// Four corners, clockwise from the top-left of the content: a rotated box.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuadSelector {
    #[serde(flatten)]
    pub frame: Frame,
    pub points: [Point; 4],
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PointSelector {
    #[serde(flatten)]
    pub frame: Frame,
    pub x: f64,
    pub y: f64,
}

/// Text found by its words, as in the W3C model. `prefix` and `suffix` tell
/// repeated words apart.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextQuoteSelector {
    pub exact: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
}

/// `[start, end)` in the page text, in Unicode code points.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextPositionSelector {
    pub start: usize,
    pub end: usize,
}

/// One target made of several regions, each any other selector.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MultiRegionSelector {
    pub selectors: Vec<Selector>,
}

/// Experimental: `[start, end]` seconds of SVG that moves or plays sound.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct TimeRangeSelector {
    pub start: f64,
    pub end: f64,
}

/// Experimental: one layer of code-as-media SVG: `image`, `language`
/// (text and captions), `motion` or `audio`, optionally one element of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerSelector {
    pub layer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// One selector. See the module documentation.
#[derive(Clone, Debug, PartialEq)]
pub enum Selector {
    Element(ElementSelector),
    Source(SourceSelector),
    Rect(RectSelector),
    Polygon(PolygonSelector),
    Polyline(PolylineSelector),
    Quad(QuadSelector),
    Point(PointSelector),
    TextQuote(TextQuoteSelector),
    TextPosition(TextPositionSelector),
    MultiRegion(MultiRegionSelector),
    TimeRange(TimeRangeSelector),
    Layer(LayerSelector),
    /// A selector of a type this version does not read, kept as it was.
    Extension(Value),
}

impl Selector {
    /// Every `type` this version reads.
    pub const TYPES: [&'static str; 12] = [
        "ElementSelector",
        "SourceSelector",
        "RectSelector",
        "PolygonSelector",
        "PolylineSelector",
        "QuadSelector",
        "PointSelector",
        "TextQuoteSelector",
        "TextPositionSelector",
        "MultiRegionSelector",
        "TimeRangeSelector",
        "LayerSelector",
    ];

    /// The JSON `type`.
    #[must_use]
    pub fn type_name(&self) -> &str {
        match self {
            Selector::Element(_) => "ElementSelector",
            Selector::Source(_) => "SourceSelector",
            Selector::Rect(_) => "RectSelector",
            Selector::Polygon(_) => "PolygonSelector",
            Selector::Polyline(_) => "PolylineSelector",
            Selector::Quad(_) => "QuadSelector",
            Selector::Point(_) => "PointSelector",
            Selector::TextQuote(_) => "TextQuoteSelector",
            Selector::TextPosition(_) => "TextPositionSelector",
            Selector::MultiRegion(_) => "MultiRegionSelector",
            Selector::TimeRange(_) => "TimeRangeSelector",
            Selector::Layer(_) => "LayerSelector",
            Selector::Extension(value) => value
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("(no type)"),
        }
    }

    /// The selector's coordinate frame, for geometric selectors.
    #[must_use]
    pub fn frame(&self) -> Option<&Frame> {
        match self {
            Selector::Rect(selector) => Some(&selector.frame),
            Selector::Polygon(selector) => Some(&selector.frame),
            Selector::Polyline(selector) => Some(&selector.frame),
            Selector::Quad(selector) => Some(&selector.frame),
            Selector::Point(selector) => Some(&selector.frame),
            _ => None,
        }
    }

    /// True for the experimental time and layer selectors.
    #[must_use]
    pub fn is_experimental(&self) -> bool {
        matches!(self, Selector::TimeRange(_) | Selector::Layer(_))
    }

    /// A page-point rectangle selector.
    #[must_use]
    pub fn rect(x: f64, y: f64, width: f64, height: f64) -> Self {
        Selector::Rect(RectSelector {
            frame: Frame::page(),
            x,
            y,
            width,
            height,
        })
    }

    /// An element selector.
    #[must_use]
    pub fn element(id: impl Into<String>) -> Self {
        Selector::Element(ElementSelector { id: id.into() })
    }

    fn to_value(&self) -> Result<Value, serde_json::Error> {
        let mut value = match self {
            Selector::Element(inner) => serde_json::to_value(inner)?,
            Selector::Source(inner) => serde_json::to_value(inner)?,
            Selector::Rect(inner) => serde_json::to_value(inner)?,
            Selector::Polygon(inner) => serde_json::to_value(inner)?,
            Selector::Polyline(inner) => serde_json::to_value(inner)?,
            Selector::Quad(inner) => serde_json::to_value(inner)?,
            Selector::Point(inner) => serde_json::to_value(inner)?,
            Selector::TextQuote(inner) => serde_json::to_value(inner)?,
            Selector::TextPosition(inner) => serde_json::to_value(inner)?,
            Selector::MultiRegion(inner) => serde_json::to_value(inner)?,
            Selector::TimeRange(inner) => serde_json::to_value(inner)?,
            Selector::Layer(inner) => serde_json::to_value(inner)?,
            Selector::Extension(value) => return Ok(value.clone()),
        };
        if let Value::Object(map) = &mut value {
            map.insert("type".into(), Value::String(self.type_name().into()));
        }
        Ok(value)
    }

    /// Reads one selector from JSON.
    ///
    /// # Errors
    ///
    /// When the value has no `type`, or a known type with missing or
    /// malformed fields.
    pub fn from_value(value: Value) -> Result<Self, serde_json::Error> {
        let name = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                <serde_json::Error as serde::de::Error>::custom(
                    "a selector needs a string \"type\"",
                )
            })?
            .to_string();
        let mut inner = value.clone();
        if let Value::Object(map) = &mut inner {
            map.remove("type");
        }
        let parsed = match name.as_str() {
            "ElementSelector" => Selector::Element(serde_json::from_value(inner)?),
            "SourceSelector" => Selector::Source(serde_json::from_value(inner)?),
            "RectSelector" => Selector::Rect(serde_json::from_value(inner)?),
            "PolygonSelector" => Selector::Polygon(serde_json::from_value(inner)?),
            "PolylineSelector" => Selector::Polyline(serde_json::from_value(inner)?),
            "QuadSelector" => Selector::Quad(serde_json::from_value(inner)?),
            "PointSelector" => Selector::Point(serde_json::from_value(inner)?),
            "TextQuoteSelector" => Selector::TextQuote(serde_json::from_value(inner)?),
            "TextPositionSelector" => Selector::TextPosition(serde_json::from_value(inner)?),
            "MultiRegionSelector" => Selector::MultiRegion(serde_json::from_value(inner)?),
            "TimeRangeSelector" => Selector::TimeRange(serde_json::from_value(inner)?),
            "LayerSelector" => Selector::Layer(serde_json::from_value(inner)?),
            _ => Selector::Extension(value),
        };
        Ok(parsed)
    }
}

impl Serialize for Selector {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_value()
            .map_err(S::Error::custom)?
            .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Selector {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let name = value
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("(no type)")
            .to_string();
        Selector::from_value(value).map_err(|error| D::Error::custom(format!("{name}: {error}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn selectors_round_trip_through_json_and_keep_unknown_types() {
        let values = [
            json!({"type": "ElementSelector", "id": "shape-42"}),
            json!({"type": "RectSelector", "space": "normalized", "x": 0.1, "y": 0.2, "width": 0.3, "height": 0.4}),
            json!({"type": "PointSelector", "space": "pixel", "viewport": {"width": 800.0, "height": 600.0, "devicePixelRatio": 2.0}, "x": 10.0, "y": 20.0}),
            json!({"type": "TextQuoteSelector", "exact": "Inspection required", "prefix": "Note: "}),
            json!({"type": "MultiRegionSelector", "selectors": [{"type": "SourceSelector", "sourceId": "Sheet1!B3"}, {"type": "TextPositionSelector", "start": 3, "end": 9}]}),
            json!({"type": "FutureSelector", "anything": [1, 2, 3]}),
        ];
        for value in values {
            let selector: Selector = serde_json::from_value(value.clone()).unwrap();
            let mut expected = value.clone();
            if selector.type_name() == "RectSelector" {
                assert_eq!(selector.frame().unwrap().space, CoordinateSpace::Normalized);
            }
            if let Selector::Extension(_) = selector {
                assert_eq!(selector.type_name(), "FutureSelector");
            } else {
                expected.as_object_mut().unwrap();
            }
            assert_eq!(serde_json::to_value(&selector).unwrap(), expected);
        }
        let defaulted: Selector = serde_json::from_value(
            json!({"type": "RectSelector", "x": 1, "y": 2, "width": 3, "height": 4}),
        )
        .unwrap();
        assert_eq!(defaulted.frame().unwrap().space, CoordinateSpace::PagePt);
        let broken = serde_json::from_value::<Selector>(json!({"type": "RectSelector", "x": 1}));
        assert!(broken.unwrap_err().to_string().contains("RectSelector"));
        assert!(serde_json::from_value::<Selector>(json!({"id": "x"})).is_err());
    }
}
