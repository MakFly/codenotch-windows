//! Small filled line graph of the last few dozen samples (the System page's cards), drawn on a
//! gpui canvas: straight segments with a 1.5 px stroke over a fill fading from 40 % to 4 % of
//! the series colour. No axes, labels or hover.
//!
//! [`sparkline_framed`] lays it edge to edge at the bottom of a rounded card: hairline gridlines
//! across the whole width, and the bottom corners follow the card's radius (gpui clips children
//! to a rectangle only, so the graph keeps inside the rounded corners by itself).
//!
//! Missing samples (`None`) are gaps: the line stops and starts again, it is never drawn
//! through 0 or bridged. The newest sample sits at the right edge; a history shorter than
//! `capacity` starts part way in, so the graph scrolls left as samples arrive.
//!
//! The geometry lives in pure functions below, unit tested.

use gpui::{
    canvas, linear_color_stop, linear_gradient, point, px, Bounds, Canvas, Hsla, PathBuilder,
    Pixels, Point, Styled, Window,
};

/// Room kept above the highest point so the stroke is never clipped.
const TOP_PAD: f32 = 2.0;
/// Stroke width.
const STROKE: f32 = 1.5;

/// One line of a [`sparkline`].
#[derive(Debug, Clone, PartialEq)]
pub struct SparkSeries {
    /// Oldest first; `None` is a gap.
    pub values: Vec<Option<f32>>,
    pub color: Hsla,
    /// Fill the area under the line.
    pub fill: bool,
}

/// The top of the scale: `fixed` when given (100 for a percentage), else the highest value of
/// every series, at least `floor` (so a quiet network does not fill the graph with noise).
pub fn scale_max(series: &[SparkSeries], fixed: Option<f32>, floor: f32) -> f32 {
    if let Some(f) = fixed.filter(|f| f.is_finite() && *f > 0.0) {
        return f;
    }
    series
        .iter()
        .flat_map(|s| s.values.iter().flatten())
        .copied()
        .filter(|v| v.is_finite())
        .fold(floor.max(f32::MIN_POSITIVE), f32::max)
}

/// The runs of consecutive values as points `(x, y)` in a `width` × `height` box: the last of
/// `values` at the right edge, one step per slot of `capacity`, 0 at the bottom and `max` at
/// the top (values outside are clamped). A run of one point is kept (drawn as a dot).
pub fn runs(
    values: &[Option<f32>],
    capacity: usize,
    width: f32,
    height: f32,
    max: f32,
) -> Vec<Vec<(f32, f32)>> {
    let n = values.len().min(capacity.max(1));
    let values = &values[values.len() - n..];
    let slots = capacity.max(2) - 1;
    let offset = capacity.max(1) - n;
    let plot_h = (height - TOP_PAD).max(1.0);
    let max = if max.is_finite() && max > 0.0 {
        max
    } else {
        1.0
    };
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    for (i, v) in values.iter().enumerate() {
        match v.filter(|v| v.is_finite()) {
            Some(v) => {
                let x = width * (offset + i) as f32 / slots as f32;
                let y = TOP_PAD + plot_h * (1.0 - (v / max).clamp(0.0, 1.0));
                current.push((x, y));
            }
            None => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// Where a sparkline sits: gridlines and the radius of the card corners it fills.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SparkFrame {
    /// Colour of the hairline gridlines; `None` draws none.
    pub grid: Option<Hsla>,
    /// Gridlines evenly spread over the scale (2: at a third and two thirds of `max`).
    pub grid_lines: usize,
    /// Radius of the bottom corners (the card's inner radius); 0 for square corners.
    pub bottom_radius: f32,
    /// Colour of the dashed line on the baseline over the part not measured yet (from the left
    /// edge to the first sample), so a young graph still spans the card; `None` draws none.
    /// No fill and no join to the first value: it reads as "no data yet", not as 0.
    pub lead_in: Option<Hsla>,
}

/// The graph element: fills its parent's width, `height` px tall. `capacity` is the number of
/// samples the width stands for; `max` the top of the scale (see [`scale_max`]).
pub fn sparkline(series: Vec<SparkSeries>, capacity: usize, max: f32, height: f32) -> Canvas<()> {
    sparkline_framed(series, capacity, max, height, SparkFrame::default())
}

/// [`sparkline`] with gridlines and rounded bottom corners (see [`SparkFrame`]).
pub fn sparkline_framed(
    series: Vec<SparkSeries>,
    capacity: usize,
    max: f32,
    height: f32,
    frame: SparkFrame,
) -> Canvas<()> {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| paint(bounds, &series, capacity, max, frame, window),
    )
    .w_full()
    .h(px(height))
    .flex_none()
}

/// The lowest point the graph may reach at `x` in a `width` × `height` box whose bottom corners
/// are rounded with `radius`: `height` between the corners, on the arc inside them.
pub fn floor_at(x: f32, width: f32, height: f32, radius: f32) -> f32 {
    let r = radius.min(width / 2.0).min(height).max(0.0);
    if r <= 0.0 {
        return height;
    }
    let dx = if x < r {
        r - x.max(0.0)
    } else if x > width - r {
        x.min(width) - (width - r)
    } else {
        return height;
    };
    height - r + (r * r - dx * dx).max(0.0).sqrt()
}

/// The bottom edge from `x_to` back to `x_from` (`x_from <= x_to`), following the rounded
/// corners one pixel at a time inside them.
pub fn bottom_edge(
    x_from: f32,
    x_to: f32,
    width: f32,
    height: f32,
    radius: f32,
) -> Vec<(f32, f32)> {
    let mut xs = vec![x_to, x_from];
    let r = radius.min(width / 2.0).max(0.0);
    if r > 0.0 {
        // Where each corner meets the straight part, then every pixel inside the corners.
        for edge in [r, width - r] {
            if edge > x_from && edge < x_to {
                xs.push(edge);
            }
        }
        let mut x = x_from.floor() + 1.0;
        while x < x_to {
            if x < r || x > width - r {
                xs.push(x);
            }
            x += 1.0;
        }
    }
    xs.sort_by(|a, b| b.total_cmp(a));
    xs.dedup();
    xs.into_iter()
        .map(|x| (x, floor_at(x, width, height, radius)))
        .collect()
}

/// Where the not-yet-measured part ends: the x of the earliest first value over `series` (the
/// newest sample at the right edge, as [`runs`] places it), `width` when nothing was measured
/// yet, `None` when the history already reaches the left edge.
pub fn lead_in_end(series: &[SparkSeries], capacity: usize, width: f32) -> Option<f32> {
    let slots = capacity.max(2) - 1;
    let first_x = |values: &[Option<f32>]| {
        let n = values.len().min(capacity.max(1));
        let values = &values[values.len() - n..];
        let offset = capacity.max(1) - n;
        values
            .iter()
            .position(|v| v.is_some_and(f32::is_finite))
            .map(|i| width * (offset + i) as f32 / slots as f32)
    };
    let end = series
        .iter()
        .filter_map(|s| first_x(&s.values))
        .fold(width, f32::min);
    (end > 0.0).then_some(end)
}

/// How far in from each side a horizontal hairline at `y` starts so it stays inside the
/// rounded bottom corners.
fn corner_inset(y: f32, width: f32, height: f32, radius: f32) -> f32 {
    if radius <= 0.0 || y + 1.0 <= height - radius {
        return 0.0;
    }
    let mut x = 0.0;
    while x < width / 2.0 && floor_at(x, width, height, radius) < y + 1.0 {
        x += 1.0;
    }
    x
}

/// Dash and space along the lead-in line, and the space kept before the first value.
const DASH_ON: f32 = 4.0;
const DASH_OFF: f32 = 4.0;
const LEAD_IN_GAP: f32 = 4.0;

/// The y of each gridline in a `height` box: `lines` evenly over the scale, top to bottom.
pub fn grid_ys(height: f32, lines: usize) -> Vec<f32> {
    let plot_h = (height - TOP_PAD).max(1.0);
    (1..=lines)
        .rev()
        .map(|k| (TOP_PAD + plot_h * (1.0 - k as f32 / (lines + 1) as f32)).round())
        .collect()
}

fn pt(origin: Point<Pixels>, x: f32, y: f32) -> Point<Pixels> {
    point(origin.x + px(x), origin.y + px(y))
}

fn paint(
    bounds: Bounds<Pixels>,
    series: &[SparkSeries],
    capacity: usize,
    max: f32,
    frame: SparkFrame,
    window: &mut Window,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    let o = bounds.origin;
    let r = frame.bottom_radius;
    if let Some(color) = frame.grid {
        for y in grid_ys(h, frame.grid_lines) {
            // A line low enough to cross a corner stops at its arc.
            let inset = corner_inset(y, w, h, r);
            window.paint_quad(gpui::fill(
                Bounds::new(
                    pt(o, inset, y),
                    gpui::size(px((w - 2.0 * inset).max(0.0)), px(1.)),
                ),
                color,
            ));
        }
    }
    if let (Some(color), Some(end)) = (frame.lead_in, lead_in_end(series, capacity, w)) {
        // On the baseline, dashed, stopping short of the first value.
        let y = h - 1.0;
        let measured = series
            .iter()
            .any(|s| s.values.iter().any(|v| v.is_some_and(f32::is_finite)));
        let end = if measured { end - LEAD_IN_GAP } else { w };
        let mut x = corner_inset(y, w, h, r);
        let stop = end.min(w - corner_inset(y, w, h, r));
        while x < stop {
            let len = DASH_ON.min(stop - x);
            window.paint_quad(gpui::fill(
                Bounds::new(pt(o, x, y), gpui::size(px(len), px(1.))),
                color,
            ));
            x += DASH_ON + DASH_OFF;
        }
    }
    for s in series {
        for mut run in runs(&s.values, capacity, w, h, max) {
            if r > 0.0 {
                for p in &mut run {
                    p.1 = p.1.min(floor_at(p.0, w, h, r));
                }
            }
            if run.len() == 1 {
                let (x, y) = run[0];
                window.paint_quad(
                    gpui::fill(
                        Bounds::new(pt(o, x - 1.5, y - 1.5), gpui::size(px(3.), px(3.))),
                        s.color,
                    )
                    .corner_radii(px(1.5)),
                );
                continue;
            }
            if s.fill {
                let mut b = PathBuilder::fill();
                let (first, last) = (run[0].0, run[run.len() - 1].0);
                b.move_to(pt(o, first, floor_at(first, w, h, r)));
                for &(x, y) in &run {
                    b.line_to(pt(o, x, y));
                }
                for (x, y) in bottom_edge(first, last, w, h, r) {
                    b.line_to(pt(o, x, y));
                }
                b.close();
                if let Ok(path) = b.build() {
                    window.paint_path(
                        path,
                        linear_gradient(
                            180.0,
                            linear_color_stop(s.color.opacity(0.40), 0.0),
                            linear_color_stop(s.color.opacity(0.04), 1.0),
                        ),
                    );
                }
            }
            let mut b = PathBuilder::stroke(px(STROKE));
            b.move_to(pt(o, run[0].0, run[0].1));
            for &(x, y) in &run[1..] {
                b.line_to(pt(o, x, y));
            }
            if let Ok(path) = b.build() {
                window.paint_path(path, s.color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gaps_split_the_line_and_are_never_zero() {
        let v = [
            Some(10.0),
            Some(20.0),
            None,
            Some(30.0),
            None,
            None,
            Some(40.0),
        ];
        let r = runs(&v, 7, 60.0, 102.0, 100.0);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].len(), 2);
        assert_eq!(r[1].len(), 1);
        assert_eq!(r[2].len(), 1);
        // x: one slot every 10 px, newest at the right edge.
        assert_eq!(r[0][0].0, 0.0);
        assert_eq!(r[1][0].0, 30.0);
        assert_eq!(r[2][0].0, 60.0);
        // y: 0 at the bottom, max at the top (after the top pad).
        assert!((r[0][0].1 - (TOP_PAD + 100.0 * 0.9)).abs() < 1e-4);
        assert!((r[2][0].1 - (TOP_PAD + 100.0 * 0.6)).abs() < 1e-4);
        // Nothing at all: no run.
        assert!(runs(&[None, None], 60, 100.0, 40.0, 100.0).is_empty());
        assert!(runs(&[], 60, 100.0, 40.0, 100.0).is_empty());
    }

    #[test]
    fn short_history_starts_part_way_and_long_history_keeps_the_newest() {
        let r = runs(&[Some(1.0), Some(2.0)], 5, 40.0, 10.0, 2.0);
        assert_eq!(r[0][0].0, 30.0);
        assert_eq!(r[0][1].0, 40.0);
        let many: Vec<Option<f32>> = (0..10).map(|i| Some(i as f32)).collect();
        let r = runs(&many, 4, 30.0, 10.0, 9.0);
        assert_eq!(r[0].len(), 4);
        assert_eq!(r[0][0].0, 0.0);
        // The newest (9) is at the top.
        assert!((r[0][3].1 - TOP_PAD).abs() < 1e-4);
    }

    #[test]
    fn values_are_clamped_and_bad_scales_do_not_panic() {
        let r = runs(
            &[Some(-5.0), Some(500.0), Some(f32::NAN)],
            3,
            20.0,
            12.0,
            100.0,
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].len(), 2, "NaN is a gap");
        assert!((r[0][0].1 - 12.0).abs() < 1e-4);
        assert!((r[0][1].1 - TOP_PAD).abs() < 1e-4);
        assert_eq!(runs(&[Some(1.0)], 0, 10.0, 10.0, 0.0).len(), 1);
    }

    #[test]
    fn rounded_corners_lift_the_floor_only_inside_them() {
        let (w, h, r) = (200.0, 56.0, 11.0);
        assert_eq!(floor_at(100.0, w, h, r), h);
        assert_eq!(floor_at(r, w, h, r), h);
        assert_eq!(floor_at(w - r, w, h, r), h);
        // At the very edge, the arc is a radius above the bottom.
        assert!((floor_at(0.0, w, h, r) - (h - r)).abs() < 1e-4);
        assert!((floor_at(w, w, h, r) - (h - r)).abs() < 1e-4);
        // Symmetric, and rising toward the edge.
        assert!((floor_at(3.0, w, h, r) - floor_at(w - 3.0, w, h, r)).abs() < 1e-4);
        assert!(floor_at(2.0, w, h, r) < floor_at(6.0, w, h, r));
        // Square corners: the bottom everywhere.
        assert_eq!(floor_at(0.0, w, h, 0.0), h);
        // The edge back from right to left: through both corners, every point on the floor.
        let edge = bottom_edge(0.0, w, w, h, r);
        assert_eq!(edge.first().unwrap().0, w);
        assert_eq!(edge.last().unwrap().0, 0.0);
        assert!(edge.windows(2).all(|p| p[0].0 > p[1].0), "right to left");
        assert!(edge
            .iter()
            .all(|&(x, y)| (y - floor_at(x, w, h, r)).abs() < 1e-4));
        assert!(
            edge.len() < 40,
            "the straight part is one segment: {}",
            edge.len()
        );
        // A run in the middle needs no corner point.
        assert_eq!(bottom_edge(50.0, 120.0, w, h, r).len(), 2);
        assert_eq!(bottom_edge(0.0, w, w, h, 0.0).len(), 2);
    }

    #[test]
    fn lead_in_runs_from_the_left_edge_to_the_first_value() {
        let s = |values: Vec<Option<f32>>| SparkSeries {
            values,
            color: gpui::black(),
            fill: true,
        };
        // Nothing measured yet: across the whole width.
        assert_eq!(lead_in_end(&[s(vec![])], 61, 120.0), Some(120.0));
        assert_eq!(lead_in_end(&[s(vec![None, None])], 61, 120.0), Some(120.0));
        // Two samples out of 61 slots: the first sits two slots from the right.
        assert_eq!(
            lead_in_end(&[s(vec![Some(1.0), Some(2.0)])], 61, 120.0),
            Some(118.0)
        );
        // A pending first sample counts as not measured.
        assert_eq!(
            lead_in_end(&[s(vec![None, Some(2.0)])], 61, 120.0),
            Some(120.0)
        );
        // The earliest first value of the two series of one card.
        let two = [
            s(vec![None, Some(1.0), Some(1.0)]),
            s(vec![Some(1.0), Some(1.0), Some(1.0)]),
        ];
        assert_eq!(lead_in_end(&two, 61, 120.0), Some(116.0));
        // A full history: no lead-in; a gap in the middle stays a gap.
        let full: Vec<Option<f32>> = (0..61).map(|i| (i != 30).then_some(1.0)).collect();
        assert_eq!(lead_in_end(&[s(full)], 61, 120.0), None);
    }

    #[test]
    fn gridlines_split_the_scale_evenly() {
        // 56 px: plot of 54 under the 2 px pad; a third and two thirds of the scale.
        assert_eq!(grid_ys(56.0, 2), vec![20.0, 38.0]);
        assert_eq!(grid_ys(56.0, 1), vec![29.0]);
        assert!(grid_ys(56.0, 0).is_empty());
    }

    #[test]
    fn scale_is_fixed_or_follows_the_data_above_a_floor() {
        let s = |values: Vec<Option<f32>>| SparkSeries {
            values,
            color: gpui::black(),
            fill: true,
        };
        let a = [s(vec![Some(5.0), None, Some(80.0)]), s(vec![Some(120.0)])];
        assert_eq!(scale_max(&a, Some(100.0), 0.0), 100.0);
        assert_eq!(scale_max(&a, None, 10.0), 120.0);
        assert_eq!(scale_max(&[s(vec![Some(3.0)])], None, 1024.0), 1024.0);
        assert!(scale_max(&[s(vec![None])], None, 0.0) > 0.0);
    }
}
