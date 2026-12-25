//! Port of components/studio/agents/agents-chat-messages.tsx with its parts:
//! thinking-row.tsx (TurnFoldTimelineRow, LiveActivityRow), loading-state.tsx
//! (+ ai/loader-grid.tsx "Drive" pattern, shimmer-label.tsx, use-elapsed.ts),
//! work-entries.tsx, message-copy-button.tsx, agent-markdown.tsx +
//! chat-markdown.css, markdown-code-block.tsx and schema-plan-block.tsx.
//!
//! CSS emulation notes:
//! - `truncate` → overflow_hidden + text_ellipsis + whitespace_nowrap.
//! - `group-hover:opacity-100` rows use GPUI `group` / `group_hover`.
//! - The shimmer gradient (ShimmerLabel) and the masked highlight sweep of
//!   LiveActivityRow are not reproduced: the label stays in its base colour.
//! - Markdown block margins (0.65rem, headings 1.25rem/0.5rem) are collapsed
//!   by hand: the gap between two blocks is the larger of the two margins.
//! - Inline `code` keeps its muted background via a text highlight; the 1px
//!   border, padding and monospace face of a run cannot be drawn inside text.
//! - The streaming caret is a block after the text, not inline at its end.

use crate::agent_markdown::{parse_inline, parse_md, parse_schema_plan_json, Inline, MdBlock, SchemaPlan};
use crate::agents_harness::AgentsHarness;
use crate::chat_store::now_ms;
use crate::chat_timestamp::format_chat_timestamp;
use crate::provider_types::{AgentChatMessage, AgentWorkLogEntry};
use crate::work_log::{format_duration, work_entry_icon_failed};
use gpui::{
    AnimationExt, div, prelude::*, px, relative, AnyElement, ClipboardItem, Context, Entity, FontStyle, FontWeight, HighlightStyle, InteractiveText, ScrollHandle, SharedString,
    StyledText, Subscription, Window,
};
use gpui_component::Icon;
use rexa_ui::{tw, with_alpha, ActiveTokens, IconName, Tokens, Tw};
use std::collections::HashSet;
use std::time::Duration;

pub struct AgentsChatMessages {
    harness: Entity<AgentsHarness>,
    scroll: ScrollHandle,
    expanded_turns: HashSet<String>,
    expanded_entries: HashSet<String>,
    wrapped: HashSet<String>,
    show_unchanged: HashSet<String>,
    copied: Option<String>,
    last_len: usize,
    _subs: Vec<Subscription>,
}

fn icon(name: IconName, size: f32, color: gpui::Hsla) -> Icon {
    Icon::new(name).size(px(size)).text_color(color)
}

fn truncate(d: gpui::Div) -> gpui::Div {
    d.overflow_hidden().text_ellipsis().whitespace_nowrap()
}

/// `turnFoldLabel` (t3code deriveTurnFolds).
pub fn turn_fold_label(m: &AgentChatMessage) -> String {
    let duration = m.duration_ms().map(format_duration);
    match (m.interrupted(), duration) {
        (true, Some(d)) => format!("You stopped after {d}"),
        (true, None) => "You stopped this response".into(),
        (false, Some(d)) => format!("Worked for {d}"),
        (false, None) => "Worked".into(),
    }
}

/// `useElapsed` format: `X.Ys` / `Xm Y.Ys`.
fn elapsed_label(started: Option<u64>) -> String {
    let total = started.map_or(0., |s| now_ms().saturating_sub(s) as f64 / 1000.);
    let total = (total * 10.).floor() / 10.;
    if total < 60. {
        format!("{total:.1}s")
    } else {
        format!("{}m {:.1}s", (total / 60.).floor() as u64, total % 60.)
    }
}

/// Block margins (rem → px) for the collapsed spacing between markdown blocks.
fn margins(b: &MdBlock) -> (f32, f32) {
    match b {
        MdBlock::Heading(..) => (20., 8.),
        MdBlock::Rule => (12., 12.),
        _ => (10.4, 10.4),
    }
}

impl AgentsChatMessages {
    pub fn new(harness: Entity<AgentsHarness>, cx: &mut Context<Self>) -> Self {
        let subs = vec![cx.observe(&harness, |this, h, cx| {
            let h = h.read(cx);
            let len = h.messages.iter().map(|m| m.content.len()).sum::<usize>() + h.messages.len() + h.work_log.len() * 7 + h.work_log.iter().filter(|e| e.status != "inProgress").count();
            if len != this.last_len {
                this.last_len = len;
                this.scroll.scroll_to_bottom();
            }
            cx.notify();
        })];
        Self {
            harness,
            scroll: ScrollHandle::new(),
            expanded_turns: HashSet::new(),
            expanded_entries: HashSet::new(),
            wrapped: HashSet::new(),
            show_unchanged: HashSet::new(),
            copied: None,
            last_len: 0,
            _subs: subs,
        }
    }

    fn copy(&mut self, key: String, text: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(key.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1200)).await;
            this.update(cx, |this, cx| {
                if this.copied.as_deref() == Some(key.as_str()) {
                    this.copied = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// `MessageCopyButton`.
    fn copy_button(&self, key: String, text: String, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let copied = self.copied.as_deref() == Some(key.as_str());
        let fg = t.foreground;
        div()
            .id(SharedString::from(format!("copy-{key}")))
            .text_color(t.muted_foreground)
            .cursor_pointer()
            .hover(move |s| s.text_color(fg))
            .child(Icon::new(if copied { IconName::Check } else { IconName::Copy }).size(px(12.)))
            .on_click(cx.listener(move |this, _, _, cx| this.copy(key.clone(), text.clone(), cx)))
            .into_any_element()
    }

    // ---- inline / markdown ----------------------------------------------------------------

    fn inline(&self, id: String, text: &str, t: &Tokens) -> AnyElement {
        let mut s = String::new();
        let mut highlights = Vec::new();
        let mut links: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        for run in parse_inline(text) {
            let start = s.len();
            match run {
                Inline::Text(x) => s.push_str(&x),
                Inline::Code(x) => {
                    s.push_str(&x);
                    highlights.push((start..s.len(), HighlightStyle { background_color: Some(t.muted), color: Some(t.foreground), ..Default::default() }));
                }
                Inline::Bold(x) => {
                    s.push_str(&x);
                    highlights.push((start..s.len(), HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() }));
                }
                Inline::Italic(x) => {
                    s.push_str(&x);
                    highlights.push((start..s.len(), HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() }));
                }
                Inline::Link { text, url } => {
                    s.push_str(&text);
                    highlights.push((start..s.len(), HighlightStyle { color: Some(t.primary), ..Default::default() }));
                    links.push((start..s.len(), url));
                }
            }
        }
        let styled = StyledText::new(s).with_highlights(highlights);
        if links.is_empty() {
            return styled.into_any_element();
        }
        let ranges: Vec<_> = links.iter().map(|(r, _)| r.clone()).collect();
        let urls: Vec<String> = links.into_iter().map(|(_, u)| u).collect();
        InteractiveText::new(SharedString::from(id), styled).on_click(ranges, move |ix, _, cx| cx.open_url(&urls[ix])).into_any_element()
    }

    fn icon_button(&self, id: String, name: IconName, active: bool, t: &Tokens) -> gpui::Stateful<gpui::Div> {
        let fg = t.foreground;
        div()
            .id(SharedString::from(id))
            .flex()
            .items_center()
            .justify_center()
            .size_6()
            .tw_rounded_md()
            .text_color(if active { t.foreground } else { t.muted_foreground })
            .when(active, |d| d.bg(with_alpha(t.foreground, 0.1)))
            .cursor_pointer()
            .hover(move |s| s.text_color(fg))
            .child(Icon::new(name).size(px(12.)))
    }

    /// `MarkdownCodeBlock`.
    fn code_block(&self, key: String, language: &str, code: &str, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let wrapped = self.wrapped.contains(&key);
        let copied = self.copied.as_deref() == Some(key.as_str());
        let (k1, k2, code_s) = (key.clone(), key.clone(), code.to_string());
        let body = div().font_family(rexa_ui::MONO).text_size(px(12.)).line_height(px(16.5)).text_color(t.foreground).p_3().child(code.to_string());
        let body = if wrapped {
            body.into_any_element()
        } else {
            div().id(SharedString::from(format!("code-x-{key}"))).overflow_x_scroll().child(body.whitespace_nowrap()).into_any_element()
        };
        div()
            .overflow_hidden()
            .tw_rounded_lg()
            .border_1()
            .border_color(with_alpha(t.border, 0.7))
            .bg(with_alpha(t.muted, 0.4))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .py(px(6.))
                    .pl_3()
                    .pr(px(6.))
                    .child(div().font_family(rexa_ui::MONO).text_size(px(11.)).text_color(t.foreground).child(if language.is_empty() { "text".to_string() } else { language.to_string() }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.))
                            .child(self.icon_button(format!("wrap-{key}"), IconName::TextWrap, wrapped, t).on_click(cx.listener(move |this, _, _, cx| {
                                if !this.wrapped.remove(&k1) {
                                    this.wrapped.insert(k1.clone());
                                }
                                cx.notify();
                            })))
                            .child(self.icon_button(format!("ccopy-{key}"), if copied { IconName::Check } else { IconName::Copy }, false, t).on_click(cx.listener(move |this, _, _, cx| this.copy(k2.clone(), code_s.clone(), cx)))),
                    ),
            )
            .child(body)
            .into_any_element()
    }

    /// `SchemaPlanBlock`.
    fn schema_plan(&self, key: String, plan: &SchemaPlan, can_apply: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let badge = |text: String, uppercase_pad: f32| div().flex_shrink_0().rounded(px(uppercase_pad)).bg(with_alpha(t.foreground, 0.05)).px(px(6.)).py(px(2.)).text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(text.to_uppercase());
        let mut root = div().overflow_hidden().tw_rounded_lg().border_1().border_color(with_alpha(t.border, 0.7)).bg(with_alpha(t.muted, 0.3));
        root = root.child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .gap_2()
                .border_b_1()
                .border_color(with_alpha(t.border, 0.5))
                .px_3()
                .py_2()
                .child(
                    div()
                        .min_w_0()
                        .child(div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(plan.title.clone().unwrap_or_else(|| "Schema plan".into())))
                        .children(plan.summary.clone().map(|s| div().mt(px(2.)).text_size(px(11.)).text_color(t.muted_foreground).child(s))),
                )
                .child(badge(if plan.mode == "build" { "build".into() } else { "plan".into() }, 6.)),
        );
        let mut tables = div().flex().flex_col().gap_3().p_3();
        for (ti, table) in plan.tables.iter().enumerate() {
            let tkey = format!("{key}:{ti}");
            tables = tables.child(
                div()
                    .overflow_hidden()
                    .rounded(px(6.))
                    .border_1()
                    .border_color(with_alpha(t.border, 0.6))
                    .bg(with_alpha(t.background, 0.4))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .border_b_1()
                            .border_color(with_alpha(t.border, 0.4))
                            .px(px(10.))
                            .py(px(6.))
                            .child(truncate(div().min_w_0().font_family(rexa_ui::MONO).text_size(px(11.)).text_color(t.foreground)).child(StyledText::new(format!("{}.{}", table.schema, table.table)).with_highlights(vec![(0..table.schema.len() + 1, HighlightStyle { color: Some(t.muted_foreground), ..Default::default() })])))
                            .child(badge(table.action.clone(), 4.)),
                    )
                    .child(self.table_columns(tkey, &table.columns, t, cx)),
            );
        }
        root = root.child(tables);
        if !plan.notes.is_empty() {
            root = root.child(div().flex().flex_col().gap_1().border_t_1().border_color(with_alpha(t.border, 0.5)).px_3().py_2().text_size(px(11.)).text_color(t.muted_foreground).children(plan.notes.iter().map(|n| div().child(format!("• {n}")))));
        }
        if let Some(sql) = &plan.apply_sql {
            let sql_c = sql.clone();
            root = root.child(
                div()
                    .border_t_1()
                    .border_color(with_alpha(t.border, 0.5))
                    .px_3()
                    .py_2()
                    .child(div().mb_1().text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(format!("PROPOSED SQL {}", if can_apply { "" } else { "(NOT EXECUTED IN PLAN MODE)" })))
                    .child(div().rounded(px(6.)).bg(with_alpha(t.background, 0.6)).p_2().font_family(rexa_ui::MONO).text_size(px(11.)).text_color(with_alpha(t.foreground, 0.9)).child(sql.clone()))
                    .when(can_apply, |d| {
                        let primary = t.primary;
                        d.child(
                            div()
                                .id(SharedString::from(format!("plan-open-{key}")))
                                .mt_2()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(primary)
                                .cursor_pointer()
                                .hover(|s| s.underline())
                                .child("Open in SQL editor")
                                .on_click(move |_, _, cx| {
                                    rexa_core::open_tab(rexa_core::TabSpec::Query { id: String::new(), title: String::new(), sql: sql_c.clone() }, cx);
                                }),
                        )
                    }),
            );
        }
        root.into_any_element()
    }

    fn table_columns(&self, key: String, columns: &[crate::agent_markdown::SchemaPlanColumn], t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        if columns.is_empty() {
            return div().px(px(10.)).py_2().text_size(px(11.)).text_color(t.muted_foreground).child("No column details").into_any_element();
        }
        let show = self.show_unchanged.contains(&key);
        let unchanged: Vec<_> = columns.iter().filter(|c| c.change == "unchanged").collect();
        let mut visible = Vec::new();
        for change in ["added", "removed", "modified", "unchanged"] {
            if change == "unchanged" {
                if show {
                    visible.extend(unchanged.iter().copied());
                }
            } else {
                visible.extend(columns.iter().filter(|c| c.change == change));
            }
        }
        let mut list = div().flex().flex_col();
        if visible.is_empty() && !unchanged.is_empty() {
            list = list.child(div().px(px(10.)).py_2().text_size(px(11.)).text_color(t.muted_foreground).child("No added or removed columns"));
        }
        for (i, col) in visible.iter().enumerate() {
            let (row_bg, row_fg, badge_bg, badge_fg) = match col.change.as_str() {
                "added" => (Some(with_alpha(tw("emerald-500"), 0.1)), rexa_ui::ink("emerald-200"), with_alpha(tw("emerald-500"), 0.2), rexa_ui::ink("emerald-300")),
                "removed" => (Some(with_alpha(tw("red-500"), 0.1)), rexa_ui::ink("red-200"), with_alpha(tw("red-500"), 0.2), rexa_ui::ink("red-300")),
                "modified" => (Some(with_alpha(tw("amber-500"), 0.1)), rexa_ui::ink("amber-100"), with_alpha(tw("amber-500"), 0.2), rexa_ui::ink("amber-300")),
                _ => (None, with_alpha(t.muted_foreground, 0.8), t.muted, t.muted_foreground),
            };
            let type_label = if col.change == "modified" && col.previous_type.is_some() {
                format!("{} → {}", col.previous_type.clone().unwrap_or_default(), col.kind)
            } else if col.kind != "—" {
                col.kind.clone()
            } else {
                String::new()
            };
            let name = truncate(div().min_w_0().flex_1().font_family(rexa_ui::MONO)).when(col.change == "removed", |d| d.line_through()).child(col.name.clone());
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(11.))
                    .text_color(row_fg)
                    .when_some(row_bg, |d, bg| d.bg(bg))
                    .when(i > 0, |d| d.border_t_1().border_color(with_alpha(t.border, 0.3)))
                    .child(div().flex_shrink_0().rounded(px(4.)).bg(badge_bg).text_color(badge_fg).px_1().py(px(2.)).text_size(px(9.)).font_weight(FontWeight::SEMIBOLD).child(col.change.to_uppercase()))
                    .child(name)
                    .when(!type_label.is_empty(), |d| d.child(div().flex_shrink_0().font_family(rexa_ui::MONO).text_color(t.muted_foreground).child(type_label))),
            );
        }
        if !unchanged.is_empty() {
            let n = unchanged.len();
            let k = key.clone();
            let fg = t.muted_foreground;
            list = list.child(
                div()
                    .id(SharedString::from(format!("unch-{key}")))
                    .w_full()
                    .border_t_1()
                    .border_color(with_alpha(t.border, 0.3))
                    .px(px(10.))
                    .py(px(6.))
                    .text_size(px(10.))
                    .text_color(with_alpha(t.muted_foreground, 0.8))
                    .cursor_pointer()
                    .hover(move |s| s.text_color(fg))
                    .child(format!("{} {n} unchanged column{}", if show { "Hide" } else { "Show" }, if n == 1 { "" } else { "s" }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.show_unchanged.remove(&k) {
                            this.show_unchanged.insert(k.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        list.into_any_element()
    }

    /// `AgentMarkdown`.
    fn markdown(&self, msg_id: &str, content: &str, streaming: bool, can_apply: bool, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let mut col = div().flex().flex_col().tw_text_sm().line_height(px(22.75)).text_color(t.foreground);
        let blocks = parse_md(content);
        let mut prev_bottom: Option<f32> = None;
        for (i, block) in blocks.iter().enumerate() {
            let key = format!("{msg_id}:{i}");
            let (top, bottom) = margins(block);
            let gap = prev_bottom.map_or(0., |b| b.max(top));
            prev_bottom = Some(bottom);
            let el: AnyElement = match block {
                MdBlock::Heading(level, text) => {
                    let size = match level {
                        1 => 20.,
                        2 => 18.,
                        3 => 16.,
                        _ => 14.,
                    };
                    div()
                        .text_size(px(size))
                        .line_height(px(size * 1.3))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if *level == 6 { t.muted_foreground } else { t.foreground })
                        .child(self.inline(format!("h-{key}"), text, &t))
                        .into_any_element()
                }
                MdBlock::Paragraph(text) => div().child(self.inline(format!("p-{key}"), text, &t)).into_any_element(),
                MdBlock::List { ordered, start, items } => div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .pl_5()
                    .children(items.iter().enumerate().map(|(n, item)| {
                        let marker = if *ordered { format!("{}.", *start as usize + n) } else { "•".into() };
                        div().relative().child(div().absolute().left(px(if *ordered { -20. } else { -14. })).text_color(t.foreground).child(marker)).child(self.inline(format!("li-{key}-{n}"), item, &t))
                    }))
                    .into_any_element(),
                MdBlock::Quote(text) => div().border_l_2().border_color(t.border).pl(px(12.8)).text_color(t.muted_foreground).child(self.inline(format!("q-{key}"), text, &t)).into_any_element(),
                MdBlock::Rule => div().h_px().bg(t.border).into_any_element(),
                MdBlock::Table { headers, rows } => {
                    let cell = |s: &str, head: bool, id: String| {
                        div().flex_1().min_w(px(60.)).border_1().border_color(t.border).px_2().py_1().when(head, |d| d.bg(with_alpha(t.muted, 0.5)).font_weight(FontWeight::MEDIUM)).child(self.inline(id, s, &t))
                    };
                    div()
                        .tw_text_xs()
                        .child(div().flex().children(headers.iter().enumerate().map(|(c, h)| cell(h, true, format!("th-{key}-{c}")))))
                        .children(rows.iter().enumerate().map(|(r, row)| div().flex().children((0..headers.len().max(row.len())).map(|c| cell(row.get(c).map(String::as_str).unwrap_or(""), false, format!("td-{key}-{r}-{c}"))))))
                        .into_any_element()
                }
                MdBlock::Code { language, code } => {
                    let lang = language.to_lowercase();
                    let plan = (["schema-plan", "schemaplan", "json", ""].contains(&lang.as_str())).then(|| parse_schema_plan_json(code)).flatten();
                    match plan {
                        Some(p) => self.schema_plan(key.clone(), &p, can_apply, &t, cx),
                        None => self.code_block(key.clone(), &lang, code, &t, cx),
                    }
                }
            };
            col = col.child(div().pt(px(gap)).child(el));
        }
        if streaming {
            col = col.child(div().ml(px(2.)).mt_1().h(px(14.)).w(px(6.)).rounded(px(2.)).bg(with_alpha(t.muted_foreground, 0.5)));
        }
        col.into_any_element()
    }

    // ---- rows ------------------------------------------------------------------------------

    /// `UserMessageRow`.
    fn user_row(&self, m: &AgentChatMessage, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let group: SharedString = format!("user-{}", m.id).into();
        let (id, harness) = (m.id.clone(), self.harness.clone());
        let fg = t.foreground;
        div()
            .group(group.clone())
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .pb_4()
            .child(div().relative().max_w(relative(0.8)).rounded(px(16.)).bg(t.accent).p_3().text_color(t.accent_foreground).child(div().tw_text_sm().line_height(px(22.75)).child(m.content.clone())))
            .child(
                div()
                    .flex()
                    .w_full()
                    .max_w(relative(0.8))
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .pr_1()
                    .tw_text_xs()
                    .opacity(0.)
                    .group_hover(group, |s| s.opacity(1.))
                    .child(
                        div()
                            .id(SharedString::from(format!("revert-{}", m.id)))
                            .text_color(t.muted_foreground)
                            .cursor_pointer()
                            .hover(move |s| s.text_color(fg))
                            .child(Icon::new(IconName::Undo2).size(px(12.)))
                            .on_click(move |_, _, cx| harness.update(cx, |h, cx| h.revert_to_message(&id, cx))),
                    )
                    .child(self.copy_button(format!("m-{}", m.id), m.content.clone(), t, cx))
                    .child(div().text_color(t.muted_foreground).child(format_chat_timestamp(m.timestamp))),
            )
            .into_any_element()
    }

    /// `LoaderGrid` (Drive): 3×3 4px cells, chevron wavefront, `pixel-on` 650 ms.
    fn loader_grid(t: &Tokens) -> AnyElement {
        let fg = t.foreground;
        let cells = (0..9).map(move |i| {
            let (r, c) = (i / 3, i % 3);
            let delay = ((c + (r as i32 - 1).unsigned_abs() as usize) * 90) as f32;
            div().size(px(4.)).rounded(px(1.)).bg(fg).opacity(0.15).with_animation(
                SharedString::from(format!("pix-{i}")),
                gpui::Animation::new(Duration::from_millis(650)).repeat(),
                move |d, p| {
                    let phase: f32 = ((p * 650. - delay).rem_euclid(650.)) / 650.;
                    let tri = 1. - (2. * phase - 1.).abs();
                    let eased = tri * tri * (3. - 2. * tri);
                    d.opacity(0.15 + 0.85 * eased)
                },
            )
        });
        let row = |cells: Vec<gpui::AnimationElement<gpui::Div>>| div().flex().gap(px(1.5)).children(cells);
        let mut all: Vec<_> = cells.collect();
        let r3 = all.split_off(6);
        let r2 = all.split_off(3);
        div().flex().flex_col().flex_shrink_0().gap(px(1.5)).child(row(all)).child(row(r2)).child(row(r3)).into_any_element()
    }

    /// `LoadingState` + `WorkingTimelineBlock`.
    fn working_block(&self, label: &str, started: Option<u64>, live: &[&AgentWorkLogEntry], t: &Tokens) -> AnyElement {
        div()
            .pb(px(6.))
            .child(
                div()
                    .border_b_1()
                    .border_color(with_alpha(t.border, 0.6))
                    .pb_2()
                    .pt_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(Self::loader_grid(t))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(label.to_string()))
                            .child(div().font_family(rexa_ui::MONO).text_size(px(12.)).text_color(t.muted_foreground).child(elapsed_label(started))),
                    ),
            )
            .when(!live.is_empty(), |d| d.child(div().mt_1().flex().flex_col().gap_px().children(live.iter().map(|e| self.live_entry(e, t)))))
            .into_any_element()
    }

    /// `LiveWorkEntryRow` / `LiveActivityRow`.
    fn live_entry(&self, e: &AgentWorkLogEntry, t: &Tokens) -> AnyElement {
        let failed = work_entry_icon_failed(&e.status);
        let secondary = t.var_or("--secondary-label", t.muted_foreground);
        let icon_muted = t.var_or("--icon-muted", t.muted_foreground);
        div()
            .flex()
            .min_h_6()
            .items_center()
            .gap(px(6.))
            .px(px(2.))
            .py(px(2.))
            .tw_text_sm()
            .line_height(px(22.75))
            .text_color(secondary)
            .child(div().flex().size_6().flex_shrink_0().items_center().justify_center().child(icon(if failed { IconName::X } else { IconName::Hammer }, 16., if failed { t.destructive } else { icon_muted }).when(!failed, |i| i.opacity(0.7))))
            .child(truncate(div().min_w_0().flex_1()).child(e.label.clone()))
            .into_any_element()
    }

    /// `TurnFoldTimelineRow`.
    fn fold_row(&self, turn_id: String, label: String, expanded: bool, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let fg = t.foreground;
        div()
            .border_b_1()
            .border_color(with_alpha(t.border, 0.6))
            .pb_2()
            .pt_1()
            .child(
                div()
                    .id(SharedString::from(format!("fold-{turn_id}")))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_1()
                    .tw_rounded_md()
                    .tw_text_sm()
                    .line_height(px(22.75))
                    .text_color(t.muted_foreground)
                    .cursor_pointer()
                    .hover(move |s| s.text_color(fg))
                    .child(label)
                    .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(14.)))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_turn(&turn_id, cx))),
            )
            .into_any_element()
    }

    fn toggle_turn(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.expanded_turns.remove(id) {
            self.expanded_turns.insert(id.to_string());
        }
        cx.notify();
    }

    /// `PlainWorkEntryRow`.
    fn plain_entry(&self, e: &AgentWorkLogEntry, t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let failed = e.status == "failed";
        let expanded = self.expanded_entries.contains(&e.id);
        let title = e.title.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| e.tool.clone());
        let detail = e.detail.as_deref().map(str::trim).filter(|s| !s.is_empty()).or(e.command.as_deref().map(str::trim).filter(|s| !s.is_empty())).unwrap_or("").to_string();
        let body = if !detail.is_empty() { Some(detail.clone()) } else { e.raw.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string) };
        let can_expand = body.is_some();
        let secondary = t.var_or("--secondary-label", t.muted_foreground);
        let icon_muted = t.var_or("--icon-muted", t.muted_foreground);
        let status_color = if failed { t.destructive } else { icon_muted };
        let id = e.id.clone();
        let accent = with_alpha(t.accent, 0.2);
        div()
            .id(SharedString::from(format!("we-{}", e.id)))
            .flex()
            .flex_col()
            .tw_rounded_md()
            .px(px(2.))
            .py(px(2.))
            .when(can_expand, |d| d.cursor_pointer().hover(move |s| s.bg(accent)).on_click(cx.listener(move |this, _, _, cx| {
                if !this.expanded_entries.remove(&id) {
                    this.expanded_entries.insert(id.clone());
                }
                cx.notify();
            })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().flex().size_5().flex_shrink_0().items_center().justify_center().child(icon(if failed { IconName::X } else { IconName::Hammer }, 14., status_color).opacity(0.8)))
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .flex_1()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_baseline()
                                    .gap(px(6.))
                                    .overflow_hidden()
                                    .text_size(px(12.))
                                    .line_height(px(20.))
                                    .child(truncate(div().min_w_0().flex_shrink(1.).font_weight(FontWeight::MEDIUM).text_color(t.foreground)).child(title))
                                    .when(!detail.is_empty(), |d| d.child(truncate(div().min_w_0().flex_1().text_color(secondary)).child(detail.clone()))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_shrink_0()
                                    .items_center()
                                    .gap_px()
                                    .when(can_expand, |d| d.child(div().flex().size_4().items_center().justify_center().child(icon(if expanded { IconName::ChevronUp } else { IconName::ChevronDown }, 12., status_color).opacity(0.7))))
                                    .child(div().flex().size_4().items_center().justify_center().when(e.status != "inProgress", |d| d.child(icon(if failed { IconName::X } else { IconName::Check }, 12., status_color)))),
                            ),
                    ),
            )
            .when(can_expand && expanded, |d| {
                d.child(
                    div()
                        .mt_1()
                        .ml_7()
                        .border_l_1()
                        .border_color(with_alpha(t.border, 0.45))
                        .pl_3()
                        .pt(px(2.))
                        .child(div().max_h_64().overflow_hidden().font_family(rexa_ui::MONO).text_size(px(11.)).line_height(px(17.875)).text_color(secondary).child(body.clone().unwrap_or_default())),
                )
            })
            .into_any_element()
    }

    /// `WorkGroupSection`.
    fn work_group(&self, turn_id: String, entries: &[&AgentWorkLogEntry], t: &Tokens, cx: &mut Context<Self>) -> AnyElement {
        let accent = with_alpha(t.accent, 0.2);
        let icon_muted = t.var_or("--icon-muted", t.muted_foreground);
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .py(px(2.))
            .child(div().flex().flex_col().gap_px().children(entries.iter().map(|e| self.plain_entry(e, t, cx))))
            .child(
                div()
                    .id(SharedString::from(format!("fewer-{turn_id}")))
                    .flex()
                    .min_h_5()
                    .w_full()
                    .items_center()
                    .gap(px(6.))
                    .tw_rounded_md()
                    .px(px(2.))
                    .py(px(2.))
                    .text_size(px(12.))
                    .line_height(px(20.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent))
                    .child(icon(IconName::ChevronUp, 14., icon_muted).opacity(0.7))
                    .child(truncate(div().font_weight(FontWeight::MEDIUM).text_color(t.foreground)).child("Show fewer tool calls"))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_turn(&turn_id, cx))),
            )
            .into_any_element()
    }

    /// `AssistantMessageRow`.
    fn assistant_row(&self, m: &AgentChatMessage, streaming: bool, can_apply: bool, t: &Tokens, cx: &mut Context<Self>) -> Option<AnyElement> {
        if streaming && m.content.is_empty() {
            return None;
        }
        let text = if m.content.is_empty() { "(empty response)".to_string() } else { m.content.clone() };
        let group: SharedString = format!("asst-{}", m.id).into();
        Some(
            div()
                .group(group.clone())
                .when(streaming, |d| d.pb_2())
                .when(!streaming, |d| d.pb_4())
                .child(
                    div()
                        .relative()
                        .min_w_0()
                        .px_1()
                        .py(px(2.))
                        .child(self.markdown(&m.id, &text, streaming, can_apply, cx))
                        .when(!streaming && !m.content.is_empty(), |d| {
                            d.child(
                                div()
                                    .mt(px(6.))
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .tw_text_xs()
                                    .opacity(0.)
                                    .group_hover(group, |s| s.opacity(1.))
                                    .child(self.copy_button(format!("m-{}", m.id), m.content.clone(), t, cx))
                                    .child(div().text_color(t.muted_foreground).child(format_chat_timestamp(m.timestamp))),
                            )
                        }),
                )
                .into_any_element(),
        )
    }
}

impl Render for AgentsChatMessages {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let h = self.harness.read(cx);
        if h.messages.is_empty() {
            return div().size_full().flex().items_center().justify_center().child(div().tw_text_sm().text_color(with_alpha(t.muted_foreground, 0.6)).child("Send a message to start the conversation.")).into_any_element();
        }
        let messages = h.messages.clone();
        let work_log = h.work_log.clone();
        let streaming = h.is_streaming;
        let started = h.streaming_started_at;
        let can_apply = h.app_mode().allow_sql_write;
        if streaming {
            // Keep the elapsed counters ticking (100 ms like useElapsed).
            window.request_animation_frame();
        }
        let last_assistant = messages.iter().rev().find(|m| m.role == "assistant").map(|m| m.id.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        for m in &messages {
            let row = div().mx_auto().w_full().min_w_0().max_w(px(768.));
            if m.role == "user" {
                rows.push(row.child(self.user_row(m, &t, cx)).into_any_element());
                continue;
            }
            let entries: Vec<&AgentWorkLogEntry> = work_log.iter().filter(|e| e.turn_id == m.id).collect();
            let streaming_this = streaming && Some(&m.id) == last_assistant.as_ref();
            let live: Vec<&AgentWorkLogEntry> = entries.iter().copied().filter(|e| e.status == "inProgress").collect();
            let mut row = row.overflow_hidden();
            if streaming_this {
                let label = if !live.is_empty() { "Working" } else { "Thinking" };
                row = row.child(self.working_block(label, started, &live, &t));
            } else if !entries.is_empty() {
                let expanded = self.expanded_turns.contains(&m.id);
                row = row.child(div().pb(px(6.)).child(self.fold_row(m.id.clone(), turn_fold_label(m), expanded, &t, cx)).when(expanded, |d| d.child(self.work_group(m.id.clone(), &entries, &t, cx))));
            }
            row = row.children(self.assistant_row(m, streaming_this, can_apply, &t, cx));
            rows.push(row.into_any_element());
        }
        div()
            .id("agents-messages")
            .size_full()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px_5()
            .child(div().h_4())
            .children(rows)
            .child(div().h_4())
            .into_any_element()
    }
}

