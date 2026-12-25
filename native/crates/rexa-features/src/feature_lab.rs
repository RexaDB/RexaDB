//! Developer tool: `View { view: "feature-lab" }` (Command menu → "Feature Lab").
//!
//! One screen to manually test the data tools: build a sandbox with fake
//! data, run the end-to-end checks from [`crate::lab`] against the current
//! connection, and open each feature pointed at the sandbox.

use crate::lab::{self, CheckResult, Status};
use crate::lab_ui;
use gpui::{div, prelude::*, px, App, AppContext, Context, FontWeight, SharedString, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Tw, MONO};
use serde_json::json;
use std::sync::Arc;

/// (title, what to try, view id, extra params)
const FEATURES: &[(&str, &str, &str)] = &[
    ("Fake data", "Pick lab_orders, preview, insert 100 rows — FKs reuse existing customers/products.", "seed-data"),
    ("Data diff", "Compare lab_customers with lab_customers_copy (target table), or with another connection.", "data-diff"),
    ("Sessions", "Live list of connections; run `SELECT pg_sleep(30)` in a SQL tab and cancel it here.", "database-sessions"),
    ("Locks", "Open two SQL tabs, `BEGIN; UPDATE … WHERE id = 1` in one, same UPDATE in the other — see the chain.", "database-locks"),
    ("Top queries", "Most expensive statements (needs pg_stat_statements on Postgres).", "database-top-queries"),
    ("Compare plans", "EXPLAIN a lab_orders query, add an index, compare again. Also: SQL editor → Explain → Bars.", "plan-compare"),
    ("Pivot", "Rows = status, Columns = product_id, Sum of total. Also: SQL results → Pivot button.", "pivot"),
    ("Notebooks", "Create a notebook with SQL, Markdown and Chart cells; Run all; Save.", "notebooks"),
    ("Data masking", "Suggest from schema → Save → open lab_customers or run SELECT * — emails are masked.", "data-masking"),
    ("Migrations", "Capture baseline, ALTER TABLE lab_customers ADD COLUMN x int, Generate migration, Write.", "migrations"),
];

pub struct FeatureLab {
    session: Arc<Session>,
    busy: Option<&'static str>,
    results: Vec<CheckResult>,
    message: Option<Result<String, String>>,
    schema: Option<String>,
}

impl FeatureLab {
    fn new(session: Arc<Session>) -> Self {
        FeatureLab { session, busy: None, results: Vec::new(), message: None, schema: None }
    }

    fn run<F, Fut>(&mut self, label: &'static str, cx: &mut Context<Self>, f: F)
    where
        F: FnOnce(Arc<dyn rexa_drivers::Driver>) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = anyhow::Result<(String, Vec<CheckResult>, Option<String>)>> + Send + 'static,
    {
        self.busy = Some(label);
        self.message = None;
        cx.notify();
        let driver = self.session.driver.clone();
        let task = runtime::spawn(async move { f(driver).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.busy = None;
                match r {
                    Ok((msg, results, schema)) => {
                        this.message = Some(Ok(msg));
                        if !results.is_empty() {
                            this.results = results;
                        }
                        if schema.is_some() {
                            this.schema = schema;
                        }
                    }
                    Err(e) => this.message = Some(Err(format!("{e:#}"))),
                }
                rexa_core::emit_studio(rexa_core::StudioEvent::SchemaChanged, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open(&self, view: &str, cx: &mut App) {
        let schema = self.schema.clone().unwrap_or_else(|| crate::data_tools::default_schema(&self.session));
        let params = match view {
            "seed-data" => json!({"schema": schema, "table": "lab_orders"}),
            "pivot" => json!({"id": "pivot-lab", "sql": format!("SELECT status, product_id, quantity, total FROM {}", lab_table(&self.session, &schema, "lab_orders"))}),
            "plan-compare" => json!({"id": "plan-compare-lab", "query": format!("SELECT * FROM {} WHERE customer_id = 7", lab_table(&self.session, &schema, "lab_orders"))}),
            "migrations" => json!({"schema": schema}),
            _ => json!({}),
        };
        rexa_core::open_tab(TabSpec::View { view: view.into(), params }, cx);
    }
}

fn lab_table(session: &Session, schema: &str, table: &str) -> String {
    let d = session.driver.dialect();
    if d == rexa_drivers::Dialect::Sqlite {
        d.quote_ident(table)
    } else {
        d.table_ref(schema, table)
    }
}

impl Render for FeatureLab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page(
            "feature-lab",
            "Feature Lab",
            "Developer tool: build a sandbox with fake data, run the end-to-end checks against this connection, and open each data tool to try it by hand.",
            cx,
        );
        let supported = lab::supported(self.session.driver.kind());
        let busy = self.busy.is_some();
        inner = inner.child(
            lab_ui::card(cx)
                .child(lab_ui::section_title(format!("Connection: {} ({})", self.session.connection.name, self.session.driver.kind().as_str()), cx))
                .child(lab_ui::note("The sandbox is lab_customers, lab_products, lab_orders (+ lab_customers_copy) — in schema rexa_lab on PostgreSQL, the current database on MySQL, main on SQLite. Nothing else is modified. Use a dev database.", cx))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(Button::new("lab-seed").outline().size(ButtonSize::Sm).icon(IconName::Database).label(if self.busy == Some("seed") { "Creating…" } else { "Create sandbox + fake data" }).disabled(busy || !supported).on_click(cx.listener(|this, _, _, cx| {
                            this.run("seed", cx, |d| async move {
                                let s = lab::seed_sandbox(&d).await?;
                                Ok((format!("Sandbox ready in “{s}”: 200 customers, 30 products, 500 orders."), vec![], Some(s)))
                            })
                        })))
                        .child(Button::new("lab-run").size(ButtonSize::Sm).icon(IconName::Play).label(if self.busy == Some("run") { "Running checks…" } else { "Run all checks" }).disabled(busy || !supported).on_click(cx.listener(|this, _, _, cx| {
                            this.run("run", cx, |d| async move {
                                let dir = lab::scratch_dir();
                                let results = lab::run_all(&d, &dir).await;
                                let _ = std::fs::remove_dir_all(&dir);
                                let failed = results.iter().filter(|r| r.status == Status::Fail).count();
                                let schema = lab::sandbox_schema(&d).await.ok();
                                Ok((if failed == 0 { "All checks passed.".into() } else { format!("{failed} check(s) failed.") }, results, schema))
                            })
                        })))
                        .child(Button::new("lab-reset").ghost().size(ButtonSize::Sm).icon(IconName::Trash).label("Drop sandbox").disabled(busy || !supported).on_click(cx.listener(|this, _, _, cx| {
                            this.run("reset", cx, |d| async move {
                                lab::reset_sandbox(&d).await?;
                                Ok(("Sandbox dropped.".into(), vec![], None))
                            })
                        }))),
                )
                .when(!supported, |d| d.child(lab_ui::note("The sandbox needs a PostgreSQL, MySQL or SQLite connection. The feature buttons below still work.", cx)))
                .children(self.message.clone().map(|m| match m {
                    Ok(s) => div().tw_text_xs().text_color(rexa_ui::ink("emerald-500")).child(s),
                    Err(e) => lab_ui::error_box(e, cx),
                })),
        );
        if !self.results.is_empty() {
            let mut list = lab_ui::card(cx).child(lab_ui::section_title("Check results", cx));
            for r in &self.results {
                let (icon, color) = match r.status {
                    Status::Pass => ("PASS", tw("emerald-500")),
                    Status::Fail => ("FAIL", tw("red-500")),
                    Status::Skip => ("SKIP", t.muted_foreground),
                };
                list = list.child(
                    div()
                        .flex()
                        .items_start()
                        .gap_3()
                        .py_1()
                        .border_b_1()
                        .border_color(with_alpha(t.studio_border, 0.5))
                        .child(div().w(px(44.)).flex_shrink_0().tw_text_xs().font_family(MONO).font_weight(FontWeight::BOLD).text_color(color).child(icon))
                        .child(div().w(px(150.)).flex_shrink_0().tw_text_xs().font_weight(FontWeight::MEDIUM).child(r.feature))
                        .child(div().flex_1().tw_text_xs().text_color(if r.status == Status::Fail { tw("red-500") } else { t.muted_foreground }).child(r.detail.clone()))
                        .child(div().w(px(70.)).flex_shrink_0().tw_text_xs().font_family(MONO).text_right().text_color(t.muted_foreground).child(format!("{} ms", r.ms))),
                );
            }
            inner = inner.child(list);
        }
        let mut grid = div().flex().flex_wrap().gap_3();
        for (i, (title, hint, view)) in FEATURES.iter().enumerate() {
            let view = *view;
            grid = grid.child(
                div()
                    .w(px(360.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_3()
                    .border_1()
                    .border_color(t.studio_border)
                    .tw_rounded_lg()
                    .child(div().flex().items_center().child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(*title)).child(div().flex_1()).child(
                        Button::new(SharedString::from(format!("lab-open-{i}"))).outline().size(ButtonSize::Xs).label("Open").on_click(cx.listener(move |this, _, _, cx| this.open(view, cx))),
                    ))
                    .child(div().tw_text_xs().text_color(t.muted_foreground).child(*hint)),
            );
        }
        inner = inner.child(lab_ui::section_title("Try each feature", cx)).child(grid).child(lab_ui::note(
            "Also try: a SQL tab with `SELECT * FROM lab_customers WHERE id <= :max_id` (parameter bar), results → Export as Excel/Parquet, and Explain → Bars.",
            cx,
        ));
        outer.child(inner)
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-feature-lab", |spec, session, _window, cx| {
        let TabSpec::View { view, .. } = spec else { return None };
        if view != "feature-lab" {
            return None;
        }
        Some(cx.new(|_| FeatureLab::new(session)).into())
    });
}
