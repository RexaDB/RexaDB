//! Visual EXPLAIN: flattens a Postgres JSON plan into rows with *self* time
//! (a node's time minus its children's, times loops), draws them as
//! proportional bars — the slowest operators are the longest, reddest bars —
//! and compares two plans (before/after an index, query A vs. query B).
//!
//! Without ANALYZE timings the bars use self *cost* instead.

use gpui::{div, prelude::*, px, relative, AnyElement, App, FontWeight, SharedString};
use rexa_ui::{tw, with_alpha, ActiveTokens, Tw, MONO};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct PlanRow {
    pub depth: usize,
    pub node_type: String,
    /// `on users` / `using users_pkey`.
    pub detail: String,
    /// Inclusive time (ms) × loops, or inclusive total cost without ANALYZE.
    pub total: f64,
    /// Time/cost spent in this node alone.
    pub self_value: f64,
    pub actual_rows: Option<f64>,
    pub plan_rows: f64,
}

impl PlanRow {
    /// actual / estimated rows, when off by 10× or more.
    pub fn misestimate(&self) -> Option<f64> {
        let actual = self.actual_rows?;
        let est = self.plan_rows.max(1.);
        let ratio = actual.max(1.) / est;
        (!(0.1..=10.).contains(&ratio)).then_some(ratio)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanSummary {
    /// True when the plan has ANALYZE timings (values are ms, else cost units).
    pub timed: bool,
    pub planning_ms: Option<f64>,
    pub execution_ms: Option<f64>,
    pub total_cost: f64,
    pub nodes: usize,
    pub seq_scans: usize,
    pub misestimates: usize,
    /// The node with the largest self value.
    pub hottest: Option<(String, f64)>,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}

fn root(plan: &Value) -> Option<&Value> {
    let p = match plan {
        Value::Array(a) => a.first()?,
        other => other,
    };
    p.get("Plan").or_else(|| p.get("Query Plan"))
}

fn top(plan: &Value) -> &Value {
    match plan {
        Value::Array(a) => a.first().unwrap_or(plan),
        other => other,
    }
}

fn inclusive(node: &Value, timed: bool) -> f64 {
    if timed {
        num(node, "Actual Total Time").unwrap_or(0.) * num(node, "Actual Loops").unwrap_or(1.).max(1.)
    } else {
        num(node, "Total Cost").unwrap_or(0.)
    }
}

fn walk(node: &Value, depth: usize, timed: bool, out: &mut Vec<PlanRow>) {
    let children: &[Value] = node.get("Plans").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]);
    let total = inclusive(node, timed);
    // InitPlan/SubPlan children can overlap the parent; never go negative.
    let child_sum: f64 = children.iter().map(|c| inclusive(c, timed)).sum();
    let mut detail = Vec::new();
    if let Some(r) = node.get("Relation Name").and_then(Value::as_str) {
        detail.push(format!("on {r}"));
    }
    if let Some(i) = node.get("Index Name").and_then(Value::as_str) {
        detail.push(format!("using {i}"));
    }
    if let Some(j) = node.get("Join Type").and_then(Value::as_str) {
        detail.push(format!("{j} join"));
    }
    out.push(PlanRow {
        depth,
        node_type: node.get("Node Type").and_then(Value::as_str).unwrap_or("?").to_string(),
        detail: detail.join(" "),
        total,
        self_value: (total - child_sum).max(0.),
        actual_rows: num(node, "Actual Rows").map(|r| r * num(node, "Actual Loops").unwrap_or(1.).max(1.)),
        plan_rows: num(node, "Plan Rows").unwrap_or(0.),
    });
    for c in children {
        walk(c, depth + 1, timed, out);
    }
}

/// Pre-order rows of the plan tree.
pub fn flatten(plan: &Value) -> Vec<PlanRow> {
    let Some(r) = root(plan) else { return Vec::new() };
    let timed = num(r, "Actual Total Time").is_some();
    let mut out = Vec::new();
    walk(r, 0, timed, &mut out);
    out
}

pub fn summarize(plan: &Value) -> PlanSummary {
    let Some(r) = root(plan) else { return PlanSummary::default() };
    let rows = flatten(plan);
    let hottest = rows.iter().max_by(|a, b| a.self_value.total_cmp(&b.self_value)).map(|h| (format!("{} {}", h.node_type, h.detail).trim().to_string(), h.self_value));
    PlanSummary {
        timed: num(r, "Actual Total Time").is_some(),
        planning_ms: num(top(plan), "Planning Time"),
        execution_ms: num(top(plan), "Execution Time"),
        total_cost: num(r, "Total Cost").unwrap_or(0.),
        nodes: rows.len(),
        seq_scans: rows.iter().filter(|r| r.node_type == "Seq Scan").count(),
        misestimates: rows.iter().filter(|r| r.misestimate().is_some()).count(),
        hottest,
    }
}

/// `(label, a, b)` metric pairs for a side-by-side comparison.
pub fn compare(a: &PlanSummary, b: &PlanSummary) -> Vec<(&'static str, Option<f64>, Option<f64>)> {
    vec![
        ("Execution (ms)", a.execution_ms, b.execution_ms),
        ("Planning (ms)", a.planning_ms, b.planning_ms),
        ("Total cost", Some(a.total_cost), Some(b.total_cost)),
        ("Plan nodes", Some(a.nodes as f64), Some(b.nodes as f64)),
        ("Seq scans", Some(a.seq_scans as f64), Some(b.seq_scans as f64)),
        ("Row misestimates (10×)", Some(a.misestimates as f64), Some(b.misestimates as f64)),
    ]
}

/// Relative change `b` vs `a` in percent.
pub fn delta_pct(a: f64, b: f64) -> Option<f64> {
    (a.abs() > f64::EPSILON).then(|| (b - a) / a * 100.)
}

pub fn fmt_value(v: f64) -> String {
    if v >= 100. || v.fract() == 0. {
        format!("{v:.0}")
    } else {
        format!("{v:.2}")
    }
}

/// The bar chart: one row per node, indented by depth, bar width = share of
/// the largest self value, colour by share of the total.
pub fn plan_bars(plan: &Value, cx: &App) -> AnyElement {
    let t = cx.tokens().clone();
    let rows = flatten(plan);
    let summary = summarize(plan);
    let unit = if summary.timed { "ms" } else { "cost" };
    let max = rows.iter().map(|r| r.self_value).fold(0., f64::max).max(f64::EPSILON);
    let sum: f64 = rows.iter().map(|r| r.self_value).sum::<f64>().max(f64::EPSILON);
    let mut col = div().flex().flex_col().gap(px(2.));
    for (i, r) in rows.iter().enumerate() {
        let share = r.self_value / sum;
        let color = if share > 0.3 {
            tw("red-500")
        } else if share > 0.1 {
            tw("amber-500")
        } else {
            t.primary
        };
        let label = div()
            .w(px(280.))
            .flex_shrink_0()
            .pl(px(r.depth as f32 * 12.))
            .flex()
            .items_center()
            .gap_1()
            .overflow_hidden()
            .child(div().tw_text_xs().font_family(MONO).font_weight(FontWeight::MEDIUM).text_color(t.foreground).whitespace_nowrap().child(r.node_type.clone()))
            .child(div().tw_text_xs().text_color(t.muted_foreground).whitespace_nowrap().text_ellipsis().child(r.detail.clone()));
        let bar = div()
            .flex_1()
            .min_w_0()
            .h(px(14.))
            .tw_rounded_sm()
            .bg(with_alpha(t.muted, 0.25))
            .child(div().h_full().tw_rounded_sm().bg(with_alpha(color, 0.75)).w(relative(((r.self_value / max) as f32).max(0.005))));
        let stats = div()
            .w(px(150.))
            .flex_shrink_0()
            .flex()
            .justify_end()
            .gap_2()
            .tw_text_xs()
            .font_family(MONO)
            .text_color(t.muted_foreground)
            .child(format!("{} {unit}", fmt_value(r.self_value)))
            .child(div().w(px(40.)).text_right().text_color(color).child(format!("{:.0}%", share * 100.)));
        let mis = r.misestimate().map(|m| {
            div()
                .tw_text_xs()
                .px_1()
                .tw_rounded_sm()
                .bg(with_alpha(tw("amber-500"), 0.15))
                .text_color(rexa_ui::ink("amber-500"))
                .child(if m > 1. { format!("{:.0}× more rows than estimated", m) } else { format!("{:.0}× fewer rows than estimated", 1. / m) })
        });
        col = col.child(
            div()
                .id(SharedString::from(format!("plan-bar-{i}")))
                .flex()
                .flex_col()
                .gap(px(2.))
                .py(px(3.))
                .child(div().flex().items_center().gap_3().child(label).child(bar).child(stats))
                .children(mis.map(|m| div().pl(px(r.depth as f32 * 12.)).child(m))),
        );
    }
    let hot = summary.hottest.clone().map(|(n, v)| format!("Hottest: {n} — {} {unit}", fmt_value(v)));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_3()
                .tw_text_xs()
                .text_color(t.muted_foreground)
                .children(summary.execution_ms.map(|e| format!("Execution {} ms", fmt_value(e))))
                .children(summary.planning_ms.map(|p| format!("Planning {} ms", fmt_value(p))))
                .child(format!("{} nodes", summary.nodes))
                .when(summary.seq_scans > 0, |d| d.child(format!("{} seq scan(s)", summary.seq_scans)))
                .children(hot),
        )
        .child(col)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn analyzed() -> Value {
        json!([{
            "Plan": {
                "Node Type": "Hash Join", "Join Type": "Inner", "Total Cost": 100.0, "Plan Rows": 10,
                "Actual Total Time": 50.0, "Actual Rows": 1000, "Actual Loops": 1,
                "Plans": [
                    {"Node Type": "Seq Scan", "Relation Name": "orders", "Total Cost": 60.0, "Plan Rows": 1000, "Actual Total Time": 30.0, "Actual Rows": 1000, "Actual Loops": 1},
                    {"Node Type": "Hash", "Total Cost": 20.0, "Plan Rows": 5, "Actual Total Time": 5.0, "Actual Rows": 5, "Actual Loops": 1,
                     "Plans": [{"Node Type": "Index Scan", "Relation Name": "users", "Index Name": "users_pkey", "Total Cost": 18.0, "Plan Rows": 5, "Actual Total Time": 4.0, "Actual Rows": 5, "Actual Loops": 1}]}
                ]
            },
            "Planning Time": 0.5, "Execution Time": 51.0
        }])
    }

    #[test]
    fn flattens_with_self_time() {
        let rows = flatten(&analyzed());
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0].node_type, "Hash Join");
        assert_eq!(rows[0].self_value, 15.0); // 50 - 30 - 5
        assert_eq!(rows[1].detail, "on orders");
        assert_eq!(rows[1].self_value, 30.0);
        assert_eq!(rows[2].self_value, 1.0); // 5 - 4
        assert_eq!(rows[3].depth, 2);
        assert_eq!(rows[3].detail, "on users using users_pkey");
        assert_eq!(rows[0].misestimate(), Some(100.0));
        assert_eq!(rows[1].misestimate(), None);
    }

    #[test]
    fn summarizes_and_compares() {
        let s = summarize(&analyzed());
        assert!(s.timed);
        assert_eq!((s.execution_ms, s.planning_ms, s.nodes, s.seq_scans, s.misestimates), (Some(51.0), Some(0.5), 4, 1, 1));
        assert_eq!(s.hottest.as_ref().unwrap().0, "Seq Scan on orders");
        let mut faster = analyzed();
        faster[0]["Execution Time"] = json!(25.5);
        let c = compare(&s, &summarize(&faster));
        assert_eq!(c[0], ("Execution (ms)", Some(51.0), Some(25.5)));
        assert_eq!(delta_pct(51.0, 25.5), Some(-50.0));
        assert_eq!(delta_pct(0.0, 1.0), None);
    }

    #[test]
    fn cost_only_plans_use_cost() {
        let plan = json!([{"Plan": {"Node Type": "Seq Scan", "Relation Name": "t", "Total Cost": 35.5, "Plan Rows": 2550}}]);
        let s = summarize(&plan);
        assert!(!s.timed);
        assert_eq!(flatten(&plan)[0].self_value, 35.5);
        assert_eq!(flatten(&plan)[0].misestimate(), None);
    }
}
