//! Views for the fake-data generator (`seed-data`), cross-connection data
//! diff (`data-diff`) and PII masking rules (`data-masking`).

use crate::data_diff::{self, DiffKind, DiffReport, Side};
use crate::{lab_ui, seed};
use gpui::{div, prelude::*, px, App, AppContext, Context, Entity, SharedString, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::Dialect;
use rexa_store::masking::{self, MaskConfig, MaskRule, MaskStrategy};
use rexa_ui::widgets::InputState;
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Select, SelectOption, Switch, TextInput, Tw, MONO};
use serde_json::Value;
use std::sync::Arc;

pub fn default_schema(session: &Session) -> String {
    match session.driver.dialect() {
        Dialect::Sqlite => "main".into(),
        Dialect::MySql => session.connection.database.clone().unwrap_or_default(),
        _ => "public".into(),
    }
}

fn load_tables<T: 'static>(session: &Arc<Session>, schema: String, cx: &mut Context<T>, done: fn(&mut T, Vec<String>, &mut Context<T>)) {
    let driver = session.driver.clone();
    let task = runtime::spawn(async move { Ok(driver.tables(&schema).await?.into_iter().filter(|t| !t.is_view).map(|t| t.name).collect::<Vec<_>>()) });
    cx.spawn(async move |this, cx| {
        let tables = task.await.unwrap_or_default();
        this.update(cx, |this, cx| {
            done(this, tables, cx);
            cx.notify();
        })
        .ok();
    })
    .detach();
}

fn table_select(id: &'static str, tables: &[String], value: Option<String>, on: impl Fn(String, &mut App) + 'static) -> Select {
    Select::with_search(id).small().w(px(260.)).placeholder("Choose a table").options(tables.iter().map(|t| SelectOption::new(t.clone(), t.clone()))).value(value).on_change(move |v, _, cx| on(v.to_string(), cx))
}

// ── Fake data ───────────────────────────────────────────────────────────────

pub struct SeedView {
    session: Arc<Session>,
    schema: String,
    tables: Vec<String>,
    table: Option<String>,
    count: Entity<InputState>,
    seed: Entity<InputState>,
    preview: Option<Result<(Vec<String>, Vec<Vec<Option<String>>>, seed::SeedPlan), String>>,
    busy: bool,
    last: Option<String>,
}

impl SeedView {
    fn new(session: Arc<Session>, params: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schema = params.get("schema").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| default_schema(&session));
        let table = params.get("table").and_then(Value::as_str).map(str::to_string);
        let count = cx.new(|cx| InputState::new(window, cx).default_value("100"));
        let seed = cx.new(|cx| InputState::new(window, cx).default_value("42"));
        let mut this = SeedView { session, schema: schema.clone(), tables: vec![], table, count, seed, preview: None, busy: false, last: None };
        load_tables(&this.session, schema, cx, |s, t, cx| {
            s.tables = t;
            if s.table.is_some() {
                s.do_preview(cx);
            }
        });
        this.busy = false;
        this
    }

    fn numbers(&self, cx: &App) -> (usize, u64) {
        let n = self.count.read(cx).value().trim().parse::<usize>().unwrap_or(100).clamp(1, 1_000_000);
        let s = self.seed.read(cx).value().trim().parse::<u64>().unwrap_or(42);
        (n, s)
    }

    fn do_preview(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else { return };
        let (driver, schema) = (self.session.driver.clone(), self.schema.clone());
        let (_, s) = self.numbers(cx);
        let task = runtime::spawn(async move { seed::preview(&driver, &schema, &table, 10, s).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.preview = Some(r.map_err(|e| format!("{e:#}")));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn generate(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else { return };
        let (n, s) = self.numbers(cx);
        let (driver, schema) = (self.session.driver.clone(), self.schema.clone());
        self.busy = true;
        cx.notify();
        let task = runtime::spawn(async move { seed::seed_table(&driver, &schema, &table, n, s).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(rep) => {
                        this.last = Some(format!("Inserted {} rows in {} statement(s).", rep.inserted, rep.statements));
                        rexa_ui::toast::success(format!("Inserted {} rows", rep.inserted), cx);
                        rexa_core::emit_studio(rexa_core::StudioEvent::SchemaChanged, cx);
                    }
                    Err(e) => {
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for SeedView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (outer, mut inner) = lab_ui::page("seed-data", "Fake Data", "Fill a table with realistic rows. Values follow column names and types; foreign keys reuse existing parent rows.", cx);
        let weak = cx.entity().downgrade();
        inner = inner.child(
            lab_ui::card(cx)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_end()
                        .gap_3()
                        .child(div().flex().flex_col().gap_1().child(lab_ui::label(format!("Table in “{}”", self.schema), cx)).child(table_select("seed-table", &self.tables, self.table.clone(), move |t, cx| {
                            weak.update(cx, |s, cx| {
                                s.table = Some(t);
                                s.do_preview(cx);
                            })
                            .ok();
                        })))
                        .child(div().flex().flex_col().gap_1().child(lab_ui::label("Rows", cx)).child(div().w(px(110.)).child(TextInput::new(&self.count).h(30.))))
                        .child(div().flex().flex_col().gap_1().child(lab_ui::label("Seed (same seed = same data)", cx)).child(div().w(px(110.)).child(TextInput::new(&self.seed).h(30.))))
                        .child(Button::new("seed-preview").outline().size(ButtonSize::Sm).icon(IconName::Eye).label("Preview").disabled(self.table.is_none()).on_click(cx.listener(|this, _, _, cx| this.do_preview(cx))))
                        .child(Button::new("seed-go").size(ButtonSize::Sm).icon(IconName::Plus).label(if self.busy { "Inserting…" } else { "Insert rows" }).disabled(self.busy || self.table.is_none()).on_click(cx.listener(|this, _, _, cx| this.generate(cx)))),
                )
                .children(self.last.clone().map(|l| div().tw_text_xs().text_color(rexa_ui::ink("emerald-500")).child(l))),
        );
        match &self.preview {
            None => {}
            Some(Err(e)) => inner = inner.child(lab_ui::error_box(e.clone(), cx)),
            Some(Ok((cols, rows, plan))) => {
                let mut c = lab_ui::card(cx).child(lab_ui::section_title("Preview (10 rows, not inserted)", cx));
                if !plan.skipped.is_empty() {
                    c = c.child(lab_ui::note(format!("Filled by the database: {}", plan.skipped.join(", ")), cx));
                }
                if !plan.empty_parents.is_empty() {
                    c = c.child(div().tw_text_xs().text_color(rexa_ui::ink("amber-500")).child(format!("Empty parent tables (seed them first): {}", plan.empty_parents.join(", "))));
                }
                inner = inner.child(c.child(lab_ui::text_table("seed-preview-table", cols, rows, 10, None, cx)));
            }
        }
        outer.child(inner)
    }
}

// ── Data diff ───────────────────────────────────────────────────────────────

pub struct DiffView {
    session: Arc<Session>,
    schema: String,
    tables: Vec<String>,
    table: Option<String>,
    connections: Vec<rexa_store::SavedConnection>,
    target_conn: i64,
    target_schema: Entity<InputState>,
    target_table: Entity<InputState>,
    deletes: bool,
    busy: bool,
    report: Option<Result<DiffReport, String>>,
    target: Option<Arc<Session>>,
}

const DIFF_LIMIT: usize = 200_000;

impl DiffView {
    fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let schema = default_schema(&session);
        let connections = rexa_store::Store::open().and_then(|s| s.connections()).unwrap_or_default();
        let target_schema = cx.new(|cx| InputState::new(window, cx).default_value(schema.clone()));
        let target_table = cx.new(|cx| InputState::new(window, cx).placeholder("same as source"));
        let id = session.connection.id;
        let this = DiffView { session, schema: schema.clone(), tables: vec![], table: None, connections, target_conn: id, target_schema, target_table, deletes: false, busy: false, report: None, target: None };
        load_tables(&this.session, schema, cx, |s, t, _| s.tables = t);
        this
    }

    fn compare(&mut self, cx: &mut Context<Self>) {
        let Some(table) = self.table.clone() else { return };
        let tt = self.target_table.read(cx).value().trim().to_string();
        let target_table = if tt.is_empty() { table.clone() } else { tt };
        let target_schema = self.target_schema.read(cx).value().trim().to_string();
        if self.target_conn == self.session.connection.id && target_table == table && target_schema == self.schema {
            rexa_ui::toast::error("Pick another connection or another table to compare against.", cx);
            return;
        }
        self.busy = true;
        cx.notify();
        let source = Side { driver: self.session.driver.clone(), schema: self.schema.clone(), table };
        let connect = match self.connections.iter().find(|c| c.id == self.target_conn) {
            Some(c) if c.id != self.session.connection.id => Some(rexa_core::connect(c.clone(), cx)),
            _ => None,
        };
        let me = self.session.clone();
        cx.spawn(async move |this, cx| {
            let target = match connect {
                Some(t) => t.await,
                None => Ok(me),
            };
            let result = match target {
                Err(e) => Err(format!("Could not connect to the target: {e:#}")),
                Ok(t) => {
                    let side = Side { driver: t.driver.clone(), schema: target_schema, table: target_table };
                    let r = runtime::spawn(async move { data_diff::diff_tables(&source, &side, DIFF_LIMIT).await }).await;
                    this.update(cx, |this, _| this.target = Some(t)).ok();
                    r.map_err(|e| format!("{e:#}"))
                }
            };
            this.update(cx, |this, cx| {
                this.busy = false;
                this.report = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn sync_statements(&self, cx: &App) -> Vec<String> {
        let (Some(Ok(rep)), Some(t)) = (&self.report, &self.target) else { return vec![] };
        let d = t.driver.dialect();
        let tt = self.target_table.read(cx).value().trim().to_string();
        let table = if tt.is_empty() { self.table.clone().unwrap_or_default() } else { tt };
        let tref = d.table_ref(self.target_schema.read(cx).value().trim(), &table);
        data_diff::sync_sql(rep, d, &tref, self.deletes)
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let stmts = self.sync_statements(cx);
        let Some(target) = self.target.clone() else { return };
        if stmts.is_empty() {
            return;
        }
        let name = target.connection.name.clone();
        let ok = rexa_ui::confirm(rexa_ui::ConfirmOptions::destructive(format!("Apply {} statements to {name}?", stmts.len())).description("They run in one transaction on the target connection.").confirm_text("Apply"), cx);
        cx.spawn(async move |this, cx| {
            if !ok.await {
                return;
            }
            let r = runtime::spawn(async move { target.driver.transaction(&stmts).await }).await;
            this.update(cx, |this, cx| {
                match r {
                    Ok(_) => {
                        rexa_ui::toast::success("Target synced", cx);
                        this.compare(cx);
                    }
                    Err(e) => {
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for DiffView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page("data-diff", "Data Diff", "Compare a table's rows with another connection (staging ↔ prod, branch ↔ main) or another table, matched by primary key.", cx);
        let (w1, w2, w3) = (cx.entity().downgrade(), cx.entity().downgrade(), cx.entity().downgrade());
        let conns: Vec<SelectOption> = self.connections.iter().map(|c| SelectOption::new(c.id.to_string(), if c.id == self.session.connection.id { format!("{} (this connection)", c.name) } else { c.name.clone() })).collect();
        inner = inner.child(
            lab_ui::card(cx).child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap_3()
                    .child(div().flex().flex_col().gap_1().child(lab_ui::label(format!("Source table ({}, “{}”)", self.session.connection.name, self.schema), cx)).child(table_select("diff-table", &self.tables, self.table.clone(), move |v, cx| {
                        w1.update(cx, |s, cx| {
                            s.table = Some(v);
                            cx.notify();
                        })
                        .ok();
                    })))
                    .child(div().flex().flex_col().gap_1().child(lab_ui::label("Target connection", cx)).child(Select::with_search("diff-conn").small().w(px(240.)).options(conns).value(Some(self.target_conn.to_string())).on_change(move |v, _, cx| {
                        w2.update(cx, |s, cx| {
                            s.target_conn = v.parse().unwrap_or(s.target_conn);
                            cx.notify();
                        })
                        .ok();
                    })))
                    .child(div().flex().flex_col().gap_1().child(lab_ui::label("Target schema", cx)).child(div().w(px(130.)).child(TextInput::new(&self.target_schema).h(30.))))
                    .child(div().flex().flex_col().gap_1().child(lab_ui::label("Target table", cx)).child(div().w(px(170.)).child(TextInput::new(&self.target_table).h(30.))))
                    .child(Button::new("diff-run").size(ButtonSize::Sm).icon(IconName::GitCompare).label(if self.busy { "Comparing…" } else { "Compare" }).disabled(self.busy || self.table.is_none()).on_click(cx.listener(|this, _, _, cx| this.compare(cx)))),
            ),
        );
        match &self.report {
            None => {}
            Some(Err(e)) => inner = inner.child(lab_ui::error_box(e.clone(), cx)),
            Some(Ok(rep)) => {
                let green = tw("emerald-500");
                let red = tw("red-500");
                let amber = tw("amber-500");
                inner = inner.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_3()
                        .child(lab_ui::stat("Identical", rep.same.to_string(), None, cx))
                        .child(lab_ui::stat("Only in source", rep.added.to_string(), (rep.added > 0).then_some(green), cx))
                        .child(lab_ui::stat("Only in target", rep.removed.to_string(), (rep.removed > 0).then_some(red), cx))
                        .child(lab_ui::stat("Changed", rep.changed.to_string(), (rep.changed > 0).then_some(amber), cx))
                        .child(lab_ui::stat("Key", rep.key_columns.join(", "), None, cx)),
                );
                if rep.truncated {
                    inner = inner.child(lab_ui::note(format!("Only the first {DIFF_LIMIT} rows of each side were compared."), cx));
                }
                if !rep.source_only_columns.is_empty() || !rep.target_only_columns.is_empty() {
                    inner = inner.child(lab_ui::note(format!("Not compared — source-only columns: [{}], target-only: [{}]", rep.source_only_columns.join(", "), rep.target_only_columns.join(", ")), cx));
                }
                if rep.is_identical() {
                    inner = inner.child(div().tw_text_sm().text_color(green).child("✓ The tables match."));
                } else {
                    let mut cols = vec!["change".to_string()];
                    cols.extend(rep.columns.iter().cloned());
                    let rows: Vec<Vec<Option<String>>> = rep
                        .diffs
                        .iter()
                        .take(500)
                        .map(|d| {
                            let (label, row) = match d.kind {
                                DiffKind::Added => ("+ only in source", d.source.clone()),
                                DiffKind::Removed => ("− only in target", d.target.clone()),
                                DiffKind::Changed => ("~ changed (source)", d.source.clone()),
                            };
                            let mut r = vec![Some(label.to_string())];
                            r.extend(row.unwrap_or_default());
                            r
                        })
                        .collect();
                    let diffs = rep.diffs.clone();
                    let columns = rep.columns.clone();
                    let hl = move |ri: usize, ci: usize| {
                        let d = diffs.get(ri)?;
                        match d.kind {
                            DiffKind::Added => (ci == 0).then_some(green),
                            DiffKind::Removed => (ci == 0).then_some(red),
                            DiffKind::Changed => (ci == 0 || columns.get(ci - 1).is_some_and(|c| d.changed.contains(c))).then_some(amber),
                        }
                    };
                    inner = inner.child(lab_ui::card(cx).child(lab_ui::section_title("Differences", cx)).child(lab_ui::text_table("diff-rows", &cols, &rows, 500, Some(&hl), cx)));
                    let stmts = self.sync_statements(cx);
                    let sql = stmts.join("\n");
                    let target_name = self.target.as_ref().map(|t| t.connection.name.clone()).unwrap_or_default();
                    inner = inner.child(
                        lab_ui::card(cx)
                            .child(lab_ui::section_title(format!("Sync SQL for the target ({} statements)", stmts.len()), cx))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(Switch::new("diff-deletes").checked(self.deletes).on_change(move |v, _, cx| {
                                        w3.update(cx, |s, cx| {
                                            s.deletes = v;
                                            cx.notify();
                                        })
                                        .ok();
                                    }))
                                    .child(lab_ui::label("Also delete rows that only exist in the target", cx))
                                    .child(div().flex_1())
                                    .child(Button::new("diff-copy").outline().size(ButtonSize::Sm).icon(IconName::Copy).label("Copy SQL").on_click(move |_, _, cx| {
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(sql.clone()));
                                        rexa_ui::toast::success("Copied", cx);
                                    }))
                                    .child(Button::new("diff-apply").destructive().size(ButtonSize::Sm).label(format!("Apply to {target_name}")).disabled(stmts.is_empty()).on_click(cx.listener(|this, _, _, cx| this.apply(cx)))),
                            )
                            .child(div().id("diff-sql").max_h(px(260.)).overflow_y_scroll().p_3().tw_rounded_lg().bg(with_alpha(t.muted, 0.2)).tw_text_xs().font_family(MONO).children(stmts.iter().take(300).map(|s| div().child(s.clone())))),
                    );
                }
            }
        }
        outer.child(inner)
    }
}

// ── Masking rules ───────────────────────────────────────────────────────────

struct RuleRow {
    column: Entity<InputState>,
    table: Entity<InputState>,
    strategy: MaskStrategy,
}

pub struct MaskingView {
    session: Arc<Session>,
    cfg: MaskConfig,
    rows: Vec<RuleRow>,
    sample: Entity<InputState>,
    dirty: bool,
    pending_suggestions: Vec<MaskRule>,
}

impl MaskingView {
    fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cfg = (*masking::load(session.connection.id)).clone();
        let rows = cfg.rules.iter().map(|r| Self::row(r, window, cx)).collect();
        let sample = cx.new(|cx| InputState::new(window, cx).default_value("ada.lovelace@example.com"));
        cx.observe(&sample, |_, _, cx| cx.notify()).detach();
        MaskingView { session, cfg, rows, sample, dirty: false, pending_suggestions: Vec::new() }
    }

    fn row(r: &MaskRule, window: &mut Window, cx: &mut Context<Self>) -> RuleRow {
        let (c, t) = (r.column.clone(), r.table.clone().unwrap_or_default());
        let column = cx.new(|cx| InputState::new(window, cx).placeholder("email, *_ssn, phone*").default_value(c));
        let table = cx.new(|cx| InputState::new(window, cx).placeholder("any table").default_value(t));
        for e in [&column, &table] {
            cx.observe(e, |this, _, cx| {
                this.dirty = true;
                cx.notify();
            })
            .detach();
        }
        RuleRow { column, table, strategy: r.strategy }
    }

    fn collect(&self, cx: &App) -> MaskConfig {
        let rules = self
            .rows
            .iter()
            .filter_map(|r| {
                let column = r.column.read(cx).value().trim().to_string();
                let table = r.table.read(cx).value().trim().to_string();
                (!column.is_empty()).then(|| MaskRule { column, table: (!table.is_empty()).then_some(table), strategy: r.strategy })
            })
            .collect();
        MaskConfig { rules, ..self.cfg.clone() }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let cfg = self.collect(cx);
        match masking::save(self.session.connection.id, &cfg) {
            Ok(()) => {
                self.cfg = cfg;
                self.dirty = false;
                rexa_ui::toast::success("Masking rules saved — rerun queries to apply them", cx);
            }
            Err(e) => {
                rexa_ui::toast::error(format!("{e:#}"), cx);
            }
        }
        cx.notify();
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        let driver = self.session.driver.clone();
        let task = runtime::spawn(async move { driver.all_tables_with_columns(None).await });
        cx.spawn(async move |this, cx| {
            let cols = task.await.unwrap_or_default();
            this.update(cx, |this, cx| {
                let existing: Vec<String> = this.rows.iter().map(|r| r.column.read(cx).value().to_lowercase()).collect();
                let mut seen = std::collections::BTreeMap::new();
                for c in cols {
                    if let Some(s) = masking::suggest_strategy(&c.column_name) {
                        let name = c.column_name.to_lowercase();
                        if !existing.contains(&name) {
                            seen.entry(name).or_insert(s);
                        }
                    }
                }
                let n = seen.len();
                this.pending_suggestions = seen.into_iter().map(|(column, strategy)| MaskRule { column, table: None, strategy }).collect();
                if n == 0 {
                    rexa_ui::toast::info("No new personal-data columns found", cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for MaskingView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Suggestions arrive without a Window; turn them into rows here.
        for r in std::mem::take(&mut self.pending_suggestions) {
            let row = Self::row(&r, window, cx);
            self.rows.push(row);
            self.dirty = true;
        }
        let (outer, mut inner) = lab_ui::page("data-masking", "Data Masking", "Hide personal data in grids, query results, exports and AI tools. Rules match column names; wildcards with *.", cx);
        let weak = cx.entity().downgrade();
        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut MaskConfig, bool)| {
            let w = weak.clone();
            div().flex().items_center().gap_2().child(Switch::new(id).checked(on).on_change(move |v, _, cx| {
                w.update(cx, |s, cx| {
                    f(&mut s.cfg, v);
                    s.dirty = true;
                    cx.notify();
                })
                .ok();
            })).child(lab_ui::label(label, cx))
        };
        inner = inner.child(
            lab_ui::card(cx)
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_6()
                        .child(toggle("mask-enabled", "Masking enabled", self.cfg.enabled, |c, v| c.enabled = v))
                        .child(toggle("mask-ai", "Also mask AI chat / MCP tool results", self.cfg.apply_to_ai, |c, v| c.apply_to_ai = v))
                        .child(toggle("mask-exports", "Also mask exports", self.cfg.apply_to_exports, |c, v| c.apply_to_exports = v)),
                )
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("mask-save").size(ButtonSize::Sm).icon(IconName::Save).label(if self.dirty { "Save •" } else { "Save" }).on_click(cx.listener(|this, _, _, cx| this.save(cx))))
                        .child(Button::new("mask-suggest").outline().size(ButtonSize::Sm).icon(IconName::Sparkles).label("Suggest from schema").on_click(cx.listener(|this, _, _, cx| this.suggest(cx))))
                        .child(Button::new("mask-add").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("Add rule").on_click(cx.listener(|this, _, window, cx| {
                            let r = Self::row(&MaskRule { column: String::new(), table: None, strategy: MaskStrategy::Full }, window, cx);
                            this.rows.push(r);
                            this.dirty = true;
                            cx.notify();
                        }))),
                ),
        );
        let sample = self.sample.read(cx).value().to_string();
        let mut rules = lab_ui::card(cx).child(lab_ui::section_title(format!("Rules ({})", self.rows.len()), cx));
        for (i, r) in self.rows.iter().enumerate() {
            let w = weak.clone();
            let masked = masking::mask_value(r.strategy, &sample).unwrap_or_else(|| "NULL".into());
            rules = rules.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(200.)).child(TextInput::new(&r.column).h(30.)))
                    .child(lab_ui::label("in", cx))
                    .child(div().w(px(180.)).child(TextInput::new(&r.table).h(30.)))
                    .child(
                        Select::new(SharedString::from(format!("mask-strategy-{i}")))
                            .small()
                            .w(px(200.))
                            .options(MaskStrategy::ALL.iter().map(|s| SelectOption::new(s.id(), s.label())))
                            .value(Some(r.strategy.id()))
                            .on_change(move |v, _, cx| {
                                w.update(cx, |s, cx| {
                                    if let (Some(row), Some(st)) = (s.rows.get_mut(i), MaskStrategy::from_id(&v)) {
                                        row.strategy = st;
                                        s.dirty = true;
                                    }
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                    .child(div().w(px(200.)).tw_text_xs().font_family(MONO).text_color(rexa_ui::ink("violet-400")).overflow_hidden().text_ellipsis().child(masked))
                    .child(Button::new(SharedString::from(format!("mask-del-{i}"))).ghost().size(ButtonSize::Xs).icon(IconName::Trash).on_click(cx.listener(move |this, _, _, cx| {
                        this.rows.remove(i);
                        this.dirty = true;
                        cx.notify();
                    }))),
            );
        }
        if self.rows.is_empty() {
            rules = rules.child(lab_ui::note("No rules yet. Try “Suggest from schema”.", cx));
        }
        inner = inner
            .child(rules)
            .child(lab_ui::card(cx).child(lab_ui::section_title("Preview a value", cx)).child(div().w(px(320.)).child(TextInput::new(&self.sample).h(30.))).child(lab_ui::note("The right-hand column of each rule shows this value masked.", cx)))
            .child(lab_ui::note("Masking is applied when data is displayed or leaves the app. It does not change the database, and anyone with direct database access still sees real values.", cx));
        outer.child(inner)
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-data-tools", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        match view.as_str() {
            "seed-data" => {
                let p = params.clone();
                Some(cx.new(|cx| SeedView::new(session, &p, window, cx)).into())
            }
            "data-diff" => Some(cx.new(|cx| DiffView::new(session, window, cx)).into()),
            "data-masking" => Some(cx.new(|cx| MaskingView::new(session, window, cx)).into()),
            _ => None,
        }
    });
}
