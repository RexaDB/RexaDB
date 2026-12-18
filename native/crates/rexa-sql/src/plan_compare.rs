//! `View { view: "plan-compare" }`: EXPLAIN two queries (or one query before
//! and after a change, e.g. adding an index) and compare them side by side —
//! headline metrics with deltas, then both plans as proportional bar charts.
//!
//! "Analyze" runs EXPLAIN ANALYZE, which *executes* the query; for anything
//! but SELECT it is wrapped in a transaction that is rolled back.

use crate::plan_viz::{compare, delta_pct, fmt_value, plan_bars, summarize};
use gpui::{div, prelude::*, px, App, AppContext, Context, Entity, FontWeight, SharedString, Window};
use rexa_core::{runtime, Session, TabSpec};
use rexa_drivers::{explain_sql, Kind};
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Switch, TextArea, Tw, MONO};
use gpui_component::input::TextareaState;
use serde_json::Value;
use std::sync::Arc;

pub struct PlanCompare {
    session: Arc<Session>,
    a: Entity<TextareaState>,
    b: Entity<TextareaState>,
    analyze: bool,
    running: bool,
    plans: [Option<Result<Value, String>>; 2],
}

/// The EXPLAIN statement for one side. Non-SELECT statements under ANALYZE
/// run inside BEGIN … ROLLBACK so they leave no changes behind.
pub fn explain_statement(kind: Kind, query: &str, analyze: bool) -> String {
    let q = query.trim().trim_end_matches(';');
    let explain = explain_sql(kind, q, analyze);
    let read = {
        let l = q.trim_start().to_ascii_lowercase();
        l.starts_with("select") || l.starts_with("with") || l.starts_with("values") || l.starts_with("table")
    };
    if analyze && !read && matches!(kind, Kind::Postgres) {
        format!("BEGIN;\n{explain};\nROLLBACK;")
    } else {
        explain
    }
}

/// EXPLAIN one query and parse its JSON plan.
pub async fn explain_json(driver: Arc<dyn rexa_drivers::Driver>, query: String, analyze: bool) -> anyhow::Result<Value> {
    let kind = driver.kind();
    if !kind.is_postgres_catalog() {
        anyhow::bail!("Visual plans need PostgreSQL (EXPLAIN … FORMAT JSON).");
    }
    let stmt = explain_statement(kind, &query, analyze);
    let r = if stmt.starts_with("BEGIN;") {
        let script = driver.execute_script(&stmt, 100).await?;
        if let Some(e) = script.error {
            // Make sure the transaction is closed after a failure.
            driver.execute("ROLLBACK", 1).await.ok();
            anyhow::bail!("{}", e.message);
        }
        script.results.into_iter().nth(1).ok_or_else(|| anyhow::anyhow!("EXPLAIN returned nothing"))?
    } else {
        driver.execute(&stmt, 100).await?
    };
    crate::explain::extract_explain_plan(&r).ok_or_else(|| anyhow::anyhow!("EXPLAIN did not return a JSON plan"))
}

impl PlanCompare {
    pub fn new(session: Arc<Session>, params: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let qa = params.get("queryA").or_else(|| params.get("query")).and_then(Value::as_str).unwrap_or("").to_string();
        let qb = params.get("queryB").and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| qa.clone());
        let a = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 14).placeholder("Query A (e.g. the current version)").default_value(qa));
        let b = cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 14).placeholder("Query B (rewritten query, or run again after adding an index)").default_value(qb));
        PlanCompare { session, a, b, analyze: true, running: false, plans: [None, None] }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        let qa = self.a.read(cx).value().to_string();
        let qb = self.b.read(cx).value().to_string();
        if qa.trim().is_empty() || qb.trim().is_empty() {
            rexa_ui::toast::error("Enter both queries", cx);
            return;
        }
        self.running = true;
        cx.notify();
        let (driver, analyze) = (self.session.driver.clone(), self.analyze);
        let task = runtime::spawn(async move {
            // Sequential so the second run sees a warm cache the same way the first did.
            let a = explain_json(driver.clone(), qa, analyze).await.map_err(|e| format!("{e:#}"));
            let b = explain_json(driver, qb, analyze).await.map_err(|e| format!("{e:#}"));
            Ok((a, b))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.running = false;
                match r {
                    Ok((a, b)) => this.plans = [Some(a), Some(b)],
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

fn side(label: &'static str, plan: &Option<Result<Value, String>>, cx: &App) -> gpui::AnyElement {
    let t = cx.tokens().clone();
    let body = match plan {
        None => div().tw_text_xs().text_color(t.muted_foreground).child("Not run yet").into_any_element(),
        Some(Err(e)) => div().tw_text_xs().font_family(MONO).text_color(t.destructive).child(e.clone()).into_any_element(),
        Some(Ok(p)) => plan_bars(p, cx),
    };
    div()
        .flex()
        .flex_col()
        .gap_2()
        .p_4()
        .border_1()
        .border_color(t.studio_border)
        .tw_rounded_lg()
        .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(label))
        .child(body)
        .into_any_element()
}

impl Render for PlanCompare {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let weak = cx.entity().downgrade();
        let metrics = match (&self.plans[0], &self.plans[1]) {
            (Some(Ok(a)), Some(Ok(b))) => {
                let (sa, sb) = (summarize(a), summarize(b));
                let mut table = div().flex().flex_col().border_1().border_color(t.studio_border).tw_rounded_lg().overflow_hidden();
                let head = |s: &'static str| div().flex_1().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).child(s);
                table = table.child(div().flex().px_3().py_2().bg(t.studio_header_bg).child(head("Metric")).child(head("A")).child(head("B")).child(head("Change")));
                for (label, a, b) in compare(&sa, &sb) {
                    let fmt = |v: Option<f64>| v.map(fmt_value).unwrap_or_else(|| "—".into());
                    let change = match (a, b) {
                        (Some(a), Some(b)) => delta_pct(a, b),
                        _ => None,
                    };
                    let (text, color) = match change {
                        Some(d) if d < -1. => (format!("{d:.0}%"), tw("emerald-500")),
                        Some(d) if d > 1. => (format!("+{d:.0}%"), tw("red-500")),
                        Some(_) => ("same".to_string(), t.muted_foreground),
                        None => ("—".to_string(), t.muted_foreground),
                    };
                    let cell = |s: String| div().flex_1().tw_text_xs().font_family(MONO).child(s);
                    table = table.child(
                        div()
                            .flex()
                            .px_3()
                            .py(px(6.))
                            .border_t_1()
                            .border_color(t.studio_border)
                            .child(div().flex_1().tw_text_xs().child(label))
                            .child(cell(fmt(a)))
                            .child(cell(fmt(b)))
                            .child(div().flex_1().tw_text_xs().font_family(MONO).font_weight(FontWeight::SEMIBOLD).text_color(color).child(text)),
                    );
                }
                let verdict = match (sa.execution_ms, sb.execution_ms) {
                    (Some(a), Some(b)) if b < a * 0.95 => Some((format!("B is {:.1}× faster", a / b.max(0.001)), tw("emerald-500"))),
                    (Some(a), Some(b)) if b > a * 1.05 => Some((format!("B is {:.1}× slower", b / a.max(0.001)), tw("red-500"))),
                    (Some(_), Some(_)) => Some(("About the same speed".to_string(), t.muted_foreground)),
                    _ => None,
                };
                Some(div().flex().flex_col().gap_2().children(verdict.map(|(v, c)| div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).text_color(c).child(v))).child(table))
            }
            _ => None,
        };
        let (w1, w2) = (weak.clone(), weak.clone());
        div().id("plan-compare").size_full().overflow_y_scroll().bg(t.studio_bg).child(
            div()
                .mx_auto()
                .w_full()
                .max_w(px(1200.))
                .p_6()
                .flex()
                .flex_col()
                .gap_4()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(div().tw_text_sm().font_weight(FontWeight::BOLD).child("Compare Query Plans"))
                        .child(div().tw_text_xs().text_color(t.muted_foreground).child(
                            "EXPLAIN two queries — or the same query before and after a change — and see which operators got faster. Bars show each operator's own time.",
                        )),
                )
                .child(
                    div()
                        .flex()
                        .gap_3()
                        .child(div().flex_1().flex().flex_col().gap_1().child(div().tw_text_xs().text_color(t.muted_foreground).child("A")).child(TextArea::new(&self.a)))
                        .child(div().flex_1().flex().flex_col().gap_1().child(div().tw_text_xs().text_color(t.muted_foreground).child("B")).child(TextArea::new(&self.b))),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_4()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(Switch::new("plan-analyze").checked(self.analyze).on_change(move |v, _, cx| {
                                    w1.update(cx, |s, cx| {
                                        s.analyze = v;
                                        cx.notify();
                                    })
                                    .ok();
                                }))
                                .child(div().tw_text_xs().text_color(t.muted_foreground).child("ANALYZE (runs the queries; writes are rolled back)")),
                        )
                        .child(
                            Button::new("plan-compare-run")
                                .size(ButtonSize::Sm)
                                .icon(IconName::Play)
                                .label(if self.running { "Running…" } else { "Compare" })
                                .disabled(self.running)
                                .on_click(move |_, _, cx| {
                                    w2.update(cx, |s, cx| s.run(cx)).ok();
                                }),
                        ),
                )
                .children(metrics)
                .child(div().flex().flex_col().gap_3().child(side("Plan A", &self.plans[0], cx)).child(side("Plan B", &self.plans[1], cx)))
                .child(div().tw_text_xs().text_color(with_alpha(t.muted_foreground, 0.7)).child(SharedString::from("Tip: run A, add an index in the SQL editor, then press Compare again with the same query in both boxes."))),
        )
    }
}

pub fn open(query: String, cx: &mut App) {
    let id = format!("plan-compare-{}", crate::store::uid());
    rexa_core::open_tab(TabSpec::View { view: "plan-compare".into(), params: serde_json::json!({"id": id, "name": "Compare Plans", "query": query}) }, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_writes_in_rollback() {
        assert!(explain_statement(Kind::Postgres, "SELECT 1;", true).starts_with("EXPLAIN (ANALYZE"));
        let w = explain_statement(Kind::Postgres, "UPDATE t SET a = 1", true);
        assert!(w.starts_with("BEGIN;") && w.ends_with("ROLLBACK;"), "{w}");
        assert!(!explain_statement(Kind::Postgres, "UPDATE t SET a = 1", false).contains("BEGIN"));
    }
}
