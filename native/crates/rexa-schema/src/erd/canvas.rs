//! The React Flow surface of schema-diagram.tsx, painted directly: dot
//! `<Background gap={16} color="var(--border)">`, smooth-step FK edges
//! (`getSmoothStepPath`, borderRadius 5, offset 20, stroke 1.5), the
//! Supabase-style `TableNode` cards, the selected edge's relation badge and
//! the drag-to-connect line.
//!
//! Everything inside the React Flow viewport scales with the zoom (CSS
//! `transform: translate(x, y) scale(zoom)`), so all sizes below are flow
//! units multiplied by `zoom`. Painting into one canvas (instead of hundreds of
//! layout elements) keeps panning / zooming at frame rate: per frame we only
//! emit quads, paths, sprites and shaped lines for the nodes that are on
//! screen. Text truncation (`text-ellipsis`) is resolved once per string in
//! flow units and cached, because text width scales linearly with the zoom.

use super::layout::{HEADER_HEIGHT, NODE_WIDTH, ROW_HEIGHT};
use super::DiagramTable;
use gpui::{
    point, px, size, App, BoxShadow, Bounds, Corners, CursorStyle, Edges, Font, Hitbox, HitboxBehavior, Hsla, PathBuilder, Pixels, Point,
    SharedString, TextAlign, TextRun, TransformationMatrix, Window,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

/// React Flow viewport transform (`{ x, y, zoom }`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Viewport {
    pub fn to_screen(&self, p: Point<f32>) -> Point<f32> {
        point(self.x + p.x * self.zoom, self.y + p.y * self.zoom)
    }
    pub fn to_flow(&self, p: Point<f32>) -> Point<f32> {
        point((p.x - self.x) / self.zoom, (p.y - self.y) / self.zoom)
    }
}

pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 2.;
/// Card border (`border-[0.5px]`).
const B: f32 = 0.5;
/// Handle box (globals.css `.react-flow__handle { width: 8px; height: 8px }`).
const HANDLE: f32 = 8.;

pub fn node_height(columns: usize) -> f32 {
    2. * B + HEADER_HEIGHT + columns as f32 * ROW_HEIGHT
}

/// Top of column row `i` (its 0.5px top border included).
pub fn row_top(i: usize) -> f32 {
    B + HEADER_HEIGHT + ROW_HEIGHT * i as f32
}

/// Vertical centre of row `i`'s padding box (where `top-1/2` handles sit).
pub fn row_center(i: usize) -> f32 {
    row_top(i) + 0.5 + (ROW_HEIGHT - 0.5) / 2.
}

/// The header's ⋮ button (`w-[16px] h-[16px]`, header `pr-1`).
pub fn menu_button(origin: (f32, f32)) -> Bounds<f32> {
    let right = origin.0 + NODE_WIDTH - B - 4.;
    let cy = origin.1 + B + (HEADER_HEIGHT - 1.) / 2.;
    Bounds { origin: point(right - 16., cy - 8.), size: size(16., 16.) }
}

pub fn is_identity(ty: &str) -> bool {
    let l = ty.to_lowercase();
    l.contains("serial") || l.contains("identity") || l.contains("auto_increment")
}

/// One FK edge (`e-${table}-${col}-${refTable}-${refCol}`).
#[derive(Clone, Debug, PartialEq)]
pub struct EdgeRef {
    pub source: usize,
    pub source_col: usize,
    pub target: usize,
    pub target_col: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

/// Handle anchor in flow coordinates (`getHandlePosition`).
pub fn handle_point(origin: (f32, f32), col: usize, side: Side) -> Point<f32> {
    let x = match side {
        Side::Left => origin.0 + B,
        Side::Right => origin.0 + NODE_WIDTH - B,
    };
    point(x, origin.1 + row_center(col))
}

/// `getPoints` + `getSmoothStepPath`'s label position for React Flow's
/// smooth-step edge (offset 20, stepPosition 0.5).
pub fn smoothstep_points(s: Point<f32>, sp: Side, t: Point<f32>, tp: Side) -> (Vec<Point<f32>>, Point<f32>) {
    let dir = |p: Side| if p == Side::Left { -1. } else { 1. };
    let offset = 20.;
    let sg = point(s.x + dir(sp) * offset, s.y);
    let tg = point(t.x + dir(tp) * offset, t.y);
    let cur = if sg.x < tg.x { 1. } else { -1. };
    let (points, center): (Vec<Point<f32>>, Point<f32>);
    if dir(sp) * dir(tp) == -1. {
        let cx = sg.x + (tg.x - sg.x) * 0.5;
        let cy = (sg.y + tg.y) / 2.;
        let vertical = vec![point(cx, sg.y), point(cx, tg.y)];
        let horizontal = vec![point(sg.x, cy), point(tg.x, cy)];
        points = if dir(sp) == cur { vertical } else { horizontal };
        center = point(cx, cy);
    } else {
        // Same-side handles (only from loose connection lines).
        let source_target = vec![point(sg.x, tg.y)];
        let target_source = vec![point(tg.x, sg.y)];
        let mut sgo = 0.;
        let mut tgo = 0.;
        let diff = (s.x - t.x).abs();
        if diff <= offset {
            let gap = (offset - 1.).min(offset - diff);
            if dir(sp) == cur {
                sgo = if sg.x > s.x { -1. } else { 1. } * gap;
            } else {
                tgo = if tg.x > t.x { -1. } else { 1. } * gap;
            }
        }
        points = if dir(sp) == cur { target_source } else { source_target };
        let (sgp, tgp) = (point(sg.x + sgo, sg.y), point(tg.x + tgo, tg.y));
        let p0 = points[0];
        let max_x = (sgp.x - p0.x).abs().max((tgp.x - p0.x).abs());
        let max_y = (sgp.y - p0.y).abs().max((tgp.y - p0.y).abs());
        center = if max_x >= max_y { point((sgp.x + tgp.x) / 2., p0.y) } else { point(p0.x, (sgp.y + tgp.y) / 2.) };
        let mut all = vec![s];
        if sgp != p0 {
            all.push(sgp);
        }
        all.extend(points.iter().copied());
        if tgp != *points.last().unwrap() {
            all.push(tgp);
        }
        all.push(t);
        return (all, center);
    }
    let mut all = vec![s];
    if sg != points[0] {
        all.push(sg);
    }
    all.extend(points.iter().copied());
    if tg != *points.last().unwrap() {
        all.push(tg);
    }
    all.push(t);
    (all, center)
}

/// Distance from `p` to the polyline (edge hit testing; interactionWidth 20).
pub fn distance_to(points: &[Point<f32>], p: Point<f32>) -> f32 {
    let mut best = f32::INFINITY;
    for w in points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let len2 = dx * dx + dy * dy;
        let t = if len2 == 0. { 0. } else { (((p.x - a.x) * dx + (p.y - a.y) * dy) / len2).clamp(0., 1.) };
        let (cx, cy) = (a.x + t * dx, a.y + t * dy);
        best = best.min((p.x - cx).hypot(p.y - cy));
    }
    best
}

#[derive(Clone)]
pub struct Colors {
    pub foreground: Hsla,
    pub muted_foreground: Hsla,
    pub muted: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    pub primary: Hsla,
    pub background: Hsla,
    pub edge: Hsla,
    pub handle_border: Hsla,
    pub dark: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Part {
    #[default]
    Header,
    Menu,
    Row(usize),
    Handle(usize, Side),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Hit {
    #[default]
    Pane,
    Node(usize, Part),
    Edge(usize),
}

/// Everything the canvas needs for one frame (cheap to build: shared data
/// sits behind `Rc`).
#[derive(Clone)]
pub struct Frame {
    pub tables: Rc<Vec<DiagramTable>>,
    pub positions: Rc<Vec<(f32, f32)>>,
    pub edges: Rc<Vec<EdgeRef>>,
    pub order: Rc<Vec<usize>>,
    pub view: Viewport,
    pub hover: Hit,
    pub selected_edge: Option<usize>,
    pub connecting: Option<(Point<f32>, Side, Point<f32>, Side)>,
    pub colors: Colors,
    pub cursor: CursorStyle,
    pub text: Rc<RefCell<TextCache>>,
}

#[derive(Default)]
pub struct TextCache {
    fits: HashMap<(String, u32, u32, bool), SharedString>,
}

impl TextCache {
    /// `whitespace-nowrap overflow-hidden text-ellipsis` in flow units.
    fn ellipsize(&mut self, text: &str, font: &Font, size_flow: f32, max_w: f32, window: &Window) -> SharedString {
        let key = (text.to_string(), (size_flow * 100.) as u32, (max_w * 10.) as u32, font.family.as_ref() == rexa_ui::MONO);
        if let Some(s) = self.fits.get(&key) {
            return s.clone();
        }
        // Measure at 10x so hinting at tiny sizes doesn't skew the widths.
        let scale = 10.;
        let measure = |s: &str| -> f32 {
            let run = TextRun { len: s.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
            f32::from(window.text_system().shape_line(SharedString::from(s.to_string()), px(size_flow * scale), &[run], None).width) / scale
        };
        let out: SharedString = if measure(text) <= max_w + 0.01 {
            text.to_string().into()
        } else {
            let chars: Vec<(usize, char)> = text.char_indices().collect();
            let (mut lo, mut hi) = (0usize, chars.len());
            while lo < hi {
                let mid = (lo + hi).div_ceil(2);
                let cut = chars.get(mid).map_or(text.len(), |c| c.0);
                if measure(&format!("{}…", &text[..cut])) <= max_w {
                    lo = mid;
                } else {
                    hi = mid - 1;
                }
            }
            let cut = chars.get(lo).map_or(text.len(), |c| c.0);
            format!("{}…", &text[..cut]).into()
        };
        self.fits.insert(key, out.clone());
        out
    }
    fn width(&mut self, text: &str, font: &Font, size_flow: f32, window: &Window) -> f32 {
        let key = (text.to_string(), (size_flow * 100.) as u32, u32::MAX, font.family.as_ref() == rexa_ui::MONO);
        if let Some(s) = self.fits.get(&key) {
            return s.parse().unwrap_or(0.);
        }
        let run = TextRun { len: text.len(), font: font.clone(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
        let w = f32::from(window.text_system().shape_line(SharedString::from(text.to_string()), px(size_flow * 10.), &[run], None).width) / 10.;
        self.fits.insert(key, w.to_string().into());
        w
    }
}

impl Frame {
    fn origin(&self, i: usize) -> (f32, f32) {
        self.positions[i]
    }

    /// Visual stacking (later = on top).
    pub fn hit(&self, p: Point<f32>, allow_connect: bool) -> Hit {
        for &i in self.order.iter().rev() {
            let (x, y) = self.origin(i);
            let t = &self.tables[i];
            let h = node_height(t.columns.len());
            if p.x < x || p.x > x + NODE_WIDTH || p.y < y || p.y > y + h {
                continue;
            }
            if menu_button((x, y)).contains(&p) {
                return Hit::Node(i, Part::Menu);
            }
            if p.y < y + B + HEADER_HEIGHT {
                return Hit::Node(i, Part::Header);
            }
            let r = (((p.y - y - B - HEADER_HEIGHT) / ROW_HEIGHT).floor().max(0.) as usize).min(t.columns.len().saturating_sub(1));
            if allow_connect {
                let cy = y + row_center(r);
                if (p.y - cy).abs() <= HANDLE / 2. + 1. {
                    if p.x <= x + B + HANDLE + 1. {
                        return Hit::Node(i, Part::Handle(r, Side::Left));
                    }
                    if p.x >= x + NODE_WIDTH - B - HANDLE - 1. {
                        return Hit::Node(i, Part::Handle(r, Side::Right));
                    }
                }
            }
            return Hit::Node(i, Part::Row(r));
        }
        for (ei, e) in self.edges.iter().enumerate().rev() {
            let (pts, _) = self.edge_points(e);
            if distance_to(&pts, p) <= 10. {
                return Hit::Edge(ei);
            }
        }
        Hit::Pane
    }

    pub fn edge_points(&self, e: &EdgeRef) -> (Vec<Point<f32>>, Point<f32>) {
        let s = handle_point(self.origin(e.source), e.source_col, Side::Right);
        let t = handle_point(self.origin(e.target), e.target_col, Side::Left);
        smoothstep_points(s, Side::Right, t, Side::Left)
    }

    /// The closest handle within `connectionRadius` (48) on another node.
    pub fn closest_handle(&self, p: Point<f32>, from_table: usize) -> Option<(usize, usize, Side, Point<f32>)> {
        let mut best: Option<(f32, (usize, usize, Side, Point<f32>))> = None;
        for (i, t) in self.tables.iter().enumerate() {
            if i == from_table {
                continue;
            }
            let o = self.origin(i);
            if p.x < o.0 - 60. || p.x > o.0 + NODE_WIDTH + 60. || p.y < o.1 - 60. || p.y > o.1 + node_height(t.columns.len()) + 60. {
                continue;
            }
            for c in 0..t.columns.len() {
                for side in [Side::Left, Side::Right] {
                    let hp = handle_point(o, c, side);
                    let d = (hp.x - p.x).hypot(hp.y - p.y);
                    if d <= 48. && best.as_ref().is_none_or(|b| d < b.0) {
                        best = Some((d, (i, c, side, hp)));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, hitbox: &Hitbox, window: &mut Window, cx: &mut App) {
        window.set_cursor_style(self.cursor, hitbox);
        let z = self.view.zoom;
        let o = bounds.origin;
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let sp = |p: Point<f32>| -> Point<Pixels> {
            let q = self.view.to_screen(p);
            point(o.x + px(q.x), o.y + px(q.y))
        };
        let c = &self.colors;

        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            // <Background gap={16} color="var(--border)" /> (dots, size 1).
            let gap = 16. * z;
            let r = z / 2.;
            // Below ~0.6 the 0.3px dots are invisible antialiasing noise; skip them (thousands of quads).
            if z >= 0.6 {
                let start_x = (self.view.x.rem_euclid(gap)) - 1. - gap / 2. + r - gap;
                let start_y = (self.view.y.rem_euclid(gap)) - 1. - gap / 2. + r - gap;
                // Sub-pixel dots fade out like the SVG pattern's antialiasing.
                let dot = if r * 2. < 1. { rexa_ui::with_alpha(c.border, (r * 2.).max(0.25)) } else { c.border };
                let d = (r * 2.).max(1.);
                let mut y = start_y;
                while y < h + gap {
                    let mut x = start_x;
                    while x < w + gap {
                        window.paint_quad(gpui::fill(Bounds::new(point(o.x + px(x - d / 2.), o.y + px(y - d / 2.)), size(px(d), px(d))), dot).corner_radii(px(d / 2.)));
                        x += gap;
                    }
                    y += gap;
                }
            }

            let visible = |x: f32, y: f32, ww: f32, hh: f32| {
                let a = self.view.to_screen(point(x, y));
                !(a.x > w || a.y > h || a.x + ww * z < 0. || a.y + hh * z < 0.)
            };

            // Edges (below nodes).
            for e in self.edges.iter() {
                let (pts, _) = self.edge_points(e);
                let (mut x0, mut y0, mut x1, mut y1) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
                for p in &pts {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                if !visible(x0 - 2., y0 - 2., x1 - x0 + 4., y1 - y0 + 4.) {
                    continue;
                }
                paint_step_path(&pts, &sp, 5., 1.5 * z, c.edge, window);
            }

            let font = window.text_style().font();
            let mono = Font { family: rexa_ui::MONO.into(), ..font.clone() };
            for &i in self.order.iter() {
                let t = &self.tables[i];
                let (x, y) = self.origin(i);
                let nh = node_height(t.columns.len());
                if !visible(x - 4., y - 4., NODE_WIDTH + 8., nh + 8.) {
                    continue;
                }
                self.paint_node(i, t, (x, y), nh, &sp, &font, &mono, window, cx);
            }

            // Connection line (ConnectionLineType.SmoothStep).
            if let Some((from, fs, to, ts)) = self.connecting {
                let (pts, _) = smoothstep_points(from, fs, to, ts);
                paint_step_path(&pts, &sp, 5., 1.5 * z, c.edge, window);
            }

            // Selected edge's relation badge.
            if let Some(e) = self.selected_edge.and_then(|i| self.edges.get(i)) {
                self.paint_badge(e, &sp, &mono, window, cx);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_node(&self, i: usize, t: &DiagramTable, (x, y): (f32, f32), nh: f32, sp: &dyn Fn(Point<f32>) -> Point<Pixels>, font: &Font, mono: &Font, window: &mut Window, cx: &mut App) {
        let z = self.view.zoom;
        let c = &self.colors;
        let rect = |x0: f32, y0: f32, ww: f32, hh: f32| Bounds { origin: sp(point(x0, y0)), size: size(px(ww * z), px(hh * z)) };
        let card = rect(x, y, NODE_WIDTH, nh);
        let sel_edge = self.selected_edge.and_then(|e| self.edges.get(e));
        let related = sel_edge.is_some_and(|e| e.source == i || e.target == i);

        // shadow-sm
        let shadows: Vec<BoxShadow> = rexa_ui::popup::shadow_sm()
            .into_iter()
            .map(|s| BoxShadow { offset: point(s.offset.x * z, s.offset.y * z), blur_radius: s.blur_radius * z, spread_radius: s.spread_radius * z, ..s })
            .collect();
        window.paint_drop_shadows(card, Corners::all(px(4. * z)), &shadows);
        // outline outline-1 outline-primary (outside the border box).
        if related {
            let ob = Bounds { origin: point(card.origin.x - px(z), card.origin.y - px(z)), size: size(card.size.width + px(2. * z), card.size.height + px(2. * z)) };
            window.paint_quad(gpui::quad(ob, Corners::all(px(5. * z)), gpui::transparent_black(), Edges::all(px(z)), c.primary, gpui::BorderStyle::Solid));
        }
        window.paint_quad(gpui::quad(card, Corners::all(px(4. * z)), c.card, Edges::all(px(B * z)), c.border, gpui::BorderStyle::Solid));
        let inner_r = px((4. - B) * z);
        // header: bg-muted, border-b border-border/60.
        let hb = rect(x + B, y + B, NODE_WIDTH - 2. * B, HEADER_HEIGHT - 1.);
        window.paint_quad(gpui::fill(hb, c.muted).corner_radii(Corners { top_left: inner_r, top_right: inner_r, bottom_left: px(0.), bottom_right: px(0.) }));
        window.paint_quad(gpui::fill(rect(x + B, y + B + HEADER_HEIGHT - 1., NODE_WIDTH - 2. * B, 1.), rexa_ui::with_alpha(c.border, 0.6)));
        let hcy = y + B + (HEADER_HEIGHT - 1.) / 2.;
        // TableIcon 12 (strokeWidth 1) + name (text-[0.55rem], text-foreground/90).
        let ix = x + B + 8.;
        paint_icon(window, cx, "ui/erd-table.svg", rect(ix, hcy - 6., 12., 12.), c.muted_foreground);
        let name_x = ix + 12. + 4.;
        let name_max = (x + NODE_WIDTH - B - 4. - 16.) - 8. - name_x;
        let name = self.text.borrow_mut().ellipsize(&t.name, font, 8.8, name_max, window);
        paint_text(window, cx, name, font, 8.8 * z, rexa_ui::with_alpha(c.foreground, 0.9), sp(point(name_x, hcy)));
        // ⋮ (painted by the DropdownMenu trigger element on top; MoreVertical 10).
        let mb = menu_button((x, y));
        let menu_hover = self.hover == Hit::Node(i, Part::Menu);
        paint_icon(
            window,
            cx,
            "ui/erd-more.svg",
            rect(mb.origin.x + 3., mb.origin.y + 3., 10., 10.),
            if menu_hover { c.foreground } else { c.muted_foreground },
        );

        let (sel_src, sel_tgt) = match sel_edge {
            Some(e) if related => (
                (e.source == i).then_some(e.source_col),
                (e.target == i).then_some(e.target_col),
            ),
            _ => (None, None),
        };
        let last = t.columns.len().saturating_sub(1);
        for (ci, col) in t.columns.iter().enumerate() {
            let top = y + row_top(ci);
            let hovered = matches!(self.hover, Hit::Node(n, Part::Row(r) | Part::Handle(r, _)) if n == i && r == ci);
            // hover:bg-muted/40 (bottom corners follow the card's rounding).
            if hovered {
                let rr = if ci == last { inner_r } else { px(0.) };
                window.paint_quad(gpui::fill(rect(x + B, top, NODE_WIDTH - 2. * B, ROW_HEIGHT), rexa_ui::with_alpha(c.muted, 0.4)).corner_radii(Corners { top_left: px(0.), top_right: px(0.), bottom_left: rr, bottom_right: rr }));
            }
            // border-t-[0.5px] border-border/60
            window.paint_quad(gpui::fill(rect(x + B, top, NODE_WIDTH - 2. * B, 0.5), rexa_ui::with_alpha(c.border, 0.6)));
            let icy = top + 0.5 + (ROW_HEIGHT - 0.5) / 2.;
            let tcy = top + 0.5 + 10.; // leading-5 line box from the row's top
            let mut ix = x + B + 8.;
            let mut icon = |path: &'static str, window: &mut Window, cx: &mut App| {
                paint_icon(window, cx, path, rect(ix, icy - 4., 8., 8.), c.muted_foreground);
                ix += 8. + 3.84;
            };
            if col.is_primary {
                icon("ui/erd-key.svg", window, cx);
            }
            icon(if col.is_nullable { "ui/erd-diamond.svg" } else { "ui/erd-diamond-fill.svg" }, window, cx);
            if col.is_primary {
                icon("ui/erd-fingerprint.svg", window, cx);
            }
            if is_identity(&col.r#type) {
                icon("ui/erd-hash.svg", window, cx);
            }
            let sec_x = ix - 3.84 + 8.;
            let sec_right = x + NODE_WIDTH - B - 4.;
            let sec_w = sec_right - sec_x;
            let type_w = self.text.borrow_mut().width(&col.r#type, mono, 6.4, window);
            let type_right = sec_right - 4.;
            let name_max = (sec_w * 0.8).min(sec_w - (type_w + 8. + 4.)).max(0.);
            let cname = self.text.borrow_mut().ellipsize(&col.name, font, 8., name_max, window);
            let selected = sel_src == Some(ci) || sel_tgt == Some(ci);
            paint_text(window, cx, cname, font, 8. * z, if selected { c.primary } else { rexa_ui::with_alpha(c.foreground, 0.8) }, sp(point(sec_x, tcy)));
            paint_text(window, cx, col.r#type.clone().into(), mono, 6.4 * z, rexa_ui::with_alpha(c.muted_foreground, 0.6), sp(point(type_right - type_w, tcy)));
            // Row handles: revealed on row hover (8px, 2px blue-500 ring, bg-background).
            if hovered {
                for side in [Side::Left, Side::Right] {
                    let hx = if side == Side::Left { x + B } else { x + NODE_WIDTH - B - HANDLE };
                    let hb = rect(hx, icy - HANDLE / 2., HANDLE, HANDLE);
                    window.paint_quad(gpui::quad(hb, Corners::all(px(HANDLE / 2. * z)), c.background, Edges::all(px(2. * z)), c.handle_border, gpui::BorderStyle::Solid));
                }
            }
        }
    }

    fn paint_badge(&self, e: &EdgeRef, sp: &dyn Fn(Point<f32>) -> Point<Pixels>, mono: &Font, window: &mut Window, cx: &mut App) {
        let z = self.view.zoom;
        let c = &self.colors;
        let (_, center) = self.edge_points(e);
        let (s, t) = (&self.tables[e.source], &self.tables[e.target]);
        let left = format!("{}.{}", s.name, s.columns[e.source_col].name);
        let right = format!("{}.{}", t.name, t.columns[e.target_col].name);
        let bold = Font { weight: gpui::FontWeight::MEDIUM, ..mono.clone() };
        let (lw, rw) = {
            let mut tc = self.text.borrow_mut();
            (tc.width(&left, &bold, 8., window), tc.width(&right, &bold, 8., window))
        };
        // Badge: h-6 p-1 gap-1 rounded-[4px] border, svg size-3.
        let bw = 4. + lw + 4. + 12. + 4. + rw + 4. + 2.;
        let bh = 24.;
        let x0 = center.x - bw / 2.;
        let y0 = center.y - bh / 2.;
        let b = Bounds { origin: sp(point(x0, y0)), size: size(px(bw * z), px(bh * z)) };
        let (bg, border) = if c.dark { (rexa_ui::with_alpha(c.primary, 0.2), rexa_ui::with_alpha(c.primary, 0.3)) } else { (rexa_ui::with_alpha(c.primary, 0.15), rexa_ui::with_alpha(c.primary, 0.25)) };
        window.paint_quad(gpui::quad(b, Corners::all(px(4. * z)), bg, Edges::all(px(z)), border, gpui::BorderStyle::Solid));
        let cy = center.y;
        let mut cx_ = x0 + 1. + 4.;
        paint_text(window, cx, left.into(), &bold, 8. * z, c.primary, sp(point(cx_, cy)));
        cx_ += lw + 4.;
        paint_icon(window, cx, "ui/erd-arrow-right.svg", Bounds { origin: sp(point(cx_, cy - 6.)), size: size(px(12. * z), px(12. * z)) }, c.primary);
        cx_ += 12. + 4.;
        paint_text(window, cx, right.into(), &bold, 8. * z, c.primary, sp(point(cx_, cy)));
    }
}

fn paint_icon(window: &mut Window, cx: &mut App, path: &'static str, bounds: Bounds<Pixels>, color: Hsla) {
    if bounds.size.width < px(0.5) {
        return;
    }
    let _ = window.paint_svg(bounds, path.into(), None, TransformationMatrix::unit(), color, cx);
}

/// Paint one line of text whose line box is vertically centred on `at.y`.
fn paint_text(window: &mut Window, cx: &mut App, text: SharedString, font: &Font, size_px: f32, color: Hsla, at: Point<Pixels>) {
    if size_px < 1.5 || text.is_empty() {
        return;
    }
    let run = TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text, px(size_px), &[run], None);
    let lh = px(size_px * 1.25);
    let _ = line.paint(point(at.x, at.y - lh / 2.), lh, TextAlign::Left, None, window, cx);
}

/// SVG path of `getSmoothStepPath`: straight segments with quadratic bends
/// (`getBend`) of `radius` flow units.
fn paint_step_path(pts: &[Point<f32>], sp: &dyn Fn(Point<f32>) -> Point<Pixels>, radius: f32, width: f32, color: Hsla, window: &mut Window) {
    if pts.len() < 2 {
        return;
    }
    let mut b = PathBuilder::stroke(px(width.max(0.3)));
    b.move_to(sp(pts[0]));
    let dist = |a: Point<f32>, b: Point<f32>| (b.x - a.x).hypot(b.y - a.y);
    for i in 1..pts.len() - 1 {
        let (a, p, c) = (pts[i - 1], pts[i], pts[i + 1]);
        let bend = (dist(a, p) / 2.).min(dist(p, c) / 2.).min(radius);
        if (a.x == p.x && p.x == c.x) || (a.y == p.y && p.y == c.y) {
            b.line_to(sp(p));
            continue;
        }
        if a.y == p.y {
            let xd = if a.x < c.x { -1. } else { 1. };
            let yd = if a.y < c.y { 1. } else { -1. };
            b.line_to(sp(point(p.x + bend * xd, p.y)));
            b.curve_to(sp(point(p.x, p.y + bend * yd)), sp(p));
        } else {
            let xd = if a.x < c.x { 1. } else { -1. };
            let yd = if a.y < c.y { -1. } else { 1. };
            b.line_to(sp(point(p.x, p.y + bend * yd)));
            b.curve_to(sp(point(p.x + bend * xd, p.y)), sp(p));
        }
    }
    b.line_to(sp(*pts.last().unwrap()));
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

/// Canvas element: hitbox in prepaint (cursor), everything else in paint.
pub fn element(frame: Frame) -> impl gpui::IntoElement {
    use gpui::Styled;
    gpui::canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| frame.paint(bounds, &hitbox, window, cx),
    )
    .absolute()
    .size_full()
}
