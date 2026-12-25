//! First run: name and appearance, then a first database. The right side is the
//! real studio with a sample shop table open, so it always matches the app and
//! follows the theme picked on the left.

use crate::{providers, sample, widgets};
use gpui::{
    div, ease_out_quint, prelude::*, px, Animation, AnimationExt, AnyElement, AnyView, App, Context, Entity, FontWeight, Focusable, Hsla, KeyDownEvent, MouseButton, SharedString, Stateful,
    Subscription, Window,
};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::Icon;
use rexa_core::Route;
use rexa_settings::model::{SettingsModel, DEFAULT_DARK_THEME_ID};
use rexa_ui::{toast, with_alpha, ActiveTokens, Button, ButtonSize, IconName, TextInput, Tokens, Tw};
use std::time::Duration;

const THEMES: [(&str, &str); 5] = [("system", "System"), ("light", "Light"), (DEFAULT_DARK_THEME_ID, "Dark"), ("zinc-dark-white", "Zinc"), ("void-blue", "Void Blue")];
const PROVIDERS: [&str; 7] = ["postgresql", "supabase", "neon", "mysql", "sqlite", "mongodb", "redis"];
const FORM_W: f32 = 392.;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    You,
    Database,
}

pub struct Onboarding {
    step: Step,
    name: Entity<InputState>,
    url: Entity<InputState>,
    /// The studio on the right, once the sample file is ready.
    preview: Option<AnyView>,
    /// (id, label, light half, main tokens)
    themes: Vec<(&'static str, &'static str, Option<Tokens>, Tokens)>,
    opening_sample: bool,
    _subs: Vec<Subscription>,
}

impl Onboarding {
    pub fn new(route: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stored = rexa_settings::profile::local_display_name();
        let name = widgets::input_state(window, cx, &if stored.is_empty() { account_name() } else { stored }, "Your name");
        let url = widgets::input_state(window, cx, "", "postgresql://user:password@host:5432/database");
        let subs = vec![
            cx.subscribe(&name, |_, _, _: &InputEvent, cx| cx.notify()),
            cx.subscribe(&url, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        let file = cx.background_executor().spawn(async { sample::file() });
        cx.spawn_in(window, async move |this, cx| {
            // Without the file the panel just stays empty; setup itself doesn't need it.
            let Ok(path) = file.await else { return };
            this.update_in(cx, |this, window, cx| {
                let route = Route::ConnectionScreen(format!("studio-preview:{}", path.display()));
                this.preview = rexa_core::Registry::build_screen(&route, window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        let load = |id: &str| rexa_ui::theme::load(Some(id), None);
        let themes = THEMES
            .iter()
            .map(|(id, label)| if *id == "system" { (*id, *label, Some(load("light")), load(DEFAULT_DARK_THEME_ID)) } else { (*id, *label, None, load(id)) })
            .collect();
        let step = if route == "onboarding:database" { Step::Database } else { Step::You };
        // Tab only moves on from something focused.
        let first = if step == Step::You { &name } else { &url };
        first.update(cx, |s, cx| s.focus(window, cx));
        Self { step, name, url, preview: None, themes, opening_sample: false, _subs: subs }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<Self>) {
        self.step = step;
        if step == Step::Database {
            self.url.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }

    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = widgets::value(&self.name, cx);
        match rexa_settings::profile::activate_local(&name) {
            Ok(()) => {
                rexa_settings::persist::local_set(rexa_settings::startup::ONBOARDING_COMPLETE_KEY, "1").ok();
                self.go(Step::Database, window, cx);
            }
            Err(e) => {
                toast::error(format!("Could not save your profile: {e:#}"), cx);
            }
        }
    }

    fn detected(&self, cx: &App) -> Option<String> {
        let url = widgets::value(&self.url, cx);
        let url = url.trim();
        (url.contains("://")).then(|| providers::detect(url, None)).flatten()
    }

    fn connect_url(&mut self, cx: &mut Context<Self>) {
        let url = widgets::value(&self.url, cx).trim().to_string();
        match self.detected(cx) {
            Some(provider) => {
                cx.set_global(crate::home::PendingUrl(url));
                rexa_core::navigate(Route::ConnectionScreen(format!("new-form:{provider}")), cx);
            }
            None => {
                toast::error("That doesn't look like a connection URL. It should start with something like postgresql:// or mysql://.", cx);
            }
        }
    }

    fn open_sample(&mut self, cx: &mut Context<Self>) {
        if self.opening_sample {
            return;
        }
        self.opening_sample = true;
        cx.notify();
        let task = cx.background_executor().spawn(async { sample::ensure() });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.opening_sample = false;
                match result {
                    Ok(id) => rexa_core::navigate(Route::Studio(id), cx),
                    Err(e) => {
                        toast::error(format!("Could not create the sample database: {e:#}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- form ----

    fn render_you(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let current = SettingsModel::global(cx).read(cx).app_theme_id.clone();
        let mut tiles = div().flex().gap(px(10.));
        for (id, label, light, main) in &self.themes {
            let (id, selected) = (*id, current == *id);
            tiles = tiles.child(
                div()
                    .id(SharedString::from(format!("onboarding-theme-{id}")))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .cursor_pointer()
                    .tab_index(0)
                    .rounded(px(10.))
                    .focus_visible(|s| s.shadow(focus_ring(t)))
                    .on_click(move |_, _, cx| SettingsModel::global(cx).update(cx, |m, cx| m.set_app_theme(id, cx)))
                    .child(
                        // The ring sits outside the swatch so it never hides its colors.
                        div()
                            .w_full()
                            .p(px(2.))
                            .rounded(px(10.))
                            .border_2()
                            .border_color(if selected { t.primary } else { gpui::transparent_black() })
                            .hover(|s| if selected { s } else { s.border_color(with_alpha(t.foreground, 0.2)) })
                            .child(swatch(light.as_ref(), main)),
                    )
                    .child(div().tw_text_xs().whitespace_nowrap().text_color(if selected { t.foreground } else { quiet(t) }).child(*label)),
            );
        }
        div()
            .flex()
            .flex_col()
            .child(heading("Set up RexaDB", "No account needed. Sign in later if you want to sync.", t))
            .child(field_label("Your name").mt(px(32.)))
            .child(text_field(&self.name, t))
            .child(field_label("Appearance").mt(px(24.)))
            .child(tiles)
            .child(
                div().mt(px(32.)).child(
                    primary_button("onboarding-continue", "Continue", t).on_click(cx.listener(|this, _, window, cx| this.save_profile(window, cx))),
                ),
            )
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .tw_text_sm()
                    .text_color(quiet(t))
                    .child("Already have an account?")
                    .child(text_button("onboarding-sign-in", t).label("Sign in").on_click(|_, _, cx| rexa_core::navigate(Route::Auth, cx))),
            )
            .into_any_element()
    }

    fn render_database(&self, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let detected = self.detected(cx);
        let tile = |id: &'static str, label: &'static str, art: AnyElement| {
            div()
                .id(SharedString::from(format!("onboarding-db-{id}")))
                .h(px(72.))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .tw_rounded_lg()
                .border_1()
                .border_color(t.studio_border)
                .cursor_pointer()
                .tab_index(0)
                .hover(|s| s.bg(t.studio_row_hover))
                .focus_visible(|s| s.shadow(focus_ring(t)))
                .child(art)
                .child(div().tw_text_xs().whitespace_nowrap().child(label))
        };
        let mut grid = div().grid().grid_cols(4).gap(px(8.));
        for id in PROVIDERS {
            let label = providers::card(id).map_or(id, |c| c.label);
            grid = grid.child(
                tile(id, label, widgets::provider_logo(id, 22., cx))
                    .on_click(move |_, _, cx| rexa_core::navigate(Route::ConnectionScreen(format!("new-form:{id}")), cx)),
            );
        }
        grid = grid.child(
            tile("all", "All types", Icon::new(IconName::Ellipsis).size(px(22.)).text_color(quiet(t)).into_any_element())
                .on_click(|_, _, cx| rexa_core::navigate(Route::ConnectionScreen("new-select".into()), cx)),
        );
        let note = match &detected {
            Some(p) => format!("{} connection. You can check the details before saving.", providers::card(p).map_or(p.as_str(), |c| c.label)),
            None => "We'll recognize the database type for you.".into(),
        };
        div()
            .flex()
            .flex_col()
            .child(heading("Connect a database", "Paste a connection URL, or pick a type and fill in the details.", t))
            .child(field_label("Connection URL").mt(px(32.)))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(div().flex_1().min_w_0().child(text_field(&self.url, t)))
                    .child(
                        Button::new("onboarding-connect")
                            .size(ButtonSize::Lg)
                            .label("Connect")
                            .disabled(detected.is_none())
                            .on_click(cx.listener(|this, _, _, cx| this.connect_url(cx))),
                    ),
            )
            .child(div().mt(px(8.)).tw_text_xs().text_color(quiet(t)).child(note))
            .child(field_label("Database type").mt(px(24.)))
            .child(grid)
            .child(
                div()
                    .id("onboarding-sample")
                    .mt(px(24.))
                    .px(px(14.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .tw_rounded_lg()
                    .bg(with_alpha(t.primary, if t.dark { 0.16 } else { 0.1 }))
                    .cursor_pointer()
                    .tab_index(0)
                    .hover(|s| s.bg(with_alpha(t.primary, if t.dark { 0.24 } else { 0.16 })))
                    .focus_visible(|s| s.shadow(focus_ring(t)))
                    .on_click(cx.listener(|this, _, _, cx| this.open_sample(cx)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(if self.opening_sample { "Opening the sample shop\u{2026}" } else { "Try the sample shop" }))
                            .child(div().tw_text_xs().text_color(quiet(t)).child("Customers, products and orders in a local SQLite file.")),
                    )
                    .child(Icon::new(IconName::ArrowRight).size_4()),
            )
            .child(
                div()
                    .mt(px(16.))
                    .flex()
                    .justify_between()
                    .child(text_button("onboarding-back", t).icon(IconName::ArrowLeft).label("Back").on_click(cx.listener(|this, _, w, cx| this.go(Step::You, w, cx))))
                    .child(text_button("onboarding-skip", t).label("Skip for now").on_click(|_, _, cx| rexa_core::navigate(Route::Connections, cx))),
            )
            .into_any_element()
    }

    // ---- preview ----

    /// The real studio on the sample shop, at full size, running off the right edge.
    fn render_preview(&self, t: &Tokens) -> AnyElement {
        const INSET: f32 = 40.;
        let light = |x: f32, color: u32| div().absolute().left(px(x)).top(px(16.)).size(px(14.)).rounded_full().bg(gpui::rgb(color));
        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .rounded(px(12.))
            .bg(rexa_ui::theme::mix(t.primary, if t.dark { 0.16 } else { 0.14 }, t.studio_bg))
            .child(
                div()
                    .absolute()
                    .left(px(INSET))
                    .top(px(INSET))
                    .bottom(px(INSET))
                    .w_full()
                    .min_w(px(1200.))
                    .rounded(px(16.))
                    .bg(t.studio_bg)
                    .shadow_xl()
                    .children(self.preview.clone())
                    // The window buttons macOS draws over the studio's header.
                    .when(cfg!(target_os = "macos"), |d| d.child(light(14., 0xff5f57)).child(light(37., 0xfebc2e)).child(light(60., 0x28c840)))
                    .child(div().absolute().inset_0().rounded(px(16.)).border_1().border_color(t.studio_border)),
            )
            // Look, don't touch: clicks, hovers and scrolling stop here.
            .child(div().id("onboarding-preview-shield").absolute().inset_0().occlude())
            .into_any_element()
    }
}

impl Render for Onboarding {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (body, key) = match self.step {
            Step::You => (self.render_you(&t, cx), "onboarding-you"),
            Step::Database => (self.render_database(&t, cx), "onboarding-database"),
        };
        div()
            .id("onboarding")
            .size_full()
            .relative()
            .flex()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                // Only from a text field: buttons and tiles handle Enter themselves.
                if e.keystroke.key != "enter" {
                    return;
                }
                if this.step == Step::You && this.name.read(cx).focus_handle(cx).is_focused(window) {
                    this.save_profile(window, cx);
                } else if this.step == Step::Database && this.url.read(cx).focus_handle(cx).is_focused(window) {
                    this.connect_url(cx);
                }
            }))
            .child(
                div().id("onboarding-form").w(px(FORM_W + 96.)).flex_shrink_0().h_full().overflow_y_scroll().child(
                    div().min_h_full().px(px(48.)).py(px(56.)).flex().flex_col().justify_center().child(
                        div()
                            .w(px(FORM_W))
                            .child(body)
                            .with_animation(key, Animation::new(Duration::from_millis(280)).with_easing(ease_out_quint()), |d, v| d.opacity(v).mt(px(10. * (1. - v)))),
                    ),
                ),
            )
            .child(div().flex_1().min_w_0().h_full().py(px(12.)).pr(px(12.)).flex().child(self.render_preview(&t)))
            .child(
                // The window has no title bar of its own; keep the top strip draggable.
                div().id("onboarding-drag").absolute().top_0().left_0().right_0().h_9().on_mouse_down(MouseButton::Left, |e, window, _| {
                    if e.click_count == 2 {
                        window.titlebar_double_click();
                    } else {
                        window.start_window_move();
                    }
                }),
            )
    }
}

// ---- pieces ----

/// Secondary text. `--muted-foreground` is too faint for text people must read.
fn quiet(t: &Tokens) -> Hsla {
    with_alpha(t.foreground, 0.7)
}

/// Keyboard focus: a ring set off by a gap, so it reads apart from the selected
/// theme's border and on filled buttons. Shadows paint in order, the gap on top.
fn focus_ring(t: &Tokens) -> Vec<gpui::BoxShadow> {
    let ring = |spread: f32, color: Hsla| gpui::BoxShadow { spread_radius: px(spread), ..rexa_ui::popup::ring(color) };
    vec![ring(4., t.ring), ring(2., t.studio_bg)]
}

fn on_primary(t: &Tokens) -> Hsla {
    t.var_or("--primary-foreground", t.background)
}

fn heading(title: &'static str, detail: &'static str, t: &Tokens) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(div().text_size(px(28.)).line_height(px(34.)).font_weight(FontWeight::SEMIBOLD).child(rexa_ui::tight(title)))
        .child(div().tw_text_sm().line_height(px(20.)).text_color(quiet(t)).child(detail))
}

fn field_label(text: &'static str) -> gpui::Div {
    div().mb(px(8.)).tw_text_sm().font_weight(FontWeight::MEDIUM).child(text)
}

/// The app's text field with a visible fill: these are the main thing on the page.
fn text_field(state: &Entity<InputState>, t: &Tokens) -> TextInput {
    TextInput::new(state).h(36.).bg(if t.dark { with_alpha(t.foreground, 0.06) } else { t.background })
}

fn text_button(id: &'static str, t: &Tokens) -> Button {
    Button::new(id).ghost().size(ButtonSize::Sm).colors(gpui::transparent_black(), t.studio_row_hover, t.foreground)
}

fn primary_button(id: &'static str, label: &'static str, t: &Tokens) -> Stateful<gpui::Div> {
    div()
        .id(id)
        .h(px(36.))
        .w_full()
        .flex()
        .items_center()
        .justify_center()
        .tw_rounded_lg()
        .bg(t.primary)
        .text_color(on_primary(t))
        .tw_text_sm()
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .tab_index(0)
        .hover(|s| s.bg(with_alpha(t.primary, 0.88)))
        .focus_visible(|s| s.shadow(focus_ring(t)))
        .child(label)
}

/// A thumbnail drawn in a theme's own colors. System shows light and dark halves.
fn swatch(light: Option<&Tokens>, main: &Tokens) -> gpui::Div {
    let pane = |t: &Tokens| {
        let bar = |w: f32, c: Hsla| div().h(px(4.)).w(px(w)).rounded_full().bg(c);
        div()
            .flex_1()
            .h_full()
            .overflow_hidden()
            .bg(t.studio_bg)
            .pt(px(10.))
            .pl(px(8.))
            .flex()
            .flex_col()
            .gap(px(5.))
            .child(bar(18., t.primary))
            .child(bar(34., with_alpha(t.foreground, 0.55)))
            .child(bar(26., with_alpha(t.foreground, 0.25)))
    };
    div().h(px(46.)).w_full().flex().overflow_hidden().rounded(px(6.)).border_1().border_color(main.studio_border)
        .children(light.map(|l| pane(l).rounded_l(px(5.))))
        .child(pane(main).rounded_r(px(5.)).when(light.is_none(), |d| d.rounded_l(px(5.))))
}

/// The computer account's full name, to save typing. Falls back to the login name.
fn account_name() -> String {
    #[cfg(target_os = "macos")]
    if let Ok(out) = std::process::Command::new("/usr/bin/id").arg("-F").output() {
        let full = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if out.status.success() && !full.is_empty() {
            return full;
        }
    }
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}
