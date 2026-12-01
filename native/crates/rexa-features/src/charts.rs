//! Port of the recharts visuals used by `components/studio/dashboard-view.tsx`
//! and `components/studio/notes/note-widget.tsx` (BarChart, AreaChart,
//! ComposedChart, PieChart + `components/ui/chart.tsx`'s ChartContainer /
//! ChartTooltipContent). GPUI has no SVG chart layer, so marks, ticks, grid
//! lines, pattern fills and tooltips are painted directly on a canvas using
//! recharts' own layout rules (margins, 30px x-axis, tickMargin, band/point
//! scales, nice y-domains, `preserveEnd` tick thinning, d3 curves).

use gpui::{
    canvas, fill, point, prelude::*, px, quad, size, App, BorderStyle, Bounds, Hsla, MouseMoveEvent, PathBuilder,
    Pixels, Point, SharedString, TextAlign, TextRun, Window,
};
use rexa_ui::with_alpha;
use std::{cell::Cell, rc::Rc};

pub type Hover = Rc<Cell<Option<usize>>>;

#[derive(Clone)]
pub struct Series {
    pub label: String,
    pub color: Hsla,
    pub values: Vec<f64>,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Pattern {
    Solid,
    /// p-chart-3: 8×8 diagonal stripes (fill 10%, 1.5px @60%, 1px @30%).
    Stripe,
    /// p-chart-4: 5×5 dots r=1.4 @60% over a 10% wash.
    Dots,
    /// p-chart-15: 5×5 dots r=1 @50% over an 8% wash.
    StepDots,
    /// p-chart-18: 8×8 crosshatch @40% / @20%.
    Cross,
    /// p-chart-17: 6×6 hatch @15% over a 4% wash.
    Hatch,
    /// linearGradient top→bottom with these opacities.
    Gradient(f32, f32),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Curve {
    Linear,
    Natural,
    Monotone,
    StepAfter,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Marks {
    /// Vertical bars; `stacked` stacks series, otherwise grouped.
    Bars { pattern: Pattern, radius: f32, stroke: bool, stacked: bool, top_radius_only: bool, gap_pct: f32, bar_size: Option<f32> },
    /// layout="vertical" bars (p-chart-12): category y axis.
    HBars { radius: f32 },
    Area { curve: Curve, pattern: Pattern, fill_opacity: f32, stroke_w: f32, dashed: bool, stacked: bool },
    /// ComposedChart (p-chart-17): hatch-filled area with no stroke + 2.5px line.
    Composed { curve: Curve },
}

#[derive(Clone, Copy, PartialEq)]
pub enum Ticks {
    Hidden,
    All,
    PreserveEnd,
    PreserveStartEnd(f32),
}

#[derive(Clone, Copy, PartialEq)]
pub enum TipStyle {
    /// shadcn ChartTooltipContent (indicator="dot").
    Chart,
    /// recharts default content with `DEFAULT_TOOLTIP_CONTENT_STYLE`.
    Dark,
    /// recharts default content, untouched (white).
    Plain,
    None,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Domain {
    /// recharts default `[0, 'auto']` with nice ticks.
    ZeroNice,
    /// `['dataMin', 'dataMax']`.
    MinMax,
    /// Explicit.
    Fixed(f64, f64),
}

#[derive(Clone, Copy, PartialEq)]
pub enum CursorKind {
    None,
    Band(Hsla),
    Line(Hsla),
}

#[derive(Clone)]
pub struct Cartesian {
    pub labels: Vec<String>,
    pub series: Vec<Series>,
    pub marks: Marks,
    /// top, right, bottom, left
    pub margin: [f32; 4],
    pub grid: Option<(Hsla, bool)>,
    pub ticks: Ticks,
    pub tick_size: f32,
    pub tick_color: Hsla,
    pub tick_format: bool,
    /// Visible y axis width (stacked bars / notes' charts).
    pub y_axis: Option<f32>,
    pub band: bool,
    pub domain: Domain,
    pub tooltip: TipStyle,
    pub cursor: CursorKind,
    pub tip_title: Option<String>,
    pub tokens: TipTokens,
    /// recharts `<Cell fill>` per category (first series only).
    pub bar_colors: Option<Vec<Hsla>>,
    /// Visible numeric axis for horizontal bars (notes' p-chart-12).
    pub category_width: f32,
}

#[derive(Clone, Copy)]
pub struct TipTokens {
    pub background: Hsla,
    pub border: Hsla,
    pub foreground: Hsla,
    pub muted: Hsla,
}

impl Cartesian {
    pub fn new(labels: Vec<String>, series: Vec<Series>, marks: Marks, tokens: TipTokens, tick_color: Hsla) -> Self {
        Self {
            labels,
            series,
            marks,
            margin: [10., 6., 8., 4.],
            grid: None,
            ticks: Ticks::PreserveEnd,
            tick_size: 12.,
            tick_color,
            tick_format: true,
            y_axis: None,
            band: true,
            domain: Domain::ZeroNice,
            tooltip: TipStyle::Chart,
            cursor: CursorKind::None,
            tip_title: None,
            tokens,
            bar_colors: None,
            category_width: 60.,
        }
    }
}

/// `formatAxisLabel`: ISO dates drop the year, long labels get "...".
pub fn format_axis_label(raw: &str) -> String {
    let b = raw.as_bytes();
    let digits = |r: std::ops::Range<usize>| r.clone().all(|i| b.get(i).is_some_and(u8::is_ascii_digit));
    if raw.len() == 10 && digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10) {
        return raw[5..].to_string();
    }
    if raw.len() == 10 && digits(0..2) && b[2] == b'/' && digits(3..5) && b[5] == b'/' && digits(6..10) {
        return raw[..5].to_string();
    }
    if raw.chars().count() > 12 {
        return format!("{}...", raw.chars().take(12).collect::<String>());
    }
    raw.to_string()
}

/// `Intl.NumberFormat("en-US", { maximumFractionDigits: 2 })`.
pub fn format_number(v: f64) -> String {
    if !v.is_finite() {
        return v.to_string();
    }
    let rounded = (v * 100.).round() / 100.;
    let neg = rounded < 0.;
    let abs = rounded.abs();
    let int = abs.trunc() as u128;
    let frac = ((abs - abs.trunc()) * 100.).round() as u32;
    let mut s = int.to_string();
    let mut out = String::new();
    while s.len() > 3 {
        let tail = s.split_off(s.len() - 3);
        out = format!(",{tail}{out}");
    }
    out = format!("{s}{out}");
    if frac > 0 {
        let f = format!("{frac:02}");
        out = format!("{out}.{}", f.trim_end_matches('0'));
    }
    if neg && (int > 0 || frac > 0) {
        format!("-{out}")
    } else {
        out
    }
}

/// `Intl.NumberFormat("en-US", { notation: "compact", maximumFractionDigits: 2 })`.
pub fn format_compact(v: f64) -> String {
    let abs = v.abs();
    let (div, suffix) = if abs >= 1e12 { (1e12, "T") } else if abs >= 1e9 { (1e9, "B") } else if abs >= 1e6 { (1e6, "M") } else if abs >= 1e3 { (1e3, "K") } else { (1., "") };
    let scaled = v / div;
    // Compact notation keeps at most 2 fraction digits but 3 significant digits
    // never apply to max-fraction formatting, so plain rounding matches.
    format!("{}{suffix}", format_number(scaled).replace(',', ""))
}

fn digit_count(v: f64) -> i32 {
    if v == 0. { 1 } else { v.abs().log10().floor() as i32 + 1 }
}

/// recharts-scale `getFormatStep`.
fn format_step(rough: f64, correction: i32) -> f64 {
    if rough <= 0. {
        return 1.;
    }
    let dc = digit_count(rough);
    let dv = 10f64.powi(dc);
    let ratio = rough / dv;
    let scale = if dc != 1 { 0.05 } else { 0.1 };
    let amend = ((ratio / scale).ceil() + correction as f64) * scale;
    amend * dv
}

/// recharts' nice `[0, auto]` domain with tickCount 5.
pub fn nice_domain(min: f64, max: f64) -> (f64, f64, Vec<f64>) {
    let lo = min.min(0.);
    let hi = max.max(0.);
    if hi == lo {
        let top = if hi == 0. { 1. } else { hi };
        return (0., top, (0..5).map(|i| top * i as f64 / 4.).collect());
    }
    let mut correction = 0;
    loop {
        let step = format_step((hi - lo) / 4., correction);
        let start = (lo / step).floor() * step;
        if start + step * 4. >= hi - 1e-9 || correction > 40 {
            let ticks = (0..5).map(|i| start + step * i as f64).collect();
            return (start, start + step * 4., ticks);
        }
        correction += 1;
    }
}

pub fn text_line(window: &mut Window, text: impl Into<SharedString>, size_px: f32, color: Hsla, weight: gpui::FontWeight, mono: bool) -> gpui::ShapedLine {
    let text: SharedString = text.into();
    let mut font = gpui::font(if mono { rexa_ui::MONO } else { rexa_ui::SANS });
    font.weight = weight;
    let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(text, px(size_px), &[run], None)
}

fn b(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x), px(y)), size(px(w.max(0.)), px(h.max(0.))))
}
fn p(x: f32, y: f32) -> Point<Pixels> {
    point(px(x), px(y))
}

fn stroke_segments(window: &mut Window, pts: &[(f32, f32)], width: f32, color: Hsla, dash: Option<[f32; 2]>) {
    if pts.len() < 2 {
        return;
    }
    let mut pb = PathBuilder::stroke(px(width));
    if let Some(d) = dash {
        pb = pb.dash_array(&[px(d[0]), px(d[1])]);
    }
    pb.move_to(p(pts[0].0, pts[0].1));
    for q in &pts[1..] {
        pb.line_to(p(q.0, q.1));
    }
    if let Ok(path) = pb.build() {
        window.paint_path(path, color);
    }
}

/// d3 `curveNatural` control points for one coordinate.
fn natural_controls(x: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let n = x.len() - 1;
    let mut a = vec![0f32; n];
    let mut bb = vec![0f32; n];
    let mut r = vec![0f32; n];
    a[0] = 0.;
    bb[0] = 2.;
    r[0] = x[0] + 2. * x[1];
    for i in 1..n.saturating_sub(1) {
        a[i] = 1.;
        bb[i] = 4.;
        r[i] = 4. * x[i] + 2. * x[i + 1];
    }
    if n >= 2 {
        a[n - 1] = 2.;
        bb[n - 1] = 7.;
        r[n - 1] = 8. * x[n - 1] + x[n];
    }
    for i in 1..n {
        let m = a[i] / bb[i - 1];
        bb[i] -= m;
        r[i] -= m * r[i - 1];
    }
    a[n - 1] = r[n - 1] / bb[n - 1];
    for i in (0..n.saturating_sub(1)).rev() {
        a[i] = (r[i] - a[i + 1]) / bb[i];
    }
    bb[n - 1] = (x[n] + a[n - 1]) / 2.;
    for i in 0..n.saturating_sub(1) {
        bb[i] = 2. * x[i + 1] - a[i + 1];
    }
    (a, bb)
}

/// Densified polyline of a d3 curve through `pts` (cubic segments sampled).
pub fn curve_points(pts: &[(f32, f32)], curve: Curve) -> Vec<(f32, f32)> {
    if pts.len() < 3 && curve != Curve::StepAfter {
        return pts.to_vec();
    }
    let cubic = |p0: (f32, f32), c1: (f32, f32), c2: (f32, f32), p1: (f32, f32), out: &mut Vec<(f32, f32)>| {
        for s in 1..=12 {
            let t = s as f32 / 12.;
            let u = 1. - t;
            let x = u * u * u * p0.0 + 3. * u * u * t * c1.0 + 3. * u * t * t * c2.0 + t * t * t * p1.0;
            let y = u * u * u * p0.1 + 3. * u * u * t * c1.1 + 3. * u * t * t * c2.1 + t * t * t * p1.1;
            out.push((x, y));
        }
    };
    let mut out = vec![pts[0]];
    match curve {
        Curve::Linear => return pts.to_vec(),
        Curve::StepAfter => {
            for w in pts.windows(2) {
                out.push((w[1].0, w[0].1));
                out.push(w[1]);
            }
        }
        Curve::Natural => {
            let xs: Vec<f32> = pts.iter().map(|q| q.0).collect();
            let ys: Vec<f32> = pts.iter().map(|q| q.1).collect();
            let (ax, bx) = natural_controls(&xs);
            let (ay, by) = natural_controls(&ys);
            for i in 0..pts.len() - 1 {
                cubic(pts[i], (ax[i], ay[i]), (bx[i], by[i]), pts[i + 1], &mut out);
            }
        }
        Curve::Monotone => {
            let n = pts.len();
            let h: Vec<f32> = (0..n - 1).map(|i| pts[i + 1].0 - pts[i].0).collect();
            let s: Vec<f32> = (0..n - 1).map(|i| if h[i] == 0. { 0. } else { (pts[i + 1].1 - pts[i].1) / h[i] }).collect();
            let mut t = vec![0f32; n];
            for i in 1..n - 1 {
                let (h0, h1, s0, s1) = (h[i - 1], h[i], s[i - 1], s[i]);
                let pp = (s0 * h1 + s1 * h0) / (h0 + h1);
                t[i] = (s0.signum() + s1.signum()) * s0.abs().min(s1.abs()).min(0.5 * pp.abs());
                if s0 == 0. || s1 == 0. {
                    t[i] = 0.;
                }
            }
            t[0] = if h[0] == 0. { 0. } else { (3. * s[0] - t[1]) / 2. };
            t[n - 1] = (3. * s[n - 2] - t[n - 2]) / 2.;
            for i in 0..n - 1 {
                let dx = h[i] / 3.;
                cubic(pts[i], (pts[i].0 + dx, pts[i].1 + dx * t[i]), (pts[i + 1].0 - dx, pts[i + 1].1 - dx * t[i + 1]), pts[i + 1], &mut out);
            }
        }
    }
    out
}

/// Fill the polygon `poly` and lay the SVG `<pattern>` over it, clipped to `clip`.
fn paint_pattern(window: &mut Window, clip: Bounds<Pixels>, origin: (f32, f32), poly: &[(f32, f32)], pattern: Pattern, color: Hsla, base_alpha: f32) {
    let fill_poly = |window: &mut Window, c: Hsla| {
        if poly.len() < 3 {
            return;
        }
        let mut pb = PathBuilder::fill();
        pb.move_to(p(poly[0].0, poly[0].1));
        for q in &poly[1..] {
            pb.line_to(p(q.0, q.1));
        }
        pb.close();
        if let Ok(path) = pb.build() {
            window.paint_path(path, c);
        }
    };
    let (x0, y0) = (f32::from(clip.origin.x), f32::from(clip.origin.y));
    let (x1, y1) = (x0 + f32::from(clip.size.width), y0 + f32::from(clip.size.height));
    // Diagonal lines x + y = c (or x − y = c) in pattern user space, clipped to `clip`.
    let diag = |window: &mut Window, period: f32, offset: f32, anti: bool, width: f32, c: Hsla| {
        let (ox, oy) = origin;
        let (lo, hi) = if anti { (x0 - ox - (y1 - oy), x1 - ox - (y0 - oy)) } else { (x0 - ox + y0 - oy, x1 - ox + y1 - oy) };
        let mut k = ((lo - offset) / period).floor() * period + offset;
        while k <= hi + period {
            // Endpoints on the clip box, computed in pattern space.
            let (a, bpt) = if anti {
                // x - y = k
                ((x0, x0 - ox - k + oy), (x1, x1 - ox - k + oy))
            } else {
                ((x0, k - (x0 - ox) + oy), (x1, k - (x1 - ox) + oy))
            };
            stroke_segments(window, &[a, bpt], width, c, None);
            k += period;
        }
    };
    window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| match pattern {
        Pattern::Solid => fill_poly(window, with_alpha(color, base_alpha)),
        Pattern::Gradient(top, bottom) => {
            let g = gpui::linear_gradient(
                180.,
                gpui::linear_color_stop(with_alpha(color, top * base_alpha.max(0.0001) / base_alpha.max(0.0001)), 0.05),
                gpui::linear_color_stop(with_alpha(color, bottom), 0.95),
            );
            if poly.len() >= 3 {
                let mut pb = PathBuilder::fill();
                pb.move_to(p(poly[0].0, poly[0].1));
                for q in &poly[1..] {
                    pb.line_to(p(q.0, q.1));
                }
                pb.close();
                if let Ok(path) = pb.build() {
                    window.paint_path(path, g);
                }
            }
        }
        Pattern::Stripe => {
            fill_poly(window, with_alpha(color, 0.1 * base_alpha));
            diag(window, 8., 0., false, 1.5, with_alpha(color, 0.6 * base_alpha));
            diag(window, 8., 4., false, 1., with_alpha(color, 0.3 * base_alpha));
        }
        Pattern::Hatch => {
            fill_poly(window, with_alpha(color, 0.04 * base_alpha));
            diag(window, 6., 0., false, 0.8, with_alpha(color, 0.15 * base_alpha));
        }
        Pattern::Cross => {
            diag(window, 8., 0., false, 0.8, with_alpha(color, 0.4 * base_alpha));
            diag(window, 8., 0., true, 0.8, with_alpha(color, 0.2 * base_alpha));
        }
        Pattern::Dots | Pattern::StepDots => {
            let (cell, r, at, wash, op) = if pattern == Pattern::Dots { (5., 1.4, 5., 0.1, 0.6) } else { (5., 1., 2.5, 0.08, 0.5) };
            fill_poly(window, with_alpha(color, wash * base_alpha));
            let (ox, oy) = origin;
            let mut gy = ((y0 - oy) / cell).floor() * cell + oy;
            while gy <= y1 + cell {
                let mut gx = ((x0 - ox) / cell).floor() * cell + ox;
                while gx <= x1 + cell {
                    let (cx, cy) = (gx + at, gy + at);
                    if inside(poly, cx, cy) {
                        window.paint_quad(quad(b(cx - r, cy - r, 2. * r, 2. * r), px(r), with_alpha(color, op * base_alpha), px(0.), gpui::transparent_black(), BorderStyle::Solid));
                    }
                    gx += cell;
                }
                gy += cell;
            }
        }
    });
}

fn inside(poly: &[(f32, f32)], x: f32, y: f32) -> bool {
    let mut c = false;
    let n = poly.len();
    let mut j = n.wrapping_sub(1);
    for i in 0..n {
        let (xi, yi) = poly[i];
        let (xj, yj) = poly[j];
        if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
            c = !c;
        }
        j = i;
    }
    c
}

fn round_rect_poly(x: f32, y: f32, w: f32, h: f32, r: [f32; 4]) -> Vec<(f32, f32)> {
    // r: top-left, top-right, bottom-right, bottom-left
    let mut out = Vec::new();
    let arc = |cx: f32, cy: f32, rad: f32, a0: f32, out: &mut Vec<(f32, f32)>| {
        for s in 0..=6 {
            let a = (a0 + 90. * s as f32 / 6.).to_radians();
            out.push((cx + rad * a.cos(), cy + rad * a.sin()));
        }
    };
    let m = (w.min(h) / 2.).max(0.);
    let r: Vec<f32> = r.iter().map(|v| v.min(m)).collect();
    arc(x + r[0], y + r[0], r[0], 180., &mut out);
    arc(x + w - r[1], y + r[1], r[1], 270., &mut out);
    arc(x + w - r[2], y + h - r[2], r[2], 0., &mut out);
    arc(x + r[3], y + h - r[3], r[3], 90., &mut out);
    out
}

fn paint_poly_stroke(window: &mut Window, poly: &[(f32, f32)], width: f32, color: Hsla) {
    let mut pts = poly.to_vec();
    if let Some(f) = poly.first() {
        pts.push(*f);
    }
    stroke_segments(window, &pts, width, color, None);
}

/// Tooltip box: label + rows (swatch color, name, value).
pub struct TipContent {
    pub label: String,
    pub rows: Vec<(Hsla, String, String)>,
}

pub fn paint_tooltip(window: &mut Window, cx: &mut App, area: Bounds<Pixels>, mouse: (f32, f32), style: TipStyle, tk: TipTokens, content: &TipContent) {
    if style == TipStyle::None {
        return;
    }
    let lh = 16.;
    let label_weight = if style == TipStyle::Chart { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL };
    let (bg, border, label_color, radius, pad_x, pad_y) = match style {
        TipStyle::Chart => (tk.background, with_alpha(tk.border, 0.5), tk.foreground, 10., 10., 6.),
        TipStyle::Dark => (rexa_ui::parse_color("#0b1220").unwrap_or(tk.background), rexa_ui::parse_color("#1f2937").unwrap_or(tk.border), rexa_ui::parse_color("#94a3b8").unwrap_or(tk.muted), 6., 10., 10.),
        _ => (gpui::white(), rexa_ui::parse_color("#cccccc").unwrap_or(tk.border), gpui::black(), 0., 10., 10.),
    };
    let label = text_line(window, content.label.clone(), 12., label_color, label_weight, false);
    let mut rows = Vec::new();
    let mut width = f32::from(label.width);
    for (color, name, value) in &content.rows {
        match style {
            TipStyle::Chart => {
                let n = text_line(window, name.clone(), 12., tk.muted, gpui::FontWeight::NORMAL, false);
                let v = text_line(window, value.clone(), 12., tk.foreground, gpui::FontWeight::SEMIBOLD, false);
                width = width.max(10. + 6. + f32::from(n.width) + 8. + f32::from(v.width));
                rows.push((*color, n, Some(v)));
            }
            _ => {
                let item = if style == TipStyle::Dark { rexa_ui::parse_color("#e2e8f0").unwrap_or(*color) } else { *color };
                let n = text_line(window, format!("{name} : {value}"), 12., item, gpui::FontWeight::NORMAL, false);
                width = width.max(f32::from(n.width));
                rows.push((*color, n, None));
            }
        }
    }
    let (w, h) = match style {
        TipStyle::Chart => {
            let w = (width + 2. * pad_x).max(160.);
            // label + border-b pb-2 mb-0.5, gap-2.5, rows gap-1.5
            let h = pad_y * 2. + lh + 8. + 1. + 2. + 10. - 2. + rows.len() as f32 * lh + (rows.len().saturating_sub(1)) as f32 * 6.;
            (w, h)
        }
        _ => (width + 2. * pad_x + 2., pad_y * 2. + lh + rows.len() as f32 * (lh + 8.) + 2.),
    };
    let (ax, ay) = (f32::from(area.origin.x), f32::from(area.origin.y));
    let (aw, ah) = (f32::from(area.size.width), f32::from(area.size.height));
    let mut x = mouse.0 + 10.;
    if x + w > ax + aw {
        x = (mouse.0 - 10. - w).max(ax);
    }
    let mut y = mouse.1 + 10.;
    if y + h > ay + ah {
        y = (mouse.1 - 10. - h).max(ay);
    }
    let shadow = gpui::BoxShadow { color: gpui::hsla(0., 0., 0., 0.25), offset: point(px(0.), px(20.)), blur_radius: px(25.), spread_radius: px(-5.), inset: false };
    if style == TipStyle::Chart {
        window.paint_drop_shadows(b(x, y, w, h), gpui::Corners::all(px(radius)), &[shadow]);
    }
    window.paint_quad(quad(b(x, y, w, h), px(radius), bg, px(1.), border, BorderStyle::Solid));
    let mut cy = y + pad_y + 1.;
    label.paint(p(x + pad_x + 1., cy), px(lh), TextAlign::Left, None, window, cx).ok();
    cy += lh;
    if style == TipStyle::Chart {
        cy += 8.;
        window.paint_quad(fill(b(x + pad_x + 1., cy, w - 2. * pad_x - 2., 1.), with_alpha(tk.border, 0.5)));
        cy += 1. + 2. + 8.;
        for (color, n, v) in rows {
            window.paint_quad(quad(b(x + pad_x + 1., cy + 3., 10., 10.), px(2.), color, px(0.), gpui::transparent_black(), BorderStyle::Solid));
            n.paint(p(x + pad_x + 17., cy), px(lh), TextAlign::Left, None, window, cx).ok();
            if let Some(v) = v {
                let vw = f32::from(v.width);
                v.paint(p(x + w - pad_x - 1. - vw, cy), px(lh), TextAlign::Left, None, window, cx).ok();
            }
            cy += lh + 6.;
        }
    } else {
        for (_, n, _) in rows {
            cy += 4.;
            n.paint(p(x + pad_x + 1., cy), px(lh), TextAlign::Left, None, window, cx).ok();
            cy += lh + 4.;
        }
    }
}

fn register_hover(window: &mut Window, bounds: Bounds<Pixels>, hover: &Hover, mouse: &Rc<Cell<(f32, f32)>>, index_at: impl Fn(f32, f32) -> Option<usize> + 'static) {
    let hover = hover.clone();
    let mouse = mouse.clone();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
        if phase != gpui::DispatchPhase::Bubble {
            return;
        }
        let (mx, my) = (f32::from(e.position.x), f32::from(e.position.y));
        let next = if bounds.contains(&e.position) { index_at(mx, my) } else { None };
        let moved = next.is_some() && mouse.get() != (mx, my);
        if next != hover.get() || moved {
            hover.set(next);
            mouse.set((mx, my));
            window.refresh();
        }
    });
}

/// Draw rotated text (the `-rotate-90 origin-top-left` y-axis label) through
/// the SVG renderer, which lays out `<text>` with system fonts.
pub fn rotated_label(text: &str, color: Hsla) -> impl IntoElement {
    let text2 = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let h = f32::from(bounds.size.height);
            let w = f32::from(bounds.size.width);
            let ty = h / 2. - 8.;
            let svg = format!(
                "<svg xmlns='http://www.w3.org/2000/svg' width='{w}' height='{h}' viewBox='0 0 {w} {h}'><text x='0' y='0' font-family='SF Pro Text, SF Pro, Helvetica Neue, Helvetica, Arial' font-size='12' text-anchor='start' dominant-baseline='hanging' transform='translate(2 {ty}) rotate(-90)'>{text2}</text></svg>"
            );
            window
                .paint_svg(bounds, format!("rexa-chart-label:{text2}:{w}x{h}").into(), Some(svg.as_bytes()), gpui::TransformationMatrix::unit(), color, cx)
                .ok();
        },
    )
    .size_full()
}

/// The cartesian chart (bars / areas / composed) filling its parent.
pub fn cartesian(chart: Rc<Cartesian>, hover: Hover) -> impl IntoElement {
    let mouse: Rc<Cell<(f32, f32)>> = Rc::new(Cell::new((0., 0.)));
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| paint_cartesian(&chart, bounds, &hover, &mouse, window, cx),
    )
    .size_full()
}

fn paint_cartesian(c: &Cartesian, bounds: Bounds<Pixels>, hover: &Hover, mouse: &Rc<Cell<(f32, f32)>>, window: &mut Window, cx: &mut App) {
    let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
    let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let n = c.labels.len();
    if n == 0 || bw <= 0. || bh <= 0. {
        return;
    }
    let horizontal = matches!(c.marks, Marks::HBars { .. });
    let x_axis_h = if c.ticks == Ticks::Hidden || horizontal { 0. } else { 30. };
    let y_axis_w = if horizontal { c.category_width } else { c.y_axis.unwrap_or(0.) };
    let [mt, mr, mb, ml] = c.margin;
    let (px0, py0) = (bx + ml + y_axis_w, by + mt);
    let (pw, ph) = ((bw - ml - mr - y_axis_w).max(1.), (bh - mt - mb - x_axis_h).max(1.));

    // Value domain.
    let stacked = matches!(c.marks, Marks::Bars { stacked: true, .. } | Marks::Area { stacked: true, .. });
    let mut vmin = f64::INFINITY;
    let mut vmax = f64::NEG_INFINITY;
    for i in 0..n {
        if stacked {
            let s: f64 = c.series.iter().map(|s| s.values.get(i).copied().unwrap_or(0.)).sum();
            vmin = vmin.min(s.min(0.));
            vmax = vmax.max(s);
        } else {
            for s in &c.series {
                let v = s.values.get(i).copied().unwrap_or(0.);
                vmin = vmin.min(v);
                vmax = vmax.max(v);
            }
        }
    }
    if !vmin.is_finite() {
        vmin = 0.;
        vmax = 1.;
    }
    let (d0, d1, yticks) = match c.domain {
        Domain::ZeroNice => nice_domain(vmin, vmax),
        Domain::MinMax => {
            let (a, z) = if vmax > vmin { (vmin, vmax) } else { (vmin - 1., vmax + 1.) };
            (a, z, vec![])
        }
        Domain::Fixed(a, z) => (a, z, vec![]),
    };
    let span = (d1 - d0).max(1e-12);
    let vy = |v: f64| py0 + ph - ((v - d0) / span) as f32 * ph;
    let vx = |v: f64| px0 + ((v - d0) / span) as f32 * pw;
    let band = if horizontal { ph / n as f32 } else { pw / n as f32 };
    let use_band = c.band || matches!(c.marks, Marks::Bars { .. } | Marks::HBars { .. });
    let cat = |i: usize| -> f32 {
        if horizontal {
            py0 + band * (i as f32 + 0.5)
        } else if use_band {
            px0 + band * (i as f32 + 0.5)
        } else if n == 1 {
            px0 + pw / 2.
        } else {
            px0 + pw * i as f32 / (n - 1) as f32
        }
    };

    // Grid (horizontal lines at the y ticks, dashed 3 3).
    if let Some((gc, dashed)) = c.grid {
        let lines: Vec<f64> = if yticks.is_empty() { (0..5).map(|i| d0 + span * i as f64 / 4.).collect() } else { yticks.clone() };
        for v in lines {
            let y = vy(v).round() + 0.5;
            stroke_segments(window, &[(px0, y), (px0 + pw, y)], 1., gc, dashed.then_some([3., 3.]));
        }
    }

    // Y axis ticks (visible axis variants).
    if let Some(_) = c.y_axis.filter(|_| !horizontal) {
        for v in &yticks {
            let t = text_line(window, format_number(*v), c.tick_size, c.tick_color, gpui::FontWeight::NORMAL, false);
            let tw = f32::from(t.width);
            t.paint(p(px0 - 8. - tw, vy(*v) - 8.), px(16.), TextAlign::Left, None, window, cx).ok();
        }
    }

    let hovered = hover.get();
    // Cursor.
    if let Some(i) = hovered {
        match c.cursor {
            CursorKind::Band(col) => {
                if horizontal {
                    window.paint_quad(fill(b(px0, py0 + band * i as f32, pw, band), col));
                } else {
                    window.paint_quad(fill(b(px0 + band * i as f32, py0, band, ph), col));
                }
            }
            CursorKind::Line(col) => {
                let x = cat(i);
                stroke_segments(window, &[(x, py0), (x, py0 + ph)], 1., col, None);
            }
            CursorKind::None => {}
        }
    }

    let origin = (bx, by);
    let k = c.series.len().max(1);
    match c.marks {
        Marks::Bars { pattern, radius, stroke, stacked, top_radius_only, gap_pct, bar_size } => {
            let gap = band * gap_pct;
            let avail = band - 2. * gap;
            let group = if stacked { 1 } else { k };
            let bar_gap = 4.;
            let mut bw1 = if group > 1 { (avail - bar_gap * (group - 1) as f32) / group as f32 } else { avail };
            if let Some(sz) = bar_size {
                bw1 = sz.min(bw1.max(0.)).min(72.);
            }
            let total = bw1 * group as f32 + bar_gap * (group.saturating_sub(1)) as f32;
            for i in 0..n {
                let start = px0 + band * i as f32 + (band - total) / 2.;
                let mut acc = 0.;
                for (si, s) in c.series.iter().enumerate() {
                    let v = s.values.get(i).copied().unwrap_or(0.);
                    let (lo, hi) = if stacked { (acc, acc + v) } else { (0f64.max(d0), v) };
                    acc += v;
                    let x = if stacked { start } else { start + si as f32 * (bw1 + bar_gap) };
                    let (y_top, y_bot) = (vy(hi.max(lo)), vy(lo.min(hi)));
                    let h = (y_bot - y_top).max(0.);
                    if h <= 0. || bw1 <= 0. {
                        continue;
                    }
                    let last = !stacked || si == c.series.len() - 1;
                    let r = if top_radius_only { if last { [radius, radius, 0., 0.] } else { [0.; 4] } } else { [radius; 4] };
                    let poly = round_rect_poly(x, y_top, bw1, h, r);
                    let first = si == 0;
                    let pat = if first { pattern } else { Pattern::Solid };
                    let color = match (&c.bar_colors, first) {
                        (Some(cs), true) if !cs.is_empty() => cs[i % cs.len()],
                        _ => s.color,
                    };
                    paint_pattern(window, b(x - 1., y_top - 1., bw1 + 2., h + 2.), origin, &poly, pat, color, 1.);
                    if stroke && first && pattern != Pattern::Solid {
                        paint_poly_stroke(window, &poly, 1., color);
                    }
                }
            }
        }
        Marks::HBars { radius } => {
            let gap = band * 0.3 / 2.;
            let avail = band - 2. * gap;
            let bh1 = if k > 1 { (avail - 4. * (k - 1) as f32) / k as f32 } else { avail };
            for i in 0..n {
                for (si, s) in c.series.iter().enumerate() {
                    let v = s.values.get(i).copied().unwrap_or(0.);
                    let y = py0 + band * i as f32 + gap + si as f32 * (bh1 + 4.);
                    let x1 = vx(v.max(0.));
                    let x0 = vx(0f64.max(d0));
                    let poly = round_rect_poly(x0, y, (x1 - x0).max(0.), bh1, if c.bar_colors.is_some() { [0., radius, radius, 0.] } else { [radius; 4] });
                    let color = match (&c.bar_colors, si) {
                        (Some(cs), 0) if !cs.is_empty() => cs[i % cs.len()],
                        _ => s.color,
                    };
                    paint_pattern(window, b(x0, y, x1 - x0, bh1), origin, &poly, Pattern::Solid, color, 1.);
                }
            }
            // category ticks on the left (tickMargin 10)
            for i in 0..n {
                let label = if c.tick_format { format_axis_label(&c.labels[i]) } else { c.labels[i].clone() };
                let t = text_line(window, label, c.tick_size, c.tick_color, gpui::FontWeight::NORMAL, false);
                let tw = f32::from(t.width);
                t.paint(p(px0 - 10. - tw, cat(i) - 8.), px(16.), TextAlign::Left, None, window, cx).ok();
            }
        }
        Marks::Area { curve, pattern, fill_opacity, stroke_w, dashed, stacked } => {
            let mut base = vec![0f64; n];
            for s in c.series.iter() {
                let tops: Vec<f64> = (0..n).map(|i| base[i] + s.values.get(i).copied().unwrap_or(0.)).collect();
                let top_pts: Vec<(f32, f32)> = (0..n).map(|i| (cat(i), vy(tops[i]))).collect();
                let line = curve_points(&top_pts, curve);
                let floor: Vec<(f32, f32)> = if stacked {
                    let bp: Vec<(f32, f32)> = (0..n).map(|i| (cat(i), vy(base[i]))).collect();
                    let mut v = curve_points(&bp, curve);
                    v.reverse();
                    v
                } else {
                    let y0 = vy(d0.max(0f64.min(d1)).max(d0));
                    vec![(cat(n - 1), y0), (cat(0), y0)]
                };
                let mut poly = line.clone();
                poly.extend(floor);
                paint_pattern(window, b(px0 - 2., py0 - 2., pw + 4., ph + 4.), origin, &poly, pattern, s.color, fill_opacity);
                stroke_segments(window, &line, stroke_w, s.color, dashed.then_some([3., 3.]));
                if stacked {
                    base = tops;
                }
            }
            if let Some(i) = hovered {
                for s in &c.series {
                    let v = s.values.get(i).copied().unwrap_or(0.);
                    let (x, y) = (cat(i), vy(v));
                    window.paint_quad(quad(b(x - 4., y - 4., 8., 8.), px(4.), s.color, px(0.), gpui::transparent_black(), BorderStyle::Solid));
                }
            }
        }
        Marks::Composed { curve } => {
            if let Some(s) = c.series.first() {
                let pts: Vec<(f32, f32)> = (0..n).map(|i| (cat(i), vy(s.values.get(i).copied().unwrap_or(0.)))).collect();
                let line = curve_points(&pts, curve);
                let y0 = vy(d0.max(0.));
                let mut poly = line.clone();
                poly.push((cat(n - 1), y0));
                poly.push((cat(0), y0));
                paint_pattern(window, b(px0 - 2., py0 - 2., pw + 4., ph + 4.), origin, &poly, Pattern::Hatch, s.color, 1.);
                stroke_segments(window, &line, 2.5, s.color, None);
                if let Some(i) = hovered {
                    let (x, y) = pts[i];
                    window.paint_quad(quad(b(x - 4., y - 4., 8., 8.), px(4.), s.color, px(0.), gpui::transparent_black(), BorderStyle::Solid));
                }
            }
        }
    }

    // X axis ticks.
    if !horizontal && c.ticks != Ticks::Hidden {
        let lines: Vec<(f32, gpui::ShapedLine)> = (0..n)
            .map(|i| {
                let label = if c.tick_format { format_axis_label(&c.labels[i]) } else { c.labels[i].clone() };
                (cat(i), text_line(window, label, c.tick_size, c.tick_color, gpui::FontWeight::NORMAL, false))
            })
            .collect();
        let (start, end) = (bx + ml + y_axis_w, bx + bw - mr);
        let mut keep = vec![false; n];
        match c.ticks {
            Ticks::All => keep.iter_mut().for_each(|k| *k = true),
            Ticks::PreserveEnd | Ticks::PreserveStartEnd(_) => {
                let gap = match c.ticks { Ticks::PreserveStartEnd(g) => g, _ => 5. };
                let mut limit = end;
                let mut lo = start;
                if let Ticks::PreserveStartEnd(_) = c.ticks {
                    keep[0] = true;
                    lo = lines[0].0 + f32::from(lines[0].1.width) / 2. + gap;
                }
                for i in (0..n).rev() {
                    let w = f32::from(lines[i].1.width);
                    let mut center = lines[i].0;
                    if i == n - 1 && center + w / 2. > limit {
                        center = limit - w / 2.;
                    }
                    if (i == 0 && keep[0]) || (center - w / 2. >= lo.min(if i == 0 { start } else { lo }) && center + w / 2. <= limit) {
                        keep[i] = true;
                        limit = center - w / 2. - gap;
                    }
                }
            }
            Ticks::Hidden => {}
        }
        let ty = py0 + ph + 12.;
        for (i, (x, line)) in lines.into_iter().enumerate() {
            if !keep[i] {
                continue;
            }
            let w = f32::from(line.width);
            let mut lx = x - w / 2.;
            if i == n - 1 {
                lx = lx.min(bx + bw - mr - w);
            }
            line.paint(p(lx, ty), px(16.), TextAlign::Left, None, window, cx).ok();
        }
    }

    // Hover + tooltip.
    let (cx0, cy0, cw, ch) = (px0, py0, pw, ph);
    let labels_n = n;
    let band_c = band;
    let use_band_c = use_band;
    register_hover(window, b(cx0, cy0, cw, ch), hover, mouse, move |mx, my| {
        let rel = if horizontal { (my - cy0) / band_c } else if use_band_c { (mx - cx0) / band_c } else if labels_n > 1 { ((mx - cx0) / cw * (labels_n - 1) as f32).round() } else { 0. };
        let i = rel.floor().max(0.) as usize;
        Some(i.min(labels_n - 1))
    });
    if let Some(i) = hovered.filter(|i| *i < n) {
        let label = if c.tooltip == TipStyle::Chart { c.labels[i].clone() } else { c.labels[i].clone() };
        let rows = c
            .series
            .iter()
            .map(|s| {
                let v = s.values.get(i).copied().unwrap_or(0.);
                let name = if c.series.len() == 1 { c.tip_title.clone().unwrap_or_else(|| s.label.clone()) } else { s.label.clone() };
                (s.color, name, format_number(v))
            })
            .collect();
        paint_tooltip(window, cx, bounds, mouse.get(), c.tooltip, c.tokens, &TipContent { label, rows });
    }
}

/// recharts `<PieChart><Pie innerRadius outerRadius paddingAngle={2}>`,
/// centered in its box (startAngle 0 = 3 o'clock, counter-clockwise).
pub fn pie(values: Rc<Vec<(String, f64, Hsla)>>, inner: f32, outer: f32, padding_deg: f32, tip: TipStyle, tokens: TipTokens, hover: Hover) -> impl IntoElement {
    let mouse: Rc<Cell<(f32, f32)>> = Rc::new(Cell::new((0., 0.)));
    canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let (bx, by) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
            let (bw, bh) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let (ccx, ccy) = (bx + bw / 2., by + bh / 2.);
            let total: f64 = values.iter().map(|v| v.1.max(0.)).sum();
            if total <= 0. {
                return;
            }
            let count = values.iter().filter(|v| v.1 > 0.).count() as f32;
            let real = 360. - padding_deg * count;
            let mut angle = 0f32;
            let mut sectors = Vec::new();
            for (i, (_, v, color)) in values.iter().enumerate() {
                if *v <= 0. {
                    continue;
                }
                let sweep = (*v / total) as f32 * real;
                let (a0, a1) = (angle, angle + sweep);
                angle = a1 + padding_deg;
                let pt = |r: f32, a: f32| (ccx + r * a.to_radians().cos(), ccy - r * a.to_radians().sin());
                let steps = ((sweep / 3.).ceil() as usize).max(2);
                let mut poly: Vec<(f32, f32)> = (0..=steps).map(|s| pt(outer, a0 + sweep * s as f32 / steps as f32)).collect();
                poly.extend((0..=steps).rev().map(|s| pt(inner, a0 + sweep * s as f32 / steps as f32)));
                let mut pb = PathBuilder::fill();
                pb.move_to(p(poly[0].0, poly[0].1));
                for q in &poly[1..] {
                    pb.line_to(p(q.0, q.1));
                }
                pb.close();
                if let Ok(path) = pb.build() {
                    window.paint_path(path, *color);
                }
                sectors.push((i, a0, a1));
            }
            let secs = sectors.clone();
            register_hover(window, bounds, &hover, &mouse, move |mx, my| {
                let (dx, dy) = (mx - ccx, ccy - my);
                let r = (dx * dx + dy * dy).sqrt();
                if r < inner || r > outer {
                    return None;
                }
                let mut a = dy.atan2(dx).to_degrees();
                if a < 0. {
                    a += 360.;
                }
                secs.iter().find(|(_, a0, a1)| a >= *a0 && a <= *a1).map(|s| s.0)
            });
            if let Some(i) = hover.get() {
                if let Some((name, v, color)) = values.get(i) {
                    paint_tooltip(window, cx, bounds, mouse.get(), tip, tokens, &TipContent { label: String::new(), rows: vec![(*color, name.clone(), format_number(*v))] });
                }
            }
        },
    )
    .size_full()
}

/// `buildTintPalette`: brightness steps around the tint.
pub fn tint_palette(base: &str, count: usize) -> Vec<Hsla> {
    let steps = [34, 22, 10, -2, -14, -26, -38, -50];
    (0..count.max(1)).map(|i| adjust_hex(base, steps[i % steps.len()])).collect()
}

/// `adjustHexColor`: add `amount` to every channel.
pub fn adjust_hex(hex: &str, amount: i32) -> Hsla {
    let h = hex.trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return rexa_ui::parse_color(hex).unwrap_or(gpui::black());
    }
    let ch = |i: usize| (i32::from_str_radix(&h[i..i + 2], 16).unwrap_or(0) + amount).clamp(0, 255) as f32 / 255.;
    gpui::Rgba { r: ch(0), g: ch(2), b: ch(4), a: 1. }.into()
}

pub fn hex(s: &str) -> Hsla {
    rexa_ui::parse_color(s).unwrap_or(gpui::black())
}

/// The theme's `--chart-1..5`.
pub fn chart_vars(t: &rexa_ui::Tokens) -> [Hsla; 5] {
    let f = |n: &str, d: &str| t.var(n).unwrap_or_else(|| hex(d));
    [f("--chart-1", "#3b82f6"), f("--chart-2", "#14b8a6"), f("--chart-3", "#f59e0b"), f("--chart-4", "#a855f7"), f("--chart-5", "#ef4444")]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers() {
        assert_eq!(format_number(1234.567), "1,234.57");
        assert_eq!(format_number(12.0), "12");
        assert_eq!(format_compact(1234.0), "1.23K");
        assert_eq!(format_compact(1_500_000.0), "1.5M");
        assert_eq!(format_compact(999.0), "999");
        assert_eq!(format_axis_label("2026-11-30"), "11-30");
        assert_eq!(format_axis_label("claude-sonnet-4-5"), "claude-sonne...");
    }
    #[test]
    fn nice() {
        let (lo, hi, t) = nice_domain(0., 37.);
        assert_eq!((lo, hi), (0., 40.));
        assert_eq!(t.len(), 5);
        let (_, hi, _) = nice_domain(0., 1234.);
        assert!(hi >= 1234. && hi <= 1600.);
    }
}
