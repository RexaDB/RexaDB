//! Port of components/studio/shortcut-navigator.tsx (Cmd+T): every keybinding as a
//! runnable row (action name, description, combo Kbd) plus "Open Keybindings" and
//! "Open Command Menu"; arrow keys / Enter, ↑ ↓ Navigate · Enter Run footer.

use crate::icons::{self, Ico};
use crate::keybindings::{self, Keybinding};
use crate::studio::Studio;
use gpui::{div, prelude::*, px, AnyElement, Context, Entity, KeyDownEvent, SharedString, Window};
use gpui_component::input::{InputEvent, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Kbd, Tw};

pub struct ShortcutNavState {
    pub input: Entity<InputState>,
    pub selected: usize,
    _sub: gpui::Subscription,
}

enum Action {
    Binding(Keybinding),
    OpenKeybindings,
    OpenCommandMenu,
}

struct Row {
    label: String,
    description: String,
    combo: Option<String>,
    icon: Ico,
    keywords: Vec<String>,
    action: Action,
}

impl Studio {
    pub fn toggle_shortcut_navigator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcut_nav.is_some() {
            self.close_shortcut_navigator(window, cx);
            return;
        }
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search shortcuts, actions, and key combos..."));
        let sub = cx.subscribe_in(&input, window, |this, _, e: &InputEvent, window, cx| match e {
            InputEvent::Change => {
                if let Some(n) = this.shortcut_nav.as_mut() {
                    n.selected = 0;
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.run_selected_shortcut(window, cx),
            _ => {}
        });
        input.update(cx, |i, cx| i.focus(window, cx));
        self.shortcut_nav = Some(ShortcutNavState { input, selected: 0, _sub: sub });
        cx.notify();
    }

    pub fn close_shortcut_navigator(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shortcut_nav = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn shortcut_rows(&self, cx: &Context<Self>) -> Vec<Row> {
        // Object.entries(keybindings).sort(([a], [b]) => a.localeCompare(b))
        let mut rows: Vec<Row> = self
            .keybindings
            .iter()
            .map(|(combo, b)| {
                let formatted = keybindings::format_shortcut(combo);
                let description = keybindings::describe(b, "Run shortcut action");
                Row {
                    label: keybindings::action_name(&b.kind).to_string(),
                    keywords: vec![formatted.clone(), b.kind.clone(), description.clone()],
                    description,
                    combo: Some(formatted),
                    icon: icons::lucide("keyboard"),
                    action: Action::Binding(b.clone()),
                }
            })
            .collect();
        rows.push(Row {
            label: "Open Keybindings".into(),
            description: "Manage and edit shortcut configuration".into(),
            combo: None,
            icon: icons::lucide("settings-2"),
            keywords: vec!["settings".into(), "keybindings".into(), "shortcuts".into()],
            action: Action::OpenKeybindings,
        });
        rows.push(Row {
            label: "Open Command Menu".into(),
            description: "Switch to the full command palette".into(),
            combo: Some(keybindings::format_shortcut("Cmd+K")),
            icon: icons::lucide("command"),
            keywords: vec!["command".into(), "palette".into(), "menu".into()],
            action: Action::OpenCommandMenu,
        });
        let query = self.shortcut_nav.as_ref().map(|n| n.input.read(cx).value().trim().to_lowercase()).unwrap_or_default();
        if query.is_empty() {
            return rows;
        }
        rows.into_iter()
            .filter(|r| {
                r.label.to_lowercase().contains(&query)
                    || r.description.to_lowercase().contains(&query)
                    || r.keywords.iter().any(|k| k.to_lowercase().contains(&query))
            })
            .collect()
    }

    fn run_shortcut_row(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        self.close_shortcut_navigator(window, cx);
        match action {
            Action::Binding(b) => {
                self.execute_binding(&b, window, cx);
            }
            Action::OpenKeybindings => self.open_simple("keybindings", cx),
            Action::OpenCommandMenu => self.toggle_command_menu(window, cx),
        }
    }

    fn run_selected_shortcut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.shortcut_nav.as_ref().map(|n| n.selected).unwrap_or(0);
        let mut rows = self.shortcut_rows(cx);
        if rows.is_empty() {
            return;
        }
        let row = rows.swap_remove(selected.min(rows.len() - 1));
        self.run_shortcut_row(row.action, window, cx);
    }

    pub fn render_shortcut_navigator(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.shortcut_nav.as_ref()?;
        let input = state.input.clone();
        let t = cx.tokens().clone();
        let rows = self.shortcut_rows(cx);
        let total = rows.len();
        let selected = if total == 0 { 0 } else { state.selected.min(total - 1) };

        let mut list = div().id("shortcut-list").flex().flex_col().max_h(gpui::relative(0.56)).max_h(px(480.)).overflow_y_scroll().px_2().py_2();
        if rows.is_empty() {
            list = list.child(div().px_3().py_10().text_center().tw_text_sm().text_color(t.muted_foreground).child("No matching shortcuts."));
        }
        let mut col = div().flex().flex_col().gap_1();
        for (i, row) in rows.into_iter().enumerate() {
            let is_sel = i == selected;
            let action = std::cell::RefCell::new(Some(row.action));
            col = col.child(
                div()
                    .id(SharedString::from(format!("shortcut-{i}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .justify_between()
                    .tw_rounded_lg()
                    .px_3()
                    .py_2()
                    .cursor_default()
                    .map(|d| if is_sel { d.bg(t.accent).text_color(t.accent_foreground) } else { d.hover(move |s| s.bg(with_alpha(t.accent, 0.6))) })
                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                        if let Some(n) = this.shortcut_nav.as_mut() {
                            if n.selected != i {
                                n.selected = i;
                                cx.notify();
                            }
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(a) = action.borrow_mut().take() {
                            this.run_shortcut_row(a, window, cx);
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size_7()
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tw_rounded_lg()
                                    .border_1()
                                    .border_color(t.studio_border)
                                    .bg(with_alpha(t.background, 0.6))
                                    .child(row.icon.el(14., t.foreground)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .child(div().truncate().tw_text_sm().child(row.label))
                                    .child(div().truncate().tw_text_xs().text_color(t.muted_foreground).child(row.description)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_shrink_0()
                            .items_center()
                            .gap_2()
                            .pl_3()
                            .children(row.combo.map(Kbd::new))
                            .when(is_sel, |d| d.child(icons::lucide("chevron-right").el(14., t.muted_foreground))),
                    ),
            );
        }
        list = list.child(col);

        let panel = div()
            .id("shortcut-navigator")
            .occlude()
            .w(px(576.))
            .max_w_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(t.studio_border)
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .shadow_2xl()
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| {
                let key = e.keystroke.key.as_str();
                match key {
                    // Wraps around, like the original's modulo navigation.
                    "down" | "up" if total > 0 => {
                        if let Some(n) = this.shortcut_nav.as_mut() {
                            n.selected = if key == "down" { (n.selected + 1) % total } else { (n.selected + total - 1) % total };
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }
                    "escape" => {
                        this.close_shortcut_navigator(window, cx);
                        cx.stop_propagation();
                    }
                    _ => {}
                }
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .border_b_1()
                    .border_color(t.studio_border)
                    .px_4()
                    .py_3()
                    .child(icons::lucide("search").el(16., t.muted_foreground))
                    .child(div().flex_1().h_8().pl_1().flex().items_center().tw_text_sm().child(gpui_component::input::Input::new(&input).appearance(false))),
            )
            .child(list)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(t.studio_border)
                    .px_4()
                    .py_2()
                    .tw_text_xs()
                    .text_color(t.muted_foreground)
                    .child(div().flex().items_center().gap_2().child(Kbd::new("↑")).child(Kbd::new("↓")).child("Navigate"))
                    .child(div().flex().items_center().gap_2().child(Kbd::new("Enter")).child("Run")),
            );
        Some(crate::dialogs::modal_layer("shortcut-nav-layer", 0.8, panel.into_any_element(), cx, |this, window, cx| {
            this.close_shortcut_navigator(window, cx)
        }))
    }
}
