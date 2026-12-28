//! Port of components/studio/ai/ai-chat-sheet.tsx (embedded sidebar mode) with
//! its parts: ai-chat-history-menu.tsx, ai-message-list.tsx,
//! ai-message-content.tsx, ai-empty-state.tsx, ai-sql-block.tsx,
//! agent-trace.tsx, shimmer-label.tsx, approval-card.tsx, task-rows.tsx,
//! ai-permission-dialog.tsx and agent-sidebar-prompt-bar.tsx (Pill variant).
//!
//! CSS emulation notes:
//! - `truncate` → `overflow_hidden + text_ellipsis + whitespace_nowrap`.
//! - The shimmer gradient on "Thinking" and the rainbow sweep / pop-in
//!   animations are not reproduced (static muted text).

use crate::agent::ApprovalQuestion;
use crate::hub::AiHub;
use crate::markdown::{self, Block, SqlToken};
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, HighlightStyle, KeyDownEvent, ScrollHandle, SharedString,
    Subscription, Window,
};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::Icon;
use rexa_core::{StudioEvent, TabSpec};
use rexa_ui::{tw, white, with_alpha, ActiveTokens, Button, ButtonSize, Dialog, DropdownMenu, IconName, MenuItem, Tokens, Tooltip, Tw};
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    At,
    Slash,
}

struct Source {
    key: String,
    name: String,
    desc: String,
    glyph: IconName,
}

#[derive(Default)]
struct ApprovalState {
    qi: usize,
    answers: HashMap<usize, Vec<usize>>,
    custom: HashMap<usize, Entity<InputState>>,
    sent: bool,
    closed: bool,
}

pub struct AiChat {
    hub: Entity<AiHub>,
    draft: Entity<TextareaState>,
    parsed: HashMap<String, (String, std::rc::Rc<Vec<Block>>)>,
    scroll: ScrollHandle,
    dismissed: bool,
    plus_open: bool,
    model_open: bool,
    model_anchor: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    composer_bounds: std::rc::Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    active_row: usize,
    attachments: Vec<String>,
    approvals: HashMap<String, ApprovalState>,
    task_open: HashMap<String, bool>,
    trace_expanded: Option<bool>,
    last_len: usize,
    _subs: Vec<Subscription>,
}

/// `parseToken`: `(^|\s)([@/])([\w-]*)$`.
fn parse_token(draft: &str) -> Option<(Menu, String, usize)> {
    let start = draft.rfind(|c: char| c.is_whitespace()).map_or(0, |i| i + draft[i..].chars().next().map_or(1, char::len_utf8));
    let word = &draft[start..];
    let mut chars = word.chars();
    let kind = match chars.next()? {
        '@' => Menu::At,
        '/' => Menu::Slash,
        _ => return None,
    };
    let query: String = chars.collect();
    if !query.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-') {
        return None;
    }
    Some((kind, query.to_lowercase(), start))
}

const COMMANDS: &[(&str, &str, &str)] = &[
    ("explain", "/explain", "Explain a query plan"),
    ("summarize", "/summarize", "Summarize a table"),
    ("generate", "/generate", "Generate SQL"),
    ("compare", "/compare", "Compare schemas"),
];

/// `ProviderBadge`.
fn provider_badge(provider: &str, size: f32, t: &Tokens) -> AnyElement {
    if let Some(cli) = provider.strip_prefix("cli:") {
        return crate::provider_icons::provider_icon(cli, size, t.dark);
    }
    match rexa_ui::provider_logo::ai_provider_logo(provider, size, t) {
        Some(logo) => logo,
        None => div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded(px(3.))
            .bg(t.muted)
            .text_size(px(8.))
            .font_weight(FontWeight::BOLD)
            .text_color(t.muted_foreground)
            .child(provider.chars().next().map(|c| c.to_ascii_uppercase().to_string()).unwrap_or_default())
            .into_any_element(),
    }
}

fn icon(name: IconName, size: f32, color: gpui::Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

fn truncate(d: gpui::Div) -> gpui::Div {
    d.overflow_hidden().text_ellipsis().whitespace_nowrap()
}

impl AiChat {
    pub fn new(hub: Entity<AiHub>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 5).submit_on_enter(true).placeholder("Write a message..."));
        let mut subs = vec![cx.observe(&hub, |this, hub, cx| {
            let len: usize = hub.read(cx).messages.iter().map(|m| m.content.len()).sum::<usize>() + hub.read(cx).messages.len();
            if len != this.last_len {
                this.last_len = len;
                this.scroll.scroll_to_bottom();
            }
            cx.notify();
        })];
        subs.push(cx.subscribe_in(&draft, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => {
                this.dismissed = false;
                this.plus_open = false;
                this.active_row = 0;
                cx.notify();
            }
            InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
            _ => {}
        }));
        hub.update(cx, |h, cx| {
            h.reload_settings(cx);
            h.load_chats(cx);
        });
        AiChat {
            hub,
            draft,
            parsed: HashMap::new(),
            scroll: ScrollHandle::new(),
            dismissed: false,
            plus_open: false,
            model_open: false,
            model_anchor: Default::default(),
            composer_bounds: Default::default(),
            active_row: 0,
            attachments: Vec::new(),
            approvals: HashMap::new(),
            task_open: HashMap::new(),
            trace_expanded: None,
            last_len: 0,
            _subs: subs,
        }
    }

    fn draft_text(&self, cx: &App) -> String {
        self.draft.read(cx).value().to_string()
    }

    fn set_draft(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_text(cx);
        // An open @ / slash menu takes Enter.
        if self.menu(&draft).is_some() && !self.rows(&draft, cx).is_empty() {
            let rows = self.rows(&draft, cx);
            let idx = self.active_row.min(rows.len() - 1);
            let key = rows[idx].key.clone();
            self.pick(&key, window, cx);
            return;
        }
        let hub = self.hub.read(cx);
        let disabled = hub.models().is_empty() || (hub.is_sending && hub.pending_approval.is_none());
        if (draft.trim().is_empty() && self.attachments.is_empty()) || disabled {
            return;
        }
        let mut text = draft.trim().to_string();
        if !self.attachments.is_empty() {
            text.push_str(&format!("\n\n[attached: {}]", self.attachments.join(", ")));
        }
        if let Err(e) = self.hub.update(cx, |h, cx| h.send_from_prompt_bar(text, cx)) {
            rexa_ui::toast::error(format!("{e:#}"), cx);
            return;
        }
        self.attachments.clear();
        self.plus_open = false;
        self.model_open = false;
        self.trace_expanded = None;
        self.set_draft(String::new(), window, cx);
    }

    fn menu(&self, draft: &str) -> Option<Menu> {
        if self.plus_open {
            return Some(Menu::At);
        }
        if self.dismissed {
            return None;
        }
        parse_token(draft).map(|(m, _, _)| m)
    }

    fn sources(&self, cx: &App) -> Vec<Source> {
        let hub = self.hub.read(cx);
        let mut ranked = hub.catalog.clone();
        let selected = hub.session.driver.kind().default_schema(&hub.session.connection.connection_string);
        ranked.sort_by(|a, b| (a.schema != selected, format!("{}.{}", a.schema, a.table)).cmp(&(b.schema != selected, format!("{}.{}", b.schema, b.table))));
        let mut out = vec![Source { key: "attach".into(), name: "Add photos & files".into(), desc: "Upload from your computer".into(), glyph: IconName::Paperclip }];
        for e in ranked.iter().take(20) {
            out.push(Source { key: format!("table:{}.{}", e.schema, e.table), name: format!("{}.{}", e.schema, e.table), desc: format!("{} columns", e.columns.len()), glyph: IconName::Table });
        }
        out.push(Source { key: "web".into(), name: "Web search".into(), desc: "Real-time news and info".into(), glyph: IconName::Globe });
        out.push(Source { key: "cmd".into(), name: "Commands".into(), desc: "Type / to see commands".into(), glyph: IconName::Command });
        out
    }

    fn rows(&self, draft: &str, cx: &App) -> Vec<Source> {
        let query = if self.plus_open { String::new() } else { parse_token(draft).map(|(_, q, _)| q).unwrap_or_default() };
        match self.menu(draft) {
            Some(Menu::At) => self.sources(cx).into_iter().filter(|s| s.name.to_lowercase().contains(&query) || s.key.to_lowercase().contains(&query)).collect(),
            Some(Menu::Slash) => COMMANDS
                .iter()
                .filter(|(_, name, desc)| name[1..].starts_with(&query) || desc.to_lowercase().contains(&query))
                .map(|(k, n, d)| Source { key: format!("cmd:{k}"), name: n.to_string(), desc: d.to_string(), glyph: IconName::Command })
                .collect(),
            None => Vec::new(),
        }
    }

    /// `pick`.
    fn pick(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_text(cx);
        let prefix = parse_token(&draft).map(|(_, _, start)| draft[..start].to_string()).unwrap_or(draft.clone());
        if key == "attach" {
            self.plus_open = false;
            let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
            let token = parse_token(&draft).is_some();
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(paths))) = rx.await {
                    this.update_in(cx, |this, window, cx| {
                        this.attachments.extend(paths.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().to_string())));
                        if token {
                            this.set_draft(prefix, window, cx);
                        }
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
            return;
        }
        let rows = self.rows(&draft, cx);
        let Some(row) = rows.iter().find(|r| r.key == key) else { return };
        let next = if key.starts_with("cmd:") { format!("{prefix}{} ", row.name) } else { format!("{prefix}@{} ", row.name) };
        self.plus_open = false;
        self.dismissed = false;
        self.set_draft(next, window, cx);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.draft_text(cx);
        let key = ev.keystroke.key.as_str();
        if self.menu(&draft).is_some() {
            let n = self.rows(&draft, cx).len();
            if n > 0 {
                match key {
                    "down" | "up" => {
                        self.active_row = if key == "down" { (self.active_row + 1) % n } else { (self.active_row + n - 1) % n };
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    "tab" => {
                        let k = self.rows(&draft, cx)[self.active_row.min(n - 1)].key.clone();
                        self.pick(&k, window, cx);
                        cx.stop_propagation();
                        return;
                    }
                    _ => {}
                }
            }
        }
        if key == "escape" {
            self.dismissed = true;
            self.plus_open = false;
            self.model_open = false;
            cx.notify();
        }
    }

    fn open_settings(cx: &mut App) {
        rexa_core::emit_studio(StudioEvent::OpenSettings { section: Some("ai".into()) }, cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let id = self.hub.read(cx).connection_id;
        rexa_core::emit_studio(StudioEvent::CloseTab(TabSpec::View { view: "ai-chat".into(), params: json!({"connectionId": id}) }), cx);
    }

    fn open_permissions(&mut self, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let current = crate::settings::permission_mode(&hub.read(cx).settings).to_string();
        let draft = cx.new(|_| PermissionDraft(current));
        rexa_ui::open_dialog(cx, move |_, cx| {
            let t = cx.tokens().clone();
            let sel = draft.read(cx).0.clone();
            let draft = draft.clone();
            let (d2, h2) = (draft.clone(), hub.clone());
            Dialog::new()
                .max_w(480.)
                .title("Assistant permissions")
                .description("Choose what the assistant can read from your database.")
                .child(rexa_ui::ai_access::choices(&sel, &t, move |value, _, cx| {
                    draft.update(cx, |d, cx| {
                        d.0 = value.into();
                        cx.notify();
                    });
                }))
                .footer(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(Button::new("perm-cancel").ghost().label("Cancel").on_click(|_, _, cx| rexa_ui::close_top(cx)))
                        .child(Button::new("perm-confirm").label("Confirm").on_click(move |_, _, cx| {
                            let mode = d2.read(cx).0.clone();
                            h2.update(cx, |h, cx| h.set_permission_mode(&mode, cx));
                            rexa_ui::close_top(cx);
                        })),
                )
        });
    }

    fn delete_chat(&mut self, chat_id: String, cx: &mut Context<Self>) {
        let hub = self.hub.clone();
        let title = hub.read(cx).chats.iter().find(|c| c.id == chat_id).map(|c| c.title.clone());
        let desc = match title {
            Some(t) => format!("\"{t}\" and its conversation will be permanently removed. This cannot be undone."),
            None => "This chat and its conversation will be permanently removed. This cannot be undone.".into(),
        };
        let ok = rexa_ui::confirm(rexa_ui::ConfirmOptions { description: Some(desc.into()), ..rexa_ui::ConfirmOptions::destructive("Delete chat?").confirm_text("Delete") }, cx);
        cx.spawn(async move |_, cx| {
            if ok.await {
                cx.update(|cx| {
                    if let Err(e) = hub.update(cx, |h, cx| h.remove_chat(&chat_id, cx)) {
                        rexa_ui::toast::error(format!("Failed to delete chat. {e}"), cx);
                    }
                });
            }
        })
        .detach();
    }

    // ---- render pieces ---------------------------------------------------------------------

    fn header_button(id: &'static str, name: IconName, tip: &'static str, t: &Tokens, f: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
        let hover_bg = if t.dark { white(0.06) } else { with_alpha(t.muted, 0.6) };
        Tooltip::studio(tip).child(
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .size_8()
                .tw_rounded_lg()
                .text_color(t.muted_foreground)
                .cursor_pointer()
                .hover(move |s| s.bg(hover_bg))
                .on_click(move |_, w, cx| f(w, cx))
                .child(Icon::new(name).size(px(14.))),
        )
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let hub = self.hub.read(cx);
        let title = hub.active_title();
        let chats = hub.chats.clone();
        let active = hub.active_chat_id.clone();
        let (h1, h2) = (self.hub.clone(), self.hub.clone());
        let this = cx.entity().downgrade();
        let this2 = this.clone();
        let history = DropdownMenu::new("ai-history")
            .align(rexa_ui::Align::Start)
            .trigger(
                div()
                    .id("ai-history-trigger")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h_7()
                    .px_2()
                    .tw_rounded_md()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.foreground)
                    .cursor_pointer()
                    .hover(|s| s.bg(rexa_ui::veil(0.06)))
                    .child(truncate(div().max_w(px(180.))).child(title))
                    .child(div().opacity(0.7).child(Icon::new(IconName::ChevronDown).size(px(12.)))),
            )
            .menu(move |mut m, _, cx| {
                let t = cx.tokens().clone();
                m = m.w(256.);
                let h = h1.clone();
                m = m.item(MenuItem::new("New Chat").icon(IconName::Plus).text_xs().on_select(move |_, cx| h.update(cx, |h, cx| h.start_new_chat(cx))));
                if !chats.is_empty() {
                    m = m.separator();
                }
                for c in &chats {
                    let (h, id) = (h2.clone(), c.id.clone());
                    let (del_id, this) = (c.id.clone(), this.clone());
                    let is_active = active.as_deref() == Some(c.id.as_str());
                    let row = div()
                        .flex()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .child(truncate(div().flex_1().min_w_0()).child(c.title.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .when(is_active, |d| d.child(div().opacity(0.7).child(Icon::new(IconName::ChevronRight).size(px(14.)))))
                                .child(
                                    Tooltip::studio("Delete Chat").side(rexa_ui::Side::Right).child(
                                        div()
                                            .id(SharedString::from(format!("del-{}", c.id)))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size_6()
                                            .tw_rounded_md()
                                            .text_color(t.muted_foreground)
                                            .hover(|s| s.text_color(tw("red-500")))
                                            .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| {
                                                cx.stop_propagation();
                                                let id = del_id.clone();
                                                this.update(cx, |this, cx| this.delete_chat(id, cx)).ok();
                                            })
                                            .child(Icon::new(IconName::Trash).size(px(12.))),
                                    ),
                                ),
                        );
                    m = m.item(MenuItem::new("").text_xs().leading(row.flex_1()).on_select(move |_, cx| h.update(cx, |h, cx| h.select_chat(&id, cx))));
                }
                m
            });
        let hub_new = self.hub.clone();
        div()
            .flex()
            .flex_shrink_0()
            .h(px(44.))
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(t.border)
            .px_4()
            .child(div().flex().items_center().child(history))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(Self::header_button("ai-new", IconName::Plus, "New Chat", &t, move |_, cx| hub_new.update(cx, |h, cx| h.start_new_chat(cx))))
                    .child(Self::header_button("ai-settings", IconName::Settings, "AI Settings", &t, |_, cx| Self::open_settings(cx)))
                    .child(Self::header_button("ai-perm", IconName::Shield, "Permissions", &t, {
                        let this = this2.clone();
                        move |_, cx| {
                            this.update(cx, |this, cx| this.open_permissions(cx)).ok();
                        }
                    }))
                    .child(Self::header_button("ai-close", IconName::X, "Close AI", &t, {
                        let this = this2.clone();
                        move |_, cx| {
                            this.update(cx, |this, cx| this.close(cx)).ok();
                        }
                    })),
            )
    }

    fn inline(id: String, order: u64, node: &Block, t: &Tokens) -> AnyElement {
        #[derive(Default)]
        struct Line {
            text: String,
            styles: Vec<(std::ops::Range<usize>, HighlightStyle)>,
            links: Vec<(std::ops::Range<usize>, String)>,
            code: Vec<std::ops::Range<usize>>,
        }
        impl Line {
            fn append(&mut self, node: &Block, mut style: HighlightStyle, t: &Tokens) {
                let start = self.text.len();
                match node {
                    Block::Strong(_) => style.font_weight = Some(FontWeight::SEMIBOLD),
                    Block::Emphasis(_) => style.font_style = Some(gpui::FontStyle::Italic),
                    Block::Delete(_) => style.strikethrough = Some(gpui::StrikethroughStyle { thickness: px(1.), color: None }),
                    Block::InlineCode(code) => {
                        self.code.push(start..start + code.value.len());
                        // Keep a separate shaped run for the monospace font override.
                        style.color.get_or_insert(t.foreground);
                    }
                    Block::Link(link) if url::Url::parse(&link.url).is_ok_and(|u| matches!(u.scheme(), "http" | "https")) => {
                        style.color = Some(t.primary);
                        for child in &link.children { self.append(child, style, t); }
                        self.links.push((start..self.text.len(), link.url.clone()));
                        return;
                    }
                    _ => {}
                }
                if let Some(children) = node.children() {
                    for child in children { self.append(child, style, t); }
                    return;
                }
                match node {
                    Block::Break(_) => self.text.push('\n'),
                    Block::Image(img) => self.text.push_str(&img.alt),
                    Block::Text(text) => self.text.push_str(&text.value.replace('\n', " ")),
                    _ => self.text.push_str(&node.to_string()),
                }
                if style != HighlightStyle::default() && self.text.len() > start {
                    self.styles.push((start..self.text.len(), style));
                }
            }
        }
        let mut line = Line::default();
        line.append(node, HighlightStyle::default(), t);
        let fonts = line.code.iter().cloned().map(|range| (range, rexa_ui::MONO.into()));
        let (text, layout) = if line.links.is_empty() {
            let text = rexa_ui::SelectableStyledText::new(SharedString::from(id), line.text)
                .highlights(line.styles).font_family_overrides(fonts).document_order(order);
            let layout = text.layout().clone();
            (text.into_any_element(), layout)
        } else {
            let styled = gpui::StyledText::new(line.text).with_highlights(line.styles).with_font_family_overrides(fonts);
            let layout = styled.layout().clone();
            let (ranges, urls): (Vec<_>, Vec<_>) = line.links.into_iter().unzip();
            let text = gpui::InteractiveText::new(SharedString::from(id), styled)
                .on_click(ranges, move |i, _, cx| cx.open_url(&urls[i]));
            (text.into_any_element(), layout)
        };
        if line.code.is_empty() { return text; }
        let bg = with_alpha(t.foreground, if t.dark { 0.10 } else { 0.07 });
        let background = gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| Self::paint_code(&layout, &line.code, bg, window),
        ).absolute().inset_0();
        div().relative().child(background).child(text).into_any_element()
    }

    // Paint each visual line separately. Whitespace used for padding must never enter
    // the selectable text, especially when copying a column name or a SQL expression.
    fn paint_code(layout: &gpui::TextLayout, ranges: &[std::ops::Range<usize>], bg: gpui::Hsla, window: &mut Window) {
        use gpui::{point, Bounds, TextAlign};
        let bounds = layout.bounds();
        let height = layout.line_height();
        let align = window.text_style().text_align;
        let mut y = bounds.top();
        let mut offset = 0;
        for line in layout.line_layouts() {
            let raw = &line.unwrapped_layout;
            let mut start = 0;
            let breaks = line.wrap_boundaries().iter().map(|b| raw.runs[b.run_ix].glyphs[b.glyph_ix].index);
            for end in breaks.chain([line.len()]) {
                let x0 = raw.x_for_index(start);
                let remaining = bounds.size.width - (raw.x_for_index(end) - x0);
                let x = bounds.left() - x0 + match align {
                    TextAlign::Left => px(0.),
                    TextAlign::Center => remaining / 2.,
                    TextAlign::Right => remaining,
                };
                for range in ranges {
                    if range.start >= offset + end { break; }
                    if range.end <= offset + start { continue; }
                    let left = x + raw.x_for_index(range.start.max(offset + start) - offset);
                    let right = x + raw.x_for_index(range.end.min(offset + end) - offset);
                    if right > left {
                        let rect = Bounds::from_corners(point(left - px(2.5), y + px(1.)), point(right + px(2.5), y + height - px(1.)));
                        window.paint_quad(gpui::fill(rect, bg).corner_radii(px(4.)));
                    }
                }
                start = end;
                y += height;
            }
            offset += line.len() + 1;
        }
    }

    fn copy_button(id: String, text: String) -> impl IntoElement {
        Tooltip::studio("Copy").child(
            Button::new(SharedString::from(id)).ghost().size(ButtonSize::IconXs).icon(IconName::Copy)
                .aria_label("Copy").on_click(move |_, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                    rexa_ui::toast::success("Copied", cx);
                }),
        )
    }

    fn message_actions(&self, m: &crate::chat_store::StoredMessage, cx: &mut Context<Self>) -> impl IntoElement {
        let user = m.role == "user";
        let hub = self.hub.read(cx);
        let busy = hub.is_sending || hub.pending_approval.is_some();
        let draft = !self.draft_text(cx).is_empty() || !self.attachments.is_empty();
        let id = m.id.clone();
        let content = m.content.clone();
        let label = if user { "Edit" } else { "Revert" };
        let tip = if draft {
            "Finish your draft before restoring an earlier prompt"
        } else {
            "Restore this prompt in a new chat. The original chat and database are unchanged."
        };
        let button = |action: &'static str, icon| {
            Button::new(SharedString::from(format!("msg-{action}-{}", m.id)))
                .ghost().size(ButtonSize::Xs).icon(icon).label(action)
        };
        div().flex().items_center().gap_1().when(user, |d| d.justify_end())
            .child(Self::copy_button(format!("copy-msg-{id}"), m.content.clone()))
            .when(!user, |d| d.child(button("Quote", IconName::PencilLine)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let mut text = this.draft_text(cx);
                    if !text.is_empty() { text.push_str("\n\n"); }
                    for line in content.lines() {
                        text.push_str("> ");
                        text.push_str(line);
                        text.push('\n');
                    }
                    text.push('\n');
                    this.set_draft(text, window, cx);
                }))))
            .when(!busy, |d| d.child(Tooltip::studio(tip).child(
                button(label, if user { IconName::Pencil } else { IconName::Undo2 })
                    .disabled(draft)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.draft_text(cx).is_empty() || !this.attachments.is_empty() { return; }
                        match this.hub.update(cx, |hub, cx| hub.restore_prompt(&id, cx)) {
                            Ok(prompt) => {
                                this.set_draft(prompt, window, cx);
                                this.trace_expanded = None;
                                rexa_ui::toast::success("Prompt restored. Original chat kept in history.", cx);
                            }
                            Err(e) => { rexa_ui::toast::error(e.to_string(), cx); }
                        }
                    })),
            )))
    }

    fn sql_block(&self, idx: String, query: &str, order: u64, t: &Tokens) -> AnyElement {
        let mut highlights = Vec::new();
        for (range, kind) in markdown::sql_tokens(query) {
            let color = match kind {
                SqlToken::Comment => t.muted_foreground,
                SqlToken::String => rexa_ui::ink("emerald-400"),
                SqlToken::Number => rexa_ui::ink("amber-300"),
                SqlToken::Keyword => rexa_ui::ink("blue-400"),
                SqlToken::Plain => t.foreground,
            };
            highlights.push((range, HighlightStyle { color: Some(color), ..Default::default() }));
        }
        let code = rexa_ui::SelectableStyledText::new(SharedString::from(format!("sql-text-{idx}")), query.to_string()).highlights(highlights).document_order(order);
        let (q1, q2) = (query.to_string(), query.to_string());
        let btn = |id: String, name: IconName, label: &'static str| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .gap_1()
                .h_6()
                .px(px(6.))
                .tw_rounded_md()
                .tw_text_xs()
                .text_color(t.muted_foreground)
                .cursor_pointer()
                .hover(|s| s.bg(rexa_ui::veil(0.06)))
                .child(Icon::new(name).size(px(12.)))
                .child(label)
        };
        div()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(t.border)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(t.border)
                    .px(px(10.))
                    .py(px(6.))
                    .child(div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).child("SQL"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Self::copy_button(format!("sql-copy-{idx}"), query.into()))
                            .child(Tooltip::studio("Open in Editor").child(btn(format!("sql-open-{idx}"), IconName::ExternalLink, "Editor").on_click(move |_, _, cx| send_to_sql(&q1, false, cx))))
                            .child(Tooltip::studio("Run Query").child(btn(format!("sql-run-{idx}"), IconName::Play, "Run").on_click(move |_, _, cx| send_to_sql(&q2, true, cx)))),
                    ),
            )
            .child(div().bg(t.background).px(px(10.)).py_2().font_family(rexa_ui::MONO).tw_text_xs().line_height(px(20.)).child(code))
            .into_any_element()
    }

    fn task_rows(&self, key: &str, block: &markdown::TaskBlock, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let list = block.list;
        let mut wrap = div().flex().flex_col().w_full().max_w(px(440.));
        wrap = if list { wrap.overflow_hidden().tw_rounded_xl().bg(t.card).border_1().border_color(t.border).shadow_sm() } else { wrap.gap_2() };
        for (i, task) in block.tasks.iter().enumerate() {
            let k = format!("{key}:{}", task.id);
            let open = self.task_open.get(&k).copied().unwrap_or(false);
            let clickable = !task.details.is_empty();
            let (badge_bg, badge_fg, glyph): (gpui::Hsla, gpui::Hsla, Option<IconName>) = match task.status.as_str() {
                "completed" => (with_alpha(tw("emerald-500"), 0.15), tw("emerald-500"), Some(IconName::Check)),
                "failed" => (with_alpha(t.destructive, 0.15), t.destructive, Some(IconName::X)),
                _ => (gpui::transparent_black(), t.foreground, None),
            };
            let badge = div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded_full()
                .bg(badge_bg)
                .text_color(badge_fg)
                .when(glyph.is_none(), |d| d.border(px(1.5)).border_color(if task.status == "in_progress" { t.foreground } else { t.border }).text_size(px(10.5)).font_weight(FontWeight::SEMIBOLD).child((i + 1).to_string()))
                .when_some(glyph, |d, g| d.child(Icon::new(g).size(px(12.))));
            let pill = match task.status.as_str() {
                "completed" => Some(("Completed", with_alpha(tw("emerald-500"), 0.1), tw("emerald-500"))),
                "failed" => Some(("Failed", with_alpha(t.destructive, 0.1), t.destructive)),
                _ => None,
            };
            let kc = k.clone();
            let mut row = div()
                .flex()
                .flex_col()
                .overflow_hidden()
                .hover(|s| s.bg(with_alpha(t.muted, 0.5)))
                .child(
                    div()
                        .id(SharedString::from(format!("task-{k}")))
                        .flex()
                        .h(px(44.))
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .px(px(10.))
                        .when(clickable, |d| d.cursor_pointer())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let v = this.task_open.get(&kc).copied().unwrap_or(false);
                            this.task_open.insert(kc.clone(), !v);
                            cx.notify();
                        }))
                        .child(div().flex().size_6().flex_shrink_0().items_center().justify_center().child(badge))
                        .child(truncate(div().flex_1().min_w_0()).text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(task.label.clone()))
                        .children(task.amount.clone().map(|a| div().text_size(px(12.5)).text_color(t.muted_foreground).child(a)))
                        .children(pill.map(|(l, bg, fg)| div().flex().items_center().h(px(22.)).rounded_full().bg(bg).px_2().text_size(px(11.5)).font_weight(FontWeight::MEDIUM).text_color(fg).child(l)))
                        .when(clickable, |d| d.child(div().flex().size_7().items_center().justify_center().text_color(with_alpha(t.muted_foreground, 0.7)).child(Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown }).size(px(15.))))),
                )
                .when(open, |d| {
                    d.child(
                        div().flex().mb(px(10.)).gap(px(10.)).px(px(10.)).child(div().w(px(24.)).flex().justify_center().child(div().w(px(1.)).h_full().bg(t.border))).child(
                            div().flex().flex_1().flex_col().gap(px(6.)).children(task.details.iter().map(|(l, m)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(div().tw_text_xs().text_color(t.muted_foreground).child(l.clone()))
                                    .child(div().font_family(rexa_ui::MONO).text_size(px(11.5)).text_color(with_alpha(t.muted_foreground, 0.7)).child(m.clone()))
                            })),
                        ),
                    )
                });
            row = if list {
                row.when(i + 1 < block.tasks.len(), |d| d.border_b_1().border_color(t.border))
            } else {
                row.bg(t.card).border_1().border_color(t.border).shadow_sm().rounded(px(if open { 14. } else { 22. }))
            };
            wrap = wrap.child(row);
        }
        wrap.into_any_element()
    }

    fn approval_card(&mut self, key: String, questions: &[ApprovalQuestion], resettable: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let n = questions.len();
        let state = self.approvals.entry(key.clone()).or_default();
        let qi = state.qi.min(n.saturating_sub(1));
        if state.closed {
            let k = key.clone();
            return div()
                .id(SharedString::from(format!("appr-open-{key}")))
                .tw_rounded_lg()
                .bg(t.card)
                .border_1()
                .border_color(t.border)
                .shadow_sm()
                .px_3()
                .py_2()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.foreground)
                .cursor_pointer()
                .hover(|s| s.bg(t.muted))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.approvals.get_mut(&k) {
                        s.closed = false;
                    }
                    cx.notify();
                }))
                .child("Open approval")
                .into_any_element();
        }
        if state.sent {
            let k = key.clone();
            return div()
                .flex()
                .w_full()
                .max_w(px(320.))
                .items_center()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded_full()
                        .bg(with_alpha(tw("emerald-500"), 0.1))
                        .py_1()
                        .pr(px(10.))
                        .pl_1()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(tw(if t.dark { "emerald-400" } else { "emerald-600" }))
                        .child(div().flex().items_center().justify_center().size(px(18.)).rounded_full().bg(tw("emerald-500")).text_color(gpui::white()).child(Icon::new(IconName::Check).size(px(11.))))
                        .child("Answers sent"),
                )
                .when(resettable, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("appr-reset-{key}")))
                            .tw_text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted_foreground)
                            .cursor_pointer()
                            .hover(|s| s.text_color(t.foreground))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.approvals.insert(k.clone(), ApprovalState::default());
                                cx.notify();
                            }))
                            .child("Start over"),
                    )
                })
                .into_any_element();
        }
        let q = &questions[qi];
        let custom = state.custom.entry(qi).or_insert_with(|| cx.new(|cx| InputState::new(window, cx).placeholder("Something else…"))).clone();
        let picked = state.answers.get(&qi).cloned().unwrap_or_default();
        let has_answer = !picked.is_empty() || !custom.read(cx).value().trim().is_empty();
        let last = qi + 1 == n;
        let mut options = div().flex().flex_col().gap_1().mt(px(10.));
        for (i, opt) in q.options.iter().enumerate() {
            let on = picked.contains(&i);
            let radio = q.kind == "radio";
            let k = key.clone();
            let mark = div()
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size_4()
                .when(radio, |d| d.rounded_full())
                .when(!radio, |d| d.rounded(px(5.)))
                .when(on, |d| d.bg(t.foreground).text_color(t.background))
                .when(!on, |d| d.border(px(1.5)).border_color(t.border))
                .when(on && radio, |d| d.child(div().size(px(6.)).rounded_full().bg(t.background)))
                .when(on && !radio, |d| d.child(Icon::new(IconName::Check).size(px(12.))));
            options = options.child(
                div()
                    .id(SharedString::from(format!("appr-{key}-{qi}-{i}")))
                    .flex()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .tw_rounded_lg()
                    .pl_1()
                    .pr_2()
                    .py_1()
                    .cursor_pointer()
                    .hover(|s| s.bg(t.muted))
                    .on_click(cx.listener(move |this, _, window, cx| this.toggle_option(&k, qi, i, window, cx)))
                    .child(mark)
                    .child(div().text_size(px(13.)).line_height(px(13.)).text_color(if on { t.foreground } else { t.muted_foreground }).child(opt.clone())),
            );
        }
        options = options.child(div().flex().items_center().gap(px(6.)).tw_rounded_lg().pl_1().pr_2().py_1().child(div().flex_1().min_w_0().pl(px(6.)).text_size(px(13.)).child(Input::new(&custom).appearance(false))));
        let (k_prev, k_next, k_skip, k_send) = (key.clone(), key.clone(), key.clone(), key.clone());
        let qs_send: Vec<ApprovalQuestion> = questions.to_vec();
        let nav = |id: String, name: IconName, disabled: bool| {
            div()
                .id(SharedString::from(id))
                .flex()
                .items_center()
                .justify_center()
                .size(px(18.))
                .rounded(px(5.))
                .when(disabled, |d| d.opacity(0.3))
                .when(!disabled, |d| d.cursor_pointer().hover(|s| s.text_color(t.foreground)))
                .child(Icon::new(name).size(px(14.)))
        };
        div()
            .w_full()
            .max_w(px(320.))
            .child(
                div()
                    .relative()
                    .overflow_hidden()
                    .tw_rounded_xl()
                    .bg(t.card)
                    .shadow_sm()
                    .border_1()
                    .border_color(t.border)
                    .child(
                        div()
                            .id(SharedString::from(format!("appr-x-{key}")))
                            .absolute()
                            .right(px(10.))
                            .top(px(10.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size_7()
                            .rounded_full()
                            .text_color(t.muted_foreground)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.muted).text_color(t.foreground))
                            .on_click(cx.listener({
                                let k = key.clone();
                                move |this, _, _, cx| {
                                    if let Some(s) = this.approvals.get_mut(&k) {
                                        s.closed = true;
                                    }
                                    cx.notify();
                                }
                            }))
                            .child(Icon::new(IconName::X).size(px(14.))),
                    )
                    .child(div().p_4().child(div().pr_7().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(q.q.clone())).child(options))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_3()
                            .border_t_1()
                            .border_color(t.border)
                            .bg(with_alpha(t.muted, 0.2))
                            .px_4()
                            .py(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_color(t.muted_foreground)
                                    .child(nav(format!("appr-prev-{key}"), IconName::ChevronUp, qi == 0).on_click(cx.listener(move |this, _, _, cx| this.goto(&k_prev, qi.saturating_sub(1), cx))))
                                    .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(format!("{} / {}", qi + 1, n)))
                                    .child(nav(format!("appr-next-{key}"), IconName::ChevronDown, last).on_click(cx.listener(move |this, _, _, cx| {
                                        if !last {
                                            this.goto(&k_next, qi + 1, cx)
                                        }
                                    }))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(Button::new(SharedString::from(format!("appr-skip-{key}"))).ghost().size(ButtonSize::Sm).label("Skip").on_click(cx.listener(move |this, _, _, cx| {
                                        if last {
                                            if let Some(s) = this.approvals.get_mut(&k_skip) {
                                                s.closed = true;
                                            }
                                            cx.notify();
                                        } else {
                                            this.goto(&k_skip, qi + 1, cx);
                                        }
                                    })))
                                    .child(Button::new(SharedString::from(format!("appr-send-{key}"))).size(ButtonSize::Sm).label(if last { "Send" } else { "Continue" }).disabled(!has_answer).on_click(cx.listener(move |this, _, _, cx| {
                                        if last {
                                            this.send_approval(&k_send, &qs_send, cx);
                                        } else {
                                            this.goto(&k_send, qi + 1, cx);
                                        }
                                    }))),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn goto(&mut self, key: &str, qi: usize, cx: &mut Context<Self>) {
        if let Some(s) = self.approvals.get_mut(key) {
            s.qi = qi;
        }
        cx.notify();
    }

    fn toggle_option(&mut self, key: &str, qi: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let questions = self.current_questions(key, cx);
        let n_questions = questions.len();
        let radio = questions.get(qi).is_none_or(|q| q.kind == "radio");
        let Some(s) = self.approvals.get_mut(key) else { return };
        let picked = s.answers.entry(qi).or_default();
        if radio {
            *picked = vec![i];
            if let Some(c) = s.custom.get(&qi) {
                c.update(cx, |c, cx| c.set_value("", window, cx));
            }
            if qi + 1 < n_questions {
                let k = key.to_string();
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(480)).await;
                    this.update(cx, |this, cx| this.goto(&k, qi + 1, cx)).ok();
                })
                .detach();
            }
        } else if let Some(pos) = picked.iter().position(|x| *x == i) {
            picked.remove(pos);
        } else {
            picked.push(i);
        }
        cx.notify();
    }

    /// Questions behind an approval card key ("pending" or "<message id>:<block>").
    fn current_questions(&self, key: &str, cx: &App) -> Vec<ApprovalQuestion> {
        let hub = self.hub.read(cx);
        if key.starts_with("pending:") {
            return hub.pending_approval.as_ref().map(|(_, q)| q.clone()).unwrap_or_default();
        }
        let mut path = key.split(':');
        let Some(blocks) = path.next().and_then(|id| self.parsed.get(id)) else { return Vec::new() };
        let mut children = blocks.1.as_slice();
        for index in path {
            let Some(node) = index.parse::<usize>().ok().and_then(|i| children.get(i)) else { break };
            if let Block::Code(fence) = node {
                return markdown::parse_approval_block(&fence.value).map(|(q, _)| q).unwrap_or_default();
            }
            let Some(nodes) = node.children() else { break };
            children = nodes;
        }
        Vec::new()
    }

    fn send_approval(&mut self, key: &str, questions: &[ApprovalQuestion], cx: &mut Context<Self>) {
        let Some(s) = self.approvals.get_mut(key) else { return };
        let payload: Vec<Value> = questions
            .iter()
            .enumerate()
            .map(|(idx, q)| {
                let selected: Vec<String> = s.answers.get(&idx).into_iter().flatten().filter_map(|i| q.options.get(*i).cloned()).collect();
                let custom = s.custom.get(&idx).map(|c| c.read(cx).value().trim().to_string()).filter(|c| !c.is_empty());
                let mut v = json!({"question": q.q, "type": q.kind, "selected": selected});
                if let Some(c) = custom {
                    v["custom"] = Value::from(c);
                }
                v
            })
            .collect();
        s.sent = true;
        if key.starts_with("pending:") {
            self.approvals.remove(key);
        }
        let res = self.hub.update(cx, |h, cx| h.submit_approval(payload, cx));
        if let Err(e) = res {
            rexa_ui::toast::error(format!("{e:#}"), cx);
        }
        cx.notify();
    }

    fn message_content(&mut self, msg_id: &str, content: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Streaming repaints every frame. Reparse only the message that changed.
        let cached = self.parsed.entry(msg_id.into()).or_default();
        if cached.0 != content {
            *cached = (content.into(), std::rc::Rc::new(markdown::parse_blocks(content)));
        }
        let blocks = cached.1.clone();
        self.render_blocks(msg_id, &blocks, &std::cell::Cell::new(0), window, cx)
    }

    fn render_blocks(&mut self, prefix: &str, blocks: &[Block], next: &std::cell::Cell<u64>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let mut col = div().flex().flex_col().min_w_0().gap_3().tw_text_sm().line_height(px(21.)).text_color(t.foreground);
        let order = || { let n = next.get(); next.set(n + 1); n };
        for (i, block) in blocks.iter().enumerate() {
            let key = format!("{prefix}:{i}");
            let el = match block {
                Block::Heading(h) => {
                    let size = match h.depth { 1 => 20., 2 => 17., _ => 15. };
                    div().mt_1().text_size(px(size)).line_height(px(size + 7.)).font_weight(FontWeight::SEMIBOLD)
                        .child(Self::inline(format!("md-{key}"), order(), block, &t)).into_any_element()
                }
                Block::ThematicBreak(_) => div().h_px().bg(t.border).into_any_element(),
                Block::Blockquote(q) => div().border_l_2().border_color(t.muted_foreground).pl_3()
                    .child(self.render_blocks(&key, &q.children, next, window, cx)).into_any_element(),
                Block::List(list) => {
                    let mut rows = div().flex().flex_col().gap_1();
                    for (j, item) in list.children.iter().enumerate() {
                        let Block::ListItem(item) = item else { continue };
                        let marker = match item.checked {
                            Some(true) => "☑".to_string(),
                            Some(false) => "☐".to_string(),
                            None if list.ordered => format!("{}.", list.start.unwrap_or(1) as usize + j),
                            None => "•".to_string(),
                        };
                        rows = rows.child(div().flex().gap_2()
                            .child(div().min_w(px(12.)).flex_shrink_0().text_center().text_color(t.muted_foreground).child(marker))
                            .child(div().flex_1().min_w_0().child(self.render_blocks(&format!("{key}:{j}"), &item.children, next, window, cx))));
                    }
                    rows.into_any_element()
                }
                Block::Code(fence) => {
                    let code = &fence.value;
                    let lang = fence.lang.as_deref().unwrap_or_default().to_lowercase();
                    if ["sql", "postgresql", "postgres", "mysql", "sqlite"].contains(&lang.as_str()) {
                        self.sql_block(key, code, order(), &t)
                    } else if let Some(tb) = ["tasks", "task", "task-rows", "task_rows"].contains(&lang.as_str()).then(|| markdown::parse_task_block(code)).flatten() {
                        self.task_rows(&key, &tb, &t, cx)
                    } else if let Some((qs, resettable)) = ["approval", "ask", "questions", "question"].contains(&lang.as_str()).then(|| markdown::parse_approval_block(code)).flatten() {
                        self.approval_card(key, &qs, resettable, window, cx)
                    } else {
                        div().overflow_hidden().tw_rounded_lg().border_1().border_color(t.border).bg(with_alpha(t.muted, 0.4))
                            .child(div().flex().items_center().justify_between().px_2().py_1().tw_text_xs().text_color(t.muted_foreground)
                                .child(truncate(div().min_w_0()).child(if lang.is_empty() { "Code".to_string() } else { lang }))
                                .child(Self::copy_button(format!("copy-code-{key}"), code.clone())))
                            .child(div().bg(t.background).p_3().font_family(rexa_ui::MONO).tw_text_xs().line_height(px(20.))
                                .child(rexa_ui::SelectableStyledText::new(SharedString::from(format!("code-{key}")), code.clone()).document_order(order())))
                            .into_any_element()
                    }
                }
                Block::Table(table) => {
                    let mut grid = div().w_full().min_w(px(table.align.len() as f32 * 94.)).tw_text_xs()
                        .tw_rounded_lg().border_1().border_color(t.border);
                    for (ri, row) in table.children.iter().enumerate() {
                        let Block::TableRow(row) = row else { continue };
                        let mut line = div().flex().border_color(t.border)
                            .when(ri == 0, |d| d.bg(t.muted).rounded_t(px(9.)).font_weight(FontWeight::SEMIBOLD)
                                .when(table.children.len() == 1, |d| d.rounded_b(px(9.))))
                            .when(ri > 0, |d| d.border_t_1());
                        for (ci, align) in table.align.iter().enumerate() {
                            let mut cell = div().flex_1().min_w_0().px_2().py(px(6.))
                                .when(*align == markdown_rs::mdast::AlignKind::Right, |d| d.text_right())
                                .when(*align == markdown_rs::mdast::AlignKind::Center, |d| d.text_center());
                            if let Some(value) = row.children.get(ci) {
                                cell = cell.child(Self::inline(format!("td-{key}-{ri}-{ci}"), order(), value, &t));
                            }
                            line = line.child(cell);
                        }
                        grid = grid.child(line);
                    }
                    div().id(SharedString::from(format!("table-{key}"))).overflow_x_scroll()
                        .child(grid).into_any_element()
                }
                Block::Definition(_) => continue,
                _ => div().child(Self::inline(format!("md-{key}"), order(), block, &t)).into_any_element(),
            };
            col = col.child(el);
        }
        col.into_any_element()
    }

    fn empty_state(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let hub = self.hub.read(cx);
        let ideas: Vec<String> = hub.catalog.iter().take(3).flat_map(|e| [format!("Show the schema for {}", e.table), format!("Give me a summary of {}.{}", e.schema, e.table)]).take(4).collect();
        div()
            .flex()
            .flex_col()
            .gap_6()
            .px_2()
            .py_4()
            .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(rexa_ui::tight("How can I assist you?")))
            .child(
                div().flex().flex_col().gap_3().child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child("Ideas")).children(ideas.into_iter().enumerate().map(|(i, idea)| {
                    let text = idea.clone();
                    div()
                        .id(("ai-idea", i))
                        .flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .tw_text_sm()
                        .text_color(t.foreground)
                        .cursor_pointer()
                        .hover(|s| s.text_color(with_alpha(t.foreground, 0.8)))
                        .on_click(cx.listener(move |this, _, window, cx| this.set_draft(text.clone(), window, cx)))
                        .child(icon(IconName::FileText, 16., t.muted_foreground).flex_shrink_0())
                        .child(idea)
                })),
            )
            .into_any_element()
    }

    /// `AgentTrace`.
    fn trace(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let hub = self.hub.read(cx);
        let steps = hub.steps.clone();
        let active = hub.is_sending;
        let has_rows = !steps.is_empty();
        let expanded = self.trace_expanded.unwrap_or(has_rows);
        let n = steps.len();
        div()
            .flex()
            .flex_col()
            .w_full()
            .child(
                div()
                    .id("ai-trace")
                    .flex()
                    .items_center()
                    .gap_2()
                    .mx(px(-6.))
                    .px(px(6.))
                    .py_1()
                    .tw_rounded_md()
                    .when(has_rows, |d| d.cursor_pointer().hover(|s| s.bg(t.muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if has_rows {
                            this.trace_expanded = Some(!expanded);
                            cx.notify();
                        }
                    }))
                    // ShimmerLabel: the moving gradient is approximated by muted text.
                    .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).whitespace_nowrap().child("Thinking"))
                    .child(div().font_family(rexa_ui::MONO).text_size(px(11.5)).text_color(t.muted_foreground).child(hub.elapsed_label()))
                    .when(has_rows, |d| d.child(icon(if expanded { IconName::ChevronUp } else { IconName::ChevronDown }, 14., t.muted_foreground))),
            )
            .when(expanded && has_rows, |d| {
                d.child(
                    div().relative().mt_1().ml(px(5.)).pl_4().child(div().absolute().left(px(3.)).top(px(-8.)).bottom(px(2.)).w(px(1.)).bg(t.border)).child(div().flex().flex_col().gap_1().py_1().children(steps.into_iter().enumerate().map(
                        |(i, step)| {
                            let done = !active || i + 1 < n;
                            div()
                                .flex()
                                .min_h_7()
                                .w_full()
                                .items_center()
                                .gap_2()
                                .rounded(px(6.))
                                .px(px(6.))
                                .py(px(2.))
                                .child(if done {
                                    icon(IconName::Check, 14., t.muted_foreground).into_any_element()
                                } else {
                                    div().size_3().flex_shrink_0().rounded_full().border(px(1.5)).border_color(t.border).into_any_element()
                                })
                                .child(truncate(div().min_w_0()).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(step))
                        },
                    ))),
                )
            })
            .into_any_element()
    }

    fn render_menus(&self, draft: &str, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = cx.tokens().clone();
        let mut out = Vec::new();
        if let Some(menu) = self.menu(draft) {
            let rows = self.rows(draft, cx);
            let query = parse_token(draft).map(|(_, q, _)| q).unwrap_or_default();
            let active = self.active_row.min(rows.len().saturating_sub(1));
            out.push(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(gpui::relative(1.))
                    .mb_2()
                    .flex()
                    .flex_col()
                    .max_h(px(260.))
                    .overflow_hidden()
                    .rounded(px(10.))
                    .border_1()
                    .border_color(t.border)
                    .bg(t.popover)
                    .p_1()
                    .shadow_lg()
                    .occlude()
                    .child(
                        div()
                            .id("ai-at-menu")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pr_1()
                            .children(rows.iter().enumerate().map(|(i, row)| {
                                let key = row.key.clone();
                                div()
                                    .id(SharedString::from(format!("at-{}", row.key)))
                                    .flex()
                                    .h_9()
                                    .w_full()
                                    .items_center()
                                    .gap(px(10.))
                                    .rounded(px(6.))
                                    .px_2()
                                    .cursor_pointer()
                                    .when(i == active, |d| d.bg(t.muted))
                                    .hover(|s| s.bg(with_alpha(t.muted, 0.5)))
                                    .on_click(cx.listener(move |this, _, window, cx| this.pick(&key, window, cx)))
                                    .when(menu == Menu::At, |d| d.child(div().flex().size_5().flex_shrink_0().items_center().justify_center().text_color(t.muted_foreground).child(Icon::new(row.glyph.clone()).size(px(15.)))))
                                    .child(div().flex_shrink_0().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(row.name.clone()))
                                    .child(truncate(div().flex_1().min_w_0()).tw_text_xs().text_color(t.muted_foreground).child(row.desc.clone()))
                            }))
                            .when(rows.is_empty(), |d| d.child(div().flex().h_9().items_center().px_2().tw_text_xs().text_color(t.muted_foreground).child(format!("No matches for “{query}”")))),
                    )
                    .child(
                        div()
                            .mt_1()
                            .flex_shrink_0()
                            .border_t_1()
                            .border_color(t.border)
                            .px_2()
                            .pt(px(6.))
                            .pb_1()
                            .text_size(px(11.))
                            .text_color(t.muted_foreground)
                            .child(if menu == Menu::At { "Type to search sources & files" } else { "Type to search commands" }),
                    )
                    .into_any_element(),
            );
        }
        if self.model_open {
            let hub = self.hub.read(cx);
            let models = hub.models();
            let selected = hub.selected_model_key();
            let composer = self.composer_bounds.get();
            let trigger = self.model_anchor.get();
            let width = composer.size.width.min(px(320.));
            let right = trigger.right().max(composer.left() + width).min(composer.right());
            let anchor = gpui::Bounds::new(gpui::point(right, composer.top()), gpui::size(px(0.), px(0.)));
            let mut list = div()
                .id("ai-model-menu")
                .w(width)
                .max_h(px(260.))
                .overflow_y_scroll()
                .rounded(px(10.))
                .border_1()
                .border_color(t.border)
                .bg(t.popover)
                .p_1()
                .shadow_lg()
                .occlude();
            if models.is_empty() {
                list = list.child(
                    div()
                        .px_2()
                        .py_6()
                        .flex()
                        .flex_col()
                        .items_center()
                        .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("No models available"))
                        .child(div().mt_1().text_size(px(11.)).line_height(px(16.)).text_color(t.muted_foreground).child("Sign in to a supported local CLI or add an API provider in AI Settings.")),
                );
            }
            for m in models {
                let on = selected.as_deref() == Some(m.key.as_str());
                let (p, md) = (m.provider.clone(), m.model.clone());
                list = list.child(
                    div()
                        .id(SharedString::from(format!("model-{}", m.key)))
                        .flex()
                        .h_8()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.))
                        .px_2()
                        .cursor_pointer()
                        .hover(|s| s.bg(t.muted))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.model_open = false;
                            this.hub.update(cx, |h, cx| h.select_model(&p, &md, cx));
                            this.draft.update(cx, |s, cx| s.focus(window, cx));
                        }))
                        .child(provider_badge(&m.provider, 14., &t))
                        .child(truncate(div().flex_1().min_w_0()).text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(m.name.clone()))
                        .child(div().flex_shrink_0().text_size(px(11.)).text_color(t.muted_foreground).child(m.tag.clone()))
                        .child(div().flex_shrink_0().text_color(t.foreground).when(!on, |d| d.invisible()).child(Icon::new(IconName::Check).size(px(13.)))),
                );
            }
            let loading = hub.local_models_loading();
            list = list.child(div().my_1().border_t_1().border_color(t.border)).child(
                Button::new("refresh-local-models").ghost().size(ButtonSize::Sm)
                    .label(if loading { "Detecting local CLIs…" } else { "Refresh local CLIs" })
                    .disabled(loading)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.hub.update(cx, |hub, cx| hub.refresh_local_models(cx));
                    })),
            );
            list = list.child(div().my_1().border_t_1().border_color(t.border)).child(
                div()
                    .id("model-settings")
                    .flex()
                    .h_8()
                    .w_full()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .px_2()
                    .tw_text_xs()
                    .text_color(t.muted_foreground)
                    .cursor_pointer()
                    .hover(|s| s.bg(t.muted))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.model_open = false;
                        Self::open_settings(cx);
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::Plus).size(px(13.)))
                    .child("AI Settings…"),
            );
            out.push(rexa_ui::popup::floating(
                anchor, rexa_ui::Side::Top, rexa_ui::Align::End, 8., 0., list,
            ));
        }
        out
    }

    fn prompt_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let draft = self.draft_text(cx);
        let hub = self.hub.read(cx);
        let streaming = hub.is_sending;
        let models = hub.models();
        let disabled = models.is_empty();
        let model = hub.selected_model_key().and_then(|k| models.iter().find(|m| m.key == k).cloned());
        let can_send = (!draft.trim().is_empty() || !self.attachments.is_empty()) && !disabled;
        let model_label = model.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| "Select model".into());
        let plus = div()
            .id("ai-plus")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .size_7()
            .rounded_full()
            .text_color(t.muted_foreground)
            .when(self.plus_open, |d| d.bg(t.muted).text_color(t.foreground))
            .when(disabled, |d| d.opacity(0.4))
            .when(!disabled, |d| d.cursor_pointer().hover(|s| s.bg(t.muted).text_color(t.foreground)))
            .on_click(cx.listener(move |this, _, window, cx| {
                if disabled {
                    return;
                }
                this.model_open = false;
                this.plus_open = !this.plus_open;
                this.draft.update(cx, |s, cx| s.focus(window, cx));
                cx.notify();
            }))
            .child(Icon::new(IconName::Plus).size(px(16.)));
        let anchor = self.model_anchor.clone();
        let picker_open = self.model_open;
        let chat = cx.entity().downgrade();
        let model_bounds = gpui::canvas(
            move |bounds, _, cx| {
                if anchor.replace(bounds) != bounds && picker_open {
                    let chat = chat.clone();
                    cx.defer(move |cx| {
                        chat.update(cx, |_, cx| cx.notify()).ok();
                    });
                }
            },
            |_, _, _, _| {},
        ).absolute().inset_0();
        let model_btn = div()
            .id("ai-model")
            .relative()
            .child(model_bounds)
            .flex()
            .flex_shrink_0()
            .h_7()
            .items_center()
            .gap(px(6.))
            .px_2()
            .rounded_full()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .when(streaming, |d| d.opacity(0.4))
            .when(!streaming && model.is_some(), |d| d.cursor_pointer().hover(|s| s.bg(t.muted)))
            .when(!streaming && model.is_none(), |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, _, cx| {
                if !streaming {
                    this.plus_open = false;
                    this.model_open = !this.model_open;
                    cx.notify();
                }
            }))
            .children(model.as_ref().map(|m| provider_badge(&m.provider, 14., &t)))
            .child(truncate(div().max_w(px(150.))).text_color(if model.is_some() { t.foreground } else { with_alpha(t.muted_foreground, 0.7) }).child(model_label))
            .child(div().text_color(with_alpha(t.muted_foreground, 0.6)).child(Icon::new(IconName::ChevronDown).size(px(11.))));
        let action = if streaming {
            div()
                .id("ai-stop")
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size_7()
                .rounded_full()
                .bg(t.destructive)
                .text_color(gpui::white())
                .shadow_sm()
                .cursor_pointer()
                .hover(|s| s.bg(with_alpha(t.destructive, 0.9)))
                .on_click(cx.listener(|this, _, _, cx| this.hub.update(cx, |h, cx| h.stop(cx))))
                .child(div().size(px(10.)).rounded(px(1.)).bg(gpui::white()))
        } else {
            div()
                .id("ai-send")
                .flex()
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .size_7()
                .rounded_full()
                .bg(if can_send { t.foreground } else { t.border })
                .text_color(if can_send { t.background } else { t.muted_foreground })
                .when(!can_send, |d| d.opacity(0.4))
                .when(can_send, |d| d.cursor_pointer())
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                .child(Icon::new(IconName::ArrowUp).size(px(16.)))
        };
        let input = div().w_full().min_w_0().min_h_7().px_1().child(
            Textarea::new(&self.draft).appearance(false).w_full().min_w_0()
                .text_size(px(14.)).line_height(px(20.)),
        );
        let attachments = (!self.attachments.is_empty()).then(|| {
            div().flex().flex_wrap().gap(px(6.)).pt(px(2.)).px_1().children(self.attachments.iter().enumerate().map(|(i, f)| {
                div()
                    .flex()
                    .h_6()
                    .items_center()
                    .gap(px(6.))
                    .bg(t.muted)
                    .py_1()
                    .pr_1()
                    .pl(px(6.))
                    .text_size(px(11.5))
                    .text_color(t.muted_foreground)
                    .shadow_sm()
                    .border_1()
                    .border_color(t.border)
                    .rounded_full()
                    .child(Icon::new(IconName::File).size(px(12.)))
                    .child(truncate(div().max_w(px(144.))).child(f.clone()))
                    .child(
                        div()
                            .id(("ai-att-x", i))
                            .flex()
                            .size_6()
                            .my(px(-4.))
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(t.border).text_color(t.foreground))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.attachments.remove(i);
                                cx.notify();
                            }))
                            .child(Icon::new(IconName::X).size(px(10.))),
                    )
            }))
        });
        let controls = div().flex().flex_col().gap_2()
            .child(input)
            .child(div().flex().items_center().gap_1().child(plus).child(model_btn).child(div().flex_1()).child(action));
        let menus = self.render_menus(&draft, cx);
        div()
            .relative()
            .w_full()
            .child(rexa_ui::popup::bounds_tracker(self.composer_bounds.clone()))
            .capture_key_down(cx.listener(Self::on_key))
            .children(menus)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .border_1()
                    .border_color(with_alpha(t.border, 0.8))
                    .bg(t.card)
                    .shadow_sm()
                    .gap(px(6.))
                    .p_2()
                    .rounded(px(16.))
                    .children(attachments)
                    .child(controls),
            )
            .into_any_element()
    }
}

struct PermissionDraft(String);

/// `handleSendAiSqlToEditor` / `handleRunAiSql`: the native studio has no
/// global SQL sheet hook from this crate, so the query opens in a new SQL tab
/// (and runs there for "Run").
fn send_to_sql(query: &str, run: bool, cx: &mut App) {
    let id = format!("ai-sql-{}", crate::chat_store::random_id());
    let spec = TabSpec::Query { id, title: "AI Query".into(), sql: query.to_string() };
    rexa_core::open_tab(spec.clone(), cx);
    if run {
        rexa_core::emit_studio(StudioEvent::TabCommand { tab: spec, command: "RUN_ACTIVE_QUERY".into() }, cx);
    }
}

impl Render for AiChat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        if let Some(prefix) = rexa_ui::empty_canvas::take_prompt(window, cx) {
            let draft = self.draft_text(cx);
            self.set_draft(if draft.starts_with(prefix) { draft } else { format!("{prefix}{draft}") }, window, cx);
        }
        let hub = self.hub.read(cx);
        let messages = hub.messages.clone();
        let connection_id = hub.connection_id;
        let designs = hub.designs.clone();
        let dashboards = hub.dashboards.clone();
        let sending = hub.is_sending;
        let pending = hub.pending_approval.clone();
        if hub.is_sending {
            // Keep the elapsed counter ticking.
            window.request_animation_frame();
        }
        let visible: std::collections::HashSet<_> = messages.iter().map(|m| &m.id).collect();
        self.parsed.retain(|id, _| visible.contains(id));
        let mut list = div().flex().flex_col().gap_3().mx_auto().max_w(px(672.)).w_full();
        if messages.is_empty() {
            list = list.child(self.empty_state(cx));
        }
        for m in &messages {
            if m.role == "user" {
                list = list.child(
                    div().flex().flex_col().items_end().gap_1().child(
                        div()
                            .max_w(gpui::relative(0.88))
                            .rounded(px(16.))
                            .bg(rexa_ui::veil(0.08))
                            .px_4()
                            .py(px(10.))
                            .tw_text_sm()
                            .line_height(px(24.))
                            .text_color(t.foreground)
                            .child(rexa_ui::SelectableStyledText::new(SharedString::from(format!("user-msg-{}", m.id)), m.content.clone())),
                    ).child(self.message_actions(m, cx)),
                );
            } else if !m.content.is_empty() || m.meta_json.is_some() {
                for (view,id,name) in &designs {
                    if name.is_empty() || !m.content.contains(&format!("**{name}**")) { continue; }
                    let params = if *view == "workflow" {
                        serde_json::json!({"id":format!("workflow-{id}"),"workflowId":id,"name":name})
                    } else {
                        serde_json::json!({"id":format!("erd-{id}"),"erdId":id,"name":name})
                    };
                    let view = *view;
                    list = list.child(div().flex().child(
                        Button::new(SharedString::from(format!("open-{view}-{}-{id}", m.id)))
                            .outline().label(format!("Open {name}")).icon_end(IconName::ArrowRight)
                            .on_click(move |_, _, cx| rexa_core::open_tab(rexa_core::TabSpec::View {view:view.into(),params:params.clone()},cx)),
                    ));
                }
                // Resolve saved names against this connection, including older chats.
                if m.content.to_ascii_lowercase().contains("dashboard") {
                    for (id, name) in &dashboards {
                        if name.is_empty() || !m.content.contains(&format!("**{name}**")) {
                            continue;
                        }
                        let id = id.clone();
                        list = list.child(div().flex().child(
                            Button::new(SharedString::from(format!("open-dashboard-{}-{id}", m.id)))
                                .outline().label(format!("Open {name}")).icon_end(IconName::ArrowRight)
                                .on_click(move |_, _, cx| rexa_core::emit_studio(
                                    StudioEvent::OpenDashboard { connection_id, id: id.clone() }, cx)),
                        ));
                    }
                }
                let el = self.message_content(&m.id, &m.content, window, cx);
                list = list.child(div().flex().flex_col().gap_2().child(el)
                    .when(m.role == "assistant" && !m.content.is_empty(), |d| d.child(self.message_actions(m, cx))));
            }
        }
        let mut body = div().px_4().py_4().child(list);
        if let Some((id, qs)) = pending {
            let card = self.approval_card(format!("pending:{id}"), &qs, true, window, cx);
            body = body.child(div().pt_2().pb_2().child(div().mx_auto().max_w(px(672.)).child(card)));
        }
        if sending {
            body = body.child(div().pt(px(if messages.is_empty() { 24. } else { 8. })).pb_2().child(div().mx_auto().max_w(px(672.)).child(self.trace(cx))));
        }
        let header = self.render_header(cx);
        let bar = self.prompt_bar(cx);
        div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(t.var("--shell-content-bg").unwrap_or(t.studio_bg))
            .text_color(t.foreground)
            .child(header)
            .child(div().id("ai-messages").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(body))
            .child(div().flex_shrink_0().px_3().pt_2().pb_3().child(div().mx_auto().max_w(px(680.)).child(bar)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert!(parse_token("hello @us").is_some_and(|(m, q, s)| m == Menu::At && q == "us" && s == 6));
        assert!(parse_token("/ex").is_some_and(|(m, _, _)| m == Menu::Slash));
        assert!(parse_token("a@b").is_none());
        assert!(parse_token("@x.y").is_none());
        assert!(parse_token("hi").is_none());
    }
}
