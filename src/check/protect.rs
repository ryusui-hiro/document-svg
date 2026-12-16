//! A protected check: comparing an edited SVG with the one it came from and
//! reporting what changed outside the regions the edit was approved for,
//! by page attributes and by rendered pixels.

use quick_xml::Reader;
use quick_xml::events::Event;
use serde::Serialize;

use crate::layers::inspect;
use crate::prompt::attribute;

/// A rectangle on the page in the root's user units (its `viewBox`), the
/// units [`outline`] and [`CheckReport`] measure the page in.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, serde::Deserialize)]
pub struct PageRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl PageRect {
    /// A rectangle with finite numbers and a width and height above 0.
    pub fn new(x: f64, y: f64, width: f64, height: f64) -> std::result::Result<Self, String> {
        let rect = PageRect {
            x,
            y,
            width,
            height,
        };
        match rect.problem() {
            Some(problem) => Err(problem.to_string()),
            None => Ok(rect),
        }
    }

    fn problem(&self) -> Option<&'static str> {
        if ![self.x, self.y, self.width, self.height]
            .iter()
            .all(|value| value.is_finite())
        {
            Some("its numbers must be finite")
        } else if self.width <= 0.0 || self.height <= 0.0 {
            Some("its width and height must be above 0")
        } else {
            None
        }
    }
}

impl std::str::FromStr for PageRect {
    type Err = String;

    /// `x,y,width,height`, such as `40,20,120,90`.
    fn from_str(text: &str) -> std::result::Result<Self, String> {
        let numbers = text
            .split(',')
            .map(|part| part.trim().parse::<f64>())
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|_| format!("{text:?} is not x,y,width,height"))?;
        let [x, y, width, height] = numbers[..] else {
            return Err(format!("{text:?} is not x,y,width,height"));
        };
        PageRect::new(x, y, width, height).map_err(|problem| format!("{text:?}: {problem}"))
    }
}

/// Most approved regions one protected check takes.
pub const MAX_APPROVED_REGIONS: usize = 64;

/// What [`compare_protected`] is told: where the edit was meant to land.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProtectOptions {
    /// The regions the edit may change, on the page. Everything else is
    /// protected. None protects the whole page.
    pub approved: Vec<PageRect>,
    /// How far, from 0 to 255, a pixel's red, green, blue or opacity
    /// (premultiplied) may move before it counts as changed. 0 by default:
    /// both pictures come from the same renderer at the same size, so an
    /// unchanged pixel is drawn identically.
    pub tolerance: u8,
}

/// The pixels that differ between two drawings in one part of the page.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct PixelChange {
    /// Pixels in this part of the page.
    pub pixels: u64,
    /// Of those, the ones that differ by more than the tolerance.
    pub changed_pixels: u64,
    /// The box around the changed pixels, on the page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage: Option<PageRect>,
    /// The same box in pixels of the drawing: left, top, width, height.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage_pixels: Option<[u32; 4]>,
}

/// Whether the pixels outside the approved regions were kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Preservation {
    /// Both were drawn and no protected pixel moved past the tolerance.
    Preserved,
    /// Protected pixels changed.
    Changed,
    /// The check could not be made; this is never a pass.
    Unverified,
}

/// What [`compare_protected`] found.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProtectedReport {
    pub status: Preservation,
    /// Why the check could not be made, when `status` is `unverified`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unverified: Option<String>,
    pub approved: Vec<PageRect>,
    pub tolerance: u8,
    /// The page both were drawn as, in user units, and the drawing's size
    /// in pixels. Absent when nothing was drawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<PageRect>,
    pub width: u32,
    pub height: u32,
    /// Outside the approved regions: what had to stay as it was. Absent when
    /// unverified, so an empty count is never read as a pass.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preservation: Option<PixelChange>,
    /// Inside the approved regions: the change that was asked for, as
    /// feedback, separate from the verdict.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_change: Option<PixelChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

impl ProtectedReport {
    fn unverified(options: &ProtectOptions, reason: String) -> Self {
        Self {
            status: Preservation::Unverified,
            unverified: Some(reason),
            approved: options.approved.clone(),
            tolerance: options.tolerance,
            page: None,
            width: 0,
            height: 0,
            preservation: None,
            requested_change: None,
            notes: Vec::new(),
        }
    }
}

/// The root's `width`, `height`, `viewBox` and `preserveAspectRatio`, which
/// together fix the page and its coordinates, as written.
fn page_attributes(svg: &str) -> Option<Vec<(&'static str, String)>> {
    let mut reader = Reader::from_str(svg);
    loop {
        match reader.read_event() {
            Ok(Event::Start(element) | Event::Empty(element)) => {
                return Some(
                    ["width", "height", "viewBox", "preserveAspectRatio"]
                        .into_iter()
                        .map(|name| {
                            let value = attribute(&element, name.as_bytes())
                                .map(|value| value.split_whitespace().collect::<Vec<_>>().join(" "))
                                .unwrap_or_default();
                            (name, value)
                        })
                        .collect(),
                );
            }
            Ok(Event::Eof) | Err(_) => return None,
            Ok(_) => {}
        }
    }
}

/// Draw `before` and `after` with the renderer PNG output uses, at the same
/// page size and scale, and count the pixels that changed outside the
/// approved regions (preservation) and inside them (the requested change).
///
/// A source comparison such as [`compare_edits`] cannot see a shared style,
/// an inherited definition or a change of paint order alter protected
/// pixels; this can. It checks still SVG only: an SVG that moves, plays
/// sound or has a script, two pages of different size or coordinates, a
/// drawing that fails and an approved region that is not a rectangle all
/// leave the check [`Preservation::Unverified`]. A pixel any approved region
/// touches counts as approved, so the anti-aliased edge of a requested change
/// is not charged to the protected part.
pub fn compare_protected(before: &str, after: &str, options: &ProtectOptions) -> ProtectedReport {
    let unverified = |reason: String| ProtectedReport::unverified(options, reason);
    if options.approved.len() > MAX_APPROVED_REGIONS {
        return unverified(format!(
            "at most {MAX_APPROVED_REGIONS} approved regions are checked; {} were given",
            options.approved.len()
        ));
    }
    if let Some((index, problem)) = options
        .approved
        .iter()
        .enumerate()
        .find_map(|(index, rect)| rect.problem().map(|problem| (index, problem)))
    {
        return unverified(format!(
            "approved region {} is invalid: {problem}",
            index + 1
        ));
    }
    for (name, svg) in [("before", before), ("after", after)] {
        let layers = inspect(svg).0;
        if layers.is_media() || layers.scripts > 0 {
            let what = if layers.is_media() {
                layers.summary()
            } else {
                format!("{} script(s)", layers.scripts)
            };
            return unverified(format!(
                "the {name} SVG is not still ({what}); only still SVG is drawn and compared"
            ));
        }
    }
    let (Some(old_page), Some(new_page)) = (page_attributes(before), page_attributes(after)) else {
        return unverified("one of the SVGs has no root element".into());
    };
    if old_page != new_page {
        let differences = old_page
            .iter()
            .zip(&new_page)
            .filter(|(old, new)| old != new)
            .map(|((name, old), (_, new))| format!("{name} {old:?} became {new:?}"))
            .collect::<Vec<_>>()
            .join(", ");
        return unverified(format!(
            "the page size or coordinates differ: {differences}"
        ));
    }
    let old = match crate::reverse::draw_page_for_comparison(before.as_bytes()) {
        Ok(page) => page,
        Err(error) => return unverified(format!("the before SVG could not be drawn: {error}")),
    };
    let new = match crate::reverse::draw_page_for_comparison(after.as_bytes()) {
        Ok(page) => page,
        Err(error) => return unverified(format!("the after SVG could not be drawn: {error}")),
    };
    if (old.width, old.height, old.scale, old.offset)
        != (new.width, new.height, new.scale, new.offset)
    {
        return unverified(format!(
            "the two drawings are not the same size: {} x {} and {} x {} pixels",
            old.width, old.height, new.width, new.height
        ));
    }
    let (width, height) = (new.width, new.height);
    let ((scale_x, scale_y), (offset_x, offset_y)) = (new.scale, new.offset);
    let to_page = |left: f64, top: f64, right: f64, bottom: f64| PageRect {
        x: (left - offset_x) / scale_x,
        y: (top - offset_y) / scale_y,
        width: (right - left) / scale_x,
        height: (bottom - top) / scale_y,
    };
    // Approved regions as pixel spans, widened to every pixel they touch.
    let spans: Vec<[u32; 4]> = options
        .approved
        .iter()
        .map(|rect| {
            let pixel = |value: f64, scale: f64, offset: f64, limit: u32, round: fn(f64) -> f64| {
                round(value * scale + offset).clamp(0.0, f64::from(limit)) as u32
            };
            [
                pixel(rect.x, scale_x, offset_x, width, f64::floor),
                pixel(rect.y, scale_y, offset_y, height, f64::floor),
                pixel(rect.x + rect.width, scale_x, offset_x, width, f64::ceil),
                pixel(rect.y + rect.height, scale_y, offset_y, height, f64::ceil),
            ]
        })
        .collect();
    #[derive(Default)]
    struct Tally {
        pixels: u64,
        changed: u64,
        bounds: Option<[u32; 4]>,
    }
    let (mut outside, mut inside) = (Tally::default(), Tally::default());
    let tolerance = options.tolerance;
    for y in 0..height {
        for x in 0..width {
            let approved = spans.iter().any(|[left, top, right, bottom]| {
                x >= *left && x < *right && y >= *top && y < *bottom
            });
            let tally = if approved { &mut inside } else { &mut outside };
            tally.pixels += 1;
            let at = (y as usize * width as usize + x as usize) * 4;
            let differs = old.pixels[at..at + 4]
                .iter()
                .zip(&new.pixels[at..at + 4])
                .any(|(a, b)| a.abs_diff(*b) > tolerance);
            if differs {
                tally.changed += 1;
                tally.bounds = Some(match tally.bounds {
                    None => [x, y, x + 1, y + 1],
                    Some([left, top, right, bottom]) => {
                        [left.min(x), top.min(y), right.max(x + 1), bottom.max(y + 1)]
                    }
                });
            }
        }
    }
    let change = |tally: &Tally| PixelChange {
        pixels: tally.pixels,
        changed_pixels: tally.changed,
        damage: tally.bounds.map(|[left, top, right, bottom]| {
            to_page(
                f64::from(left),
                f64::from(top),
                f64::from(right),
                f64::from(bottom),
            )
        }),
        damage_pixels: tally
            .bounds
            .map(|[left, top, right, bottom]| [left, top, right - left, bottom - top]),
    };
    let mut report = ProtectedReport {
        status: if outside.changed == 0 {
            Preservation::Preserved
        } else {
            Preservation::Changed
        },
        unverified: None,
        approved: options.approved.clone(),
        tolerance,
        page: Some(to_page(0.0, 0.0, f64::from(width), f64::from(height))),
        width,
        height,
        preservation: Some(change(&outside)),
        requested_change: Some(change(&inside)),
        notes: Vec::new(),
    };
    if outside.pixels == 0 {
        report.status = Preservation::Unverified;
        report.unverified =
            Some("the approved regions cover the whole page, so nothing is protected".into());
        report.preservation = None;
    }
    if !options.approved.is_empty() && inside.pixels == 0 {
        report
            .notes
            .push("no approved region overlaps the page".into());
    } else if !options.approved.is_empty() && inside.changed == 0 {
        report.notes.push(
            "nothing changed inside the approved regions: the requested change was not drawn"
                .into(),
        );
    }
    if options.approved.is_empty() {
        report
            .notes
            .push("no region was approved: the whole page is protected".into());
    }
    report
}

#[cfg(test)]
mod protected_tests {
    use super::*;
    use crate::check::{DOCUMENT, compare_edits};

    /// A 512 × 512 page drawn at one pixel per unit: a balloon in the
    /// approved region, an 8 × 8 prop and a ground strip sharing one style,
    /// and a sun and a cloud that overlap, all outside it.
    struct Scene {
        balloon_radius: u32,
        prop_x: u32,
        ink: &'static str,
        cloud_under_sun: bool,
        extra_root: &'static str,
        extra_content: &'static str,
    }

    impl Default for Scene {
        fn default() -> Self {
            Self {
                balloon_radius: 40,
                prop_x: 400,
                ink: "#333333",
                cloud_under_sun: false,
                extra_root: "",
                extra_content: "",
            }
        }
    }

    impl Scene {
        fn svg(&self) -> String {
            let sun = r##"<rect id="sun" x="300" y="40" width="80" height="80" fill="#ffcc00"/>"##;
            let cloud =
                r##"<rect id="cloud" x="340" y="80" width="120" height="60" fill="#8899aa"/>"##;
            let (first, second) = if self.cloud_under_sun {
                (cloud, sun)
            } else {
                (sun, cloud)
            };
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512"{extra_root}>
<style>.ink {{ fill: {ink} }}</style>
<rect id="ground" class="ink" x="0" y="480" width="512" height="32"/>
<circle id="balloon" cx="150" cy="150" r="{radius}" fill="#e63946"/>
<rect id="prop" class="ink" x="{prop_x}" y="400" width="8" height="8"/>
{first}{second}{extra_content}
</svg>"##,
                extra_root = self.extra_root,
                ink = self.ink,
                radius = self.balloon_radius,
                prop_x = self.prop_x,
                extra_content = self.extra_content,
            )
        }
    }

    /// Around the balloon, with room for it to grow.
    const BALLOON: PageRect = PageRect {
        x: 90.0,
        y: 90.0,
        width: 120.0,
        height: 120.0,
    };

    fn approve(regions: &[PageRect]) -> ProtectOptions {
        ProtectOptions {
            approved: regions.to_vec(),
            tolerance: 0,
        }
    }

    fn protected(before: &Scene, after: &Scene, options: &ProtectOptions) -> ProtectedReport {
        compare_protected(&before.svg(), &after.svg(), options)
    }

    #[test]
    fn zero_changes_are_preserved_and_say_the_request_drew_nothing() {
        let report = protected(&Scene::default(), &Scene::default(), &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        assert_eq!((report.width, report.height), (512, 512));
        assert_eq!(
            report.page,
            Some(PageRect {
                x: 0.0,
                y: 0.0,
                width: 512.0,
                height: 512.0
            })
        );
        let kept = report.preservation.as_ref().unwrap();
        assert_eq!(kept.changed_pixels, 0);
        assert_eq!(kept.damage, None);
        assert_eq!(
            kept.pixels + report.requested_change.as_ref().unwrap().pixels,
            512 * 512
        );
        assert_eq!(report.requested_change.as_ref().unwrap().changed_pixels, 0);
        assert!(report.notes.iter().any(|note| note.contains("not drawn")));
    }

    #[test]
    fn a_balloon_resize_inside_the_approved_region_is_preserved() {
        let after = Scene {
            balloon_radius: 48,
            ..Scene::default()
        };
        let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        assert_eq!(report.preservation.as_ref().unwrap().changed_pixels, 0);
        let requested = report.requested_change.as_ref().unwrap();
        assert!(requested.changed_pixels > 0);
        let damage = requested.damage.unwrap();
        assert!(damage.x >= BALLOON.x && damage.x + damage.width <= BALLOON.x + BALLOON.width);
        assert!(damage.y >= BALLOON.y && damage.y + damage.height <= BALLOON.y + BALLOON.height);
        assert!(report.notes.is_empty(), "{:?}", report.notes);
    }

    #[test]
    fn the_same_edit_plus_a_moved_8x8_prop_reports_the_prop() {
        let after = Scene {
            balloon_radius: 48,
            prop_x: 412,
            ..Scene::default()
        };
        let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed, "{report:?}");
        let kept = report.preservation.as_ref().unwrap();
        // 64 pixels where the prop was and 64 where it is now: under 0.05 % of
        // the page, which a whole-page score would round away.
        assert_eq!(kept.changed_pixels, 128);
        assert_eq!(
            kept.damage,
            Some(PageRect {
                x: 400.0,
                y: 400.0,
                width: 20.0,
                height: 8.0
            })
        );
        assert_eq!(kept.damage_pixels, Some([400, 400, 20, 8]));
        assert!(report.requested_change.as_ref().unwrap().changed_pixels > 0);
    }

    #[test]
    fn a_shared_style_change_is_caught_where_the_source_diff_names_no_part() {
        let after = Scene {
            ink: "#2a9d8f",
            ..Scene::default()
        };
        let (old, new) = (Scene::default().svg(), after.svg());
        let edits = compare_edits(&old, &new);
        assert_eq!(edits.changed.len(), 1);
        assert_eq!(edits.changed[0].0, DOCUMENT);
        let report = compare_protected(&old, &new, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed);
        let kept = report.preservation.as_ref().unwrap();
        // The ground strip and the prop share the style.
        assert_eq!(kept.changed_pixels, 512 * 32 + 64);
        assert_eq!(kept.damage_pixels, Some([0, 400, 512, 112]));
        assert_eq!(report.requested_change.as_ref().unwrap().changed_pixels, 0);
    }

    #[test]
    fn tolerance_absorbs_small_colour_moves_only() {
        let after = Scene {
            ink: "#343434",
            ..Scene::default()
        };
        let strict = protected(&Scene::default(), &after, &approve(&[BALLOON]));
        assert_eq!(strict.status, Preservation::Changed);
        let loose = protected(
            &Scene::default(),
            &after,
            &ProtectOptions {
                approved: vec![BALLOON],
                tolerance: 1,
            },
        );
        assert_eq!(loose.status, Preservation::Preserved);
        assert_eq!(loose.tolerance, 1);
    }

    #[test]
    fn reordered_overlapping_shapes_change_only_the_overlap() {
        let after = Scene {
            cloud_under_sun: true,
            ..Scene::default()
        };
        let (old, new) = (Scene::default().svg(), after.svg());
        let edits = compare_edits(&old, &new);
        assert!(edits.changed.is_empty(), "{:?}", edits.changed);
        let report = compare_protected(&old, &new, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Changed);
        let kept = report.preservation.as_ref().unwrap();
        assert_eq!(kept.changed_pixels, 40 * 40);
        assert_eq!(kept.damage_pixels, Some([340, 80, 40, 40]));
        // Approving the overlap as well makes the same edit a requested one.
        let overlap = PageRect {
            x: 340.0,
            y: 80.0,
            width: 40.0,
            height: 40.0,
        };
        let report = compare_protected(&old, &new, &approve(&[BALLOON, overlap]));
        assert_eq!(report.status, Preservation::Preserved);
        assert_eq!(
            report.requested_change.as_ref().unwrap().changed_pixels,
            40 * 40
        );
    }

    #[test]
    fn a_different_page_motion_and_a_failed_drawing_are_unverified() {
        let unverified = |after: Scene, expected: &str| {
            let report = protected(&Scene::default(), &after, &approve(&[BALLOON]));
            assert_eq!(report.status, Preservation::Unverified, "{report:?}");
            assert!(
                report.unverified.as_deref().unwrap().contains(expected),
                "{:?}",
                report.unverified
            );
            assert_eq!(report.preservation, None);
            assert_eq!(report.requested_change, None);
        };
        let resized = Scene::default().svg().replace(
            r#"width="512" height="512""#,
            r#"width="1024" height="1024""#,
        );
        let report = compare_protected(&Scene::default().svg(), &resized, &approve(&[BALLOON]));
        assert_eq!(report.status, Preservation::Unverified);
        assert!(
            report
                .unverified
                .unwrap()
                .contains("width \"512\" became \"1024\"")
        );
        unverified(
            Scene {
                extra_content: r#"<style>@keyframes spin { to { transform: rotate(1turn) } } #prop { animation: spin 2s infinite }</style>"#,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r##"<animate href="#prop" attributeName="x" to="300" dur="1s"/>"##,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r#"<script>void 0</script>"#,
                ..Scene::default()
            },
            "not still",
        );
        unverified(
            Scene {
                extra_content: r#"<image href="https://example.com/a.png" width="5" height="5"/>"#,
                ..Scene::default()
            },
            "after SVG could not be drawn",
        );
        let report = compare_protected(
            &Scene::default().svg(),
            "<svg><g></svg>",
            &approve(&[BALLOON]),
        );
        assert_eq!(report.status, Preservation::Unverified);
    }

    #[test]
    fn approved_regions_are_rectangles_and_cannot_cover_everything() {
        assert_eq!(
            "10, 20,30,40".parse::<PageRect>().unwrap(),
            PageRect {
                x: 10.0,
                y: 20.0,
                width: 30.0,
                height: 40.0
            }
        );
        assert!("10,20,30".parse::<PageRect>().is_err());
        assert!("10,20,0,40".parse::<PageRect>().is_err());
        assert!("10,20,NaN,40".parse::<PageRect>().is_err());
        let bad = PageRect {
            x: 0.0,
            y: 0.0,
            width: -1.0,
            height: 5.0,
        };
        let report = protected(&Scene::default(), &Scene::default(), &approve(&[bad]));
        assert_eq!(report.status, Preservation::Unverified);
        let everything = PageRect {
            x: -10.0,
            y: -10.0,
            width: 600.0,
            height: 600.0,
        };
        let report = protected(
            &Scene::default(),
            &Scene::default(),
            &approve(&[everything]),
        );
        assert_eq!(report.status, Preservation::Unverified);
        assert_eq!(report.preservation, None);
    }

    #[test]
    fn regions_are_in_view_box_units_whatever_the_drawing_scale() {
        // A 256-unit viewBox drawn on a 512-pixel page: two pixels per unit.
        let small = |prop_x: u32| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 256 256">
<circle cx="75" cy="75" r="20" fill="#e63946"/><rect x="{prop_x}" y="200" width="4" height="4" fill="#333"/></svg>"##
            )
        };
        let around_prop = PageRect {
            x: 196.0,
            y: 196.0,
            width: 20.0,
            height: 12.0,
        };
        let report = compare_protected(&small(200), &small(206), &approve(&[around_prop]));
        assert_eq!(report.status, Preservation::Preserved, "{report:?}");
        let requested = report.requested_change.unwrap();
        assert_eq!(requested.changed_pixels, 2 * 8 * 8);
        assert_eq!(
            requested.damage,
            Some(PageRect {
                x: 200.0,
                y: 200.0,
                width: 10.0,
                height: 4.0
            })
        );
        let around_circle = PageRect {
            x: 50.0,
            y: 50.0,
            width: 50.0,
            height: 50.0,
        };
        let report = compare_protected(&small(200), &small(206), &approve(&[around_circle]));
        assert_eq!(report.status, Preservation::Changed);
        // A square viewBox centred on a wide page, as preserveAspectRatio
        // places it: 2.56 pixels per unit, 128 pixels of margin either side.
        let wide = |x: u32| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" width="512" height="256" viewBox="0 0 100 100"><rect x="{x}" y="50" width="25" height="25" fill="#333"/></svg>"##
            )
        };
        let report = compare_protected(&wide(0), &wide(25), &approve(&[]));
        assert_eq!(report.status, Preservation::Changed);
        assert_eq!(
            report.page,
            Some(PageRect {
                x: -50.0,
                y: 0.0,
                width: 200.0,
                height: 100.0
            })
        );
        assert_eq!(
            report.preservation.unwrap().damage,
            Some(PageRect {
                x: 0.0,
                y: 50.0,
                width: 50.0,
                height: 25.0
            })
        );
        assert!(
            report
                .notes
                .iter()
                .any(|note| note.contains("whole page is protected"))
        );
    }
}
