//! History's commit graph: which column ("lane") each commit sits in and the lines between commits, as
//! Git graph views draw them. `layout` is pure (tested below); `cell` and `gutter` paint one row's slice, so
//! rows of any height (an open commit, a section header) keep the lines continuous.

use gpui::{canvas, div, point, px, Bounds, Div, Hsla, ParentElement as _, PathBuilder, Pixels, Styled as _, Window};

/// Lane spacing and the first lane's centre, in px. Kept small: a straight history is a 10 px spine.
pub const LANE: f32 = 9.;
const PAD: f32 = 5.;
/// Node diameter, and the ring of a commit not pulled yet.
const NODE: f32 = 5.;
const RING: f32 = 6.;
const STROKE: f32 = 1.2;
/// Lanes past this many share the last column.
const MAX_LANES: usize = 8;

/// One line in a row's slice. `y` is 0 at the row's top, 1 at the node, 2 at the row's bottom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seg { pub from: (usize, u8), pub to: (usize, u8), pub color: usize }

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub node: usize,
    pub color: usize,
    pub segs: Vec<Seg>,
    /// Lanes still running below this row, with their colours: what a gutter under it continues.
    pub below: Vec<(usize, usize)>,
}

/// Lays out commits given newest first, each child before its parents, as `(hash, parents)`.
/// Returns one row per commit and the number of lanes used.
pub fn layout<'a>(commits: impl IntoIterator<Item = (&'a str, &'a [String])>) -> (Vec<Row>, usize) {
    // Each lane: the hash it waits for, and its colour.
    let mut lanes: Vec<Option<(String, usize)>> = vec![];
    let mut next_color = 0usize;
    let mut width = 0usize;
    let mut rows = vec![];
    let free = |lanes: &mut Vec<Option<(String, usize)>>| match lanes.iter().position(Option::is_none) { Some(i) => i, None => { lanes.push(None); lanes.len() - 1 } };
    for (hash, parents) in commits {
        let mut segs = vec![];
        let waiting: Vec<usize> = lanes.iter().enumerate().filter(|(_, l)| l.as_ref().is_some_and(|(h, _)| h == hash)).map(|(i, _)| i).collect();
        let (node, color) = match waiting.first() {
            Some(&i) => (i, lanes[i].as_ref().map_or(0, |l| l.1)),
            None => { let i = free(&mut lanes); let c = next_color; next_color += 1; (i, c) }
        };
        // Lines from above: lanes waiting for this commit meet at its node; the others pass by.
        for (i, l) in lanes.iter().enumerate() {
            let Some((h, c)) = l else { continue };
            if h == hash { segs.push(Seg { from: (i, 0), to: (node, 1), color: *c }); }
            else { segs.push(Seg { from: (i, 0), to: (i, 2), color: *c }); }
        }
        for &i in &waiting { lanes[i] = None; }
        // Lines to its parents: the first stays in this lane (or joins the lane already waiting for it);
        // the others open lanes of their own unless one already waits for them.
        for (n, parent) in parents.iter().enumerate() {
            if let Some(k) = lanes.iter().position(|l| l.as_ref().is_some_and(|(h, _)| h == parent)) {
                let c = lanes[k].as_ref().map_or(0, |l| l.1);
                if n == 0 && k > node && lanes[node].is_none() {
                    // The line continues in this (lower-numbered) lane: the lane further out bends over into it.
                    lanes[node] = lanes[k].take();
                    for s in segs.iter_mut().filter(|s| s.from == (k, 0) && s.to == (k, 2)) { s.to = (node, 2); }
                    segs.push(Seg { from: (node, 1), to: (node, 2), color: c });
                    continue;
                }
                segs.push(Seg { from: (node, 1), to: (k, 2), color: if n == 0 { color } else { c } });
                continue;
            }
            let (k, c) = if n == 0 && lanes[node].is_none() { (node, color) } else { let k = free(&mut lanes); let c = next_color; next_color += 1; (k, c) };
            lanes[k] = Some((parent.clone(), c));
            segs.push(Seg { from: (node, 1), to: (k, 2), color: c });
        }
        while lanes.last().is_some_and(Option::is_none) { lanes.pop(); }
        width = width.max(lanes.len()).max(node + 1);
        let below = lanes.iter().enumerate().filter_map(|(i, l)| l.as_ref().map(|(_, c)| (i, *c))).collect();
        rows.push(Row { node, color, segs, below });
    }
    (rows, width.min(MAX_LANES))
}

/// The main line (colour 0) is a neutral grey, so a straight history reads as a spine and colour means a
/// branch: from the second lane on, blue, red, amber, green, violet, teal, pink, olive in turn.
pub fn color(i: usize, dark: bool) -> Hsla {
    if i == 0 { return gpui::hsla(0., 0., if dark { 0.40 } else { 0.72 }, 1.); }
    const HUES: [(f32, f32); 8] = [(214., 0.70), (8., 0.62), (36., 0.85), (150., 0.50), (262., 0.50), (186., 0.55), (330., 0.55), (75., 0.45)];
    let (h, s) = HUES[(i - 1) % HUES.len()];
    gpui::hsla(h / 360., s, if dark { 0.60 } else { 0.47 }, 1.)
}

pub fn width(lanes: usize) -> f32 { PAD * 2. + LANE * (lanes.max(1) - 1) as f32 }

fn x(lane: usize) -> f32 { PAD + LANE * lane.min(MAX_LANES - 1) as f32 }

/// A row's slice of the graph, as wide as `lanes` and as tall as the row; the node sits `node_y` px from the
/// top. Lines reach a pixel past the row's edges so the gap between rows doesn't break them. `hollow` draws the
/// node as a ring (commits not pulled yet).
pub fn cell(row: &Row, lanes: usize, node_y: f32, hollow: bool, dark: bool, ring_bg: Hsla) -> Div {
    let row = row.clone();
    div().relative().flex_shrink_0().w(px(width(lanes))).self_stretch().child(canvas(|_, _, _| {}, move |b, _, window, _| {
        for s in &row.segs { line(window, b, *s, node_y, dark); }
        let c = point(b.origin.x + px(x(row.node)), b.origin.y + px(node_y));
        let col = color(row.color, dark);
        if hollow {
            window.paint_quad(gpui::fill(Bounds::centered_at(c, gpui::size(px(RING), px(RING))), col).corner_radii(px(RING / 2.)));
            window.paint_quad(gpui::fill(Bounds::centered_at(c, gpui::size(px(RING - 2.4), px(RING - 2.4))), ring_bg).corner_radii(px((RING - 2.4) / 2.)));
        } else {
            window.paint_quad(gpui::fill(Bounds::centered_at(c, gpui::size(px(NODE), px(NODE))), col).corner_radii(px(NODE / 2.)));
        }
    }).absolute().top_0().left_0().size_full())
}

/// Straight lines through a row that has no commit of its own (an open commit's files, a section header).
pub fn gutter(below: &[(usize, usize)], lanes: usize, dark: bool) -> Div {
    let below = below.to_vec();
    div().relative().flex_shrink_0().w(px(width(lanes))).self_stretch().child(canvas(|_, _, _| {}, move |b, _, window, _| {
        for &(lane, c) in &below { line(window, b, Seg { from: (lane, 0), to: (lane, 2), color: c }, 0., dark); }
    }).absolute().top_0().left_0().size_full())
}

fn line(window: &mut Window, b: Bounds<Pixels>, s: Seg, node_y: f32, dark: bool) {
    let h = f32::from(b.size.height);
    let y = |v: u8| match v { 0 => -1.5, 1 => node_y, _ => h + 1.5 };
    let (x0, y0, x1, y1) = (x(s.from.0), y(s.from.1), x(s.to.0), y(s.to.1));
    let at = |px_: f32, py_: f32| point(b.origin.x + px(px_), b.origin.y + px(py_));
    let mut p = PathBuilder::stroke(px(STROKE));
    p.move_to(at(x0, y0));
    if (x0 - x1).abs() < 0.5 {
        p.line_to(at(x1, y1));
    } else if s.from.1 == 1 {
        // Leaving the node sideways: a short curve over into the other lane, then straight down.
        let bend = (y0 + 12.).min(y1);
        p.cubic_bezier_to(at(x1, bend), at(x0, (y0 + bend) / 2. + 2.), at(x1, (y0 + bend) / 2. - 2.));
        p.line_to(at(x1, y1));
    } else {
        // Arriving at the node from another lane: straight down, then a short curve in.
        let bend = (y1 - 12.).max(y0);
        p.line_to(at(x0, bend));
        p.cubic_bezier_to(at(x1, y1), at(x0, (bend + y1) / 2. + 2.), at(x1, (bend + y1) / 2. - 2.));
    }
    if let Ok(path) = p.build() { window.paint_path(path, color(s.color, dark)); }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(c: &[(&str, &[&str])]) -> (Vec<Row>, usize) {
        let owned: Vec<(String, Vec<String>)> = c.iter().map(|(h, p)| (h.to_string(), p.iter().map(|s| s.to_string()).collect())).collect();
        layout(owned.iter().map(|(h, p)| (h.as_str(), p.as_slice())))
    }

    #[::core::prelude::v1::test]
    fn straight_history_is_one_lane() {
        let (rows, w) = run(&[("c", &["b"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(w, 1);
        assert!(rows.iter().all(|r| r.node == 0));
        assert_eq!(rows[2].below, vec![]);
    }

    #[::core::prelude::v1::test]
    fn merge_opens_and_closes_a_lane() {
        // m merges f into the line; f and b both come from a.
        let (rows, w) = run(&[("m", &["b", "f"]), ("f", &["a"]), ("b", &["a"]), ("a", &[])]);
        assert_eq!(w, 2);
        assert_eq!(rows[0].node, 0);
        assert_eq!(rows[1].node, 1, "the merged branch's commit sits in its own lane");
        assert_eq!(rows[2].node, 0);
        // At b the branch's lane bends back into the main one, so a sits on the main line.
        assert!(rows[2].segs.iter().any(|s| s.from == (1, 0) && s.to == (0, 2)));
        assert_eq!(rows[2].below.len(), 1);
        assert_eq!(rows[3].node, 0);
        assert_eq!(rows[3].below, vec![]);
    }

    #[::core::prelude::v1::test]
    fn branch_tips_get_their_own_lane() {
        // Two tips (x and y) on the same parent.
        let (rows, w) = run(&[("x", &["a"]), ("y", &["a"]), ("a", &[])]);
        assert_eq!(w, 2);
        assert_eq!((rows[0].node, rows[1].node, rows[2].node), (0, 1, 0));
        assert_ne!(rows[0].color, rows[1].color);
    }
}
