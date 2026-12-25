//! The old app's theming: base tokens come from `app/globals.css` (`:root` /
//! `.dark`, exported to assets/theme-base.json; the light palette there was
//! redesigned for the native app and no longer matches the CSS), overlaid with the
//! selected app theme (built-ins from lib/studio/app-themes.ts, exported to
//! assets/themes.json, plus the user's `custom_app_themes` setting).

use gpui::{App, Global, Hsla, Rgba};
use serde::Deserialize;
use std::collections::HashMap;

#[derive(Deserialize, Clone)]
struct AppThemeDef {
    id: String,
    base: String,
    colors: HashMap<String, String>,
}

#[derive(Deserialize)]
struct BaseTokens {
    light: HashMap<String, String>,
    dark: HashMap<String, String>,
}

/// Resolved design tokens. Field names mirror the CSS variables.
#[derive(Clone)]
pub struct Tokens {
    pub dark: bool,
    vars: HashMap<String, String>,
    pub background: Hsla,
    pub foreground: Hsla,
    pub card: Hsla,
    pub popover: Hsla,
    pub primary: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub accent: Hsla,
    pub accent_foreground: Hsla,
    pub destructive: Hsla,
    pub border: Hsla,
    pub input: Hsla,
    pub ring: Hsla,
    pub sidebar: Hsla,
    pub studio_bg: Hsla,
    pub studio_border: Hsla,
    pub studio_header_bg: Hsla,
    pub studio_row_hover: Hsla,
    pub studio_selection: Hsla,
    pub radius: f32,
}

impl Global for Tokens {}

impl Tokens {
    /// Any CSS variable as a color (for tokens without a dedicated field).
    pub fn var(&self, name: &str) -> Option<Hsla> {
        parse_color(&self.resolve(name)?)
    }

    /// `var(name, fallback)`.
    pub fn var_or(&self, name: &str, fallback: Hsla) -> Hsla {
        self.var(name).unwrap_or(fallback)
    }

    /// `--menu-bg` falling back to `--popover` (menus: `bg-[var(--menu-bg,var(--popover))]`).
    pub fn menu_bg(&self) -> Hsla {
        self.var_or("--menu-bg", self.popover)
    }

    fn resolve(&self, name: &str) -> Option<String> {
        let mut value = self.vars.get(name)?.trim().to_string();
        for _ in 0..8 {
            let Some(start) = value.find("var(") else { break };
            let end = start + matching_paren(&value[start + 3..])? + 3;
            let inner = &value[start + 4..end];
            let (var, fallback) = match inner.split_once(',') {
                Some((v, f)) => (v.trim(), Some(f.trim())),
                None => (inner.trim(), None),
            };
            // `--color-*` are Tailwind's palette (`var(--color-emerald-500)`).
            let palette = || {
                let name = var.strip_prefix("--color-")?;
                palette().get(name).cloned()
            };
            let replacement = self
                .vars
                .get(var)
                .cloned()
                .or_else(palette)
                .or_else(|| fallback.map(str::to_string))?;
            value.replace_range(start..=end, &replacement);
        }
        Some(value)
    }

    fn color(&self, name: &str) -> Hsla {
        self.var(name).unwrap_or_else(|| {
            eprintln!("theme: unresolved {name}");
            gpui::transparent_black()
        })
    }
}

fn matching_paren(s: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in s.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

pub fn load(app_theme_id: Option<&str>, custom_themes_json: Option<&str>) -> Tokens {
    let base: BaseTokens = serde_json::from_str(include_str!("../../../assets/theme-base.json")).unwrap();
    let mut themes: Vec<AppThemeDef> = serde_json::from_str(include_str!("../../../assets/themes.json")).unwrap();
    if let Some(custom) = custom_themes_json.and_then(|j| serde_json::from_str::<Vec<AppThemeDef>>(j).ok()) {
        themes.extend(custom);
    }
    let selected = app_theme_id.and_then(|id| themes.iter().find(|t| t.id == id));
    let dark = match (selected, app_theme_id) {
        (Some(theme), _) => theme.base != "light",
        (None, Some("light")) => false,
        _ => true,
    };

    // `.dark` only overrides `:root`, so start from light and layer on top.
    let mut vars = base.light.clone();
    if dark {
        vars.extend(base.dark.clone());
    }
    if let Some(theme) = selected {
        vars.extend(theme.colors.clone());
    }

    let mut t = Tokens {
        dark,
        vars,
        background: Hsla::default(),
        foreground: Hsla::default(),
        card: Hsla::default(),
        popover: Hsla::default(),
        primary: Hsla::default(),
        muted: Hsla::default(),
        muted_foreground: Hsla::default(),
        accent: Hsla::default(),
        accent_foreground: Hsla::default(),
        destructive: Hsla::default(),
        border: Hsla::default(),
        input: Hsla::default(),
        ring: Hsla::default(),
        sidebar: Hsla::default(),
        studio_bg: Hsla::default(),
        studio_border: Hsla::default(),
        studio_header_bg: Hsla::default(),
        studio_row_hover: Hsla::default(),
        studio_selection: Hsla::default(),
        radius: 10.,
    };
    t.background = t.color("--background");
    t.foreground = t.color("--foreground");
    t.card = t.color("--card");
    t.popover = t.color("--popover");
    t.primary = t.color("--primary");
    t.muted = t.color("--muted");
    t.muted_foreground = t.color("--muted-foreground");
    t.accent = t.color("--accent");
    t.accent_foreground = t.color("--accent-foreground");
    t.destructive = t.color("--destructive");
    t.border = t.color("--border");
    t.input = t.color("--input");
    t.ring = t.color("--ring");
    t.sidebar = t.color("--sidebar");
    t.studio_bg = t.color("--studio-bg");
    t.studio_border = t.color("--studio-border");
    t.studio_header_bg = t.color("--studio-header-bg");
    t.studio_row_hover = t.color("--studio-row-hover");
    t.studio_selection = t.color("--studio-selection");
    if let Some(rem) = t.resolve("--radius").and_then(|r| r.strip_suffix("rem").and_then(|n| n.parse::<f32>().ok())) {
        t.radius = rem * 16.;
    }
    t
}

/// Install tokens as a global and map them onto gpui-component's theme so
/// library widgets (editor, table, menus) match the hand-built screens.
pub fn install(tokens: Tokens, cx: &mut App) {
    use gpui_component::theme::{Theme, ThemeMode};
    LIGHT.store(!tokens.dark, std::sync::atomic::Ordering::Relaxed);
    Theme::change(if tokens.dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    let theme = Theme::global_mut(cx);
    let c = &mut theme.colors;
    c.background = tokens.background;
    c.foreground = tokens.foreground;
    c.border = tokens.border;
    c.input = tokens.input;
    c.ring = tokens.ring;
    c.muted = tokens.muted;
    c.muted_foreground = tokens.muted_foreground;
    c.accent = tokens.accent;
    c.accent_foreground = tokens.accent_foreground;
    c.popover = tokens.popover;
    c.popover_foreground = tokens.foreground;
    c.primary = tokens.primary;
    c.primary_foreground = tokens.var_or("--primary-foreground", gpui::white());
    c.danger = tokens.destructive;
    c.sidebar = tokens.sidebar;
    c.list = tokens.studio_bg;
    c.list_head = tokens.var("--table-header-bg").unwrap_or(tokens.studio_header_bg);
    c.list_hover = tokens.studio_row_hover;
    c.list_active = tokens.studio_selection;
    c.list_even = tokens.studio_bg;
    c.table = tokens.studio_bg;
    c.table_head = c.list_head;
    c.table_hover = tokens.studio_row_hover;
    c.table_active = tokens.studio_selection;
    c.table_even = tokens.studio_bg;
    c.table_row_border = tokens.studio_border;
    c.selection = tokens.studio_selection;
    theme.radius = gpui::px(tokens.radius);
    theme.font_family = SANS.into();
    theme.mono_font_family = MONO.into();
    cx.set_global(tokens);
}

/// `--font-sans` resolves to SF Pro on macOS. `--font-mono` is "Geist Mono",
/// "SFMono-Regular", Menlo, …; neither of the first two is installed and
/// WebKit doesn't map SFMono-Regular, so the old app renders Menlo.
pub const SANS: &str = ".SystemUIFont";
pub const MONO: &str = "Menlo";

pub trait ActiveTokens {
    fn tokens(&self) -> &Tokens;
}

impl ActiveTokens for App {
    fn tokens(&self) -> &Tokens {
        self.global::<Tokens>()
    }
}

// ---- CSS color parsing -------------------------------------------------------

pub fn parse_color(input: &str) -> Option<Hsla> {
    let s = input.trim().to_ascii_lowercase();
    if s == "transparent" {
        return Some(gpui::transparent_black());
    }
    if let Some(hex) = s.strip_prefix('#') {
        return parse_hex(hex).map(Into::into);
    }
    let (func, args) = s.split_once('(')?;
    let args = args.strip_suffix(')')?;
    let (channels, alpha) = split_alpha(args);
    let alpha = alpha.map_or(Some(1.), |a| parse_number_or_pct(&a, 1.))?;
    match func.trim() {
        "rgb" | "rgba" => {
            let v: Vec<f32> = channels.iter().map(|c| parse_number_or_pct(c, 255.)).collect::<Option<_>>()?;
            Some(Rgba { r: v[0] / 255., g: v[1] / 255., b: v[2] / 255., a: alpha }.into())
        }
        "hsl" | "hsla" => {
            let h = channels.first()?.trim_end_matches("deg").parse::<f32>().ok()?;
            let sat = parse_number_or_pct(channels.get(1)?, 100.)? / 100.;
            let light = parse_number_or_pct(channels.get(2)?, 100.)? / 100.;
            Some(gpui::hsla(h / 360., sat, light, alpha))
        }
        "oklch" => {
            let l = parse_number_or_pct(channels.first()?, 1.)?;
            let c = channels.get(1)?.parse::<f32>().ok()?;
            let h = channels.get(2).map_or(Some(0.), |h| h.trim_end_matches("deg").parse::<f32>().ok())?;
            Some(oklch_to_rgba(l, c, h, alpha).into())
        }
        _ => None,
    }
}

/// Split "r g b / a", "r, g, b, a" or "r g b" into channels and optional alpha.
fn split_alpha(args: &str) -> (Vec<String>, Option<String>) {
    let (main, alpha) = match args.split_once('/') {
        Some((m, a)) => (m, Some(a.trim().to_string())),
        None => (args, None),
    };
    let mut parts: Vec<String> = main
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    let alpha = alpha.or_else(|| (parts.len() == 4).then(|| parts.pop().unwrap()));
    (parts, alpha)
}

fn parse_number_or_pct(s: &str, scale: f32) -> Option<f32> {
    match s.trim().strip_suffix('%') {
        Some(p) => Some(p.parse::<f32>().ok()? / 100. * scale),
        None => s.trim().parse().ok(),
    }
}

fn parse_hex(hex: &str) -> Option<Rgba> {
    let expand = |s: &str| -> String { s.chars().flat_map(|c| [c, c]).collect() };
    let full = match hex.len() {
        3 | 4 => expand(hex),
        6 | 8 => hex.to_string(),
        _ => return None,
    };
    let byte = |i: usize| u8::from_str_radix(&full[i..i + 2], 16).ok().map(|b| b as f32 / 255.);
    Some(Rgba {
        r: byte(0)?,
        g: byte(2)?,
        b: byte(4)?,
        a: if full.len() == 8 { byte(6)? } else { 1. },
    })
}

fn oklch_to_rgba(l: f32, c: f32, h: f32, a: f32) -> Rgba {
    let (sin, cos) = h.to_radians().sin_cos();
    let (oa, ob) = (c * cos, c * sin);
    let l_ = (l + 0.396_337_78 * oa + 0.215_803_76 * ob).powi(3);
    let m_ = (l - 0.105_561_346 * oa - 0.063_854_17 * ob).powi(3);
    let s_ = (l - 0.089_484_18 * oa - 1.291_485_5 * ob).powi(3);
    let lin = [
        4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_,
        -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_,
        -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_,
    ];
    let gamma = |x: f32| {
        let x = x.clamp(0., 1.);
        if x <= 0.003_130_8 { 12.92 * x } else { 1.055 * x.powf(1. / 2.4) - 0.055 }
    };
    Rgba { r: gamma(lin[0]), g: gamma(lin[1]), b: gamma(lin[2]), a }
}

/// `#rrggbb` + alpha byte, like the `${tone}1a` trick used for tag badges.
pub fn with_alpha(color: Hsla, alpha: f32) -> Hsla {
    Hsla { a: color.a * alpha, ..color }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rgb(c: Hsla) -> (u8, u8, u8) {
        let r: Rgba = c.into();
        ((r.r * 255.).round() as u8, (r.g * 255.).round() as u8, (r.b * 255.).round() as u8)
    }

    #[test]
    fn parses_css_colors() {
        assert_eq!(rgb(parse_color("#111113").unwrap()), (0x11, 0x11, 0x13));
        assert_eq!(rgb(parse_color("rgba(59, 130, 246, 0.18)").unwrap()), (59, 130, 246));
        assert_eq!(rgb(parse_color("oklch(1 0 0)").unwrap()), (255, 255, 255));
        assert_eq!(rgb(parse_color("oklch(0.145 0 0)").unwrap()), (10, 10, 10));
    }

    #[test]
    fn resolves_rexadb_dark() {
        let t = load(Some("rexadb-dark"), None);
        assert!(t.dark);
        assert_eq!(rgb(t.background), (0x11, 0x11, 0x13));
        assert_eq!(rgb(t.studio_border), (0x36, 0x3a, 0x3f));
        assert_eq!(t.radius, 10.);
    }

    #[test]
    fn light_theme_text_is_readable() {
        let lum = |c: Hsla| {
            let r: Rgba = c.into();
            let f = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126 * f(r.r) + 0.7152 * f(r.g) + 0.0722 * f(r.b)
        };
        let contrast = |a: Hsla, b: Hsla| {
            let (a, b) = (lum(a), lum(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        let t = load(Some("light"), None);
        assert!(!t.dark);
        for (name, fg, bg) in [
            ("text", t.foreground, t.background),
            ("muted text", t.muted_foreground, t.background),
            ("muted text on the sidebar", t.muted_foreground, t.sidebar),
            ("button text", t.var("--primary-foreground").unwrap(), t.primary),
            ("links", t.primary, t.background),
            ("errors", t.destructive, t.background),
        ] {
            assert!(contrast(fg, bg) >= 4.5, "{name}: {:.2}", contrast(fg, bg));
        }
    }
}

/// A Tailwind v4 palette color by name, e.g. `tw("emerald-400")`, `tw("white")`.
pub fn tw(name: &str) -> Hsla {
    palette()
        .get(name)
        .and_then(|v| parse_color(v))
        .unwrap_or_else(|| panic!("unknown tailwind color {name}"))
}

fn palette() -> &'static HashMap<String, String> {
    use std::sync::OnceLock;
    static PALETTE: OnceLock<HashMap<String, String>> = OnceLock::new();
    PALETTE.get_or_init(|| serde_json::from_str(include_str!("../../../assets/tailwind-colors.json")).unwrap())
}

/// CSS `color-mix(in srgb, a p%, b)`.
pub fn mix(a: Hsla, p: f32, b: Hsla) -> Hsla {
    let (x, y): (Rgba, Rgba) = (a.into(), b.into());
    let q = 1. - p;
    let alpha = x.a * p + y.a * q;
    if alpha == 0. {
        return gpui::transparent_black();
    }
    let ch = |cx: f32, cy: f32| (cx * x.a * p + cy * y.a * q) / alpha;
    Rgba { r: ch(x.r, y.r), g: ch(x.g, y.g), b: ch(x.b, y.b), a: alpha }.into()
}

/// `white/[0.07]` etc.
pub fn white(alpha: f32) -> Hsla {
    gpui::hsla(0., 0., 1., alpha)
}

/// Whether the installed theme is a light one, for the two helpers below (they are
/// called where no `Tokens` is at hand).
static LIGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A neutral overlay for hovers, selections and hairlines: `white(alpha)` on dark
/// themes, a cool ink at nearly the same strength on light ones.
pub fn veil(alpha: f32) -> Hsla {
    if LIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        gpui::hsla(220. / 360., 0.3, 0.2, alpha * 0.8)
    } else {
        white(alpha)
    }
}

/// A Tailwind color for text and icons. Name the shade meant for dark themes
/// (100–500); light themes get one dark enough to read on white.
pub fn ink(name: &str) -> Hsla {
    if LIGHT.load(std::sync::atomic::Ordering::Relaxed) {
        if let Some((hue, shade)) = name.rsplit_once('-') {
            let shade = if shade == "400" { "600" } else { "700" };
            return tw(&format!("{hue}-{shade}"));
        }
    }
    tw(name)
}

/// `.tui-mode` (globals.css): flat terminal palette derived from the theme's
/// foreground/background and `--radius: 0`. The studio shell switches the font to
/// mono. (`.tui-mode * { border-radius: 0 }` on fixed Tailwind radii is not emulated.)
pub fn apply_tui_mode(mut t: Tokens) -> Tokens {
    let (fg, bg) = (t.foreground, t.background);
    let css = |c: Hsla| {
        let r: Rgba = c.into();
        let b = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
        format!("#{:02x}{:02x}{:02x}{:02x}", b(r.r), b(r.g), b(r.b), b(r.a))
    };
    let tint = |p: f32| mix(fg, p, bg);
    let border = tint(0.18);
    let muted_fg = mix(fg, 0.65, gpui::transparent_black());
    let set: Vec<(&str, Hsla)> = vec![
        ("--card", bg),
        ("--card-foreground", fg),
        ("--popover", bg),
        ("--popover-foreground", fg),
        ("--secondary", tint(0.06)),
        ("--secondary-foreground", fg),
        ("--muted", tint(0.04)),
        ("--muted-foreground", muted_fg),
        ("--accent", tint(0.06)),
        ("--accent-foreground", fg),
        ("--border", border),
        ("--input", border),
        ("--ring", fg),
        ("--studio-bg", bg),
        ("--studio-border", border),
        ("--studio-header-bg", bg),
        ("--table-header-bg", bg),
        ("--studio-row-hover", tint(0.08)),
        ("--studio-selection", tint(0.18)),
    ];
    for (name, color) in set {
        t.vars.insert(name.to_string(), css(color));
    }
    t.vars.insert("--radius".into(), "0rem".into());
    t.card = bg;
    t.popover = bg;
    t.muted = tint(0.04);
    t.muted_foreground = muted_fg;
    t.accent = tint(0.06);
    t.accent_foreground = fg;
    t.border = border;
    t.input = border;
    t.ring = fg;
    t.studio_bg = bg;
    t.studio_border = border;
    t.studio_header_bg = bg;
    t.studio_row_hover = tint(0.08);
    t.studio_selection = tint(0.18);
    t.radius = 0.;
    t
}

static TUI_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether [`load`] results should get [`apply_tui_mode`] (`tuiMode` setting).
pub fn tui_mode_enabled() -> bool {
    TUI_MODE.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn set_tui_mode(on: bool) {
    TUI_MODE.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// [`load`] with the TUI palette applied when `tuiMode` is on.
pub fn load_effective(app_theme_id: Option<&str>, custom_themes_json: Option<&str>) -> Tokens {
    let t = load(app_theme_id, custom_themes_json);
    if tui_mode_enabled() {
        apply_tui_mode(t)
    } else {
        t
    }
}
