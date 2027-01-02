//! The camera that looks at a shape from the side (`<a:scene3d>`), which
//! PowerPoint calls 3-D rotation. What it sees of a flat shape is drawn
//! without perspective: parallel lines stay parallel.

use quick_xml::events::BytesStart;

use crate::ir::{IDENTITY, Matrix};
use crate::ooxml::{attribute, parse_i64};

/// The turns of Office's preset cameras in degrees: latitude, longitude and
/// revolution.
const PRESETS: &[(&str, [f64; 3])] = &[
    ("isometricTopUp", [324.6, 314.7, 60.2]),
    ("isometricTopDown", [324.6, 45.0, 299.8]),
    ("isometricBottomUp", [35.4, 45.0, 60.2]),
    ("isometricBottomDown", [35.4, 314.7, 299.8]),
    ("isometricLeftDown", [35.0, 45.0, 0.0]),
    ("isometricLeftUp", [325.0, 45.0, 0.0]),
    ("isometricRightUp", [35.0, 315.0, 0.0]),
    ("isometricRightDown", [325.0, 315.0, 0.0]),
    ("isometricOffAxis1Left", [18.0, 64.0, 0.0]),
    ("isometricOffAxis1Right", [18.0, 334.0, 0.0]),
    ("isometricOffAxis1Top", [301.3, 306.5, 57.6]),
    ("isometricOffAxis2Left", [18.0, 26.0, 0.0]),
    ("isometricOffAxis2Right", [18.0, 296.0, 0.0]),
    ("isometricOffAxis2Top", [301.3, 53.5, 302.4]),
    ("isometricOffAxis3Left", [342.0, 64.0, 0.0]),
    ("isometricOffAxis3Right", [342.0, 334.0, 0.0]),
    ("isometricOffAxis3Bottom", [58.7, 306.5, 302.4]),
    ("isometricOffAxis4Left", [342.0, 26.0, 0.0]),
    ("isometricOffAxis4Right", [342.0, 296.0, 0.0]),
    ("isometricOffAxis4Bottom", [58.7, 53.5, 57.6]),
    ("perspectiveLeft", [0.0, 20.0, 0.0]),
    ("perspectiveRight", [0.0, 340.0, 0.0]),
    ("perspectiveAbove", [340.0, 0.0, 0.0]),
    ("perspectiveBelow", [20.0, 0.0, 0.0]),
    ("perspectiveRelaxedModerately", [324.8, 0.0, 0.0]),
    ("perspectiveRelaxed", [309.6, 0.0, 0.0]),
    ("perspectiveContrastingLeftFacing", [10.4, 43.9, 356.4]),
    ("perspectiveContrastingRightFacing", [10.4, 316.1, 3.6]),
    ("perspectiveHeroicLeftFacing", [10.4, 43.9, 356.4]),
    ("perspectiveHeroicRightFacing", [10.4, 316.1, 3.6]),
    ("perspectiveHeroicExtremeLeftFacing", [8.1, 34.5, 357.1]),
    ("perspectiveHeroicExtremeRightFacing", [8.1, 325.5, 2.9]),
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Camera {
    /// Latitude, longitude and revolution in degrees.
    turns: [f64; 3],
    /// Things further away look smaller to it.
    perspective: bool,
}

impl Camera {
    /// From `<a:camera>`.
    pub(super) fn preset(start: &BytesStart<'_>) -> Self {
        let name = attribute(start, b"prst").unwrap_or_default();
        Self {
            turns: PRESETS
                .iter()
                .find(|(preset, _)| *preset == name)
                .map_or([0.0; 3], |(_, turns)| *turns),
            perspective: name.starts_with("perspective"),
        }
    }

    /// From the `<a:rot>` in it, which stands in place of the preset's turns.
    pub(super) fn turn(&mut self, start: &BytesStart<'_>) {
        self.turns = [b"lat".as_slice(), b"lon", b"rev"]
            .map(|name| parse_i64(attribute(start, name), 0) as f64 / 60_000.0);
    }

    /// Whether it sees the far side of a shape smaller than the near one.
    pub(super) fn narrows(&self) -> bool {
        self.perspective
            && self.turns[..2]
                .iter()
                .any(|turn| turn.to_radians().sin().abs() > 1e-6)
    }

    /// What it makes of the plane of a shape around the shape's centre.
    pub(super) fn matrix(&self, center_x: f64, center_y: f64) -> Matrix {
        if self.turns.iter().all(|turn| turn.rem_euclid(360.0) == 0.0) {
            return IDENTITY;
        }
        let [(lat_sin, lat_cos), (lon_sin, lon_cos), (rev_sin, rev_cos)] =
            self.turns.map(|turn| turn.to_radians().sin_cos());
        // Where a step to the right and one down lead, before the revolution.
        let right = (lon_cos, lon_sin * lat_sin);
        let down = (0.0, lat_cos);
        // The revolution goes the other way round than `<a:xfrm rot>`.
        let revolve = |(x, y): (f64, f64)| (x * rev_cos + y * rev_sin, y * rev_cos - x * rev_sin);
        let ((a, b), (c, d)) = (revolve(right), revolve(down));
        [
            a,
            b,
            c,
            d,
            center_x - a * center_x - c * center_y,
            center_y - b * center_x - d * center_y,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn camera(name: &str) -> Camera {
        let turns = PRESETS
            .iter()
            .find(|(preset, _)| *preset == name)
            .unwrap()
            .1;
        Camera {
            turns,
            perspective: false,
        }
    }

    #[test]
    fn isometric_cameras_see_the_sides_of_a_cube() {
        // The angle on the page of a step to the right and of one down, up
        // counted as positive.
        for (name, right, down) in [
            ("isometricRightUp", 30.0, -90.0),
            ("isometricRightDown", -30.0, -90.0),
            ("isometricLeftDown", -30.0, -90.0),
            ("isometricLeftUp", 30.0, -90.0),
            ("isometricTopUp", 30.0, -30.0),
        ] {
            let [a, b, c, d, ..] = camera(name).matrix(0.0, 0.0);
            let angle = |x: f64, y: f64| (-y).atan2(x).to_degrees();
            assert!((angle(a, b) - right).abs() < 1.0, "{name} {}", angle(a, b));
            assert!((angle(c, d) - down).abs() < 1.0, "{name} {}", angle(c, d));
            // All sides of the cube are as long.
            assert!((a.hypot(b) - 0.816).abs() < 0.01, "{name}");
            assert!((c.hypot(d) - 0.816).abs() < 0.01, "{name}");
        }
    }

    #[test]
    fn a_camera_that_looks_straight_only_turns() {
        let camera = Camera {
            turns: [0.0, 0.0, 90.0],
            perspective: true,
        };
        assert!(!camera.narrows());
        // Against the clock: the right side comes to the top.
        let (x, y) = crate::ir::transform_point(camera.matrix(10.0, 10.0), 20.0, 10.0);
        assert!((x - 10.0).abs() < 1e-9 && y.abs() < 1e-9, "{x} {y}");
    }
}
