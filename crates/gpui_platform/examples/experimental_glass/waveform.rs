//! A shared test pattern for the glass examples. The grid and curves are all
//! painted by GPUI, so the lens can refract them even in a transparent window.
use gpui::{
    App, Bounds, Instant, Path, PathBuilder, Pixels, Point, Rgba, Window, fill, point, px, rgb,
    size,
};
use std::f32::consts::TAU;

const PERIOD: f32 = 256.;

pub(super) struct Playback {
    phase: f32,
    playing_since: Option<Instant>,
}

impl Playback {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            phase: 0.,
            playing_since: (!cx.reduce_motion()).then(|| cx.background_executor().now()),
        }
    }

    pub(super) fn is_playing(&self) -> bool {
        self.playing_since.is_some()
    }

    fn phase_at(&self, now: Instant) -> f32 {
        match self.playing_since {
            Some(start) => (self.phase + (now - start).as_secs_f32() * 48.) % PERIOD,
            None => self.phase,
        }
    }

    pub(super) fn toggle(&mut self, cx: &App) {
        let now = cx.background_executor().now();
        self.phase = self.phase_at(now);
        self.playing_since = self.playing_since.is_none().then_some(now);
    }

    pub(super) fn phase(&self, window: &Window, cx: &App) -> f32 {
        if self.is_playing() {
            window.request_animation_frame();
        }
        self.phase_at(cx.background_executor().now())
    }
}

pub(super) fn plot(
    bounds: Bounds<Pixels>,
    phase: f32,
    gain: f32,
    grid: [Rgba; 2],
    window: &mut Window,
) {
    let [horizontal, vertical] = grid;
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    for i in 0..=(height / 32.) as usize {
        let y = bounds.top() + px(i as f32 * 32.);
        window.paint_quad(fill(
            Bounds::new(point(bounds.left(), y), size(bounds.size.width, px(1.))),
            horizontal,
        ));
    }
    for i in 0..=(width / 32.) as usize {
        let x = bounds.left() + px(i as f32 * 32.) + px(phase.rem_euclid(32.));
        window.paint_quad(fill(
            Bounds::new(point(x, bounds.top()), size(px(1.), bounds.size.height)),
            vertical,
        ));
    }
    for (offset, amplitude, color) in [(1.4, 0.18, 0xff996a), (0., 0.28, 0x5be4ff)] {
        let path = wave(bounds, phase, offset, height * amplitude * gain);
        window.paint_path(path, rgb(color));
    }
}

// Build the 2.5 px stroke directly as a single filled contour. GPUI bins
// quadratic edges, so this skips stroking thousands of short line segments.
fn wave(bounds: Bounds<Pixels>, phase: f32, offset: f32, amplitude: f32) -> Path {
    // Keep the edges within 0.1 px even at the peaks at 1440 px and 1.5× gain.
    const SEGMENTS: usize = 48;
    const STEP: f32 = PERIOD / SEGMENTS as f32;

    // Sample both sides along the unit normal at endpoints and midpoints.
    // Leave out the linear x term so we can reuse one period without seams.
    let center = bounds.center().y;
    let mut edges: [[Point<Pixels>; 2]; 2 * SEGMENTS] = std::array::from_fn(|i| {
        let angle = (i as f32 * STEP * 0.5 - phase) * TAU / PERIOD + offset;
        let (sin, cos) = angle.sin_cos();
        let slope = amplitude * TAU / PERIOD * cos;
        let normal = point(px(-slope), px(1.)) * (1.25 / (1. + slope * slope).sqrt());
        let p = point(bounds.left(), center + px(amplitude * sin));
        [p - normal, p + normal]
    });
    // Solve B(1/2) = (from + 2 * control + to) / 4 for each control.
    for i in (1..edges.len()).step_by(2) {
        for side in 0..2 {
            let endpoints = edges[i - 1][side] + edges[(i + 1) % edges.len()][side];
            edges[i][side] = edges[i][side] * 2. - endpoints * 0.5;
        }
    }
    let at = |i: usize, side: usize| {
        let mut p = edges[i % edges.len()][side];
        p.x += px(i as f32 * STEP * 0.5);
        p
    };

    // Trace one edge past the right clip, then the other back to the start.
    let end = 2 * ((f32::from(bounds.size.width) + 2.) / STEP).ceil() as usize;
    let mut path = PathBuilder::fill();
    path.move_to(at(0, 0));
    for i in (1..end).step_by(2) {
        path.curve_to(at(i + 1, 0), at(i, 0));
    }
    path.line_to(at(end, 1));
    for i in (1..end).rev().step_by(2) {
        path.curve_to(at(i - 1, 1), at(i, 1));
    }
    path.close();
    path.build().expect("plot stroke")
}

// The Criterion target includes this module too, without a Rust test harness.
#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use gpui::{ContentMask, PaintedPath};

    #[test]
    fn outline_tracks_both_sides_of_the_sine() {
        const WIDTH: usize = 3 * 256;
        for (height, phase, offset, amplitude, scale) in [
            (584., 0., 1.4, 584. * 0.18 * 0.25, 1.),
            (1440., 37.25, 1.4, 1440. * 0.18, 1.25),
            (1440., 255.875, 0., 1440. * 0.28 * 1.5, 1.5),
        ] {
            let bounds = Bounds::new(Point::default(), size(px(WIDTH as f32), px(height)));
            let path = wave(bounds, phase, offset, amplitude);
            let painted = PaintedPath::new(path, scale, ContentMask { bounds }, rgb(0).into());
            let mut curves = Vec::new();
            painted.append_to(&mut vec![], &mut curves, &mut vec![]);

            // Sample the actual binned edges, including both period boundaries.
            let angle = |x: f32| (x - phase) * TAU / 256. + offset;
            let mut seen = [[false; 2]; WIDTH / 8];
            for curve in curves {
                for t in [0., 0.2, 0.5, 0.8, 1.] {
                    let p = (curve.p0 + (curve.b + curve.a * t) * t) / scale;
                    if !(2.0..WIDTH as f32).contains(&p.x) {
                        continue; // butt caps
                    }
                    // Project the edge onto the sine by iteratively stepping
                    // along its tangent. Measuring vertically would amplify
                    // errors by up to 15x on the steepest sections.
                    let mut x = p.x;
                    for _ in 0..6 {
                        let (sin, cos) = angle(x).sin_cos();
                        let slope = amplitude * cos * TAU / 256.;
                        let dy = p.y - (height * 0.5 + amplitude * sin);
                        x += (p.x - x + slope * dy) / (1. + slope * slope);
                    }
                    let dy = p.y - (height * 0.5 + amplitude * angle(x).sin());
                    let radius = (p.x - x).hypot(dy);
                    assert!((radius - 1.25).abs() < 0.1, "distance {radius} at {p:?}");
                    seen[p.x as usize / 8][usize::from(dy > 0.)] = true;
                }
            }
            assert!(seen.iter().all(|sides| *sides == [true, true]));
        }
    }

    #[test]
    fn fullscreen_waveforms_limit_uploaded_curves() {
        // The 3440 px playground minus the sidebar. The previous 2 px
        // polyline needed over 11,000 curve entries after tile binning.
        let bounds = Bounds::new(Point::default(), size(px(3146.), px(1440.)));
        let mut curves = Vec::new();
        let mut tiles = Vec::new();
        for (offset, amplitude) in [(1.4, 0.18), (0., 0.28)] {
            let path = wave(bounds, 37.25, offset, 1440. * amplitude);
            let painted = PaintedPath::new(path, 1., ContentMask { bounds }, rgb(0).into());
            painted.append_to(&mut vec![], &mut curves, &mut tiles);
        }
        assert!(
            (1..7000).contains(&curves.len()),
            "{} listed curves in {} tiles",
            curves.len(),
            tiles.len()
        );
    }
}
