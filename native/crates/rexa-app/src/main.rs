//! RexaDB native: window setup and route → screen dispatch. All screens come
//! from feature crates via `rexa_core::Registry`.

// Without this Windows opens a terminal beside the app, and closing it kills the app.
// Debug builds keep it for their log output.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod open_target;

use gpui::{
    div, point, prelude::*, px, size, AnyView, App, AppContext, Bounds, Context, KeyDownEvent, Subscription,
    TitlebarOptions, Window, WindowBounds, WindowOptions,
};
use gpui_component::Root;
use rexa_core::{navigator, Registry, Route, RouteChanged};
use rexa_ui::{window_chrome, ActiveTokens};

struct AppRoot {
    route: Route,
    view: Option<AnyView>,
    _nav: Subscription,
    _settings: Subscription,
}

impl AppRoot {
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if event.keystroke.key.eq_ignore_ascii_case("q") && modifiers.platform && !modifiers.shift && !modifiers.alt && !modifiers.control {
            cx.quit();
            cx.stop_propagation();
        }
    }

    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let nav = navigator(cx);
        let sub = cx.subscribe_in(&nav, window, |this, nav, _: &RouteChanged, window, cx| {
            this.route = nav.read(cx).route.clone();
            this.view = Registry::build_screen(&this.route, window, cx);
            cx.notify();
        });
        let settings = rexa_settings::model::SettingsModel::global(cx);
        // `data-button-style` is applied at boot (SettingsModel::set only covers changes).
        let button_style = settings.read(cx).str("buttonStyle");
        rexa_ui::button::set_global_style(&button_style, cx);
        let settings_sub = cx.observe(&settings, |_, _, cx| cx.notify());
        let route = nav.read(cx).route.clone();
        let view = Registry::build_screen(&route, window, cx);
        Self { route, view, _nav: sub, _settings: settings_sub }
    }
}

/// Whether the screen has its own top bar with the window buttons. The rest get a
/// plain strip above them where the OS draws no buttons.
fn has_title_bar(route: &Route) -> bool {
    match route {
        Route::Auth | Route::Team => false,
        Route::ConnectionScreen(s) => {
            !matches!(s.as_str(), "settings" | "profile" | "cloud-sync" | "compare" | "accept-invite" | "team-invite" | "ui-gallery") && !s.starts_with("dev-sql")
        }
        _ => true,
    }
}

impl Render for AppRoot {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens();
        let model = rexa_settings::model::SettingsModel::read(cx);
        let translucent = model.is_some_and(|m| m.bool("noiseBgTranslucent"));
        let zoom = model.map_or(100., |m| m.num("appZoom") as f32).clamp(50., 200.);
        window.set_rem_size(px(16. * zoom / 100.));
        window.set_background_appearance(if translucent { gpui::WindowBackgroundAppearance::Blurred } else { gpui::WindowBackgroundAppearance::Opaque });
        div()
            .size_full()
            .capture_key_down(cx.listener(Self::on_key))
            .bg(if translucent { gpui::transparent_black() } else { t.studio_bg })
            .text_color(t.foreground)
            .font_family(rexa_ui::app_font::family(cx))
            .when(window_chrome::draws_controls(window) && !has_title_bar(&self.route), |el| {
                el.flex().flex_col().child(window_chrome::title_strip(window, cx))
            })
            .children(self.view.clone().map(|view| div().flex_1().min_h_0().size_full().child(view)))
            .when(self.view.is_none(), |el| {
                el.flex().items_center().justify_center().child(format!("No screen registered for {:?}", self.route))
            })
    }
}

/// The old app's `<body class="antialiased">` (-webkit-font-smoothing: antialiased)
/// turns off macOS font smoothing, which otherwise thickens glyph strokes. GPUI
/// smooths unless this app's `AppleFontSmoothing` preference is 0, so set it before
/// the text system first reads it (it caches the value).
fn disable_font_smoothing() {
    #[cfg(target_os = "macos")]
    unsafe {
        use core_foundation_sys::base::{kCFAllocatorDefault, CFRelease};
        use core_foundation_sys::number::{kCFNumberSInt32Type, CFNumberCreate};
        use core_foundation_sys::preferences::{kCFPreferencesCurrentApplication, CFPreferencesSetAppValue};
        use core_foundation_sys::string::{kCFStringEncodingUTF8, CFStringCreateWithCString};
        let key = CFStringCreateWithCString(kCFAllocatorDefault, c"AppleFontSmoothing".as_ptr(), kCFStringEncodingUTF8);
        let zero: i32 = 0;
        let value = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &zero as *const i32 as *const _);
        CFPreferencesSetAppValue(key, value as _, kCFPreferencesCurrentApplication);
        CFRelease(value as _);
        CFRelease(key as _);
    }
}

fn main() {
    let start = std::time::Instant::now();
    let trace = std::env::var_os("REXA_TRACE_STARTUP").is_some();
    let mark = move |phase: &str| {
        if trace {
            eprintln!("startup {phase} {:.2} ms", start.elapsed().as_secs_f64() * 1000.);
        }
    };
    // `rexadb --mcp`: the RexaDB MCP stdio server (lib/agents/mcp/external-stdio.ts).
    if std::env::args().any(|a| a == "--mcp") {
        if let Err(e) = rexa_ai::mcp::run_stdio() {
            eprintln!("[rexadb-mcp] fatal: {e:#}");
            std::process::exit(1);
        }
        return;
    }
    // `rexadb --agent-mcp`: per-turn MCP server for Agents CLI harnesses (lib/agents/mcp/stdio.ts).
    if std::env::args().any(|a| a == "--agent-mcp") { return rexa_ai::agent_mcp::run_stdio().unwrap_or_else(|e| { eprintln!("[rexadb-mcp] fatal: {e:#}"); std::process::exit(1) }); }
    // Shaders and pipelines build in the background while AppKit starts.
    #[cfg(target_os = "macos")]
    gpui_apple::metal_renderer::prepare_renderer();
    rexa_core::runtime::init();
    disable_font_smoothing();
    // `rexadb open <database-url-or-file-path>` (src-tauri parse_open_target).
    let argv: Vec<String> = std::env::args().collect();
    if let Some(target) = open_target::parse_open_target(&argv, None) {
        open_target::enqueue(&target);
    }
    mark("runtime");
    let app = gpui_platform::application().with_assets(rexa_ui::assets::Assets);
    // Database URLs opened via the registered schemes (`open 'postgres://…'`, browser links).
    app.on_open_urls(|urls| {
        for u in urls {
            open_target::enqueue(&u);
        }
    });
    mark("platform");
    app.run(move |cx: &mut App| {
        mark("launch");
        rexa_ui::init(cx);
        mark("ui");
        let (theme_id, custom, studio) = rexa_store::Store::open()
            .map(|s| (s.setting("app_theme_id").ok().flatten(), s.setting("custom_app_themes").ok().flatten(), s.setting("studio_settings").ok().flatten()))
            .unwrap_or_default();
        // `.tui-mode` on the root (useGlobalStudioSettings → tuiMode).
        let tui = studio.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v.get("tuiMode").and_then(|b| b.as_bool())).unwrap_or(false);
        rexa_ui::theme::set_tui_mode(tui);
        rexa_ui::theme::install(rexa_ui::theme::load_effective(theme_id.as_deref(), custom.as_deref()), cx);

        mark("theme");
        rexa_core::init(cx);
        rexa_connections::init(cx);
        rexa_studio::init(cx);
        rexa_grid::init(cx);
        rexa_sql::init(cx);
        rexa_schema::init(cx);
        rexa_settings::init(cx);
        rexa_ai::init(cx);
        rexa_features::init(cx);
        rexa_providers::init(cx);

        mark("services");
        // Dev aid: REXA_ROUTE=studio:<id> opens a route directly.
        if let Ok(r) = std::env::var("REXA_ROUTE") {
            if let Some(id) = r.strip_prefix("studio:").and_then(|i| i.parse().ok()) {
                rexa_core::navigate(Route::Studio(id), cx);
            } else if let Some(screen) = r.strip_prefix("screen:") {
                rexa_core::navigate(Route::ConnectionScreen(screen.into()), cx);
            }
        }
        // DesktopOpenHandler: drain open requests (launch + while running).
        cx.spawn(async move |cx| loop {
            for target in open_target::take_all() {
                let vault = cx.update(|cx| rexa_core::credential_vault(cx));
                let t2 = target.clone();
                let result = cx.background_executor().spawn(async move { open_target::open_database_target(&t2, vault.as_deref()) }).await;
                cx.update(|cx| match result {
                    Ok((id, name, credentials_updated)) => {
                        if credentials_updated {
                            // The cached driver still holds the old credentials.
                            cx.default_global::<rexa_core::Sessions>().open.remove(&id);
                        }
                        rexa_ui::toast::success(format!("Opened {name}"), cx);
                        rexa_core::navigate(Route::Studio(id), cx);
                    }
                    Err(e) => {
                        rexa_ui::toast::error(format!("Could not open database: {e:#}"), cx);
                    }
                });
            }
            cx.background_executor().timer(std::time::Duration::from_millis(300)).await;
        })
        .detach();
        // Dev aid: REXA_OPEN_VIEW=<view id> opens a studio view tab once the studio is up.
        if let Ok(view) = std::env::var("REXA_OPEN_VIEW") {
            cx.spawn(async move |cx| {
                let secs = std::env::var("REXA_OPEN_VIEW_DELAY").ok().and_then(|s| s.parse().ok()).unwrap_or(2);
                cx.background_executor().timer(std::time::Duration::from_secs(secs)).await;
                // REXA_OPEN_VIEW_PARAMS=<json> passes the tab params (e.g. {"id":"dashboard-<id>"}).
                let params = std::env::var("REXA_OPEN_VIEW_PARAMS").ok().and_then(|p| serde_json::from_str(&p).ok()).unwrap_or(serde_json::Value::Null);
                cx.update(|cx| rexa_core::open_tab(rexa_core::TabSpec::View { view, params }, cx));
            })
            .detach();
        }

        // tauri.conf.json: 1200×800, min 800×600, overlay title bar, traffic lights at (14, 21).
        // REXA_WINDOW_SIZE=WxH overrides the size (for side-by-side comparison with the old app).
        let (w, h) = std::env::var("REXA_WINDOW_SIZE")
            .ok()
            .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))))
            .unwrap_or((1200., 800.));
        let bounds = Bounds::centered(None, size(px(w), px(h)), cx);
        mark("opening");
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(800.), px(600.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("RexaDB".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(14.), px(16.))),
                }),
                ..Default::default()
            },
            |window, cx| {
                mark("window");
                let root = cx.new(|cx| AppRoot::new(window, cx));
                mark("screen");
                if trace {
                    window.on_next_frame(move |_, _| mark("next frame"));
                }
                cx.new(|cx| Root::new(root, window, cx))
            },
        )
        .expect("failed to open the main window");
        mark("opened");
        cx.activate(true);
    });
}
