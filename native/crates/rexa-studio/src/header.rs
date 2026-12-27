//! Port of components/app-shell/modern-vscode-header.tsx (floating title bar:
//! back/forward + connection dropdown + search bar centered, layout toggles on
//! the right), modern-ui-search.tsx, modern-connection-dropdown.tsx,
//! vscode-layout-icons.tsx and customize-layout-popover.tsx (as a menu).

use crate::icons::{self, Ico};
use crate::keybindings;
use crate::menu::{Compact, MenuEntry};
use crate::studio::Studio;
use gpui::{div, PathBuilder, prelude::*, px, AnyElement, Context, MouseButton, SharedString, Window};
use rexa_ui::window_chrome::{window_controls, DragRegion, LEADING_INSET};
use rexa_ui::{with_alpha, ActiveTokens, Tw};

/// Codicon paths (16×16) used by the layout toggles.
pub mod codicons {
    pub const SIDEBAR_LEFT_ON: &str = "M12.5 1C13.881 1 15 2.119 15 3.5V12.5C15 13.881 13.881 15 12.5 15H3.5C2.119 15 1 13.881 1 12.5V3.5C1 2.119 2.119 1 3.5 1H12.5ZM12.5 14C13.328 14 14 13.328 14 12.5V3.5C14 2.672 13.328 2 12.5 2H7V14H12.5Z";
    pub const SIDEBAR_LEFT_OFF: &str = "M1 3.5V12.5C1 13.879 2.122 15 3.5 15H12.5C13.878 15 15 13.879 15 12.5V3.5C15 2.122 13.878 1 12.5 1H3.5C2.122 1 1 2.122 1 3.5ZM12.5 14H7V2H12.5C13.327 2 14 2.673 14 3.5V12.5C14 13.327 13.327 14 12.5 14ZM2 3.5C2 2.673 2.673 2 3.5 2H6V14H3.5C2.673 14 2 13.327 2 12.5V3.5Z";
    pub const SIDEBAR_RIGHT_ON: &str = "M12.5 1C13.881 1 15 2.119 15 3.5V12.5C15 13.881 13.881 15 12.5 15H3.5C2.119 15 1 13.881 1 12.5V3.5C1 2.119 2.119 1 3.5 1H12.5ZM9 14V2H3.5C2.672 2 2 2.672 2 3.5V12.5C2 13.328 2.672 14 3.5 14H9Z";
    pub const SIDEBAR_RIGHT_OFF: &str = "M12.5 1H3.5C2.122 1 1 2.122 1 3.5V12.5C1 13.879 2.122 15 3.5 15H12.5C13.878 15 15 13.879 15 12.5V3.5C15 2.122 13.878 1 12.5 1ZM2 12.5V3.5C2 2.673 2.673 2 3.5 2H9V14H3.5C2.673 14 2 13.327 2 12.5ZM14 12.5C14 13.327 13.327 14 12.5 14H10V2H12.5C13.327 2 14 2.673 14 3.5V12.5Z";
    pub const PANEL_ON: &str = "M15 12.5C15 13.881 13.881 15 12.5 15H3.5C2.119 15 1 13.881 1 12.5V3.5C1 2.119 2.119 1 3.5 1H12.5C13.881 1 15 2.119 15 3.5V12.5ZM2 10H14V3.5C14 2.672 13.328 2 12.5 2H3.5C2.672 2 2 2.672 2 3.5V10Z";
    pub const PANEL_OFF: &str = "M12.5 1H3.5C2.122 1 1 2.121 1 3.5V12.5C1 13.879 2.122 15 3.5 15H12.5C13.878 15 15 13.879 15 12.5V3.5C15 2.121 13.878 1 12.5 1ZM14 12.5C14 13.327 13.327 14 12.5 14H3.5C2.673 14 2 13.327 2 12.5V11H14V12.5ZM14 10H2V3.5C2 2.673 2.673 2 3.5 2H12.5C13.327 2 14 2.673 14 3.5V10Z";
    pub const ACTIVITY_BAR: &str = "M12.5 1H3.5C2.119 1 1 2.119 1 3.5V12.5C1 13.881 2.119 15 3.5 15H12.5C13.881 15 15 13.881 15 12.5V3.5C15 2.119 13.881 1 12.5 1ZM4 14V2H12.5C13.328 2 14 2.672 14 3.5V12.5C14 13.328 13.328 14 12.5 14H4Z";
    pub const EYE_OPEN: &str = "M2.98444 8.62471L2.98346 8.62815C2.91251 8.8948 2.63879 9.05404 2.37202 8.9833C1.94098 8.86907 2.01687 8.37186 2.01687 8.37186L2.03453 8.31047C2.03453 8.31047 2.06063 8.22636 2.08166 8.1653C2.12369 8.04329 2.18795 7.87274 2.27931 7.66977C2.46154 7.26493 2.75443 6.72477 3.19877 6.18295C4.09629 5.08851 5.60509 4 8.00017 4C10.3952 4 11.904 5.08851 12.8016 6.18295C13.2459 6.72477 13.5388 7.26493 13.721 7.66977C13.8124 7.87274 13.8766 8.04329 13.9187 8.1653C13.9397 8.22636 13.9552 8.27541 13.9658 8.31047C13.9711 8.328 13.9752 8.34204 13.9781 8.35236L13.9816 8.365L13.9827 8.36916L13.9832 8.37069L13.9835 8.37186C14.0542 8.63878 13.8952 8.91253 13.6283 8.9833C13.3618 9.05397 13.0885 8.89556 13.0172 8.62937L13.0169 8.62815L13.0159 8.62471L13.0085 8.5997C13.0014 8.57616 12.9898 8.53927 12.9732 8.49095C12.9399 8.39422 12.8866 8.25227 12.8091 8.08023C12.6538 7.73508 12.4041 7.27523 12.0283 6.81706C11.2857 5.9115 10.0445 5 8.00017 5C5.95584 5 4.71464 5.9115 3.97201 6.81706C3.59627 7.27523 3.34655 7.73508 3.19119 8.08023C3.11375 8.25227 3.06047 8.39422 3.02715 8.49095C3.01051 8.53927 2.9989 8.57616 2.99179 8.5997L2.98444 8.62471ZM8.00024 7C6.61953 7 5.50024 8.11929 5.50024 9.5C5.50024 10.8807 6.61953 12 8.00024 12C9.38096 12 10.5002 10.8807 10.5002 9.5C10.5002 8.11929 9.38096 7 8.00024 7ZM6.50024 9.5C6.50024 8.67157 7.17182 8 8.00024 8C8.82867 8 9.50024 8.67157 9.50024 9.5C9.50024 10.3284 8.82867 11 8.00024 11C7.17182 11 6.50024 10.3284 6.50024 9.5Z";
    pub const EYE_CLOSED: &str = "M10.1196 10.8267L14.1464 14.8536C14.3417 15.0488 14.6583 15.0488 14.8536 14.8536C15.0488 14.6583 15.0488 14.3417 14.8536 14.1464L1.85355 1.14645C1.65829 0.951184 1.34171 0.951184 1.14645 1.14645C0.951184 1.34171 0.951184 1.65829 1.14645 1.85355L4.37624 5.08334C3.90117 5.4183 3.5126 5.80026 3.19877 6.18295C2.75443 6.72477 2.46154 7.26493 2.27931 7.66977C2.18795 7.87274 2.12369 8.04329 2.08166 8.1653C2.06063 8.22636 2.03453 8.31047 2.03453 8.31047L2.01687 8.37186C2.01687 8.37186 1.94098 8.86907 2.37202 8.9833C2.63879 9.05404 2.91251 8.8948 2.98346 8.62815L2.98444 8.62471L2.99179 8.5997C2.9989 8.57616 3.01051 8.53927 3.02715 8.49095C3.06047 8.39421 3.11375 8.25227 3.19119 8.08023C3.34655 7.73507 3.59627 7.27523 3.97201 6.81706C4.26363 6.46146 4.63213 6.10494 5.09595 5.80306L6.67356 7.38067C5.9688 7.82277 5.50024 8.60667 5.50024 9.5C5.50024 10.8807 6.61953 12 8.00024 12C8.89358 12 9.67747 11.5314 10.1196 10.8267ZM9.3807 10.0878C9.15205 10.6241 8.62005 11 8.00024 11C7.17182 11 6.50024 10.3284 6.50024 9.5C6.50024 8.88019 6.87616 8.34819 7.41244 8.11955L9.3807 10.0878ZM6.31962 4.19853L7.174 5.05291C7.43366 5.01852 7.70875 5 8.00017 5C10.0445 5 11.2857 5.9115 12.0283 6.81706C12.4041 7.27523 12.6538 7.73507 12.8091 8.08023C12.8866 8.25227 12.9399 8.39421 12.9732 8.49095C12.9898 8.53927 13.0014 8.57616 13.0085 8.5997L13.0159 8.62471L13.0169 8.62815L13.0172 8.62937C13.0885 8.89555 13.3618 9.05397 13.6283 8.9833C13.8952 8.91253 14.0542 8.63878 13.9835 8.37186L13.9832 8.37069L13.9827 8.36916L13.9816 8.365L13.9781 8.35236C13.9752 8.34204 13.9711 8.328 13.9658 8.31047C13.9552 8.27541 13.9397 8.22636 13.9187 8.1653C13.8766 8.04329 13.8124 7.87274 13.721 7.66977C13.5388 7.26493 13.2459 6.72477 12.8016 6.18295C11.904 5.0885 10.3952 4 8.00017 4C7.38264 4 6.82403 4.07236 6.31962 4.19853Z";
    pub const STATUS_BAR: &str = "M1 3.5V12.5C1 13.881 2.119 15 3.5 15H12.5C13.881 15 15 13.881 15 12.5V3.5C15 2.119 13.881 1 12.5 1H3.5C2.119 1 1 2.119 1 3.5ZM14 12H2V3.5C2 2.672 2.672 2 3.5 2H12.5C13.328 2 14 2.672 14 3.5V12Z";
    pub const CUSTOMIZE: [&str; 3] = [
        "M5.5 1C6.327 1 7 1.673 7 2.5V13.5C7 14.327 6.327 15 5.5 15H2.5C1.673 15 1 14.327 1 13.5V2.5C1 1.673 1.673 1 2.5 1H5.5ZM2.5 2C2.225 2 2 2.225 2 2.5V13.5C2 13.775 2.225 14 2.5 14H5.5C5.775 14 6 13.775 6 13.5V2.5C6 2.225 5.775 2 5.5 2H2.5Z",
        "M13.5 9C14.327 9 15 9.673 15 10.5V13.5C15 14.327 14.327 15 13.5 15H10.5C9.673 15 9 14.327 9 13.5V10.5C9 9.673 9.673 9 10.5 9H13.5ZM10.5 10C10.225 10 10 10.225 10 10.5V13.5C10 13.775 10.225 14 10.5 14H13.5C13.775 14 14 13.775 14 13.5V10.5C14 10.225 13.775 10 13.5 10H10.5Z",
        "M13.5 1C14.327 1 15 1.673 15 2.5V5.5C15 6.327 14.327 7 13.5 7H10.5C9.673 7 9 6.327 9 5.5V2.5C9 1.673 9.673 1 10.5 1H13.5ZM10.5 2C10.225 2 10 2.225 10 2.5V5.5C10 5.775 10.225 6 10.5 6H13.5C13.775 6 14 5.775 14 5.5V2.5C14 2.225 13.775 2 13.5 2H10.5Z",
    ];
}

/// Paint SVG path data (16×16 viewBox, nonzero fill) at `size` px.
pub fn codicon(paths: Vec<&'static str>, size: f32, color: gpui::Hsla) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let scale = size / 16.;
            for d in &paths {
                if let Some(path) = svg_path(d, bounds.origin, scale) {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .size(px(size))
    .flex_shrink_0()
}

/// Minimal SVG path parser for the codicon subset (M L H V C Z, absolute).
fn svg_path(d: &str, origin: gpui::Point<gpui::Pixels>, scale: f32) -> Option<gpui::Path<gpui::Pixels>> {
    let mut b = PathBuilder::fill();
    let mut tokens: Vec<String> = Vec::new();
    let mut cur = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
            tokens.push(ch.to_string());
        } else if ch == ' ' || ch == ',' {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else if ch == '-' && !cur.is_empty() && !cur.ends_with('e') {
            tokens.push(std::mem::take(&mut cur));
            cur.push(ch);
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let pt = |x: f32, y: f32| gpui::point(origin.x + px(x * scale), origin.y + px(y * scale));
    let (mut x, mut y, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut i = 0;
    let mut cmd = 'M';
    let num = |i: &mut usize| -> Option<f32> {
        let v = tokens.get(*i)?.parse::<f32>().ok()?;
        *i += 1;
        Some(v)
    };
    while i < tokens.len() {
        if let Some(c) = tokens[i].chars().next().filter(|c| c.is_ascii_alphabetic()) {
            cmd = c;
            i += 1;
            if cmd == 'Z' || cmd == 'z' {
                b.close();
                x = sx;
                y = sy;
                continue;
            }
        }
        match cmd {
            'M' => {
                x = num(&mut i)?;
                y = num(&mut i)?;
                sx = x;
                sy = y;
                b.move_to(pt(x, y));
                cmd = 'L';
            }
            'L' => {
                x = num(&mut i)?;
                y = num(&mut i)?;
                b.line_to(pt(x, y));
            }
            'H' => {
                x = num(&mut i)?;
                b.line_to(pt(x, y));
            }
            'V' => {
                y = num(&mut i)?;
                b.line_to(pt(x, y));
            }
            'C' => {
                let (x1, y1, x2, y2) = (num(&mut i)?, num(&mut i)?, num(&mut i)?, num(&mut i)?);
                x = num(&mut i)?;
                y = num(&mut i)?;
                b.cubic_bezier_to(pt(x, y), pt(x1, y1), pt(x2, y2));
            }
            _ => return None,
        }
    }
    b.build().ok()
}

impl Studio {
    /// navButtonClass: size-[22px] rounded-[4px] text-muted-foreground hover:bg-sidebar hover:text-foreground [&_svg]:size-3.5
    fn nav_button(&self, id: &str, disabled: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = cx.tokens().clone();
        div()
            .id(SharedString::from(id.to_string()))
            // Header buttons sit on the drag region; on Windows it would claim their clicks.
            .occlude()
            .size(px(22.))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .text_color(t.muted_foreground)
            .when(disabled, |d| d.opacity(0.5))
            .when(!disabled, |d| d.cursor_pointer().hover(move |s| s.bg(t.sidebar).text_color(t.foreground)))
    }

    fn layout_toggle(&self, id: &str, path: &'static str, tooltip: String, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let t = cx.tokens().clone();
        let tip: SharedString = tooltip.into();
        self.nav_button(id, false, cx)
            .tooltip(move |w, cx| rexa_ui::overlay::tooltip::Tooltip::new(tip.clone()).build(w, cx))
            .tooltip_show_delay(std::time::Duration::from_millis(120))
            .child(codicon(vec![path], 14., t.muted_foreground))
    }

    pub fn render_title_bar(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let kb = self.keybindings.clone();
        let shortcut = |kind: &str| keybindings::combo_for(&kb, kind).map(keybindings::format_shortcut);
        let with_sc = |label: &str, kind: &str| match shortcut(kind) {
            Some(s) => format!("{label} ({s})"),
            None => label.to_string(),
        };
        let back = self.nav_button("nav-back", true, cx).child(icons::S_LEFT.el(14., t.muted_foreground));
        let forward = self.nav_button("nav-forward", true, cx).child(icons::S_RIGHT.el(14., t.muted_foreground));

        // ModernConnectionDropdown trigger
        let conn_name: SharedString = self.connection.as_ref().map(|c| c.name.clone()).unwrap_or_default().into();
        let conn_open = self.menu_is_open("dd:header-connections");
        let connection = div()
            .id("header-connection")
            .occlude()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .max_w(px(160.))
            .px_2()
            .rounded(px(4.))
            .border_1()
            .border_color(t.border)
            .bg(if t.dark { t.sidebar } else { t.background })
            .tw_text_11()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(t.muted_foreground)
            .cursor_pointer()
            .when(conn_open, |d| d.text_color(t.foreground))
            .hover(move |s| s.text_color(t.foreground))
            .relative()
            .child(bounds_recorder(self.conn_trigger.clone()))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if this.menu_is_open("dd:header-connections") {
                    this.close_menu(cx);
                    return;
                }
                // DropdownMenuContent align="start" sideOffset={6}: under the trigger's left edge.
                let b = this.conn_trigger.get();
                let items = this.connection_menu_items();
                this.open_menu("dd:header-connections", gpui::point(b.left(), b.bottom() + px(6.)), 224., items, cx);
            }))
            .children(self.connection.as_ref().map(|c| crate::sidebar::connection_logo(&c.kind, c.icon.as_deref(), 14., &t)))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().child(conn_name))
            .child(icons::lucide("chevrons-up-down").el(12., t.muted_foreground).opacity(0.5));

        // ModernUISearchBar: h-[22px] w-64 rounded-[4px] border bg-sidebar px-2.5 text-[11px]
        let search_kbd = keybindings::shortcut_label(&kb, "TOGGLE_COMMAND_MENU", "Cmd+K");
        let search = div()
            .id("header-search")
            .occlude()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(22.))
            .w_64()
            .px(px(10.))
            .rounded(px(4.))
            .border_1()
            .border_color(t.border)
            .bg(if t.dark { t.sidebar } else { t.background })
            .tw_text_11()
            .tw_leading_none()
            .text_color(t.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.text_color(t.foreground))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| this.toggle_command_menu(window, cx)))
            .child(icons::lucide("search").el(12., t.muted_foreground))
            .child(div().flex_1().min_w_0().child("Search"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .h(px(14.))
                    .px_1()
                    .rounded(px(4.))
                    .border_1()
                    .border_color(t.border)
                    .bg(with_alpha(t.background, 0.6))
                    .tw_text_10()
                    .tw_leading_none()
                    .text_color(t.muted_foreground)
                    .child(search_kbd),
            );

        let center = div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .child(div().flex().items_center().justify_center().gap_1().child(back).child(forward).child(connection).child(search));

        let sidebar_open = self.sidebar_open();
        let right = div()
            .relative()
            .ml_auto()
            .flex()
            .items_center()
            .justify_end()
            .gap(px(2.))
            .child(
                self.layout_toggle(
                    "toggle-sidebar",
                    if sidebar_open { codicons::SIDEBAR_LEFT_ON } else { codicons::SIDEBAR_LEFT_OFF },
                    with_sc("Toggle Primary Side Bar", "TOGGLE_SIDEBAR"),
                    cx,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.set_sidebar_open(!sidebar_open, cx))),
            )
            .child(
                self.layout_toggle(
                    "toggle-secondary",
                    if self.ai_open { codicons::SIDEBAR_RIGHT_ON } else { codicons::SIDEBAR_RIGHT_OFF },
                    with_sc("Toggle Secondary Side Bar", "TOGGLE_AI_PANEL"),
                    cx,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| this.toggle_ai(cx))),
            )
            .child(
                self.layout_toggle(
                    "toggle-panel",
                    if self.panel_open { codicons::PANEL_ON } else { codicons::PANEL_OFF },
                    with_sc("Toggle Panel", "TOGGLE_BOTTOM_PANEL"),
                    cx,
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.panel_open = !this.panel_open;
                    cx.notify();
                })),
            )
            .child(
                self.nav_button("customize-layout", false, cx)
                    .size(px(24.))
                    .relative()
                    .when(self.layout_popover_open, |d| d.bg(t.var_or("--shell-content-bg", t.sidebar)).text_color(t.foreground))
                    .child(bounds_recorder(self.layout_trigger.clone()))
                    .tooltip(|w, cx| rexa_ui::overlay::tooltip::Tooltip::new("Customize Layout").build(w, cx))
                    .tooltip_show_delay(std::time::Duration::from_millis(120))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.layout_popover_open = !this.layout_popover_open;
                        cx.notify();
                    }))
                    .child(codicon(codicons::CUSTOMIZE.to_vec(), 14., t.muted_foreground)),
            );

        // absolute inset-x-0 top-0 h-[measured 40px] px-2, traffic-light inset 72px; drag region.
        div()
            .id("title-bar")
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h_10()
            .flex()
            .items_center()
            .gap_2()
            .pl(px(LEADING_INSET))
            .pr_2()
            .window_drag_region()
            .child(center)
            .child(right)
            .children(window_controls(window, cx))
            .into_any_element()
    }

    pub fn connection_menu_items(&self) -> Vec<MenuEntry> {
        // ModernConnectionDropdown: label text-[10px] + separator, items gap-2 text-xs.
        let mut items = vec![MenuEntry::SmallLabel("Connections".into()), MenuEntry::Separator];
        if self.connections.is_empty() {
            items.push(MenuEntry::item("No connections", |_, _, _| {}).disabled(true));
        }
        for c in &self.connections {
            let id = c.id;
            let current = id == self.connection_id;
            items.push(
                MenuEntry::item(c.name.clone(), move |s, _, cx| s.switch_connection(id, cx))
                    .checked(current)
                    .logo(c.kind.clone(), c.icon.clone())
                    .compact(if current { Compact::Current } else { Compact::Normal }),
            );
        }
        items.push(MenuEntry::Separator);
        items.push(MenuEntry::item("New connection", |s, _, cx| s.go_home(cx)).icon(icons::lucide("plus")).compact(Compact::Muted));
        items
    }

    /// customize-layout-popover.tsx: non-modal popover (w-80 p-1.5, align end, sideOffset 6)
    /// with one LayoutRow per region: icon, label, Kbd shortcut / "no shortcut", eye toggle.
    pub fn render_layout_popover(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.layout_popover_open {
            return None;
        }
        let t = cx.tokens().clone();
        let kb = self.keybindings.clone();
        let row_hover = t.var_or("--shell-content-bg", t.sidebar);
        type Toggle = fn(&mut Studio, &mut Context<Studio>);
        let rows: [(&'static str, Vec<&'static str>, &'static str, bool, Toggle); 5] = [
            ("Activity Bar", vec![codicons::ACTIVITY_BAR], "TOGGLE_ACTIVITY_BAR", self.activity_bar_open, |s, cx| {
                s.activity_bar_open = !s.activity_bar_open;
                cx.notify();
            }),
            (
                "Primary Side Bar",
                vec![if self.sidebar_open() { codicons::SIDEBAR_LEFT_ON } else { codicons::SIDEBAR_LEFT_OFF }],
                "TOGGLE_SIDEBAR",
                self.sidebar_open(),
                |s, cx| {
                    let open = s.sidebar_open();
                    s.set_sidebar_open(!open, cx)
                },
            ),
            (
                "Secondary Side Bar",
                vec![if self.ai_open { codicons::SIDEBAR_RIGHT_ON } else { codicons::SIDEBAR_RIGHT_OFF }],
                "TOGGLE_AI_PANEL",
                self.ai_open,
                |s, cx| s.toggle_ai(cx),
            ),
            ("Panel", vec![if self.panel_open { codicons::PANEL_ON } else { codicons::PANEL_OFF }], "TOGGLE_BOTTOM_PANEL", self.panel_open, |s, cx| {
                s.panel_open = !s.panel_open;
                cx.notify();
            }),
            ("Status Bar", vec![codicons::STATUS_BAR], "TOGGLE_STATUS_BAR", self.status_bar_open, |s, cx| {
                s.status_bar_open = !s.status_bar_open;
                cx.notify();
            }),
        ];
        let mut list = div().flex().flex_col().gap(px(2.));
        for (i, (label, icon, kind, open, toggle)) in rows.into_iter().enumerate() {
            let shortcut = keybindings::combo_for(&kb, kind).map(keybindings::format_shortcut);
            list = list.child(
                div()
                    .id(("layout-row", i))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .rounded(px(8.))
                    .px_2()
                    .py(px(6.))
                    .hover(move |s| s.bg(row_hover))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(10.))
                            .child(codicon(icon, 16., t.muted_foreground))
                            .child(div().truncate().tw_text_sm().child(label)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap(px(10.))
                            .child(match shortcut {
                                Some(s) => rexa_ui::Kbd::new(s).into_any_element(),
                                None => div()
                                    .text_size(px(10.))
                                    .text_color(with_alpha(t.muted_foreground, 0.5))
                                    .child(rexa_ui::tracked_text::tracked("NO SHORTCUT", 0.025))
                                    .into_any_element(),
                            })
                            .child(
                                div()
                                    .id(("layout-eye", i))
                                    .size_6()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(t.muted))
                                    .on_click(cx.listener(move |this, _, _, cx| toggle(this, cx)))
                                    .child(codicon(
                                        vec![if open { codicons::EYE_OPEN } else { codicons::EYE_CLOSED }],
                                        16.,
                                        if open { t.foreground } else { t.muted_foreground },
                                    )),
                            ),
                    ),
            );
        }
        let b = self.layout_trigger.get();
        let panel = div()
            .occlude()
            .w_80()
            .p(px(6.))
            .tw_rounded_lg()
            .border_1()
            .border_color(t.border)
            .bg(t.popover)
            .text_color(t.foreground)
            .shadow_md()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.layout_popover_open = false;
                cx.notify();
            }))
            .child(div().px(px(10.)).py(px(6.)).tw_text_xs().font_weight(gpui::FontWeight::MEDIUM).text_color(t.muted_foreground).child("Customize Layout"))
            .child(list);
        Some(
            gpui::deferred(gpui::anchored().anchor(gpui::Anchor::TopRight).position(gpui::point(b.right(), b.bottom() + px(6.))).child(panel))
                .with_priority(2)
                .into_any_element(),
        )
    }

    /// handleToggleAiSheet (sidebar mode): opening AI closes the SQL sheet.
    pub fn toggle_ai(&mut self, cx: &mut Context<Self>) {
        self.ai_open = !self.ai_open;
        if self.ai_open {
            self.sql_sheet_open = false;
        }
        cx.notify();
    }

    pub fn toggle_sql_sheet(&mut self, cx: &mut Context<Self>) {
        self.sql_sheet_open = !self.sql_sheet_open;
        if self.sql_sheet_open {
            self.ai_open = false;
        }
        cx.notify();
    }
}

#[allow(dead_code)]
fn _ico(_: Ico) {}

/// Records an element's painted bounds (absolute, fills the parent) so menus can
/// anchor to the trigger like Radix `PopoverContent` instead of the mouse position.
fn bounds_recorder(cell: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>) -> impl IntoElement {
    gpui::canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full()
}
