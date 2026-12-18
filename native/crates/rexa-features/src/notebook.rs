//! SQL notebooks: SQL, Markdown and chart cells saved per connection.
//!
//! Views: `notebooks` (list / create) and `notebook` (`params.notebookId`).
//! Files: `<app data>/notebooks/<connection id>/<notebook id>.json`, so a
//! notebook can be shared by copying the file (or committing it).

use crate::lab_ui;
use anyhow::{Context as _, Result};
use gpui::{div, prelude::*, px, App, AppContext, Context, Entity, FontWeight, SharedString, Window};
use gpui_component::input::TextareaState;
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_ui::widgets::InputState;
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, TextArea, TextInput, Tw, MONO};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CellKind {
    Sql,
    Markdown,
    /// SQL whose result is drawn as a bar chart (first column = label,
    /// first numeric column = value).
    Chart,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotebookCell {
    pub id: String,
    pub kind: CellKind,
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notebook {
    pub id: String,
    pub name: String,
    pub connection_id: i64,
    pub cells: Vec<NotebookCell>,
    /// Unix millis.
    pub updated_at: i64,
}

pub fn new_id(prefix: &str) -> String {
    let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    format!("{prefix}{:x}", n ^ (u128::from(std::process::id()) << 64))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl Notebook {
    pub fn new(connection_id: i64, name: &str) -> Self {
        Notebook {
            id: new_id("nb-"),
            name: name.to_string(),
            connection_id,
            cells: vec![
                NotebookCell { id: new_id("c-"), kind: CellKind::Markdown, source: "# Notes\nDescribe what this notebook investigates.".into() },
                NotebookCell { id: new_id("c-"), kind: CellKind::Sql, source: "SELECT 1 AS answer".into() },
            ],
            updated_at: now_ms(),
        }
    }
}

pub fn dir_for(root: &Path, connection_id: i64) -> PathBuf {
    root.join("notebooks").join(connection_id.to_string())
}

fn root() -> PathBuf {
    rexa_store::app_data_dir()
}

fn safe(id: &str) -> Result<&str> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        anyhow::bail!("Invalid notebook id");
    }
    Ok(id)
}

pub fn save_in(root: &Path, nb: &Notebook) -> Result<PathBuf> {
    let dir = dir_for(root, nb.connection_id);
    std::fs::create_dir_all(&dir).context("Could not create the notebooks folder")?;
    let path = dir.join(format!("{}.json", safe(&nb.id)?));
    std::fs::write(&path, serde_json::to_string_pretty(nb)?)?;
    Ok(path)
}

pub fn load_in(root: &Path, connection_id: i64, id: &str) -> Result<Notebook> {
    let path = dir_for(root, connection_id).join(format!("{}.json", safe(id)?));
    Ok(serde_json::from_str(&std::fs::read_to_string(&path).with_context(|| format!("Notebook {id} not found"))?)?)
}

/// Newest first.
pub fn list_in(root: &Path, connection_id: i64) -> Vec<Notebook> {
    let mut out: Vec<Notebook> = std::fs::read_dir(dir_for(root, connection_id))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    out
}

pub fn delete_in(root: &Path, connection_id: i64, id: &str) -> Result<()> {
    std::fs::remove_file(dir_for(root, connection_id).join(format!("{}.json", safe(id)?)))?;
    Ok(())
}

/// Label/value pairs for a chart cell: first column = label, first column
/// whose values are all numeric = value.
pub fn chart_series(columns: &[String], rows: &[Vec<Option<String>>]) -> Option<(String, Vec<(String, f64)>)> {
    let vi = (0..columns.len()).find(|&i| i != 0 && !rows.is_empty() && rows.iter().all(|r| r.get(i).and_then(|v| v.as_deref()).is_none_or(|v| v.trim().parse::<f64>().is_ok())))
        .or_else(|| (columns.len() == 1 && rows.iter().all(|r| r[0].as_deref().is_some_and(|v| v.parse::<f64>().is_ok()))).then_some(0))?;
    let points = rows
        .iter()
        .take(50)
        .map(|r| {
            let label = if vi == 0 { String::new() } else { r.first().cloned().flatten().unwrap_or_else(|| "(null)".into()) };
            (label, r.get(vi).and_then(|v| v.as_deref()).and_then(|v| v.trim().parse().ok()).unwrap_or(0.))
        })
        .collect();
    Some((columns[vi].clone(), points))
}

/// Very small Markdown subset: `#` headings, `-`/`*` bullets, `` `code` ``
/// lines, paragraphs.
pub fn markdown_blocks(src: &str) -> Vec<(u8, String)> {
    // 1-3 = heading level, 4 = bullet, 5 = code, 0 = paragraph
    let mut out = Vec::new();
    let mut in_code = false;
    for line in src.lines() {
        let l = line.trim_end();
        if l.trim_start().starts_with("```") {
            in_code = !in_code;
            continue;
        }
        if in_code {
            out.push((5, l.to_string()));
        } else if let Some(h) = l.strip_prefix("### ") {
            out.push((3, h.to_string()));
        } else if let Some(h) = l.strip_prefix("## ") {
            out.push((2, h.to_string()));
        } else if let Some(h) = l.strip_prefix("# ") {
            out.push((1, h.to_string()));
        } else if let Some(b) = l.trim_start().strip_prefix("- ").or_else(|| l.trim_start().strip_prefix("* ")) {
            out.push((4, b.to_string()));
        } else if !l.trim().is_empty() {
            out.push((0, l.to_string()));
        }
    }
    out
}

// ── views ───────────────────────────────────────────────────────────────────

type Output = std::result::Result<rexa_drivers::QueryResult, String>;

struct CellState {
    cell: NotebookCell,
    editor: Entity<TextareaState>,
    output: Option<Output>,
    running: bool,
    editing: bool,
}

pub struct NotebookView {
    session: Arc<Session>,
    nb: Notebook,
    title: Entity<InputState>,
    cells: Vec<CellState>,
    dirty: bool,
}

impl NotebookView {
    fn new(session: Arc<Session>, params: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let conn = session.connection.id;
        let nb = params
            .get("notebookId")
            .and_then(Value::as_str)
            .and_then(|id| load_in(&root(), conn, id).ok())
            .unwrap_or_else(|| {
                let nb = Notebook::new(conn, "Untitled notebook");
                save_in(&root(), &nb).ok();
                nb
            });
        let title = cx.new(|cx| InputState::new(window, cx).default_value(nb.name.clone()));
        cx.observe(&title, |this, _, cx| {
            this.dirty = true;
            cx.notify();
        })
        .detach();
        let cells = nb.cells.iter().map(|c| Self::cell_state(c.clone(), window, cx)).collect();
        NotebookView { session, nb, title, cells, dirty: false }
    }

    fn cell_state(cell: NotebookCell, window: &mut Window, cx: &mut Context<Self>) -> CellState {
        let placeholder = match cell.kind {
            CellKind::Sql => "SELECT …",
            CellKind::Chart => "SELECT label, value FROM …",
            CellKind::Markdown => "# Heading, - bullets, paragraphs",
        };
        let src = cell.source.clone();
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 20).placeholder(placeholder).default_value(src));
        cx.observe(&editor, |this, _, cx| {
            this.dirty = true;
            cx.notify();
        })
        .detach();
        let editing = cell.kind != CellKind::Markdown || cell.source.trim().is_empty();
        CellState { cell, editor, output: None, running: false, editing }
    }

    fn sync(&mut self, cx: &App) {
        self.nb.name = self.title.read(cx).value().to_string();
        self.nb.cells = self.cells.iter().map(|c| NotebookCell { source: c.editor.read(cx).value().to_string(), ..c.cell.clone() }).collect();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        self.sync(cx);
        self.nb.updated_at = now_ms();
        match save_in(&root(), &self.nb) {
            Ok(_) => {
                self.dirty = false;
                rexa_core::emit_studio(rexa_core::StudioEvent::RenameTab { tab: self.spec(), title: self.nb.name.clone() }, cx);
                rexa_ui::toast::success("Notebook saved", cx);
            }
            Err(e) => {
                rexa_ui::toast::error(format!("{e:#}"), cx);
            }
        }
        cx.notify();
    }

    fn spec(&self) -> TabSpec {
        TabSpec::View { view: "notebook".into(), params: serde_json::json!({"id": format!("notebook-{}", self.nb.id), "notebookId": self.nb.id}) }
    }

    fn run_cell(&mut self, i: usize, cx: &mut Context<Self>) {
        let Some(c) = self.cells.get_mut(i) else { return };
        if c.cell.kind == CellKind::Markdown {
            c.editing = false;
            cx.notify();
            return;
        }
        let sql = c.editor.read(cx).value().to_string();
        if sql.trim().is_empty() {
            return;
        }
        c.running = true;
        cx.notify();
        let driver = self.session.driver.clone();
        let conn = self.session.connection.id;
        let id = c.cell.id.clone();
        let task = runtime::spawn(async move {
            let mut r = driver.execute(&sql, 1000).await?;
            r.apply_mask(&rexa_store::masking::load(conn), None);
            Ok(r)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                if let Some(c) = this.cells.iter_mut().find(|c| c.cell.id == id) {
                    c.running = false;
                    c.output = Some(r.map_err(|e| format!("{e:#}")));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn run_all(&mut self, cx: &mut Context<Self>) {
        for i in 0..self.cells.len() {
            self.run_cell(i, cx);
        }
    }

    fn add(&mut self, kind: CellKind, window: &mut Window, cx: &mut Context<Self>) {
        let cell = NotebookCell { id: new_id("c-"), kind, source: String::new() };
        let mut st = Self::cell_state(cell, window, cx);
        st.editing = true;
        self.cells.push(st);
        self.dirty = true;
        cx.notify();
    }

    fn render_output(&self, c: &CellState, i: usize, cx: &App) -> Option<gpui::AnyElement> {
        let t = cx.tokens().clone();
        Some(match c.output.as_ref()? {
            Err(e) => lab_ui::error_box(e.clone(), cx).into_any_element(),
            Ok(r) if c.cell.kind == CellKind::Chart => {
                let rows = r.text_rows();
                match chart_series(&r.columns, &rows) {
                    None => lab_ui::note("A chart needs a label column and a numeric value column.", cx).into_any_element(),
                    Some((name, pts)) => {
                        let max = pts.iter().map(|p| p.1.abs()).fold(0., f64::max).max(f64::EPSILON);
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(lab_ui::label(name, cx))
                            .children(pts.into_iter().map(|(l, v)| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(div().w(px(160.)).flex_shrink_0().tw_text_xs().overflow_hidden().text_ellipsis().child(l))
                                    .child(div().flex_1().h(px(14.)).child(div().h_full().tw_rounded_sm().bg(with_alpha(t.primary, 0.7)).w(gpui::relative(((v.abs() / max) as f32).max(0.004)))))
                                    .child(div().w(px(90.)).tw_text_xs().font_family(MONO).text_right().child(crate::pivot::fmt_num(v)))
                            }))
                            .into_any_element()
                    }
                }
            }
            Ok(r) if r.columns.is_empty() => lab_ui::note(format!("OK{}", r.affected.map(|a| format!(" — {a} rows affected")).unwrap_or_default()), cx).into_any_element(),
            Ok(r) => div()
                .flex()
                .flex_col()
                .gap_1()
                .child(lab_ui::text_table(SharedString::from(format!("nb-out-{i}")), &r.columns, &r.text_rows(), 100, None, cx))
                .child(lab_ui::note(format!("{} rows · {:.0} ms", r.rows.len(), r.elapsed.as_secs_f64() * 1000.), cx))
                .into_any_element(),
        })
    }
}

impl Render for NotebookView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page("notebook", "Notebook", "SQL, Markdown and chart cells — run them top to bottom and save the whole investigation.", cx);
        inner = inner.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().w(px(320.)).child(TextInput::new(&self.title).h(32.)))
                .child(Button::new("nb-run-all").size(ButtonSize::Sm).icon(IconName::Play).label("Run all").on_click(cx.listener(|this, _, _, cx| this.run_all(cx))))
                .child(Button::new("nb-save").outline().size(ButtonSize::Sm).icon(IconName::Save).label(if self.dirty { "Save •" } else { "Save" }).on_click(cx.listener(|this, _, _, cx| this.save(cx))))
                .child(div().flex_1())
                .child(lab_ui::note(format!("{} cells", self.cells.len()), cx)),
        );
        let n = self.cells.len();
        for i in 0..n {
            let c = &self.cells[i];
            let kind = c.cell.kind;
            let badge = match kind {
                CellKind::Sql => ("SQL", t.primary),
                CellKind::Markdown => ("Markdown", tw("violet-500")),
                CellKind::Chart => ("Chart", tw("emerald-500")),
            };
            let header = div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().tw_text_xs().px_1().tw_rounded_sm().bg(with_alpha(badge.1, 0.15)).text_color(badge.1).child(badge.0))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child(format!("[{}]", i + 1)))
                .child(div().flex_1())
                .when(kind == CellKind::Markdown && !c.editing, |d| {
                    d.child(Button::new(SharedString::from(format!("nb-edit-{i}"))).ghost().size(ButtonSize::Xs).label("Edit").on_click(cx.listener(move |this, _, _, cx| {
                        this.cells[i].editing = true;
                        cx.notify();
                    })))
                })
                .child(
                    Button::new(SharedString::from(format!("nb-run-{i}")))
                        .ghost()
                        .size(ButtonSize::Xs)
                        .icon(IconName::Play)
                        .label(if c.running { "Running…" } else if kind == CellKind::Markdown { "Render" } else { "Run" })
                        .on_click(cx.listener(move |this, _, _, cx| this.run_cell(i, cx))),
                )
                .when(i > 0, |d| {
                    d.child(Button::new(SharedString::from(format!("nb-up-{i}"))).ghost().size(ButtonSize::Xs).icon(IconName::ArrowUp).on_click(cx.listener(move |this, _, _, cx| {
                        this.cells.swap(i, i - 1);
                        this.dirty = true;
                        cx.notify();
                    })))
                })
                .when(i + 1 < n, |d| {
                    d.child(Button::new(SharedString::from(format!("nb-down-{i}"))).ghost().size(ButtonSize::Xs).icon(IconName::ArrowDown).on_click(cx.listener(move |this, _, _, cx| {
                        this.cells.swap(i, i + 1);
                        this.dirty = true;
                        cx.notify();
                    })))
                })
                .child(Button::new(SharedString::from(format!("nb-del-{i}"))).ghost().size(ButtonSize::Xs).icon(IconName::Trash).on_click(cx.listener(move |this, _, _, cx| {
                    this.cells.remove(i);
                    this.dirty = true;
                    cx.notify();
                })));
            let body = if kind == CellKind::Markdown && !c.editing {
                let src = c.editor.read(cx).value().to_string();
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(markdown_blocks(&src).into_iter().map(|(k, text)| match k {
                        1 => div().tw_text_lg().font_weight(FontWeight::BOLD).child(text),
                        2 => div().tw_text_base().font_weight(FontWeight::SEMIBOLD).child(text),
                        3 => div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(text),
                        4 => div().tw_text_sm().flex().gap_2().child("•").child(text),
                        5 => div().tw_text_xs().font_family(MONO).px_2().bg(with_alpha(t.muted, 0.3)).child(text),
                        _ => div().tw_text_sm().child(text),
                    }))
                    .into_any_element()
            } else {
                div().font_family(if kind == CellKind::Markdown { rexa_ui::SANS } else { MONO }).child(TextArea::new(&c.editor)).into_any_element()
            };
            let output = self.render_output(c, i, cx);
            inner = inner.child(lab_ui::card(cx).child(header).child(body).children(output));
        }
        inner = inner.child(
            div()
                .flex()
                .gap_2()
                .child(Button::new("nb-add-sql").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("SQL cell").on_click(cx.listener(|this, _, w, cx| this.add(CellKind::Sql, w, cx))))
                .child(Button::new("nb-add-md").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("Markdown cell").on_click(cx.listener(|this, _, w, cx| this.add(CellKind::Markdown, w, cx))))
                .child(Button::new("nb-add-chart").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("Chart cell").on_click(cx.listener(|this, _, w, cx| this.add(CellKind::Chart, w, cx)))),
        );
        outer.child(inner)
    }
}

pub struct NotebookList {
    session: Arc<Session>,
    items: Vec<Notebook>,
}

impl NotebookList {
    fn reload(&mut self) {
        self.items = list_in(&root(), self.session.connection.id);
    }
}

pub fn open_notebook(nb: &Notebook, cx: &mut App) {
    rexa_core::open_tab(TabSpec::View { view: "notebook".into(), params: serde_json::json!({"id": format!("notebook-{}", nb.id), "name": nb.name, "notebookId": nb.id}) }, cx);
}

impl Render for NotebookList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page("notebooks", "Notebooks", "Saved SQL notebooks for this connection.", cx);
        inner = inner.child(
            div()
                .flex()
                .gap_2()
                .child(Button::new("nb-new").size(ButtonSize::Sm).icon(IconName::Plus).label("New notebook").on_click(cx.listener(|this, _, _, cx| {
                    let nb = Notebook::new(this.session.connection.id, "Untitled notebook");
                    if let Err(e) = save_in(&root(), &nb) {
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                        return;
                    }
                    this.reload();
                    open_notebook(&nb, cx);
                    cx.notify();
                })))
                .child(Button::new("nb-refresh").outline().size(ButtonSize::Sm).icon(IconName::RefreshCw).label("Refresh").on_click(cx.listener(|this, _, _, cx| {
                    this.reload();
                    cx.notify();
                }))),
        );
        let mut list = div().flex().flex_col().gap_2();
        for nb in &self.items {
            let (open, del) = (nb.clone(), nb.clone());
            let when = chrono::DateTime::from_timestamp_millis(nb.updated_at).map(|d| d.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string()).unwrap_or_default();
            list = list.child(
                div()
                    .id(SharedString::from(format!("nb-row-{}", nb.id)))
                    .flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .border_1()
                    .border_color(t.studio_border)
                    .tw_rounded_lg()
                    .cursor_pointer()
                    .hover(|s| s.bg(with_alpha(t.muted, 0.15)))
                    .on_click(move |_, _, cx| open_notebook(&open, cx))
                    .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(nb.name.clone()))
                    .child(lab_ui::note(format!("{} cells · {when}", nb.cells.len()), cx))
                    .child(div().flex_1())
                    .child(Button::new(SharedString::from(format!("nb-delete-{}", nb.id))).ghost().size(ButtonSize::Xs).icon(IconName::Trash).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        delete_in(&root(), del.connection_id, &del.id).ok();
                        this.reload();
                        cx.notify();
                    }))),
            );
        }
        if self.items.is_empty() {
            list = list.child(lab_ui::note("No notebooks yet.", cx));
        }
        outer.child(inner.child(list))
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-notebooks", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        match view.as_str() {
            "notebook" => {
                let params = params.clone();
                Some(cx.new(|cx| NotebookView::new(session, &params, window, cx)).into())
            }
            "notebooks" => Some(
                cx.new(|_| {
                    let mut l = NotebookList { session, items: Vec::new() };
                    l.reload();
                    l
                })
                .into(),
            ),
            _ => None,
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_list_load_delete() {
        let tmp = std::env::temp_dir().join(format!("rexa-nb-{}", std::process::id()));
        let mut nb = Notebook::new(5, "Revenue");
        nb.cells.push(NotebookCell { id: "c-chart".into(), kind: CellKind::Chart, source: "SELECT 'a', 1".into() });
        save_in(&tmp, &nb).unwrap();
        assert_eq!(load_in(&tmp, 5, &nb.id).unwrap(), nb);
        assert_eq!(list_in(&tmp, 5).len(), 1);
        assert!(list_in(&tmp, 6).is_empty());
        assert!(load_in(&tmp, 5, "../etc").is_err());
        delete_in(&tmp, 5, &nb.id).unwrap();
        assert!(list_in(&tmp, 5).is_empty());
        let _ = std::fs::remove_dir_all(tmp);
    }

    #[test]
    fn chart_and_markdown() {
        let s = |v: &str| Some(v.to_string());
        let (name, pts) = chart_series(&["status".into(), "n".into()], &[vec![s("paid"), s("3")], vec![s("open"), s("1")]]).unwrap();
        assert_eq!(name, "n");
        assert_eq!(pts, vec![("paid".into(), 3.0), ("open".into(), 1.0)]);
        assert!(chart_series(&["a".into(), "b".into()], &[vec![s("x"), s("y")]]).is_none());
        let md = markdown_blocks("# T\n\ntext\n- a\n```\ncode\n```\n## S");
        assert_eq!(md, vec![(1, "T".into()), (0, "text".into()), (4, "a".into()), (5, "code".into()), (2, "S".into())]);
    }
}
