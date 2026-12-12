//! 2D affine maps in SVG's `[a, b, c, d, e, f]` order: `(x, y)` goes to
//! `(a*x + c*y + e, b*x + d*y + f)`.

use crate::ir::Matrix;

pub(crate) const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

/// `outer ∘ inner`: apply `inner` first.
pub(crate) fn compose(outer: Matrix, inner: Matrix) -> Matrix {
    let [a1, b1, c1, d1, e1, f1] = outer;
    let [a2, b2, c2, d2, e2, f2] = inner;
    [
        a1 * a2 + c1 * b2,
        b1 * a2 + d1 * b2,
        a1 * c2 + c1 * d2,
        b1 * c2 + d1 * d2,
        a1 * e2 + c1 * f2 + e1,
        b1 * e2 + d1 * f2 + f1,
    ]
}

pub(crate) fn apply(matrix: Matrix, (x, y): (f64, f64)) -> (f64, f64) {
    let [a, b, c, d, e, f] = matrix;
    (a * x + c * y + e, b * x + d * y + f)
}

/// The linear part applied to a direction.
pub(crate) fn apply_vector(matrix: Matrix, (x, y): (f64, f64)) -> (f64, f64) {
    let [a, b, c, d, ..] = matrix;
    (a * x + c * y, b * x + d * y)
}

pub(crate) fn determinant(matrix: Matrix) -> f64 {
    matrix[0] * matrix[3] - matrix[1] * matrix[2]
}

pub(crate) fn invert(matrix: Matrix) -> Option<Matrix> {
    let det = determinant(matrix);
    if !det.is_finite() || det.abs() < 1e-300 {
        return None;
    }
    let [a, b, c, d, e, f] = matrix;
    Some([
        d / det,
        -b / det,
        -c / det,
        a / det,
        (c * f - d * e) / det,
        (b * e - a * f) / det,
    ])
}

pub(crate) fn scale(factor: f64) -> Matrix {
    [factor, 0.0, 0.0, factor, 0.0, 0.0]
}

/// The uniform scale of a similarity, or `None` when the map shears or
/// scales the axes differently.
pub(crate) fn similarity_scale(matrix: Matrix) -> Option<f64> {
    let [a, b, c, d, ..] = matrix;
    let x = a.hypot(b);
    let y = c.hypot(d);
    let tolerance = 1e-9 * x.max(y).max(1e-300);
    ((x - y).abs() <= tolerance * 1e3 && (a * c + b * d).abs() <= tolerance * 1e3 && x > 0.0)
        .then_some(x)
}

pub(crate) fn normalize((x, y): (f64, f64)) -> Option<(f64, f64)> {
    let length = x.hypot(y);
    (length.is_finite() && length > 1e-12).then(|| (x / length, y / length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compose_applies_inner_first_and_inverts() {
        let rotate = [0.0, 1.0, -1.0, 0.0, 0.0, 0.0];
        let shift = [1.0, 0.0, 0.0, 1.0, 10.0, 0.0];
        let both = compose(shift, rotate);
        let point = apply(both, (1.0, 0.0));
        assert!((point.0 - 10.0).abs() < 1e-12 && (point.1 - 1.0).abs() < 1e-12);
        let back = apply(invert(both).unwrap(), point);
        assert!((back.0 - 1.0).abs() < 1e-12 && back.1.abs() < 1e-12);
        assert_eq!(similarity_scale(scale(2.0)), Some(2.0));
        assert_eq!(similarity_scale([2.0, 0.0, 0.0, 1.0, 0.0, 0.0]), None);
    }
}
