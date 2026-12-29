//! Pivot / group-by over a query result (`View { view: "pivot" }`).
//!
//! Pick a row field, an optional column field, a value field and an
//! aggregate. Small results are pivoted in the app; "Compute on server"
//! pushes the GROUP BY into SQL (`SELECT r, c, agg(v) FROM (<query>) … GROUP BY`)
//! so million-row tables never leave the database.

use crate::lab_ui;
use anyhow::{bail, Result};
use gpui::{div, prelude::*, px, App, AppContext, Context, FontWeight, SharedString, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::{Dialect, QueryResult};
use rexa_ui::{with_alpha, ActiveTokens, Button, ButtonSize, IconName, Select, SelectOption, Switch, TextArea, Tw, MONO};
use gpui_component::input::TextareaState;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Agg {
    Count,
    CountDistinct,
    Sum,
    Avg,
    Min,
    Max,
}

impl Agg {
    pub const ALL: [Agg; 6] = [Agg::Count, Agg::CountDistinct, Agg::Sum, Agg::Avg, Agg::Min, Agg::Max];
    pub fn id(self) -> &'static str {
        match self {
            Agg::Count => "count",
            Agg::CountDistinct => "count_distinct",
            Agg::Sum => "sum",
            Agg::Avg => "avg",
            Agg::Min => "min",
            Agg::Max => "max",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Agg::Count => "Count",
            Agg::CountDistinct => "Count distinct",
            Agg::Sum => "Sum",
            Agg::Avg => "Average",
            Agg::Min => "Min",
            Agg::Max => "Max",
        }
    }
    pub fn from_id(s: &str) -> Agg {
        Agg::ALL.into_iter().find(|a| a.id() == s).unwrap_or(Agg::Count)
    }
    fn needs_value(self) -> bool {
        self != Agg::Count
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PivotSpec {
    pub row: String,
    pub column: Option<String>,
    pub value: Option<String>,
    pub agg: Agg,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PivotTable {
    pub row_field: String,
    pub col_values: Vec<String>,
    /// (row label, one cell per column value, row total)
    pub rows: Vec<(String, Vec<Option<f64>>, Option<f64>)>,
    pub col_totals: Vec<Option<f64>>,
    pub grand_total: Option<f64>,
}

#[derive(Default, Clone)]
struct Acc {
    count: usize,
    sum: f64,
    nums: usize,
    min: Option<f64>,
    max: Option<f64>,
    distinct: std::collections::HashSet<String>,
}

impl Acc {
    fn push(&mut self, v: Option<&str>) {
        let Some(v) = v else { return };
        self.count += 1;
        self.distinct.insert(v.to_string());
        if let Ok(f) = v.trim().parse::<f64>() {
            self.nums += 1;
            self.sum += f;
            self.min = Some(self.min.map_or(f, |m| m.min(f)));
            self.max = Some(self.max.map_or(f, |m| m.max(f)));
        }
    }
    fn result(&self, agg: Agg) -> Option<f64> {
        match agg {
            Agg::Count => Some(self.count as f64),
            Agg::CountDistinct => Some(self.distinct.len() as f64),
            Agg::Sum => (self.nums > 0).then_some(self.sum),
            Agg::Avg => (self.nums > 0).then(|| self.sum / self.nums as f64),
            Agg::Min => self.min,
            Agg::Max => self.max,
        }
    }
}

const NULL_LABEL: &str = "(null)";

/// Pivot text rows in memory. `Count` counts rows (value field optional).
pub fn pivot(columns: &[String], rows: &[Vec<Option<String>>], spec: &PivotSpec) -> Result<PivotTable> {
    let idx = |name: &str| columns.iter().position(|c| c == name).ok_or_else(|| anyhow::anyhow!("Unknown field {name}"));
    let ri = idx(&spec.row)?;
    let ci = spec.column.as_deref().map(idx).transpose()?;
    let vi = spec.value.as_deref().map(idx).transpose()?;
    if spec.agg.needs_value() && vi.is_none() {
        bail!("{} needs a value field.", spec.agg.label());
    }
    let label = |row: &Vec<Option<String>>, i: usize| row.get(i).cloned().flatten().unwrap_or_else(|| NULL_LABEL.into());
    let mut cells: BTreeMap<(String, String), Acc> = BTreeMap::new();
    let mut row_acc: BTreeMap<String, Acc> = BTreeMap::new();
    let mut col_acc: BTreeMap<String, Acc> = BTreeMap::new();
    let mut all = Acc::default();
    for row in rows {
        let r = label(row, ri);
        let c = ci.map(|i| label(row, i)).unwrap_or_default();
        let v: Option<&str> = match vi {
            Some(i) => row.get(i).and_then(|x| x.as_deref()),
            None => Some("1"), // Count rows
        };
        cells.entry((r.clone(), c.clone())).or_default().push(v);
        row_acc.entry(r).or_default().push(v);
        col_acc.entry(c).or_default().push(v);
        all.push(v);
    }
    let col_values: Vec<String> = col_acc.keys().cloned().collect();
    let sorted_rows = sort_labels(row_acc.keys().cloned().collect());
    let col_values = sort_labels(col_values);
    let out_rows = sorted_rows
        .iter()
        .map(|r| {
            let vals = col_values.iter().map(|c| cells.get(&(r.clone(), c.clone())).and_then(|a| a.result(spec.agg))).collect();
            (r.clone(), vals, row_acc.get(r).and_then(|a| a.result(spec.agg)))
        })
        .collect();
    Ok(PivotTable {
        row_field: spec.row.clone(),
        col_totals: col_values.iter().map(|c| col_acc.get(c).and_then(|a| a.result(spec.agg))).collect(),
        col_values,
        rows: out_rows,
        grand_total: all.result(spec.agg),
    })
}

/// Numeric labels sort numerically, others alphabetically; NULL last.
fn sort_labels(mut v: Vec<String>) -> Vec<String> {
    v.sort_by(|a, b| {
        let na = a == NULL_LABEL;
        let nb = b == NULL_LABEL;
        na.cmp(&nb).then_with(|| match (a.parse::<f64>(), b.parse::<f64>()) {
            (Ok(x), Ok(y)) => x.total_cmp(&y),
            _ => a.cmp(b),
        })
    });
    v
}

/// The same pivot as one GROUP BY on the server. The result has columns
/// `r`, `c`, `v` and can be fed back to [`pivot`] with `Agg::Sum`.
pub fn pivot_sql(base: &str, spec: &PivotSpec, dialect: Dialect) -> String {
    let q = |c: &str| dialect.quote_ident(c);
    let base = base.trim().trim_end_matches(';');
    let value = spec.value.as_deref().map(q);
    let num = |v: &str| match dialect {
        Dialect::MySql => format!("CAST({v} AS DECIMAL(38,6))"),
        Dialect::Sqlite => v.to_string(),
        _ => format!("CAST({v} AS NUMERIC)"),
    };
    let agg = match (spec.agg, &value) {
        (Agg::Count, None) => "COUNT(*)".to_string(),
        (Agg::Count, Some(v)) => format!("COUNT({v})"),
        (Agg::CountDistinct, Some(v)) => format!("COUNT(DISTINCT {v})"),
        (Agg::Sum, Some(v)) => format!("SUM({})", num(v)),
        (Agg::Avg, Some(v)) => format!("AVG({})", num(v)),
        (Agg::Min, Some(v)) => format!("MIN({})", num(v)),
        (Agg::Max, Some(v)) => format!("MAX({})", num(v)),
        (_, None) => "COUNT(*)".to_string(),
    };
    let col = spec.column.as_deref().map(q).unwrap_or_else(|| "''".into());
    format!("SELECT {} AS r, {col} AS c, {agg} AS v\nFROM ({base}) AS src\nGROUP BY 1, 2\nORDER BY 1, 2", q(&spec.row))
}

pub fn fmt_num(v: f64) -> String {
    if v.fract() == 0. && v.abs() < 1e15 {
        let s = format!("{}", v as i64);
        // thousands separators
        let (neg, digits) = s.strip_prefix('-').map_or((false, s.as_str()), |d| (true, d));
        let mut out = String::new();
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        if neg {
            format!("-{out}")
        } else {
            out
        }
    } else {
        format!("{v:.2}")
    }
}

/// Starting fields for a fresh result: group by a column whose values repeat
/// (a status or category, not an id), and sum the first numeric measure.
pub fn default_fields(columns: &[String], rows: &[Vec<Option<String>>]) -> (Option<String>, Option<String>, Agg) {
    let n = rows.len();
    let stats: Vec<(usize, bool)> = (0..columns.len())
        .map(|i| {
            let mut seen = std::collections::HashSet::new();
            let mut numeric = true;
            let mut any = false;
            for r in rows {
                if let Some(Some(v)) = r.get(i) {
                    any = true;
                    numeric &= v.trim().parse::<f64>().is_ok();
                    seen.insert(v.as_str());
                }
            }
            (seen.len(), any && numeric)
        })
        .collect();
    let id_like = |c: &str| {
        let l = c.to_lowercase();
        l == "id" || l == "uuid" || l.ends_with("_id") || c.ends_with("Id")
    };
    let limit = (n / 2).clamp(2, 50);
    let row = (0..columns.len())
        .filter(|&i| !stats[i].1 && stats[i].0 >= 2 && stats[i].0 <= limit && !id_like(&columns[i]))
        .min_by_key(|&i| stats[i].0)
        .or_else(|| (0..columns.len()).filter(|&i| stats[i].0 >= 2 && stats[i].0 < n).min_by_key(|&i| stats[i].0))
        .or((!columns.is_empty()).then_some(0))
        .map(|i| columns[i].clone());
    let value = (0..columns.len())
        .find(|&i| stats[i].1 && !id_like(&columns[i]) && Some(&columns[i]) != row.as_ref())
        .map(|i| columns[i].clone());
    let agg = if value.is_some() { Agg::Sum } else { Agg::Count };
    (row, value, agg)
}

// ── view ────────────────────────────────────────────────────────────────────

pub struct PivotView {
    session: Arc<Session>,
    sql: gpui::Entity<TextareaState>,
    source: Option<std::result::Result<QueryResult, String>>,
    row: Option<String>,
    column: Option<String>,
    value: Option<String>,
    agg: Agg,
    server: bool,
    table: Option<std::result::Result<PivotTable, String>>,
    loading: bool,
}

const CLIENT_LIMIT: usize = 50_000;

impl PivotView {
    pub fn new(session: Arc<Session>, params: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sql = params.get("sql").and_then(Value::as_str).unwrap_or("").to_string();
        let st = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 10).placeholder("SELECT … (the data to pivot)").default_value(sql.clone()));
        let mut this = PivotView { session, sql: st, source: None, row: None, column: None, value: None, agg: Agg::Count, server: false, table: None, loading: false };
        if !sql.trim().is_empty() {
            this.load(cx);
        }
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let sql = self.sql.read(cx).value().to_string();
        if sql.trim().is_empty() {
            return;
        }
        self.loading = true;
        cx.notify();
        let driver = self.session.driver.clone();
        let conn = self.session.connection.id;
        let task = runtime::spawn(async move {
            let mut r = driver.execute(&sql, CLIENT_LIMIT).await?;
            r.apply_mask(&rexa_store::masking::load(conn), None);
            Ok(r)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match r {
                    Ok(r) => {
                        // Sensible defaults: first text-ish column as rows, a numeric one as value.
                        if this.row.as_ref().is_none_or(|c| !r.columns.contains(c)) {
                            let (row, value, agg) = default_fields(&r.columns, &r.text_rows());
                            this.row = row;
                            this.column = None;
                            this.value = value;
                            this.agg = agg;
                        }
                        this.source = Some(Ok(r));
                        this.compute(cx);
                    }
                    Err(e) => {
                        this.source = Some(Err(format!("{e:#}")));
                        this.table = None;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn spec(&self) -> Option<PivotSpec> {
        Some(PivotSpec { row: self.row.clone()?, column: self.column.clone(), value: self.value.clone(), agg: self.agg })
    }

    fn compute(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = self.spec() else { return };
        if self.server {
            let sql = pivot_sql(&self.sql.read(cx).value(), &spec, self.session.driver.dialect());
            let driver = self.session.driver.clone();
            self.loading = true;
            let task = runtime::spawn(async move { driver.execute(&sql, 100_000).await });
            cx.spawn(async move |this, cx| {
                let r = task.await;
                this.update(cx, |this, cx| {
                    this.loading = false;
                    this.table = Some(match r {
                        Ok(r) => {
                            let s = PivotSpec { row: "r".into(), column: Some("c".into()), value: Some("v".into()), agg: Agg::Sum };
                            pivot(&r.columns, &r.text_rows(), &s).map(|mut t| {
                                t.row_field = spec.row.clone();
                                if spec.column.is_none() {
                                    t.col_values = vec![String::new()];
                                }
                                t
                            }).map_err(|e| format!("{e:#}"))
                        }
                        Err(e) => Err(format!("{e:#}")),
                    });
                    cx.notify();
                })
                .ok();
            })
            .detach();
            return;
        }
        if let Some(Ok(r)) = &self.source {
            self.table = Some(pivot(&r.columns, &r.text_rows(), &spec).map_err(|e| format!("{e:#}")));
        }
        cx.notify();
    }

    fn render_table(&self, t: &PivotTable, cx: &App) -> gpui::AnyElement {
        let tok = cx.tokens().clone();
        let single = t.col_values.len() == 1 && t.col_values[0].is_empty();
        let measure = match (&self.value, self.agg) {
            (Some(v), a) if a.needs_value() => format!("{} of {v}", a.label()),
            (_, a) => a.label().to_string(),
        };
        let headers: Vec<String> = if single { vec![measure] } else { t.col_values.clone() };
        let max = t.rows.iter().flat_map(|r| r.1.iter().flatten()).fold(0f64, |m, v| m.max(v.abs())).max(f64::EPSILON);
        let w = if single { 260. } else { 140. };
        let label_w = 260.;
        let head = |text: String, right: bool| {
            div()
                .px_3()
                .py(px(8.))
                .tw_text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(tok.muted_foreground)
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .when(right, |d| d.text_right())
                .child(text)
        };
        // A number with a quiet bar behind it showing its share of the largest cell.
        let cell = |v: Option<f64>, bar: bool| {
            let base = div().w(px(w)).flex_shrink_0().relative().px_3().py(px(6.)).tw_text_xs().font_family(MONO).text_right();
            match v {
                Some(v) => base
                    .when(bar, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left(px(6.))
                                .top(px(4.))
                                .bottom(px(4.))
                                .w(px(((w - 12.) * (v.abs() / max) as f32).max(2.)))
                                .rounded_sm()
                                .bg(with_alpha(tok.foreground, 0.07)),
                        )
                    })
                    .child(div().relative().child(fmt_num(v))),
                None => base.text_color(with_alpha(tok.muted_foreground, 0.4)).child("—"),
            }
        };
        let mut grid = div().flex().flex_col().min_w_full();
        grid = grid.child(
            div()
                .flex()
                .border_b_1()
                .border_color(tok.border)
                .bg(tok.studio_header_bg)
                .child(head(t.row_field.clone(), false).w(px(label_w)).flex_shrink_0())
                .children(headers.iter().map(|h| head(h.clone(), true).w(px(w)).flex_shrink_0()))
                .when(!single, |d| d.child(head("Total".into(), true).w(px(w)).flex_shrink_0().text_color(tok.foreground))),
        );
        for (i, (label, vals, total)) in t.rows.iter().take(1000).enumerate() {
            grid = grid.child(
                div()
                    .id(("pivot-row", i))
                    .flex()
                    .border_b_1()
                    .border_color(with_alpha(tok.border, 0.6))
                    .hover(|s| s.bg(with_alpha(tok.foreground, 0.03)))
                    .child(
                        div()
                            .w(px(label_w))
                            .flex_shrink_0()
                            .px_3()
                            .py(px(6.))
                            .tw_text_xs()
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .when(label == NULL_LABEL, |d| d.text_color(tok.muted_foreground).italic())
                            .child(label.clone()),
                    )
                    .children(vals.iter().map(|v| cell(*v, true)))
                    .when(!single, |d| d.child(cell(*total, false).font_weight(FontWeight::SEMIBOLD))),
            );
        }
        grid = grid.child(
            div()
                .flex()
                .bg(tok.studio_header_bg)
                .child(div().w(px(label_w)).flex_shrink_0().px_3().py(px(7.)).tw_text_xs().font_weight(FontWeight::SEMIBOLD).child("Total"))
                .children(t.col_totals.iter().map(|v| cell(*v, false).font_weight(FontWeight::SEMIBOLD)))
                .when(!single, |d| d.child(cell(t.grand_total, false).font_weight(FontWeight::BOLD))),
        );
        div()
            .id("pivot-grid")
            .overflow_x_scroll()
            .border_1()
            .border_color(tok.border)
            .tw_rounded_lg()
            .overflow_hidden()
            .child(grid)
            .into_any_element()
    }
}

impl Render for PivotView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tok = cx.tokens().clone();
        let (outer, mut inner) = lab_ui::page(
            "pivot",
            "Pivot",
            "Summarize a query: group its rows by one column, optionally split them into columns by another, and calculate a value for each cell.",
            cx,
        );
        let weak = cx.entity().downgrade();

        // Source query: compact SQL with the run button beside it.
        let source_rows = match &self.source {
            Some(Ok(r)) => Some((r.rows.len(), r.truncated)),
            _ => None,
        };
        inner = inner.child(
            div()
                .flex()
                .flex_col()
                .border_1()
                .border_color(tok.border)
                .tw_rounded_lg()
                .overflow_hidden()
                .child(div().p_1().font_family(MONO).child(TextArea::new(&self.sql)))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(tok.border)
                        .bg(tok.studio_header_bg)
                        .child(lab_ui::note(
                            match source_rows {
                                Some((n, true)) => format!("Read the first {} rows (the limit when pivoting in the app)", fmt_num(n as f64)),
                                Some((n, false)) => format!("{} source rows", fmt_num(n as f64)),
                                None => "The query whose rows you want to summarize".into(),
                            },
                            cx,
                        ))
                        .child(
                            Button::new("pivot-run")
                                .outline()
                                .size(ButtonSize::Sm)
                                .icon(IconName::Play)
                                .label(if self.loading { "Running…" } else { "Run" })
                                .disabled(self.loading)
                                .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                        ),
                ),
        );

        if let Some(Ok(r)) = &self.source {
            let none = SelectOption::new("__none__", "None");
            let opts = |with_none: bool| {
                let mut o: Vec<SelectOption> = if with_none { vec![none.clone()] } else { vec![] };
                o.extend(r.columns.iter().map(|c| SelectOption::new(c.clone(), c.clone())));
                o
            };
            let set = |f: fn(&mut PivotView, Option<String>)| {
                let w = weak.clone();
                move |v: SharedString, _: &mut Window, cx: &mut App| {
                    w.update(cx, |s, cx| {
                        f(s, (v.as_ref() != "__none__").then(|| v.to_string()));
                        s.compute(cx);
                    })
                    .ok();
                }
            };
            let w_agg = weak.clone();
            let w_srv = weak.clone();
            let field = |l: &'static str, el: gpui::AnyElement| div().flex().flex_col().gap(px(6.)).w(px(190.)).child(lab_ui::label(l, cx)).child(el);
            let needs_value = self.agg.needs_value();
            inner = inner.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap_3()
                            .child(field("Group rows by", Select::new("pivot-row").small().w_full().options(opts(false)).value(self.row.clone()).on_change(set(|s, v| s.row = v)).into_any_element()))
                            .child(field(
                                "Split into columns by",
                                Select::new("pivot-col").small().w_full().options(opts(true)).value(Some(self.column.clone().unwrap_or("__none__".into()))).on_change(set(|s, v| s.column = v)).into_any_element(),
                            ))
                            .child(field(
                                "Show",
                                Select::new("pivot-agg")
                                    .small()
                                    .w_full()
                                    .options(Agg::ALL.iter().map(|a| SelectOption::new(a.id(), if *a == Agg::Count { "Count of rows" } else { a.label() })))
                                    .value(Some(self.agg.id()))
                                    .on_change(move |v, _, cx| {
                                        w_agg.update(cx, |s, cx| {
                                            s.agg = Agg::from_id(&v);
                                            // Sum / Average / … need a column: start from the first numeric one.
                                            if s.agg.needs_value() && s.value.is_none() {
                                                if let Some(Ok(r)) = &s.source {
                                                    s.value = default_fields(&r.columns, &r.text_rows()).1;
                                                }
                                            }
                                            s.compute(cx);
                                        })
                                        .ok();
                                    })
                                    .into_any_element(),
                            ))
                            .when(needs_value, |d| {
                                d.child(field(
                                    "Of",
                                    Select::new("pivot-val")
                                        .small()
                                        .w_full()
                                        .placeholder("Pick a column")
                                        .options(opts(false))
                                        .value(self.value.clone())
                                        .on_change(set(|s, v| s.value = v))
                                        .into_any_element(),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .h(px(32.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(Switch::new("pivot-server").checked(self.server).on_change(move |v, _, cx| {
                                        w_srv.update(cx, |s, cx| {
                                            s.server = v;
                                            s.compute(cx);
                                        })
                                        .ok();
                                    }))
                                    .child(lab_ui::label("Compute in database", cx)),
                            )
                            .child(Button::new("pivot-sql").outline().size(ButtonSize::Sm).icon(IconName::SquareTerminal).label("Open as SQL").on_click(cx.listener(|this, _, _, cx| {
                                if let Some(spec) = this.spec() {
                                    let sql = pivot_sql(&this.sql.read(cx).value(), &spec, this.session.driver.dialect());
                                    rexa_core::open_tab(TabSpec::Query { id: String::new(), title: "Pivot SQL".into(), sql }, cx);
                                }
                            }))),
                    ),
            );
            if r.truncated && !self.server {
                inner = inner.child(lab_ui::note(format!("Only the first {} rows were summarized. Turn on \"Compute in database\" for exact totals.", fmt_num(CLIENT_LIMIT as f64)), cx));
            }
            // Grouping by a unique column gives one row per group: say why.
            if let (Some(Ok(t)), Some(row)) = (&self.table, &self.row) {
                if t.rows.len() > 1 && t.rows.len() == r.rows.len() && !self.server {
                    inner = inner.child(lab_ui::note(
                        format!("Every value of {row} is different, so each group holds a single row. Group by a column whose values repeat, such as a status, type or date."),
                        cx,
                    ));
                }
            }
        }
        let body: Option<gpui::AnyElement> = match (&self.source, &self.table) {
            (Some(Err(e)), _) => Some(lab_ui::error_box(e.clone(), cx).into_any_element()),
            (_, Some(Err(e))) => Some(lab_ui::error_box(e.clone(), cx).into_any_element()),
            (_, Some(Ok(t))) => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(self.render_table(t, cx))
                    .child(lab_ui::note(
                        format!("{} groups{}", fmt_num(t.rows.len() as f64), if t.rows.len() > 1000 { " (first 1,000 shown)" } else { "" }),
                        cx,
                    ))
                    .into_any_element(),
            ),
            _ => None,
        };
        outer.child(inner.children(body))
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-pivot", |spec, session, window, cx| {
        let TabSpec::View { view, params } = spec else { return None };
        if view != "pivot" {
            return None;
        }
        let params = params.clone();
        Some(cx.new(|cx| PivotView::new(session, &params, window, cx)).into())
    });
}

/// Count rows per value of one column (handy for tests / quick checks).
pub fn group_counts(columns: &[String], rows: &[Vec<Option<String>>], field: &str) -> Result<HashMap<String, f64>> {
    let t = pivot(columns, rows, &PivotSpec { row: field.into(), column: None, value: None, agg: Agg::Count })?;
    Ok(t.rows.into_iter().filter_map(|(l, _, total)| total.map(|v| (l, v))).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> (Vec<String>, Vec<Vec<Option<String>>>) {
        let s = |v: &str| Some(v.to_string());
        (
            vec!["status".into(), "region".into(), "amount".into()],
            vec![
                vec![s("paid"), s("EU"), s("10")],
                vec![s("paid"), s("US"), s("5.5")],
                vec![s("open"), s("EU"), s("2")],
                vec![s("paid"), s("EU"), None],
                vec![None, s("US"), s("1")],
            ],
        )
    }

    #[test]
    fn pivots_and_totals() {
        let (c, r) = data();
        let t = pivot(&c, &r, &PivotSpec { row: "status".into(), column: Some("region".into()), value: Some("amount".into()), agg: Agg::Sum }).unwrap();
        assert_eq!(t.col_values, vec!["EU", "US"]);
        assert_eq!(t.rows[0], ("open".to_string(), vec![Some(2.0), None], Some(2.0)));
        assert_eq!(t.rows[1], ("paid".to_string(), vec![Some(10.0), Some(5.5)], Some(15.5)));
        assert_eq!(t.rows[2].0, NULL_LABEL);
        assert_eq!(t.col_totals, vec![Some(12.0), Some(6.5)]);
        assert_eq!(t.grand_total, Some(18.5));
        let counts = group_counts(&c, &r, "status").unwrap();
        assert_eq!(counts["paid"], 3.0);
        let avg = pivot(&c, &r, &PivotSpec { row: "region".into(), column: None, value: Some("amount".into()), agg: Agg::Avg }).unwrap();
        assert_eq!(avg.rows[0].2, Some(6.0)); // EU: (10 + 2) / 2 — NULL ignored
        assert!(pivot(&c, &r, &PivotSpec { row: "status".into(), column: None, value: None, agg: Agg::Sum }).is_err());
    }

    #[test]
    fn defaults_skip_ids() {
        let cols: Vec<String> = ["id", "status", "amount"].iter().map(|s| s.to_string()).collect();
        let rows: Vec<Vec<Option<String>>> = (0..10)
            .map(|i| vec![Some(format!("{i}")), Some(if i % 2 == 0 { "open" } else { "closed" }.into()), Some(format!("{}", i * 3))])
            .collect();
        let (row, value, agg) = default_fields(&cols, &rows);
        assert_eq!(row.as_deref(), Some("status"));
        assert_eq!(value.as_deref(), Some("amount"));
        assert_eq!(agg, Agg::Sum);
    }

    #[test]
    fn server_sql() {
        let spec = PivotSpec { row: "status".into(), column: Some("region".into()), value: Some("amount".into()), agg: Agg::Sum };
        assert_eq!(
            pivot_sql("SELECT * FROM orders;", &spec, Dialect::Postgres),
            "SELECT \"status\" AS r, \"region\" AS c, SUM(CAST(\"amount\" AS NUMERIC)) AS v\nFROM (SELECT * FROM orders) AS src\nGROUP BY 1, 2\nORDER BY 1, 2"
        );
        assert_eq!(fmt_num(1234567.0), "1,234,567");
        assert_eq!(fmt_num(-1000.0), "-1,000");
        assert_eq!(fmt_num(2.5), "2.50");
    }
}
