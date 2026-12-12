use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, Ordering};

use egui::epaint::{CubicBezierShape, Mesh, PathShape, PathStroke};
use egui::{Color32, Context, Id, Painter, Pos2, Rect, Shape, Stroke, Vec2};

use crate::ui::theme;

static REDUCED_MOTION: AtomicBool = AtomicBool::new(false);

pub fn reduced_motion() -> bool {
    REDUCED_MOTION.load(Ordering::Relaxed)
}

pub fn set_reduced_motion(on: bool) {
    REDUCED_MOTION.store(on, Ordering::Relaxed);
}

/// `LFACTORY_REDUCED_MOTION=1`, or OS reduce-motion setting (macOS / GNOME).
pub fn system_prefers_reduced_motion() -> bool {
    if let Ok(v) = std::env::var("LFACTORY_REDUCED_MOTION") {
        return v == "1" || v.eq_ignore_ascii_case("true");
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("defaults")
            .args(["read", "com.apple.universalaccess", "reduceMotion"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new("gsettings")
            .args(["get", "org.gnome.desktop.interface", "enable-animations"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "false")
            .unwrap_or(false)
    }
}

#[derive(Clone, Copy)]
struct Tween {
    from: f32,
    to: f32,
    start: f64,
}

pub fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Animated value: starts from 0 the first time `id` is seen, then glides to every new target.
pub fn tween(ctx: &Context, id: Id, target: f32, seconds: f32) -> f32 {
    if reduced_motion() {
        return target;
    }
    let now = ctx.input(|i| i.time);
    let state = ctx.data_mut(|d| {
        let entry = d.get_temp_mut_or_insert_with(id, || Tween {
            from: 0.0,
            to: target,
            start: now,
        });
        if (entry.to - target).abs() > f32::EPSILON {
            let current = tween_value(entry, now, seconds);
            *entry = Tween {
                from: current,
                to: target,
                start: now,
            };
        }
        *entry
    });
    let value = tween_value(&state, now, seconds);
    if (now - state.start) < seconds as f64 {
        ctx.request_repaint();
    }
    value
}

fn tween_value(t: &Tween, now: f64, seconds: f32) -> f32 {
    let p = ((now - t.start) as f32 / seconds.max(0.001)).clamp(0.0, 1.0);
    t.from + (t.to - t.from) * ease_out_cubic(p)
}

/// 0..1 progress for "draw in" effects, restarted whenever `id` changes.
pub fn reveal(ctx: &Context, id: Id, seconds: f32) -> f32 {
    tween(ctx, id, 1.0, seconds)
}

/// Smooth 0..1 oscillation, keeps the frame loop alive while used.
pub fn pulse(ctx: &Context, period: f32) -> f32 {
    if reduced_motion() {
        return 0.0;
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(33));
    let t = ctx.input(|i| i.time) as f32;
    0.5 - 0.5 * (t * TAU / period).cos()
}

/// Clock for looping effects; frozen at 0 under reduced motion.
pub fn time(ctx: &Context) -> f32 {
    if reduced_motion() {
        return 0.0;
    }
    ctx.input(|i| i.time) as f32
}

/// Status dot with an expanding halo when the status is live.
pub fn status_dot(ctx: &Context, painter: &Painter, center: Pos2, color: Color32, live: bool) {
    if live {
        let p = pulse(ctx, 1.6);
        painter.circle_filled(
            center,
            3.5 + 5.0 * p,
            theme::alpha(color, (70.0 * (1.0 - p)) as u8),
        );
    }
    painter.circle_filled(center, 3.5, color);
}

/// Area chart with gradient fill. `values` are 0..1; `progress` draws the line in from the left.
pub fn area_chart(
    painter: &Painter,
    rect: Rect,
    values: &[f32],
    color: Color32,
    progress: f32,
    marker: Option<usize>,
) {
    if values.is_empty() {
        return;
    }
    let pts = chart_points(rect, values);
    let visible = clip_polyline(&pts, progress);
    if visible.len() < 2 {
        if let Some(p) = visible.first() {
            painter.circle_filled(*p, 3.0, color);
        }
        return;
    }

    let mut mesh = Mesh::default();
    let top = theme::alpha(color, 70);
    let bottom = theme::alpha(color, 0);
    for p in &visible {
        mesh.colored_vertex(*p, top);
        mesh.colored_vertex(Pos2::new(p.x, rect.bottom()), bottom);
    }
    for i in 0..(visible.len() as u32 - 1) {
        let a = i * 2;
        mesh.add_triangle(a, a + 1, a + 2);
        mesh.add_triangle(a + 1, a + 3, a + 2);
    }
    painter.add(Shape::mesh(mesh));
    painter.add(PathShape::line(
        visible.clone(),
        Stroke::new(1.8_f32, color),
    ));

    if let Some(i) = marker {
        if i < pts.len() && progress >= 0.999 {
            let p = pts[i];
            painter.line_segment(
                [Pos2::new(p.x, rect.top()), Pos2::new(p.x, rect.bottom())],
                Stroke::new(1.0_f32, theme::alpha(theme::text_primary(), 70)),
            );
            painter.circle_filled(p, 4.5, theme::bg_card());
            painter.circle_stroke(p, 4.5, Stroke::new(2.0_f32, theme::text_primary()));
        }
    } else if let Some(last) = visible.last() {
        painter.circle_filled(*last, 3.0, color);
    }
}

fn chart_points(rect: Rect, values: &[f32]) -> Vec<Pos2> {
    let n = values.len();
    let pad = 6.0;
    values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = if n == 1 {
                rect.center().x
            } else {
                rect.left() + rect.width() * i as f32 / (n - 1) as f32
            };
            let y = rect.bottom() - pad - (rect.height() - 2.0 * pad) * v.clamp(0.0, 1.0);
            Pos2::new(x, y)
        })
        .collect()
}

fn clip_polyline(pts: &[Pos2], progress: f32) -> Vec<Pos2> {
    if pts.len() < 2 || progress >= 1.0 {
        return pts.to_vec();
    }
    let x_end = pts[0].x + (pts[pts.len() - 1].x - pts[0].x) * progress.max(0.0);
    let mut out = vec![pts[0]];
    for w in pts.windows(2) {
        if w[1].x < x_end {
            out.push(w[1]);
            continue;
        }
        let t = (x_end - w[0].x) / (w[1].x - w[0].x).max(0.001);
        out.push(w[0] + (w[1] - w[0]) * t);
        break;
    }
    out
}

/// Ring gauge, sweeping clockwise from 12 o'clock.
pub fn ring(painter: &Painter, center: Pos2, radius: f32, width: f32, ratio: f32, color: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(width, theme::bg_elevated()));
    let ratio = ratio.clamp(0.0, 1.0);
    if ratio <= 0.0 {
        return;
    }
    let steps = (64.0 * ratio).ceil().max(2.0) as usize;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let a = -TAU / 4.0 + TAU * ratio * i as f32 / steps as f32;
            center + Vec2::angled(a) * radius
        })
        .collect();
    painter.add(PathShape::line(pts, Stroke::new(width, color)));
}

/// Horizontal progress bar with rounded ends.
pub fn bar(painter: &Painter, rect: Rect, ratio: f32, color: Color32) {
    let r = (rect.height() / 2.0) as u8;
    painter.rect_filled(rect, r, theme::bg_elevated());
    let mut fill = rect;
    fill.set_width(rect.width() * ratio.clamp(0.0, 1.0));
    if fill.width() > 1.0 {
        painter.rect_filled(fill, r, color);
    }
}

/// Cubic edge between two points; `flow` animates dashes and particles towards `to`.
pub fn edge(painter: &Painter, points: [Pos2; 4], color: Color32, width: f32, flow: Option<f32>) {
    let curve =
        CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, PathStroke::NONE);
    let poly = curve.flatten(Some(0.5));
    let Some(t) = flow else {
        painter.add(PathShape::line(poly.clone(), Stroke::new(width, color)));
        arrow_head(painter, &poly, color);
        return;
    };

    painter.add(PathShape::line(
        poly.clone(),
        Stroke::new(width, theme::alpha(color, 60)),
    ));
    let dash = 8.0;
    let gap = 7.0;
    let offset = (t * 40.0) % (dash + gap);
    let mut walked = 0.0f32;
    for w in poly.windows(2) {
        let len = (w[1] - w[0]).length();
        let mut s = 0.0;
        while s < len {
            let step = (len - s).min(1.5);
            let phase = (walked + s - offset).rem_euclid(dash + gap);
            if phase < dash {
                let a = w[0] + (w[1] - w[0]) * (s / len);
                let b = w[0] + (w[1] - w[0]) * ((s + step) / len);
                painter.line_segment([a, b], Stroke::new(width, color));
            }
            s += step;
        }
        walked += len;
    }
    for k in 0..if reduced_motion() { 0 } else { 3 } {
        let u = ((t * 0.45) + k as f32 / 3.0).fract();
        let p = curve.sample(u);
        painter.circle_filled(p, 6.0, theme::alpha(color, 40));
        painter.circle_filled(p, 2.6, theme::text_primary());
    }
    arrow_head(painter, &poly, color);
}

fn arrow_head(painter: &Painter, poly: &[Pos2], color: Color32) {
    if poly.len() < 2 {
        return;
    }
    let tip = poly[poly.len() - 1];
    let dir = (tip - poly[poly.len() - 2]).normalized();
    let normal = dir.rot90();
    let base = tip - dir * 7.0;
    painter.add(Shape::convex_polygon(
        vec![tip, base + normal * 4.0, base - normal * 4.0],
        color,
        Stroke::NONE,
    ));
}

/// Soft halo behind a rounded rect, intensity 0..1. Paint before the rect itself.
pub fn glow(painter: &Painter, rect: Rect, radius: u8, color: Color32, intensity: f32) {
    let layers = 7;
    for i in (1..=layers).rev() {
        let spread = i as f32 * 2.2;
        let a = (intensity * 22.0 * (1.0 - i as f32 / (layers as f32 + 1.0))) as u8;
        painter.rect_filled(
            rect.expand(spread),
            radius.saturating_add(spread as u8),
            theme::alpha(color, a),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_is_bounded() {
        assert_eq!(ease_out_cubic(0.0), 0.0);
        assert_eq!(ease_out_cubic(1.0), 1.0);
        assert!(ease_out_cubic(0.5) > 0.5);
    }

    #[test]
    fn clip_polyline_stops_at_progress() {
        let pts = vec![
            Pos2::new(0.0, 0.0),
            Pos2::new(10.0, 0.0),
            Pos2::new(20.0, 10.0),
        ];
        let half = clip_polyline(&pts, 0.5);
        assert_eq!(half.len(), 2);
        assert_eq!(half[1], Pos2::new(10.0, 0.0));
        assert_eq!(clip_polyline(&pts, 1.0).len(), 3);
    }
}
