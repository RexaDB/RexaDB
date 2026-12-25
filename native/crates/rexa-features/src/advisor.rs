//! Port of components/advisor/{advisor-view,advisor-detail-sheet,advisor-shared,
//! advisor-disabled-state}.tsx. The check catalogue and result formatting are in
//! `advisor_checks` (lib/db/advisor).
//!
//! Layout: severity tabs (Errors / Warnings / Info), the toolbar with category
//! pills, the check-title filter popover, Refresh and Export, an optional error
//! banner, the resizable three-column issue table (skeleton rows while the first
//! run is in flight) and the contained, non-modal detail sheet docked on the right.
//! Like the original, the Export button and the sheet's Resolve buttons have no
//! action yet.

use gpui::{div, prelude::*, px, svg, AnyElement, App, AppContext, Context, FontWeight, Hsla, MouseButton, MouseMoveEvent, SharedString, Subscription, Window};
use gpui_component::scroll::ScrollableElement;
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::Kind;
use rexa_ui::widgets::Icon;
use rexa_ui::{tw, with_alpha, ActiveTokens, Align, Button, ButtonSize, Checkbox, IconName, Popover, Spinner, Tw, MONO};
use std::collections::BTreeSet;
use std::sync::Arc;

use crate::advisor_checks::{self, AdvisorResult, Row, Severity, CHECKS};

// ---- advisor-shared.tsx ------------------------------------------------------------------

/// `EntityIcon`
fn entity_icon(check_id: &str) -> IconName {
    match check_id {
        "tables-without-rls" | "tables-without-pk" | "rls-policies-missing" | "table-bloat" | "cache-hit-ratio" | "missing-foreign-key-indexes" | "missing-indexes-on-fk" => IconName::Table2,
        "superuser-roles" => IconName::User,
        "slow-queries" => IconName::Terminal,
        "disabled-triggers" => IconName::Zap,
        "function-search-path-mutable" | "security-definer-public" | "security-definer-authenticated" => IconName::SquareFunction,
        "leaked-password-protection" => IconName::Shield,
        _ => IconName::Database,
    }
}

fn icon_el(name: IconName, size: f32, color: Hsla) -> AnyElement {
    div().flex_shrink_0().child(Icon::new(name).size(px(size)).text_color(color)).into_any_element()
}

/// `CheckIcon` (advisor-view.tsx)
fn check_icon(category: &str) -> IconName {
    match category {
        "security" => IconName::Shield,
        "performance" => IconName::Zap,
        _ => IconName::Database,
    }
}

// ---- data helpers --------------------------------------------------------------------------

struct FlatRow {
    result: usize,
    entity: String,
}

/// A check whose query errored: `formatResult` reports it as not passed with no rows.
fn check_failed(r: &AdvisorResult) -> bool {
    !r.passed && r.rows.is_empty()
}

fn failing(r: &AdvisorResult, severity: Severity, category: &str) -> bool {
    !r.passed && r.check.severity == severity && (category == "all" || r.check.category == category)
}

/// `buildFlatRows`
fn build_flat_rows(results: &[AdvisorResult], severity: Severity, category: &str, filter: &BTreeSet<String>) -> Vec<FlatRow> {
    results
        .iter()
        .enumerate()
        .filter(|(_, r)| failing(r, severity, category) && (filter.is_empty() || filter.contains(r.check.title)))
        .flat_map(|(i, r)| {
            if check_failed(r) {
                // The check's query itself failed (permissions, timeout, …): the original
                // labels this row with the check title, which then reads as a detected
                // issue ("Table `Tables without RLS` …"). Show no entity instead; the row
                // and the sheet show the error text (`result.detail`).
                vec![FlatRow { result: i, entity: "—".to_string() }]
            } else if r.rows.is_empty() {
                vec![FlatRow { result: i, entity: r.check.title.to_string() }]
            } else {
                r.rows.iter().map(|row: &Row| FlatRow { result: i, entity: advisor_checks::entity_label(r.check.id, row) }).collect()
            }
        })
        .collect()
}

/// `countEntities` (also the category pill counts).
fn count(results: &[AdvisorResult], severity: Severity, category: &str) -> usize {
    results.iter().filter(|r| failing(r, severity, category)).map(|r| r.rows.len().max(1)).sum()
}

// ---- advisor-detail-sheet.tsx --------------------------------------------------------------

fn category_badge_color(category: &str) -> Hsla {
    match category {
        "security" => rexa_ui::ink("orange-400"),
        "performance" => rexa_ui::ink("blue-400"),
        _ => rexa_ui::ink("purple-400"),
    }
}

/// `getIssueText`
pub fn issue_text(check_id: &str, entity: &str) -> String {
    match check_id {
        "tables-without-rls" => format!("Table `{entity}` does not have Row Level Security enabled"),
        "tables-without-pk" => format!("Table `{entity}` is missing a primary key constraint"),
        "superuser-roles" => format!("Role `{entity}` has superuser privileges"),
        "rls-policies-missing" => format!("Table `{entity}` has RLS enabled but zero policies — all access is blocked"),
        "slow-queries" => format!("Query `{entity}` has an average execution time exceeding 1 second"),
        "unused-indexes" => format!("Index `{entity}` has never been scanned"),
        "table-bloat" => format!("Table `{entity}` has significant dead tuple bloat"),
        "cache-hit-ratio" => format!("Table `{entity}` has a cache hit ratio below 99%"),
        "missing-indexes-on-fk" => format!("Foreign key `{entity}` is missing an index"),
        "disabled-triggers" => format!("Trigger `{entity}` is currently disabled"),
        "indexes-on-low-cardinality" => format!("Index `{entity}` targets a low-cardinality column"),
        "missing-foreign-key-indexes" => format!("Table `{entity}` has no indexes at all"),
        "duplicate-index" => format!("Table `{entity}` has duplicate indexes — only one is needed"),
        "multiple-permissive-policies" => format!("Table `{entity}` has multiple permissive policies that OR together, slowing queries"),
        "auth-rls-initplan" => format!("Policy `{entity}` calls auth functions directly instead of wrapping in SELECT"),
        "function-search-path-mutable" => format!("Function `{entity}` has a role mutable search_path"),
        "security-definer-public" => format!("Function `{entity}` is a SECURITY DEFINER callable by unauthenticated users"),
        "security-definer-authenticated" => format!("Function `{entity}` is a SECURITY DEFINER callable by signed-in users"),
        "leaked-password-protection" => "Leaked password protection is currently disabled in Auth settings".into(),
        _ => format!("`{entity}` has an issue"),
    }
}

/// `getSecondaryAction`
pub fn secondary_action(check_id: &str) -> &'static str {
    match check_id {
        "tables-without-rls" | "tables-without-pk" | "rls-policies-missing" | "table-bloat" | "cache-hit-ratio" | "missing-foreign-key-indexes" => "View table",
        "superuser-roles" => "View roles",
        "slow-queries" => "View queries",
        "unused-indexes" | "indexes-on-low-cardinality" | "duplicate-index" => "View indexes",
        "multiple-permissive-policies" | "auth-rls-initplan" => "View policies",
        "disabled-triggers" => "View triggers",
        "function-search-path-mutable" | "security-definer-public" | "security-definer-authenticated" => "View functions",
        "leaked-password-protection" => "Auth settings",
        _ => "View in SQL",
    }
}

/// `text.split(/(`[^`]+`)/g)` → (is_code, text) parts.
pub fn issue_parts(text: &str) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('`') {
        match rest[start + 1..].find('`') {
            Some(len) if len > 0 => {
                if start > 0 {
                    out.push((false, rest[..start].to_string()));
                }
                out.push((true, rest[start + 1..start + 1 + len].to_string()));
                rest = &rest[start + 2 + len..];
            }
            _ => break,
        }
    }
    if !rest.is_empty() {
        out.push((false, rest.to_string()));
    }
    out
}

// ---- view ----------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Col {
    IssueType,
    Entity,
}

pub struct Advisor {
    session: Arc<Session>,
    spec: TabSpec,
    results: Vec<AdvisorResult>,
    running: bool,
    error: Option<String>,
    active_severity: Severity,
    active_category: &'static str,
    pending_filter: BTreeSet<String>,
    active_filter: BTreeSet<String>,
    selected: Option<(usize, String)>,
    col_widths: (f32, f32),
    drag: Option<(Col, f32, f32)>,
    _sub: Subscription,
}

impl Advisor {
    fn new(session: Arc<Session>, spec: TabSpec, cx: &mut Context<Self>) -> Self {
        let sub = cx.subscribe(&rexa_core::studio_bus(cx), move |this, _, event: &rexa_core::StudioEvent, cx| {
            if matches!(event, rexa_core::StudioEvent::TabCommand { tab, command } if tab == &this.spec && command == "REFRESH_CURRENT_TAB") {
                this.run_checks(cx);
            }
        });
        let mut this = Self {
            session,
            spec,
            results: Vec::new(),
            running: false,
            error: None,
            active_severity: Severity::Warning,
            active_category: "all",
            pending_filter: BTreeSet::new(),
            active_filter: BTreeSet::new(),
            selected: None,
            col_widths: (280., 240.),
            drag: None,
            _sub: sub,
        };
        if this.is_postgres() {
            this.run_checks(cx);
        }
        this
    }

    /// `dbType === "postgresql" | "postgres" | "supabase-mgmt"`
    fn is_postgres(&self) -> bool {
        matches!(self.session.driver.kind(), Kind::Postgres | Kind::SupabaseMgmt)
    }

    /// runChecks (`runAdvisorChecks`: every check, read-only).
    fn run_checks(&mut self, cx: &mut Context<Self>) {
        self.running = true;
        self.error = None;
        cx.notify();
        let driver = self.session.driver.clone();
        let task = runtime::spawn(async move {
            let mut results = Vec::with_capacity(CHECKS.len());
            for check in CHECKS {
                match driver.execute_readonly(check.sql, 500).await {
                    Ok(result) => {
                        let rows: Vec<Row> = result
                            .rows
                            .iter()
                            .map(|row| result.columns.iter().cloned().zip(row.iter().map(|cell| cell.display().to_string())).collect())
                            .collect();
                        results.push(advisor_checks::format_result(check, rows, None));
                    }
                    Err(error) => results.push(advisor_checks::format_result(check, Vec::new(), Some(format!("{error:#}")))),
                }
            }
            anyhow::Ok(results)
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                match results {
                    Ok(r) => this.results = r,
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                this.running = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_severity(&mut self, s: Severity, cx: &mut Context<Self>) {
        self.active_severity = s;
        self.active_category = "all";
        self.active_filter.clear();
        self.pending_filter.clear();
        cx.notify();
    }

    /// The severity tab strip.
    fn render_tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let mut strip = div().flex().flex_shrink_0().border_b_1().border_color(t.studio_border);
        for (sev, label, noun, dot) in [(Severity::Critical, "Errors", "error", "red-500"), (Severity::Warning, "Warnings", "warning", "amber-500"), (Severity::Info, "Info", "suggestion", "green-500")] {
            let n = count(&self.results, sev, "all");
            let active = self.active_severity == sev;
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("adv-sev-{label}")))
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(10.))
                    .px_5()
                    .py_3()
                    .border_b_2()
                    .border_color(if active { t.foreground } else { gpui::transparent_black() })
                    .when(!active, |d| d.hover(move |d| d.border_color(with_alpha(t.muted_foreground, 0.2))))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.set_severity(sev, cx)))
                    .child(div().size_3().flex_shrink_0().rounded(px(3.)).bg(tw(dot)))
                    .child(
                        div()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().tw_text_sm().tw_leading_none().font_weight(FontWeight::MEDIUM).text_color(if active { t.foreground } else { t.muted_foreground }).child(label))
                                    .child(icon_el(IconName::Info, 12., with_alpha(t.muted_foreground, 0.5))),
                            )
                            .child(div().mt_1().tw_text_xs().tw_leading_none().text_color(t.muted_foreground).child(format!("{n} {noun}{}", if n != 1 { "s" } else { "" }))),
                    ),
            );
        }
        strip.into_any_element()
    }

    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let sev = self.active_severity;
        let mut pills = div().flex().items_center().gap(px(2.));
        for cat in ["all", "security", "performance", "schema"] {
            let active = self.active_category == cat;
            let label = if cat == "all" { "All".to_string() } else { format!("{}{}", cat[..1].to_uppercase(), &cat[1..]) };
            pills = pills.child(
                div()
                    .id(SharedString::from(format!("adv-cat-{cat}")))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py_1()
                    .tw_rounded_md()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .when(active, |d| d.bg(t.muted).text_color(t.foreground))
                    .when(!active, |d| d.text_color(t.muted_foreground).hover(move |d| d.text_color(t.foreground).bg(with_alpha(t.muted, 0.5))))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_category = cat;
                        cx.notify();
                    }))
                    .child(label)
                    .child(div().text_color(t.muted_foreground).child(count(&self.results, sev, cat).to_string())),
            );
        }

        // Filter popover: all unique check titles for the active severity + category.
        let mut options: Vec<&'static str> = Vec::new();
        for r in self.results.iter().filter(|r| failing(r, sev, self.active_category)) {
            if !options.contains(&r.check.title) {
                options.push(r.check.title);
            }
        }
        let w = cx.entity().downgrade();
        let filtered = !self.active_filter.is_empty();
        let pending = self.pending_filter.clone();
        let w_open = w.clone();
        let filter = Popover::new("adv-filter")
            .align(Align::Start)
            .w(Some(288.))
            .p(0.)
            .trigger_with(move |open| {
                let b = Button::new("adv-filter-btn")
                    .outline()
                    .size(ButtonSize::Sm)
                    .child(div().flex().items_center().gap(px(6.)).tw_text_xs().child("Filter").child(Icon::new(IconName::ChevronDown).size(px(12.))));
                // `border-primary text-primary` when a filter is applied (only the text colour is expressible).
                let b = if filtered { b.colors(gpui::transparent_black(), t.muted, t.primary) } else { b };
                div()
                    .id("adv-filter-trigger")
                    .on_click(move |_, _, cx| {
                        // onOpenChange(open): start from the applied filter.
                        if !open {
                            w_open
                                .update(cx, |s, cx| {
                                    s.pending_filter = s.active_filter.clone();
                                    cx.notify();
                                })
                                .ok();
                        }
                    })
                    .child(b)
            })
            .content(move |ctl, _, cx| {
                let t = cx.tokens().clone();
                let (w1, w2) = (w.clone(), w.clone());
                let ctl = ctl.clone();
                let rows: Vec<AnyElement> = if options.is_empty() {
                    vec![div().px_3().py_2().tw_text_xs().text_color(t.muted_foreground).child("No options").into_any_element()]
                } else {
                    options
                        .iter()
                        .enumerate()
                        .map(|(i, title)| {
                            let checked = pending.contains(*title);
                            let (w, title2) = (w.clone(), title.to_string());
                            div()
                                .id(SharedString::from(format!("adv-filter-opt-{i}")))
                                .flex()
                                .items_start()
                                .gap_3()
                                .px_3()
                                .py(px(10.))
                                .cursor_pointer()
                                .hover(move |d| d.bg(t.studio_row_hover))
                                .on_click(move |_, _, cx| {
                                    let title = title2.clone();
                                    w.update(cx, |s, cx| {
                                        if !s.pending_filter.remove(&title) {
                                            s.pending_filter.insert(title);
                                        }
                                        cx.notify();
                                    })
                                    .ok();
                                })
                                .child(div().mt(px(2.)).flex_shrink_0().child(Checkbox::new(SharedString::from(format!("adv-filter-cb-{i}"))).checked(checked)))
                                .child(div().tw_text_xs().line_height(px(16.5)).child(title.to_string()))
                                .into_any_element()
                        })
                        .collect()
                };
                div()
                    .child(div().px_3().py(px(10.)).border_b_1().border_color(t.studio_border).child(div().tw_text_xs().text_color(t.muted_foreground).child("Select filter")))
                    .child(div().id("adv-filter-list").py_1().max_h(px(288.)).overflow_y_scrollbar().children(rows))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .px_3()
                            .py(px(10.))
                            .border_t_1()
                            .border_color(t.studio_border)
                            .child(Button::new("adv-filter-clear").ghost().size(ButtonSize::Sm).child(div().tw_text_xs().child("Clear")).on_click(move |_, _, cx| {
                                w1.update(cx, |s, cx| {
                                    s.pending_filter.clear();
                                    cx.notify();
                                })
                                .ok();
                            }))
                            .child(Button::new("adv-filter-save").size(ButtonSize::Sm).child(div().tw_text_xs().child("Save")).on_click(move |_, window, cx| {
                                w2.update(cx, |s, cx| {
                                    s.active_filter = s.pending_filter.clone();
                                    cx.notify();
                                })
                                .ok();
                                ctl.close(window, cx);
                            })),
                    )
            });

        let running = self.running;
        let refresh = Button::new("adv-refresh").outline().size(ButtonSize::Sm).disabled(running).on_click(cx.listener(|this, _, _, cx| this.run_checks(cx))).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .tw_text_xs()
                // Loader2 `animate-spin` → the kit spinner.
                .child(if running { Spinner::new(12.).into_any_element() } else { icon_el(IconName::RefreshCw, 12., t.foreground) })
                .child(if running { "Running..." } else { "Refresh" }),
        );
        let export = Button::new("adv-export").outline().size(ButtonSize::Sm).child(div().flex().items_center().gap(px(6.)).tw_text_xs().child("Export").child(Icon::new(IconName::ChevronDown).size(px(12.))));
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(t.studio_border)
            .child(pills)
            .child(div().flex().items_center().gap_2().child(filter).child(div().flex().items_center().gap_2().child(refresh).child(export)))
            .into_any_element()
    }

    fn header_cell(&self, label: &'static str, col: Option<Col>, width: Option<f32>, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let header_bg = t.var("--table-header-bg").unwrap_or(t.studio_header_bg);
        let cell_text = t.var("--studio-cell-text").unwrap_or(t.foreground);
        let el = div()
            .relative()
            .h_10()
            .flex_shrink_0()
            .when_some(width, |d, w| d.w(px(w)))
            .when(width.is_none(), |d| d.flex_1().min_w_0())
            .border_b_1()
            .border_color(t.studio_border)
            .when(col.is_some(), |d| d.border_r_1())
            .bg(header_bg)
            .child(div().px_4().h_full().flex().items_center().child(div().truncate().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(cell_text).child(label)));
        let Some(col) = col else { return el.into_any_element() };
        let group = SharedString::from(format!("adv-resize-{label}"));
        el.child(
            div()
                .id(group.clone())
                .absolute()
                .top_0()
                .right_0()
                .h_full()
                .w_2()
                .cursor_col_resize()
                .group(group.clone())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                        let w = if col == Col::IssueType { this.col_widths.0 } else { this.col_widths.1 };
                        this.drag = Some((col, f32::from(e.position.x), w));
                        cx.stop_propagation();
                    }),
                )
                .child(div().absolute().right_0().top_2().bottom_2().w(px(1.)).group_hover(group, |d| d.bg(with_alpha(tw("blue-500"), 0.6)))),
        )
        .into_any_element()
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let (w1, w2) = self.col_widths;
        let line = with_alpha(t.studio_border, 0.4);
        if self.running && self.results.is_empty() {
            let header_bg = t.var("--table-header-bg").unwrap_or(t.studio_header_bg);
            let head = div()
                .flex()
                .child(div().h_10().w(px(w1)).flex_shrink_0().bg(header_bg).border_b_1().border_r_1().border_color(t.studio_border))
                .child(div().h_10().w(px(w2)).flex_shrink_0().bg(header_bg).border_b_1().border_r_1().border_color(t.studio_border))
                .child(div().h_10().flex_1().bg(header_bg).border_b_1().border_color(t.studio_border));
            let rows: Vec<AnyElement> = (0..14)
                .map(|i| {
                    div()
                        .flex()
                        .border_b_1()
                        .border_color(line)
                        .child(div().w(px(w1)).flex_shrink_0().px_4().py_3().border_r_1().border_color(line).child(rexa_ui::skeleton(SharedString::from(format!("adv-sk-a{i}")), |d| d.h_3().w(gpui::relative(0.8)), cx)))
                        .child(div().w(px(w2)).flex_shrink_0().px_4().py_3().border_r_1().border_color(line).child(rexa_ui::skeleton(SharedString::from(format!("adv-sk-b{i}")), |d| d.h_3().w(gpui::relative(0.75)), cx)))
                        .child(div().flex_1().px_4().py_3().child(rexa_ui::skeleton(SharedString::from(format!("adv-sk-c{i}")), |d| d.h_3().w_full(), cx)))
                        .into_any_element()
                })
                .collect();
            return div().id("adv-grid").flex_1().min_h_0().overflow_y_scrollbar().child(head).children(rows).into_any_element();
        }
        let flat = build_flat_rows(&self.results, self.active_severity, self.active_category, &self.active_filter);
        let head = div()
            .flex()
            .flex_shrink_0()
            .child(self.header_cell("Issue type", Some(Col::IssueType), Some(w1), cx))
            .child(self.header_cell("Entity/item", Some(Col::Entity), Some(w2), cx))
            .child(self.header_cell("Description", None, None, cx));
        let fg = with_alpha(t.foreground, 0.9);
        let body: Vec<AnyElement> = if flat.is_empty() {
            let what = match self.active_severity {
                Severity::Critical => "errors",
                Severity::Warning => "warnings",
                Severity::Info => "suggestions",
            };
            vec![div()
                .h(px(112.))
                .flex()
                .items_center()
                .justify_center()
                .tw_text_sm()
                .text_color(t.muted_foreground)
                .child(if self.running { "Running checks…".to_string() } else { format!("No {what}") })
                .into_any_element()]
        } else {
            flat.into_iter()
                .enumerate()
                .map(|(i, row)| {
                    let r = &self.results[row.result];
                    let (idx, entity) = (row.result, row.entity.clone());
                    div()
                        .id(SharedString::from(format!("adv-row-{i}")))
                        .flex()
                        .h_9()
                        .border_b_1()
                        .border_color(line)
                        .cursor_pointer()
                        .hover(move |d| d.bg(t.studio_row_hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.selected = Some((idx, entity.clone()));
                            cx.notify();
                        }))
                        .child(
                            div()
                                .w(px(w1))
                                .flex_shrink_0()
                                .h_full()
                                .px_4()
                                .border_r_1()
                                .border_color(line)
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(icon_el(check_icon(r.check.category), 12., t.muted_foreground))
                                .child(div().min_w_0().truncate().font_family(MONO).tw_text_xs().text_color(fg).child(r.check.title)),
                        )
                        .child(
                            div()
                                .w(px(w2))
                                .flex_shrink_0()
                                .h_full()
                                .px_4()
                                .border_r_1()
                                .border_color(line)
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(icon_el(entity_icon(r.check.id), 12., t.muted_foreground))
                                .child(div().min_w_0().truncate().font_family(MONO).tw_text_xs().text_color(fg).child(row.entity)),
                        )
                        .child(div().flex_1().min_w_0().h_full().px_4().flex().items_center().child(if check_failed(r) {
                            div().min_w_0().truncate().tw_text_xs().text_color(t.destructive).child(r.detail.clone())
                        } else {
                            div().min_w_0().truncate().tw_text_xs().text_color(t.muted_foreground).child(r.check.description)
                        }))
                        .into_any_element()
                })
                .collect()
        };
        // `thead sticky top-0`: the header stays outside the scrolling body.
        div().flex_1().min_h_0().flex().flex_col().child(head).child(div().id("adv-grid").flex_1().min_h_0().overflow_y_scrollbar().children(body)).into_any_element()
    }

    /// AdvisorDetailSheet (contained, non-modal: docked beside the grid).
    fn render_sheet(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (idx, entity) = self.selected.clone()?;
        let result = self.results.get(idx)?;
        let check = result.check;
        let t = cx.tokens().clone();
        let display_entity = Some(entity).filter(|e| !e.is_empty() && e != "—");
        let issue = if check_failed(result) {
            result.detail.clone()
        } else {
            display_entity.as_deref().map_or_else(|| check.description.to_string(), |e| issue_text(check.id, e))
        };
        let badge = category_badge_color(check.category);
        let section = |title: &'static str, mb: f32, body: AnyElement| div().child(div().mb(px(mb)).tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(title)).child(body).into_any_element();
        // Inline flow emulation: words are separate runs so the line wraps between them.
        let mut issue_el = div().flex().flex_wrap().items_center().tw_text_sm().line_height(px(22.75)).text_color(t.muted_foreground);
        for (code, text) in issue_parts(&issue) {
            if code {
                issue_el = issue_el.child(div().mx(px(2.)).px(px(6.)).py(px(2.)).rounded(px(4.)).bg(t.muted).font_family(MONO).tw_text_xs().text_color(t.foreground).child(text));
            } else {
                for word in text.split_inclusive(' ') {
                    issue_el = issue_el.child(div().whitespace_nowrap().child(word.replace(' ', "\u{a0}")));
                }
            }
        }
        let mut body = div().px_5().py_5().flex().flex_col().gap_7();
        if let Some(e) = display_entity {
            body = body.child(section(
                "Entity",
                10.,
                div()
                    .flex()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .bg(with_alpha(t.muted, 0.6))
                            .border_1()
                            .border_color(t.studio_border)
                            .rounded_full()
                            .px_3()
                            .py(px(6.))
                            .child(icon_el(entity_icon(check.id), 14., t.muted_foreground))
                            .child(div().font_family(MONO).tw_text_xs().text_color(t.foreground).child(e)),
                    )
                    .into_any_element(),
            ));
        }
        body = body
            .child(section("Issue", 10., issue_el.into_any_element()))
            .child(section("Description", 10., div().tw_text_sm().line_height(px(22.75)).text_color(t.muted_foreground).child(check.description).into_any_element()));
        if let Some(sql) = result.sql_statement.clone() {
            body = body.child(section(
                "Fix",
                10.,
                div().bg(with_alpha(t.muted, 0.6)).border_1().border_color(t.studio_border).tw_rounded_lg().p_3().tw_text_xs().font_family(MONO).child(sql).into_any_element(),
            ));
        }
        let primary_fg = t.var("--primary-foreground").unwrap_or(t.background);
        body = body.child(section(
            "Resolve",
            12.,
            div()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .child(
                            // Ask Assistant split button (rounded-r-none / rounded-l-none halves).
                            div()
                                .flex()
                                .items_stretch()
                                .h_8()
                                .tw_rounded_lg()
                                .overflow_hidden()
                                .bg(t.primary)
                                .text_color(primary_fg)
                                .tw_text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(div().id("adv-ask").flex().items_center().gap(px(6.)).px(px(10.)).cursor_pointer().child(icon_el(IconName::Sparkles, 14., primary_fg)).child("Ask Assistant"))
                                .child(div().id("adv-ask-more").flex().items_center().px_2().border_l_1().border_color(with_alpha(primary_fg, 0.2)).cursor_pointer().child(icon_el(IconName::ChevronDown, 14., primary_fg))),
                        )
                        .child(Button::new("adv-secondary").outline().size(ButtonSize::Sm).child(div().tw_text_xs().child(secondary_action(check.id)))),
                )
                .child(
                    div()
                        .id("adv-learn-more")
                        .mt_3()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .cursor_pointer()
                        .hover(move |d| d.text_color(t.foreground))
                        .child("Learn more")
                        .child(svg().path("icons/external-link.svg").size(px(12.)).text_color(t.muted_foreground)),
                )
                .into_any_element(),
        ));
        let header = div()
            .relative()
            .flex()
            .flex_shrink_0()
            .h_9()
            .items_center()
            .gap_1()
            .border_b_1()
            .border_color(t.border)
            .p_1()
            .pl_3()
            .pr(px(40.))
            .child(
                div()
                    .h_7()
                    .min_w(px(96.))
                    .max_w(px(208.))
                    .flex()
                    .items_center()
                    .tw_rounded_md()
                    .bg(t.var_or("--studio-tab-active", t.muted))
                    .px_2()
                    .tw_text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().truncate().child(check.title)),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .px_2()
                    .py(px(2.))
                    .rounded_full()
                    .border_1()
                    .border_color(with_alpha(badge, 0.4))
                    .bg(with_alpha(badge, 0.05))
                    .text_size(px(10.))
                    .line_height(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(badge)
                    .child(rexa_ui::tracked_text::tracked(check.category.to_uppercase(), 0.1)),
            )
            .child(
                div()
                    .id("adv-sheet-close")
                    .absolute()
                    .right(px(12.))
                    .top(px(10.))
                    .cursor_pointer()
                    .text_color(t.muted_foreground)
                    .hover(move |d| d.text_color(t.foreground))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selected = None;
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::X).size(px(16.))),
            );
        Some(
            // Docked via rexa_ui::sheet_dock (the dock card owns width/border/rounding).
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(t.background)
                .text_color(t.foreground)
                .child(header)
                .child(div().id("adv-sheet-body").flex_1().min_h_0().overflow_y_scrollbar().child(body))
                .into_any_element(),
        )
    }
}

/// AdvisorDisabledState
fn disabled_state(cx: &App) -> AnyElement {
    let t = cx.tokens();
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .py_16()
        .px_6()
        .text_center()
        .child(div().mb_4().child(icon_el(IconName::TriangleAlert, 40., tw("amber-500"))))
        .child(div().mb_2().tw_text_lg().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Advisor requires a PostgreSQL connection"))
        .child(div().mb_6().max_w(px(448.)).tw_text_sm().text_color(t.muted_foreground).child(
            "The Advisor feature analyzes PostgreSQL databases for performance, security, and schema improvements. Connect to a PostgreSQL database to get started.",
        ))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .tw_text_xs()
                .text_color(t.muted_foreground)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .child("Some checks require the")
                        .child(div().text_color(t.foreground).bg(t.muted).px_1().rounded(px(4.)).font_family(MONO).child("pg_stat_statements"))
                        .child("extension."),
                )
                .child("Connection types supported: PostgreSQL, Supabase, Neon, and any Postgres-compatible database."),
        )
        .into_any_element()
}

impl Render for Advisor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        if !self.is_postgres() {
            return div().size_full().bg(t.studio_bg).child(disabled_state(cx)).into_any_element();
        }
        let tabs = self.render_tabs(cx);
        let toolbar = self.render_toolbar(cx);
        let grid = self.render_grid(cx);
        let open = self.render_sheet(cx).is_some();
        rexa_ui::sheet_dock::sync(cx, open, 420., |this, _, cx| this.render_sheet(cx));
        let sheet: Option<AnyElement> = None;
        let error = self.error.clone().map(|e| {
            let red = tw("red-500");
            div()
                .flex()
                .flex_shrink_0()
                .items_start()
                .gap_3()
                .mx_4()
                .mt_3()
                .tw_rounded_lg()
                .border_1()
                .border_color(with_alpha(red, 0.2))
                .bg(with_alpha(red, 0.05))
                .p_3()
                .child(div().mt(px(2.)).child(icon_el(IconName::TriangleAlert, 16., red)))
                .child(div().tw_text_xs().text_color(red).child(e))
        });
        let main = div().flex_1().min_w_0().h_full().flex().flex_col().overflow_hidden().child(tabs).child(toolbar).children(error).child(grid);
        div()
            .id("advisor")
            .size_full()
            .flex()
            .bg(t.studio_bg)
            .text_color(t.foreground)
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                // ResizableTh: `Math.max(80, startW + dx)`.
                if let Some((col, start_x, start_w)) = this.drag {
                    let next = (start_w + f32::from(e.position.x) - start_x).max(80.);
                    match col {
                        Col::IssueType => this.col_widths.0 = next,
                        Col::Entity => this.col_widths.1 = next,
                    }
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(main)
            .children(sheet)
            .into_any_element()
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-advisor", |spec, session, _window, cx| {
        let TabSpec::View { view, .. } = spec else {
            return None;
        };
        if view != "advisor" {
            return None;
        }
        let spec = spec.clone();
        Some(cx.new(|cx| Advisor::new(session, spec, cx)).into())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_text_helpers() {
        assert_eq!(issue_text("tables-without-rls", "public.t"), "Table `public.t` does not have Row Level Security enabled");
        assert_eq!(issue_parts("Table `public.t` has x"), vec![(false, "Table ".into()), (true, "public.t".into()), (false, " has x".into())]);
        assert_eq!(secondary_action("slow-queries"), "View queries");
        assert_eq!(secondary_action("x"), "View in SQL");
    }

    #[test]
    fn flat_rows_and_counts() {
        let rls = CHECKS.iter().find(|c| c.id == "tables-without-rls").unwrap();
        let row: Row = [("schema_name".to_string(), "public".to_string()), ("table_name".to_string(), "t".to_string())].into();
        let results = vec![advisor_checks::format_result(rls, vec![row.clone(), row], None)];
        let sev = rls.severity;
        assert_eq!(count(&results, sev, "all"), 2);
        assert_eq!(build_flat_rows(&results, sev, "all", &BTreeSet::new()).len(), 2);
        assert_eq!(build_flat_rows(&results, sev, "all", &BTreeSet::from(["nope".to_string()])).len(), 0);
    }

    #[test]
    fn failed_checks_are_not_reported_as_entities() {
        let rls = CHECKS.iter().find(|c| c.id == "tables-without-rls").unwrap();
        let results = vec![advisor_checks::format_result(rls, Vec::new(), Some("permission denied for table pg_class".into()))];
        assert!(check_failed(&results[0]));
        assert!(results[0].detail.contains("permission denied"));
        let rows = build_flat_rows(&results, rls.severity, "all", &BTreeSet::new());
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].entity, "—");
    }
}
