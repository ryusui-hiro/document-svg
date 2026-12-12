//! Triangulation of one polygon with holes by ear clipping, after the
//! earcut algorithm (Mapbox, ISC licence): holes are bridged into the outer
//! ring, ears are cut, and rings that resist are cured of local
//! self-intersections and split. The z-order hash earcut uses for speed is
//! left out; profiles are capped in size instead.

use super::geometry::Point;

#[derive(Clone, Copy, Debug)]
struct Node {
    /// Vertex index in the flattened input.
    i: usize,
    x: f64,
    y: f64,
    prev: usize,
    next: usize,
    steiner: bool,
}

struct Earcut {
    nodes: Vec<Node>,
    triangles: Vec<[usize; 3]>,
}

/// Triangles over the vertices of `outer` followed by each hole in turn, as
/// indices into that concatenation. Triangles are counter-clockwise (y up).
pub fn triangulate(outer: &[Point], holes: &[Vec<Point>]) -> Vec<[usize; 3]> {
    let mut data: Vec<Point> = outer.to_vec();
    let mut hole_starts = Vec::new();
    for hole in holes {
        hole_starts.push(data.len());
        data.extend_from_slice(hole);
    }
    let mut earcut = Earcut {
        nodes: Vec::with_capacity(data.len() * 3 / 2),
        triangles: Vec::with_capacity(data.len()),
    };
    let Some(mut outer_node) = earcut.linked_list(&data, 0, outer.len(), true) else {
        return Vec::new();
    };
    if earcut.nodes[outer_node].next == earcut.nodes[outer_node].prev {
        return Vec::new();
    }
    if !hole_starts.is_empty() {
        outer_node = earcut.eliminate_holes(&data, &hole_starts, outer_node);
    }
    earcut.earcut_linked(Some(outer_node), 0);
    let mut triangles = earcut.triangles;
    for triangle in &mut triangles {
        let [a, b, c] = *triangle;
        let (p, q, r) = (data[a], data[b], data[c]);
        let cross = (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0]);
        if cross < 0.0 {
            *triangle = [a, c, b];
        }
    }
    triangles
}

impl Earcut {
    fn n(&self, i: usize) -> &Node {
        &self.nodes[i]
    }

    fn area(&self, p: usize, q: usize, r: usize) -> f64 {
        let (p, q, r) = (self.n(p), self.n(q), self.n(r));
        (q.y - p.y) * (r.x - q.x) - (q.x - p.x) * (r.y - q.y)
    }

    fn equals(&self, a: usize, b: usize) -> bool {
        self.n(a).x == self.n(b).x && self.n(a).y == self.n(b).y
    }

    fn insert_node(&mut self, i: usize, p: Point, last: Option<usize>) -> usize {
        let index = self.nodes.len();
        let mut node = Node {
            i,
            x: p[0],
            y: p[1],
            prev: index,
            next: index,
            steiner: false,
        };
        if let Some(last) = last {
            node.next = self.nodes[last].next;
            node.prev = last;
            let after = self.nodes[last].next;
            self.nodes.push(node);
            self.nodes[after].prev = index;
            self.nodes[last].next = index;
        } else {
            self.nodes.push(node);
        }
        index
    }

    fn remove_node(&mut self, p: usize) {
        let (prev, next) = (self.nodes[p].prev, self.nodes[p].next);
        self.nodes[next].prev = prev;
        self.nodes[prev].next = next;
    }

    fn linked_list(
        &mut self,
        data: &[Point],
        start: usize,
        end: usize,
        clockwise: bool,
    ) -> Option<usize> {
        if end <= start {
            return None;
        }
        let mut sum = 0.0;
        let mut j = end - 1;
        for i in start..end {
            sum += (data[j][0] - data[i][0]) * (data[i][1] + data[j][1]);
            j = i;
        }
        let mut last = None;
        if clockwise == (sum > 0.0) {
            for (i, point) in data.iter().enumerate().take(end).skip(start) {
                last = Some(self.insert_node(i, *point, last));
            }
        } else {
            for i in (start..end).rev() {
                last = Some(self.insert_node(i, data[i], last));
            }
        }
        if let Some(node) = last
            && self.equals(node, self.n(node).next)
        {
            let next = self.n(node).next;
            self.remove_node(node);
            last = Some(next);
        }
        last
    }

    fn filter_points(&mut self, start: usize, end: Option<usize>) -> usize {
        let mut end = end.unwrap_or(start);
        let mut p = start;
        loop {
            let mut again = false;
            let node = *self.n(p);
            if !node.steiner
                && (self.equals(p, node.next) || self.area(node.prev, p, node.next) == 0.0)
            {
                self.remove_node(p);
                p = node.prev;
                end = p;
                if p == self.n(p).next {
                    break;
                }
                again = true;
            } else {
                p = node.next;
            }
            if !again && p == end {
                break;
            }
        }
        end
    }

    fn earcut_linked(&mut self, ear: Option<usize>, pass: u8) {
        let Some(mut ear) = ear else {
            return;
        };
        let mut stop = ear;
        while self.n(ear).prev != self.n(ear).next {
            let prev = self.n(ear).prev;
            let next = self.n(ear).next;
            if self.is_ear(ear) {
                self.triangles
                    .push([self.n(prev).i, self.n(ear).i, self.n(next).i]);
                self.remove_node(ear);
                ear = self.n(next).next;
                stop = ear;
                continue;
            }
            ear = next;
            if ear == stop {
                match pass {
                    0 => {
                        let filtered = self.filter_points(ear, None);
                        self.earcut_linked(Some(filtered), 1);
                    }
                    1 => {
                        let filtered = self.filter_points(ear, None);
                        let cured = self.cure_local_intersections(filtered);
                        self.earcut_linked(Some(cured), 2);
                    }
                    _ => self.split_earcut(ear),
                }
                break;
            }
        }
    }

    fn is_ear(&self, ear: usize) -> bool {
        let (a, b, c) = (self.n(ear).prev, ear, self.n(ear).next);
        if self.area(a, b, c) >= 0.0 {
            return false;
        }
        let (pa, pb, pc) = (self.n(a), self.n(b), self.n(c));
        let x0 = pa.x.min(pb.x).min(pc.x);
        let y0 = pa.y.min(pb.y).min(pc.y);
        let x1 = pa.x.max(pb.x).max(pc.x);
        let y1 = pa.y.max(pb.y).max(pc.y);
        let mut p = pc.next;
        while p != a {
            let node = self.n(p);
            if node.x >= x0
                && node.x <= x1
                && node.y >= y0
                && node.y <= y1
                && point_in_triangle([pa.x, pa.y], [pb.x, pb.y], [pc.x, pc.y], [node.x, node.y])
                && self.area(node.prev, p, node.next) >= 0.0
            {
                return false;
            }
            p = node.next;
        }
        true
    }

    fn cure_local_intersections(&mut self, start: usize) -> usize {
        let mut start = start;
        let mut p = start;
        loop {
            let a = self.n(p).prev;
            let b = self.n(self.n(p).next).next;
            let p_next = self.n(p).next;
            if !self.equals(a, b)
                && self.intersects(a, p, p_next, b)
                && self.locally_inside(a, b)
                && self.locally_inside(b, a)
            {
                self.triangles.push([self.n(a).i, self.n(p).i, self.n(b).i]);
                self.remove_node(p);
                self.remove_node(p_next);
                p = b;
                start = b;
            }
            p = self.n(p).next;
            if p == start {
                break;
            }
        }
        self.filter_points(p, None)
    }

    fn split_earcut(&mut self, start: usize) {
        let mut a = start;
        loop {
            let mut b = self.n(self.n(a).next).next;
            while b != self.n(a).prev {
                if self.n(a).i != self.n(b).i && self.is_valid_diagonal(a, b) {
                    let c = self.split_polygon(a, b);
                    let a_next = self.n(a).next;
                    let a = self.filter_points(a, Some(a_next));
                    let c_next = self.n(c).next;
                    let c = self.filter_points(c, Some(c_next));
                    self.earcut_linked(Some(a), 0);
                    self.earcut_linked(Some(c), 0);
                    return;
                }
                b = self.n(b).next;
            }
            a = self.n(a).next;
            if a == start {
                break;
            }
        }
    }

    fn eliminate_holes(&mut self, data: &[Point], starts: &[usize], outer: usize) -> usize {
        let mut queue = Vec::new();
        for (k, &start) in starts.iter().enumerate() {
            let end = starts.get(k + 1).copied().unwrap_or(data.len());
            if let Some(list) = self.linked_list(data, start, end, false) {
                if list == self.n(list).next {
                    self.nodes[list].steiner = true;
                }
                queue.push(self.leftmost(list));
            }
        }
        queue.sort_by(|a, b| {
            self.n(*a)
                .x
                .total_cmp(&self.n(*b).x)
                .then(self.n(*a).y.total_cmp(&self.n(*b).y))
        });
        let mut outer = outer;
        for hole in queue {
            outer = self.eliminate_hole(hole, outer);
        }
        outer
    }

    fn eliminate_hole(&mut self, hole: usize, outer: usize) -> usize {
        let Some(bridge) = self.find_hole_bridge(hole, outer) else {
            return outer;
        };
        let reverse = self.split_polygon(bridge, hole);
        let reverse_next = self.n(reverse).next;
        self.filter_points(reverse, Some(reverse_next));
        let bridge_next = self.n(bridge).next;
        self.filter_points(bridge, Some(bridge_next))
    }

    fn find_hole_bridge(&self, hole: usize, outer: usize) -> Option<usize> {
        let (hx, hy) = (self.n(hole).x, self.n(hole).y);
        let mut qx = f64::NEG_INFINITY;
        let mut m = None;
        let mut p = outer;
        loop {
            let node = self.n(p);
            let next = self.n(node.next);
            if hy <= node.y && hy >= next.y && next.y != node.y {
                let x = node.x + (hy - node.y) * (next.x - node.x) / (next.y - node.y);
                if x <= hx && x > qx {
                    qx = x;
                    m = Some(if node.x < next.x { p } else { node.next });
                    if x == hx {
                        return m;
                    }
                }
            }
            p = node.next;
            if p == outer {
                break;
            }
        }
        let mut m = m?;
        let stop = m;
        let (mx, my) = (self.n(m).x, self.n(m).y);
        let mut tan_min = f64::INFINITY;
        p = m;
        loop {
            let node = self.n(p);
            if hx >= node.x
                && node.x >= mx
                && hx != node.x
                && point_in_triangle(
                    [if hy < my { hx } else { qx }, hy],
                    [mx, my],
                    [if hy < my { qx } else { hx }, hy],
                    [node.x, node.y],
                )
            {
                let tan = (hy - node.y).abs() / (hx - node.x);
                if self.locally_inside(p, hole)
                    && (tan < tan_min
                        || (tan == tan_min
                            && (node.x > self.n(m).x
                                || (node.x == self.n(m).x && self.sector_contains_sector(m, p)))))
                {
                    m = p;
                    tan_min = tan;
                }
            }
            p = node.next;
            if p == stop {
                break;
            }
        }
        Some(m)
    }

    fn sector_contains_sector(&self, m: usize, p: usize) -> bool {
        self.area(self.n(m).prev, m, self.n(p).prev) < 0.0
            && self.area(self.n(p).next, m, self.n(m).next) < 0.0
    }

    fn leftmost(&self, start: usize) -> usize {
        let mut p = start;
        let mut leftmost = start;
        loop {
            let (node, best) = (self.n(p), self.n(leftmost));
            if node.x < best.x || (node.x == best.x && node.y < best.y) {
                leftmost = p;
            }
            p = node.next;
            if p == start {
                break;
            }
        }
        leftmost
    }

    fn is_valid_diagonal(&self, a: usize, b: usize) -> bool {
        let (na, nb) = (self.n(a), self.n(b));
        self.n(na.next).i != nb.i
            && self.n(na.prev).i != nb.i
            && !self.intersects_polygon(a, b)
            && ((self.locally_inside(a, b)
                && self.locally_inside(b, a)
                && self.middle_inside(a, b)
                && (self.area(na.prev, a, nb.prev) != 0.0 || self.area(a, nb.prev, b) != 0.0))
                || (self.equals(a, b)
                    && self.area(na.prev, a, na.next) > 0.0
                    && self.area(nb.prev, b, nb.next) > 0.0))
    }

    fn intersects(&self, p1: usize, q1: usize, p2: usize, q2: usize) -> bool {
        let sign = |v: f64| {
            if v > 0.0 {
                1
            } else if v < 0.0 {
                -1
            } else {
                0
            }
        };
        let o1 = sign(self.area(p1, q1, p2));
        let o2 = sign(self.area(p1, q1, q2));
        let o3 = sign(self.area(p2, q2, p1));
        let o4 = sign(self.area(p2, q2, q1));
        if o1 != o2 && o3 != o4 {
            return true;
        }
        (o1 == 0 && self.on_segment(p1, p2, q1))
            || (o2 == 0 && self.on_segment(p1, q2, q1))
            || (o3 == 0 && self.on_segment(p2, p1, q2))
            || (o4 == 0 && self.on_segment(p2, q1, q2))
    }

    fn on_segment(&self, p: usize, q: usize, r: usize) -> bool {
        let (p, q, r) = (self.n(p), self.n(q), self.n(r));
        q.x <= p.x.max(r.x) && q.x >= p.x.min(r.x) && q.y <= p.y.max(r.y) && q.y >= p.y.min(r.y)
    }

    fn intersects_polygon(&self, a: usize, b: usize) -> bool {
        let (ia, ib) = (self.n(a).i, self.n(b).i);
        let mut p = a;
        loop {
            let node = self.n(p);
            let next = self.n(node.next);
            if node.i != ia
                && next.i != ia
                && node.i != ib
                && next.i != ib
                && self.intersects(p, node.next, a, b)
            {
                return true;
            }
            p = node.next;
            if p == a {
                break;
            }
        }
        false
    }

    fn locally_inside(&self, a: usize, b: usize) -> bool {
        let node = self.n(a);
        if self.area(node.prev, a, node.next) < 0.0 {
            self.area(a, b, node.next) >= 0.0 && self.area(a, node.prev, b) >= 0.0
        } else {
            self.area(a, b, node.prev) < 0.0 || self.area(a, node.next, b) < 0.0
        }
    }

    fn middle_inside(&self, a: usize, b: usize) -> bool {
        let (na, nb) = (self.n(a), self.n(b));
        let (px, py) = ((na.x + nb.x) / 2.0, (na.y + nb.y) / 2.0);
        let mut inside = false;
        let mut p = a;
        loop {
            let node = self.n(p);
            let next = self.n(node.next);
            if ((node.y > py) != (next.y > py))
                && next.y != node.y
                && (px < (next.x - node.x) * (py - node.y) / (next.y - node.y) + node.x)
            {
                inside = !inside;
            }
            p = node.next;
            if p == a {
                break;
            }
        }
        inside
    }

    /// Link `a` to `b` with a two-way bridge, duplicating both; returns the
    /// copy of `b`.
    fn split_polygon(&mut self, a: usize, b: usize) -> usize {
        let a2 = self.nodes.len();
        let b2 = a2 + 1;
        let node_a = self.nodes[a];
        let node_b = self.nodes[b];
        let (an, bp) = (node_a.next, node_b.prev);
        self.nodes.push(Node {
            steiner: false,
            ..node_a
        });
        self.nodes.push(Node {
            steiner: false,
            ..node_b
        });
        self.nodes[a].next = b;
        self.nodes[b].prev = a;
        self.nodes[a2].next = an;
        self.nodes[an].prev = a2;
        self.nodes[b2].next = a2;
        self.nodes[a2].prev = b2;
        self.nodes[bp].next = b2;
        self.nodes[b2].prev = bp;
        b2
    }
}

fn point_in_triangle(a: Point, b: Point, c: Point, p: Point) -> bool {
    (c[0] - p[0]) * (a[1] - p[1]) >= (a[0] - p[0]) * (c[1] - p[1])
        && (a[0] - p[0]) * (b[1] - p[1]) >= (b[0] - p[0]) * (a[1] - p[1])
        && (b[0] - p[0]) * (c[1] - p[1]) >= (c[0] - p[0]) * (b[1] - p[1])
}

#[cfg(test)]
mod tests {
    use super::super::geometry::{circle_ring, signed_area};
    use super::*;

    fn covered_area(data: &[Point], triangles: &[[usize; 3]]) -> f64 {
        triangles
            .iter()
            .map(|t| signed_area(&[data[t[0]], data[t[1]], data[t[2]]]))
            .sum()
    }

    #[test]
    fn square_with_round_hole_is_covered_exactly() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut hole = circle_ring([5.0, 5.0], 2.0, 0.01);
        hole.reverse();
        let triangles = triangulate(&outer, std::slice::from_ref(&hole));
        let mut data = outer.clone();
        data.extend_from_slice(&hole);
        let expected = 100.0 - signed_area(&hole).abs();
        assert!((covered_area(&data, &triangles) - expected).abs() < 1e-9);
        assert!(
            triangles
                .iter()
                .all(|t| { signed_area(&[data[t[0]], data[t[1]], data[t[2]]]) >= 0.0 })
        );
    }

    #[test]
    fn concave_outline_and_two_holes() {
        // An L shape with two square holes.
        let outer = vec![
            [0.0, 0.0],
            [30.0, 0.0],
            [30.0, 10.0],
            [10.0, 10.0],
            [10.0, 30.0],
            [0.0, 30.0],
        ];
        let holes = vec![
            vec![[2.0, 2.0], [2.0, 6.0], [6.0, 6.0], [6.0, 2.0]],
            vec![[20.0, 2.0], [20.0, 6.0], [24.0, 6.0], [24.0, 2.0]],
        ];
        let triangles = triangulate(&outer, &holes);
        let mut data = outer.clone();
        for hole in &holes {
            data.extend_from_slice(hole);
        }
        let expected = 500.0 - 32.0;
        assert!((covered_area(&data, &triangles) - expected).abs() < 1e-9);
    }
}
