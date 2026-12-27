//! Popup menus of the studio: components/ui/context-menu.tsx and
//! components/ui/dropdown-menu.tsx look (ring-1 ring-border, rounded-lg, p-1,
//! `--menu-bg` → popover), rendered by the shell so context menus and
//! dropdowns share one implementation.

use crate::icons::Ico;
use crate::studio::{OpenMenu, Studio};
use gpui::{
    anchored, deferred, div, point, prelude::*, px, AnyElement, Bounds, Context, Hsla, MouseButton, Pixels, Point,
    SharedString, Window,
};
use rexa_ui::{white, with_alpha, ActiveTokens, Tw};
use std::{cell::Cell, rc::Rc};

type MenuBounds = Rc<Cell<Bounds<Pixels>>>;

pub type MenuAction = Rc<dyn Fn(&mut Studio, &mut Window, &mut Context<Studio>)>;

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    Normal,
    Destructive,
    /// text-amber-500 (Truncate Table)
    Amber,
    /// text-red-500 (Delete Table)
    Red,
}

#[derive(Clone, Copy, PartialEq)]
pub enum MenuStyle {
    /// context-menu.tsx items: px-2 py-1.5 text-xs
    Context,
    /// dropdown-menu.tsx items: px-1.5 py-1 text-sm gap-1.5
    Dropdown,
}

/// Per-item text treatment for compact (`gap-2 text-xs`) dropdowns.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Compact {
    #[default]
    Off,
    Normal,
    /// `font-medium text-foreground`.
    Current,
    /// `text-muted-foreground`.
    Muted,
}

pub enum MenuEntry {
    Label(SharedString),
    /// `DropdownMenuLabel text-[10px] font-medium tracking-wide text-muted-foreground`.
    SmallLabel(SharedString),
    Separator,
    Item {
        label: SharedString,
        icon: Option<Ico>,
        tone: Tone,
        checked: bool,
        swatch: Option<Hsla>,
        disabled: bool,
        /// Connection type and custom icon; the connection's logo leads the row (size-3.5).
        logo: Option<(String, Option<String>)>,
        compact: Compact,
        action: MenuAction,
    },
    Submenu {
        label: SharedString,
        items: Vec<MenuEntry>,
    },
}

impl MenuEntry {
    pub fn item(label: impl Into<SharedString>, action: impl Fn(&mut Studio, &mut Window, &mut Context<Studio>) + 'static) -> Self {
        MenuEntry::Item {
            label: label.into(),
            icon: None,
            tone: Tone::Normal,
            checked: false,
            swatch: None,
            disabled: false,
            logo: None,
            compact: Compact::Off,
            action: Rc::new(action),
        }
    }
    pub fn icon(mut self, ico: Ico) -> Self {
        if let MenuEntry::Item { icon, .. } = &mut self {
            *icon = Some(ico);
        }
        self
    }
    pub fn tone(mut self, t: Tone) -> Self {
        if let MenuEntry::Item { tone, .. } = &mut self {
            *tone = t;
        }
        self
    }
    pub fn checked(mut self, c: bool) -> Self {
        if let MenuEntry::Item { checked, .. } = &mut self {
            *checked = c;
        }
        self
    }
    pub fn swatch(mut self, color: Hsla) -> Self {
        if let MenuEntry::Item { swatch, .. } = &mut self {
            *swatch = Some(color);
        }
        self
    }
    pub fn disabled(mut self, d: bool) -> Self {
        if let MenuEntry::Item { disabled, .. } = &mut self {
            *disabled = d;
        }
        self
    }
    pub fn logo(mut self, kind: impl Into<String>, icon: Option<String>) -> Self {
        if let MenuEntry::Item { logo, .. } = &mut self {
            *logo = Some((kind.into(), icon));
        }
        self
    }
    pub fn compact(mut self, c: Compact) -> Self {
        if let MenuEntry::Item { compact, .. } = &mut self {
            *compact = c;
        }
        self
    }
}


impl Studio {
    pub fn open_menu(&mut self, id: impl Into<SharedString>, position: Point<Pixels>, min_width: f32, items: Vec<MenuEntry>, cx: &mut Context<Self>) {
        self.menu = Some(OpenMenu { id: id.into(), position, min_width, items, open_sub: None });
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    pub fn menu_is_open(&self, id: &str) -> bool {
        self.menu.as_ref().is_some_and(|m| m.id.as_ref() == id)
    }

    pub fn render_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.menu.as_ref()?;
        let style = if menu.id.starts_with("dd:") { MenuStyle::Dropdown } else { MenuStyle::Context };
        let submenu_bounds = MenuBounds::default();
        let body = menu_box(&menu.items, style, menu.min_width, menu.open_sub, Some(&submenu_bounds), cx);
        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(
                        div()
                            .occlude()
                            .on_mouse_down_out(cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                                // Submenus extend beyond the parent menu's hitbox.
                                if !submenu_bounds.get().contains(&event.position) {
                                    this.close_menu(cx);
                                }
                            }))
                            .child(body),
                    ),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

fn menu_box(items: &[MenuEntry], style: MenuStyle, min_width: f32, open_sub: Option<usize>, submenu_bounds: Option<&MenuBounds>, cx: &mut Context<Studio>) -> gpui::Div {
    let t = cx.tokens().clone();
    let bg = t.var("--menu-bg").unwrap_or(t.popover);
    let mut el = div()
        .flex()
        .flex_col()
        .min_w(px(min_width))
        .p_1()
        .tw_rounded_lg()
        .border_1()
        .border_color(t.border)
        .bg(bg)
        .text_color(t.foreground)
        .shadow(vec![gpui::BoxShadow {
            color: gpui::hsla(0., 0., 0., 0.25),
            offset: point(px(0.), px(25.)),
            blur_radius: px(50.),
            spread_radius: px(-12.),
            inset: false,
        }]);
    for (i, entry) in items.iter().enumerate() {
        el = el.child(render_entry(entry, i, style, submenu_bounds.filter(|_| open_sub == Some(i)), submenu_bounds.is_some(), &t, cx));
    }
    el
}

fn render_entry(entry: &MenuEntry, index: usize, style: MenuStyle, open_submenu_bounds: Option<&MenuBounds>, top: bool, t: &rexa_ui::Tokens, cx: &mut Context<Studio>) -> AnyElement {
    let hover_bg = if t.dark { white(0.1) } else { t.accent };
    let row = |id: SharedString| {
        let mut r = div().id(id).flex().items_center().gap(px(6.)).tw_rounded_lg().whitespace_nowrap().cursor_default();
        r = match style {
            MenuStyle::Context => r.px_2().py(px(6.)).tw_text_xs(),
            MenuStyle::Dropdown => r.px(px(6.)).py_1().tw_text_sm(),
        };
        r
    };
    match entry {
        MenuEntry::Label(l) => div()
            .px(px(6.))
            .py_1()
            .tw_text_xs()
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(t.muted_foreground)
            .child(l.clone())
            .into_any_element(),
        MenuEntry::SmallLabel(l) => div()
            .px(px(6.))
            .py(px(6.))
            .text_size(px(10.))
            .line_height(px(14.))
            .font_weight(gpui::FontWeight::MEDIUM)
            .text_color(t.muted_foreground)
            .child(rexa_ui::tracked_text::tracked(l.clone(), 0.025))
            .into_any_element(),
        MenuEntry::Separator => div().mx(px(-4.)).my_1().h(px(1.)).bg(t.border).into_any_element(),
        MenuEntry::Item { label, icon, tone, checked, swatch, disabled, logo, compact, action } => {
            let compact = *compact;
            let color = match tone {
                Tone::Normal => t.foreground,
                Tone::Destructive => t.destructive,
                Tone::Amber => rexa_ui::tw("amber-500"),
                Tone::Red => rexa_ui::tw("red-500"),
            };
            let hover = match tone {
                Tone::Normal => hover_bg,
                Tone::Destructive => with_alpha(t.destructive, if t.dark { 0.2 } else { 0.1 }),
                Tone::Amber => with_alpha(rexa_ui::tw("amber-500"), 0.1),
                Tone::Red => with_alpha(rexa_ui::tw("red-500"), 0.1),
            };
            let icon_size = if style == MenuStyle::Context { 14. } else { 16. };
            let action = action.clone();
            let disabled = *disabled;
            row(SharedString::from(format!("menu-item-{index}-{label}")))
                .text_color(color)
                .when(disabled, |r| r.opacity(0.5))
                .when(!disabled, |r| {
                    r.hover(move |s| s.bg(hover)).on_click(cx.listener(move |this, _, window, cx| {
                        this.menu = None;
                        action(this, window, cx);
                        cx.notify();
                    }))
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered && top {
                        if let Some(m) = this.menu.as_mut() {
                            if m.open_sub.is_some() {
                                m.open_sub = None;
                                cx.notify();
                            }
                        }
                    }
                }))
                .children(swatch.map(|c| div().size(px(8.)).mr_2().tw_rounded_lg().bg(c)))
                .when(compact != Compact::Off, |r| {
                    r.gap_2().tw_text_xs().when(compact == Compact::Muted, |r| r.text_color(t.muted_foreground))
                })
                .children(logo.as_ref().map(|(kind, icon)| crate::sidebar::connection_logo(kind, icon.as_deref(), 14., &t)))
                .children(icon.map(|i| {
                    let size = if compact != Compact::Off { 14. } else { icon_size };
                    i.el(size, if *tone == Tone::Normal { t.muted_foreground } else { color })
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .when(compact == Compact::Current, |d| d.font_weight(gpui::FontWeight::MEDIUM).text_color(t.foreground))
                        .child(label.clone()),
                )
                .when(*checked, |r| {
                    // Compact dropdowns use a muted check (ModernConnectionDropdown); others keep emerald.
                    let c = if compact != Compact::Off { t.muted_foreground } else { rexa_ui::tw("emerald-500") };
                    r.child(crate::icons::lucide("check").el(14., c))
                })
                .into_any_element()
        }
        MenuEntry::Submenu { label, items } => {
            let sub = open_submenu_bounds.map(|bounds| {
                div()
                    .absolute()
                    .left_full()
                    .top(px(-5.))
                    .pl_1()
                    .occlude()
                    .child(rexa_ui::popup::bounds_tracker(bounds.clone()))
                    .child(menu_box(items, style, 128., None, None, cx))
            });
            row(SharedString::from(format!("menu-sub-{index}-{label}")))
                .relative()
                .when(sub.is_some(), |r| r.bg(hover_bg))
                .hover(move |s| s.bg(hover_bg))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        if let Some(m) = this.menu.as_mut() {
                            m.open_sub = Some(index);
                            cx.notify();
                        }
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    if let Some(m) = this.menu.as_mut() {
                        m.open_sub = Some(index);
                        cx.notify();
                    }
                }))
                .child(div().flex_1().child(label.clone()))
                .child(crate::icons::lucide("chevron-right").el(16., t.muted_foreground))
                .children(sub)
                .into_any_element()
        }
    }
}
