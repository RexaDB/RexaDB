//! The SQL results grid — a read-only port of the look of
//! `@rexadbapp/data-table/grid` (Glide Data Grid) as the SQL editor and the
//! query-history logs configure it: 40px header (`500 12px`, type icon,
//! chevron menu zone), `checkbox-visible` row markers (44px), relaxed 36px
//! rows, 13px sans cells with 8px padding, `NULL` in muted italic, column
//! widths from `computeAutoColumnWidths` (7.5px/char, 150–600px), a trailing
//! "Add column" column, and the theme from `useGlideGridTheme`.
//!
//! Approximations: no column resize, sorting menu or frozen first column
//! (rexa-grid owns the full table editor); the header chevron is drawn but
//! has no menu. Cmd+C copies the selected cell (or the checked rows),
//! double-click edits the cell when the owner marked its column editable
//! ([`ResultsGrid::set_editable`]) and copies it otherwise, and right-click
//! opens Copy / Edit / Set NULL.

use gpui::{
    div, point, prelude::*, px, uniform_list, AnyElement, App, Bounds, ClipboardItem, Context, Element, ElementId,
    Entity, EventEmitter, Subscription, FocusHandle, Focusable, FontWeight, GlobalElementId, InspectorElementId, LayoutId, Pixels, ScrollHandle,
    Hsla, ListHorizontalSizingBehavior, MouseButton, Rgba, ScrollStrategy, SharedString, UniformListScrollHandle,
    Window,
};
use gpui_component::Icon;
use rexa_drivers::{Cell, QueryResult, TypeCategory};
use rexa_ui::widgets::{InputEvent, InputState};
use rexa_ui::{square_check, toast, tw, with_alpha, ActiveTokens, ContextMenu, IconName, MenuItem, TextInput, Tokens, Tw};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

const HEADER_HEIGHT: f32 = 40.;
const ROW_MARKER_WIDTH: f32 = 44.;
const ADD_COLUMN_WIDTH: f32 = 150.;
const CHAR_WIDTH: f32 = 7.5;
const MIN_WIDTH: f32 = 150.;
const MAX_WIDTH: f32 = 600.;
const CELL_PADDING: f32 = 20.;
const HEADER_ICON_SPACE: f32 = 24.;

/// Custom cell rendering (the query-history logs' `customCellRenderer`).
pub type CellRenderer = Rc<dyn Fn(&str, &Cell, &Tokens) -> Option<gpui::AnyElement>>;

pub struct ResultsGrid {
    result: Arc<QueryResult>,
    widths: Vec<f32>,
    pub row_height: f32,
    pub show_add_column: bool,
    selected_rows: BTreeSet<usize>,
    selected_cell: Option<(usize, usize)>,
    hovered_row: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    pub cell_renderer: Option<CellRenderer>,
    /// Per result column: double-click edits instead of copying.
    editable: Vec<bool>,
    /// `(row, col, input)` of the open inline editor.
    editing: Option<(usize, usize, Entity<InputState>)>,
    /// Cell the context menu was opened on (`None` outside the cells).
    menu_cell: Option<(usize, usize)>,
    _edit_sub: Option<Subscription>,
}

/// Inline edits for the owner to write back (`value: None` = SQL NULL).
pub enum ResultsGridEvent {
    CommitEdit { row: usize, col: usize, value: Option<String> },
}

impl EventEmitter<ResultsGridEvent> for ResultsGrid {}

impl Focusable for ResultsGrid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// `computeAutoColumnWidths` (no table structure for SQL results).
pub fn auto_widths(r: &QueryResult) -> Vec<f32> {
    r.columns
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let header = name.chars().count() as f32 * CHAR_WIDTH + HEADER_ICON_SPACE;
            let mut max_len = (header / CHAR_WIDTH).ceil() as usize;
            for row in r.rows.iter().take(1000) {
                if let Some(Cell::Text(s)) = row.get(i) {
                    max_len = max_len.max(s.chars().count());
                }
            }
            (max_len as f32 * CHAR_WIDTH + CELL_PADDING).clamp(MIN_WIDTH, MAX_WIDTH)
        })
        .collect()
}

fn mix(a: Hsla, b: Hsla, amount: f32) -> Hsla {
    let (a, b): (Rgba, Rgba) = (a.into(), b.into());
    let m = |x: f32, y: f32| x + (y - x) * amount;
    Rgba { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: 1. }.into()
}

/// `useGlideGridTheme` + `useGlideHoverColors`.
pub struct GridTheme {
    pub bg_cell: Hsla,
    pub bg_header: Hsla,
    pub border: Hsla,
    pub text_dark: Hsla,
    pub text_medium: Hsla,
    pub row_hover: Hsla,
}

impl GridTheme {
    pub fn new(t: &Tokens) -> Self {
        let border = t.var("--border").unwrap_or(t.studio_border);
        GridTheme {
            bg_cell: t.studio_bg,
            bg_header: mix(border, t.studio_bg, 0.8),
            border,
            text_dark: t.var("--studio-cell-text").unwrap_or(t.foreground),
            text_medium: t.var("--studio-cell-muted").unwrap_or(t.muted_foreground),
            row_hover: with_alpha(t.var("--studio-accent-purple").unwrap_or_else(|| tw("violet-600")), 0.05),
        }
    }
}

/// Editor text equals the cell (an empty editor over NULL is no change).
fn same_value(cell: &Cell, text: &str) -> bool {
    match cell {
        Cell::Null => text.is_empty(),
        Cell::Text(s) => s == text,
    }
}

fn type_icon(category: TypeCategory) -> IconName {
    match category {
        TypeCategory::Integer | TypeCategory::Decimal => IconName::Hash,
        TypeCategory::Date | TypeCategory::Time | TypeCategory::Timestamp => IconName::Calendar,
        TypeCategory::Boolean => IconName::SquareCheck,
        TypeCategory::Uuid => IconName::Database,
        TypeCategory::Json => IconName::List,
        _ => IconName::Type,
    }
}

impl ResultsGrid {
    pub fn new(result: Arc<QueryResult>, cx: &mut Context<Self>) -> Self {
        let widths = auto_widths(&result);
        ResultsGrid {
            result,
            widths,
            row_height: 36.,
            show_add_column: true,
            selected_rows: BTreeSet::new(),
            selected_cell: None,
            hovered_row: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            cell_renderer: None,
            editable: Vec::new(),
            editing: None,
            menu_cell: None,
            _edit_sub: None,
        }
    }

    pub fn set_result(&mut self, result: Arc<QueryResult>, cx: &mut Context<Self>) {
        if Arc::ptr_eq(&self.result, &result) {
            return;
        }
        self.widths = auto_widths(&result);
        self.result = result;
        self.selected_rows.clear();
        self.selected_cell = None;
        self.editable.clear();
        self.editing = None;
        self._edit_sub = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    pub fn result(&self) -> &Arc<QueryResult> {
        &self.result
    }

    /// Swap in an edited copy of the current result, keeping selection,
    /// scroll and widths.
    pub fn patch_result(&mut self, result: Arc<QueryResult>, cx: &mut Context<Self>) {
        self.result = result;
        cx.notify();
    }

    /// Which columns of `for_result` accept inline edits (ignored when the
    /// grid has moved on to another result meanwhile).
    pub fn set_editable(&mut self, for_result: &Arc<QueryResult>, editable: Vec<bool>, cx: &mut Context<Self>) {
        if Arc::ptr_eq(&self.result, for_result) {
            self.editable = editable;
            cx.notify();
        }
    }

    fn is_editable(&self, col: usize) -> bool {
        self.editable.get(col).copied().unwrap_or(false)
    }

    fn cell_text(&self, row: usize, col: usize) -> Option<String> {
        self.result.rows.get(row).and_then(|r| r.get(col)).map(|c| c.as_str().unwrap_or("").to_string())
    }

    fn copy_cell(&self, row: usize, col: usize, cx: &mut App) {
        if let Some(text) = self.cell_text(row, col) {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast::success("Copied to clipboard", cx);
        }
    }

    fn row_json(&self, row: usize) -> Option<serde_json::Value> {
        let r = self.result.rows.get(row)?;
        let map = self
            .result
            .columns
            .iter()
            .zip(r)
            .map(|(k, c)| (k.clone(), c.as_str().map_or(serde_json::Value::Null, |s| serde_json::Value::String(s.to_string()))))
            .collect();
        Some(serde_json::Value::Object(map))
    }

    fn copy_rows_json(&self, rows: &[usize], cx: &mut App) {
        let values: Vec<_> = rows.iter().filter_map(|r| self.row_json(*r)).collect();
        let text = if values.len() == 1 {
            serde_json::to_string_pretty(&values[0])
        } else {
            serde_json::to_string_pretty(&values)
        };
        if let Ok(text) = text {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            toast::success("Copied to clipboard", cx);
        }
    }

    /// Tab-separated rows with a header line (pastes into spreadsheets).
    fn copy_rows_tsv(&self, rows: &[usize], cx: &mut App) {
        let clean = |s: &str| s.replace(['\t', '\n', '\r'], " ");
        let mut lines = vec![self.result.columns.iter().map(|c| clean(c)).collect::<Vec<_>>().join("\t")];
        for r in rows {
            if let Some(row) = self.result.rows.get(*r) {
                lines.push(row.iter().map(|c| clean(c.as_str().unwrap_or(""))).collect::<Vec<_>>().join("\t"));
            }
        }
        cx.write_to_clipboard(ClipboardItem::new_string(lines.join("\n")));
        toast::success(format!("Copied {} row{}", rows.len(), if rows.len() == 1 { "" } else { "s" }), cx);
    }

    fn start_edit(&mut self, row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_editable(col) {
            return;
        }
        let Some(text) = self.cell_text(row, col) else { return };
        let state = cx.new(|cx| InputState::new(window, cx));
        state.update(cx, |s, cx| {
            s.set_value(text, window, cx);
            s.focus(window, cx);
        });
        self._edit_sub = Some(cx.subscribe_in(&state, window, |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => this.commit_edit(window, cx),
            // Blur only saves a real change (a menu or focus hop must not close a fresh editor).
            InputEvent::Blur if this.edit_changed(cx) => this.commit_edit(window, cx),
            _ => {}
        }));
        self.selected_cell = Some((row, col));
        self.editing = Some((row, col, state));
        cx.notify();
    }

    fn edit_changed(&self, cx: &App) -> bool {
        self.editing.as_ref().is_some_and(|(r, c, state)| {
            let value = state.read(cx).value();
            self.result.rows.get(*r).and_then(|row| row.get(*c)).is_some_and(|cell| !same_value(cell, &value))
        })
    }

    fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((row, col, state)) = self.editing.take() else { return };
        self._edit_sub = None;
        let value = state.read(cx).value().to_string();
        let original = self.result.rows.get(row).and_then(|r| r.get(col));
        let unchanged = original.is_some_and(|c| same_value(c, &value));
        if !unchanged {
            cx.emit(ResultsGridEvent::CommitEdit { row, col, value: Some(value) });
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.take().is_some() {
            self._edit_sub = None;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    pub fn set_widths(&mut self, widths: Vec<f32>) {
        self.widths = widths;
    }

    fn copy_selection(&self, cx: &mut App) {
        if let Some((r, c)) = self.selected_cell {
            self.copy_cell(r, c, cx);
        } else if !self.selected_rows.is_empty() {
            let rows: Vec<usize> = self.selected_rows.iter().copied().collect();
            self.copy_rows_tsv(&rows, cx);
        }
    }
}

impl Render for ResultsGrid {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let g = GridTheme::new(&t);
        let result = self.result.clone();
        let widths = self.widths.clone();
        let total_width: f32 =
            ROW_MARKER_WIDTH + widths.iter().sum::<f32>() + if self.show_add_column { ADD_COLUMN_WIDTH } else { 0. };
        let all_selected = !result.rows.is_empty() && self.selected_rows.len() == result.rows.len();

        let header_cell = |w: f32| {
            div()
                .flex_shrink_0()
                .w(px(w))
                .h_full()
                .flex()
                .items_center()
                .border_r_1()
                .border_b_1()
                .border_color(g.border)
        };
        let header = div()
            .flex()
            .flex_shrink_0()
            .h(px(HEADER_HEIGHT))
            .w(px(total_width))
            .bg(g.bg_header)
            .child(
                header_cell(ROW_MARKER_WIDTH)
                    .justify_center()
                    .id("hdr-check")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        let n = this.result.rows.len();
                        if this.selected_rows.len() == n {
                            this.selected_rows.clear();
                        } else {
                            this.selected_rows = (0..n).collect();
                        }
                        cx.notify();
                    }))
                    .child(square_check(all_selected, cx)),
            )
            .children(result.columns.iter().enumerate().map(|(i, name)| {
                let meta = result.column_type(i);
                header_cell(widths[i])
                    .pl(px(8.))
                    .gap(px(6.))
                    .child(Icon::new(type_icon(meta.category)).size(px(14.)).text_color(g.text_medium))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(g.text_dark)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .w(px(30.))
                            .flex_shrink_0()
                            .flex()
                            .justify_center()
                            .child(Icon::new(IconName::ChevronDown).size(px(14.)).text_color(g.text_medium)),
                    )
            }))
            .when(self.show_add_column, |el| {
                el.child(
                    header_cell(ADD_COLUMN_WIDTH)
                        .pl(px(8.))
                        .gap(px(6.))
                        .child(Icon::new(IconName::Plus).size(px(14.)).text_color(g.text_medium))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(g.text_medium)
                                .child("Add column"),
                        ),
                )
            });

        let row_height = self.row_height;
        let selected_rows = self.selected_rows.clone();
        let selected_cell = self.selected_cell;
        let hovered = self.hovered_row;
        let show_add = self.show_add_column;
        let renderer = self.cell_renderer.clone();
        let editing = self.editing.as_ref().map(|(r, c, s)| (*r, *c, s.clone()));
        let entity = cx.entity();
        let g2 = GridTheme::new(&t);
        let t2 = t.clone();
        let body = uniform_list("sql-results-rows", result.rows.len(), move |range, _window, cx| {
            range
                .map(|ix| {
                    let row = &result.rows[ix];
                    let checked = selected_rows.contains(&ix);
                    let bg = if checked {
                        with_alpha(tw("blue-500"), 0.1)
                    } else if hovered == Some(ix) {
                        g2.row_hover
                    } else {
                        gpui::transparent_black()
                    };
                    let e = entity.clone();
                    div()
                        .id(("row", ix))
                        .flex()
                        .h(px(row_height))
                        .w(px(total_width))
                        .bg(g2.bg_cell)
                        .child(
                            div().absolute().size_full().bg(bg),
                        )
                        .relative()
                        .on_hover({
                            let e = e.clone();
                            move |hovering, _, cx| {
                                e.update(cx, |this, cx| {
                                    if *hovering {
                                        this.hovered_row = Some(ix);
                                    } else if this.hovered_row == Some(ix) {
                                        this.hovered_row = None;
                                    }
                                    cx.notify();
                                })
                            }
                        })
                        .child(
                            div()
                                .id(("mark", ix))
                                .flex_shrink_0()
                                .w(px(ROW_MARKER_WIDTH))
                                .h_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .border_r_1()
                                .border_b_1()
                                .border_color(g2.border)
                                .cursor_pointer()
                                .on_click({
                                    let e = e.clone();
                                    move |_, _, cx| {
                                        e.update(cx, |this, cx| {
                                            if !this.selected_rows.remove(&ix) {
                                                this.selected_rows.insert(ix);
                                            }
                                            // Cmd+C copies the checked rows.
                                            this.selected_cell = None;
                                            cx.notify();
                                        })
                                    }
                                })
                                .child(square_check(checked, cx)),
                        )
                        .children(row.iter().enumerate().map(|(ci, cell)| {
                            let is_sel = selected_cell == Some((ix, ci));
                            let col_name = result.columns.get(ci).cloned().unwrap_or_default();
                            let custom = renderer.as_ref().and_then(|r| r(&col_name, cell, &t2));
                            let content = custom.unwrap_or_else(|| match cell {
                                Cell::Null => div()
                                    .text_color(g2.text_medium)
                                    .italic()
                                    .child("NULL")
                                    .into_any_element(),
                                Cell::Text(s) => {
                                    let text: String = s.chars().take(500).collect::<String>().replace(['\n', '\r'], " ");
                                    div().text_color(g2.text_dark).child(SharedString::from(text)).into_any_element()
                                }
                            });
                            let editor = editing.as_ref().filter(|(r, c, _)| *r == ix && *c == ci).map(|(_, _, s)| s.clone());
                            let (e, e_right) = (e.clone(), e.clone());
                            let cell_el = div()
                                .id(("cell", ix * 4096 + ci))
                                .flex_shrink_0()
                                .w(px(widths[ci]))
                                .h_full()
                                .relative()
                                .flex()
                                .items_center()
                                .px(px(8.))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(13.))
                                .line_height(px(16.))
                                .border_r_1()
                                .border_b_1()
                                .border_color(g2.border)
                                .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                                    e.update(cx, |this, cx| {
                                        if this.editing.as_ref().is_some_and(|(r, c, _)| *r == ix && *c == ci) {
                                            return;
                                        }
                                        this.commit_edit(window, cx);
                                        this.selected_cell = Some((ix, ci));
                                        if ev.click_count >= 2 {
                                            if this.is_editable(ci) {
                                                this.start_edit(ix, ci, window, cx);
                                                // Keep the grid's track_focus from taking focus back from the editor.
                                                window.prevent_default();
                                                return;
                                            }
                                            this.copy_cell(ix, ci, cx);
                                        }
                                        window.focus(&this.focus, cx);
                                        cx.notify();
                                    })
                                })
                                .on_mouse_down(MouseButton::Right, move |_, _, cx| {
                                    e_right.update(cx, |this, cx| {
                                        this.selected_cell = Some((ix, ci));
                                        this.menu_cell = Some((ix, ci));
                                        cx.notify();
                                    })
                                })
                                .child(content)
                                .when_some(editor, |d, state| {
                                    let e = entity.clone();
                                    d.child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .bg(g2.bg_cell)
                                            .on_key_down(move |ev: &gpui::KeyDownEvent, window, cx| {
                                                if ev.keystroke.key == "escape" {
                                                    e.update(cx, |this, cx| this.cancel_edit(window, cx));
                                                    cx.stop_propagation();
                                                }
                                            })
                                            .child(TextInput::new(&state).h(row_height - 2.).xs()),
                                    )
                                })
                                .when(is_sel, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .top(px(1.5))
                                            .left(px(1.5))
                                            .right(px(1.5))
                                            .bottom(px(1.5))
                                            .border_1()
                                            .border_color(tw("blue-500")),
                                    )
                                });
                            cell_el
                        }))
                        .when(show_add, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(ADD_COLUMN_WIDTH))
                                    .h_full()
                                    .border_r_1()
                                    .border_b_1()
                                    .border_color(g2.border),
                            )
                        })
                })
                .collect::<Vec<_>>()
        })
        .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(&self.scroll)
        .flex_1()
        .min_h_0();


        let root = div()
            .track_focus(&self.focus)
            .key_context("SqlResultsGrid")
            .on_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                if k.key == "c" && k.modifiers.platform {
                    this.copy_selection(cx);
                    cx.stop_propagation();
                }
            }))
            .flex_1()
            .flex()
            .flex_col()
            .min_h_0()
            .size_full()
            .overflow_hidden()
            .bg(g.bg_cell)
            .font_family(rexa_ui::SANS)
            .child(div().w_full().overflow_hidden().flex_shrink_0().child(ResultsHeader {
                header: header.into_any_element(),
                scroll: self.scroll.0.borrow().base_handle.clone(),
            }))
            .child(body)
            // Prepaint the list first while keeping the header inside the grid's clip.
            .with_dynamic_prepaint_order(|_, _| [1, 0].into_iter().collect())
            .tw_text_xs();

        let weak = cx.entity().downgrade();
        ContextMenu::new("sql-results-menu")
            .size_full()
            .menu(move |m, _, cx| {
                let Some(this) = weak.upgrade() else { return m };
                let grid = this.read(cx);
                let checked: Vec<usize> = grid.selected_rows.iter().copied().collect();
                let all: Vec<usize> = (0..grid.result.rows.len()).collect();
                let cell = grid.menu_cell;
                let can_edit = cell.is_some_and(|(_, c)| grid.is_editable(c));
                let w = weak.clone();
                let act = move |f: Rc<dyn Fn(&mut ResultsGrid, &mut Window, &mut Context<ResultsGrid>)>| {
                    let w = w.clone();
                    move |window: &mut Window, cx: &mut App| {
                        w.update(cx, |this, cx| f(this, window, cx)).ok();
                    }
                };
                let mut m = m.w(200.);
                if let Some((r, c)) = cell {
                    m = m
                        .item(MenuItem::new("Copy value").icon(IconName::Copy).text_xs().on_select(act(Rc::new(move |this, _, cx| this.copy_cell(r, c, cx)))))
                        .item(MenuItem::new("Copy row as JSON").text_xs().on_select(act(Rc::new(move |this, _, cx| this.copy_rows_json(&[r], cx)))))
                        .item(MenuItem::new("Copy row as TSV").text_xs().on_select(act(Rc::new(move |this, _, cx| this.copy_rows_tsv(&[r], cx)))));
                }
                if !checked.is_empty() {
                    let (a, b) = (checked.clone(), checked.clone());
                    m = m
                        .separator()
                        .item(MenuItem::new(format!("Copy {} checked rows as JSON", a.len())).text_xs().on_select(act(Rc::new(move |this, _, cx| this.copy_rows_json(&a, cx)))))
                        .item(MenuItem::new(format!("Copy {} checked rows as TSV", b.len())).text_xs().on_select(act(Rc::new(move |this, _, cx| this.copy_rows_tsv(&b, cx)))));
                }
                m = m
                    .separator()
                    .item(MenuItem::new("Copy all rows as TSV").text_xs().disabled(all.is_empty()).on_select(act(Rc::new(move |this, _, cx| this.copy_rows_tsv(&all, cx)))));
                if let (true, Some((r, c))) = (can_edit, cell) {
                    m = m
                        .separator()
                        .item(MenuItem::new("Edit cell").icon(IconName::Pencil).text_xs().on_select(act(Rc::new(move |this, window, cx| this.start_edit(r, c, window, cx)))))
                        .item(MenuItem::new("Set NULL").text_xs().on_select(act(Rc::new(move |_, _, cx| cx.emit(ResultsGridEvent::CommitEdit { row: r, col: c, value: None })))));
                }
                m
            })
            .child(
                root.capture_any_mouse_down(cx.listener(|this, _, _, _| this.menu_cell = None)),
            )
    }
}

/// Prepaint after the list clamps its offset, so rows and header use the same
/// horizontal position in every frame, including at the scroll limits.
struct ResultsHeader {
    header: AnyElement,
    scroll: ScrollHandle,
}

impl IntoElement for ResultsHeader {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for ResultsHeader {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.header.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = point(self.scroll.offset().x, px(0.));
        window.with_element_offset(offset, |window| self.header.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.header.paint(window, cx);
    }
}
