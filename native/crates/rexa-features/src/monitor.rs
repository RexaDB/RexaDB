//! Live database activity: running sessions (with cancel / terminate), lock
//! waits as blocker → blocked chains, and the most expensive queries from
//! `pg_stat_statements` / MySQL's `performance_schema`.
//!
//! Views: `database-sessions`, `database-locks`, `database-top-queries`
//! (the first two were already in the studio's tab registry with no body).

use crate::lab_ui;
use anyhow::{bail, Result};
use gpui::{div, prelude::*, px, App, AppContext, Context, FontWeight, SharedString, Task, Window};
use rexa_core::{runtime, Registry, Session, TabSpec};
use rexa_drivers::{Driver, Kind, QueryResult};
use rexa_ui::{tw, with_alpha, ActiveTokens, Button, ButtonSize, IconName, Switch, Tw, MONO};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Postgres,
    MySql,
}

pub fn engine(kind: Kind) -> Option<Engine> {
    match kind {
        Kind::Postgres | Kind::SupabaseMgmt => Some(Engine::Postgres),
        Kind::MySql => Some(Engine::MySql),
        _ => None,
    }
}

pub fn sessions_sql(e: Engine) -> &'static str {
    match e {
        Engine::Postgres => {
            "SELECT pid::text AS pid, usename AS user_name, datname AS database, application_name AS application, \
             client_addr::text AS client, state, \
             CASE WHEN wait_event IS NOT NULL THEN wait_event_type || ':' || wait_event END AS waiting_on, \
             round(EXTRACT(EPOCH FROM (now() - query_start))::numeric, 1)::text AS duration_s, \
             round(EXTRACT(EPOCH FROM (now() - xact_start))::numeric, 1)::text AS xact_s, \
             NULLIF(array_to_string(pg_blocking_pids(pid), ','), '') AS blocked_by, \
             left(query, 2000) AS query \
             FROM pg_stat_activity \
             WHERE pid <> pg_backend_pid() AND backend_type = 'client backend' \
             ORDER BY (state = 'idle'), query_start NULLS LAST"
        }
        Engine::MySql => {
            "SELECT CAST(ID AS CHAR) AS pid, USER AS user_name, DB AS `database`, '' AS application, HOST AS client, \
             LOWER(COMMAND) AS state, STATE AS waiting_on, CAST(TIME AS CHAR) AS duration_s, NULL AS xact_s, NULL AS blocked_by, \
             LEFT(INFO, 2000) AS query \
             FROM information_schema.PROCESSLIST WHERE ID <> CONNECTION_ID() ORDER BY (COMMAND = 'Sleep'), TIME DESC"
        }
    }
}

/// Blocker → blocked pairs.
pub fn lock_waits_sql(e: Engine) -> &'static str {
    match e {
        Engine::Postgres => {
            "SELECT blocked.pid::text AS blocked_pid, blocked.usename AS blocked_user, \
             round(EXTRACT(EPOCH FROM (now() - blocked.query_start))::numeric, 1)::text AS waiting_s, \
             left(blocked.query, 500) AS blocked_query, \
             blocking.pid::text AS blocking_pid, blocking.usename AS blocking_user, blocking.state AS blocking_state, \
             left(blocking.query, 500) AS blocking_query \
             FROM pg_stat_activity blocked \
             JOIN LATERAL unnest(pg_blocking_pids(blocked.pid)) AS b(pid) ON true \
             JOIN pg_stat_activity blocking ON blocking.pid = b.pid \
             ORDER BY blocked.query_start"
        }
        Engine::MySql => {
            "SELECT CAST(waiting_pid AS CHAR) AS blocked_pid, NULL AS blocked_user, CAST(wait_age_secs AS CHAR) AS waiting_s, \
             waiting_query AS blocked_query, CAST(blocking_pid AS CHAR) AS blocking_pid, NULL AS blocking_user, NULL AS blocking_state, \
             blocking_query FROM sys.innodb_lock_waits ORDER BY wait_age_secs DESC"
        }
    }
}

/// Every held / awaited lock (Postgres only; MySQL shows waits).
pub fn locks_sql(e: Engine) -> Option<&'static str> {
    match e {
        Engine::Postgres => Some(
            "SELECT l.pid::text AS pid, l.locktype, l.mode, l.granted::text AS granted, \
             COALESCE(c.relname, l.relation::text, l.transactionid::text, l.virtualxid) AS object, \
             a.state, left(a.query, 300) AS query \
             FROM pg_locks l LEFT JOIN pg_class c ON c.oid = l.relation LEFT JOIN pg_stat_activity a ON a.pid = l.pid \
             WHERE l.pid IS DISTINCT FROM pg_backend_pid() AND (c.relnamespace IS NULL OR c.relnamespace <> 'pg_catalog'::regnamespace) \
             ORDER BY l.granted, l.pid LIMIT 500",
        ),
        Engine::MySql => None,
    }
}

pub fn top_queries_available_sql(e: Engine) -> &'static str {
    match e {
        Engine::Postgres => "SELECT count(*)::text FROM pg_extension WHERE extname = 'pg_stat_statements'",
        Engine::MySql => "SELECT CAST(COUNT(*) AS CHAR) FROM performance_schema.setup_consumers WHERE NAME = 'statements_digest' AND ENABLED = 'YES'",
    }
}

pub fn top_queries_sql(e: Engine, legacy_pg: bool) -> String {
    match e {
        Engine::Postgres => {
            let (total, mean) = if legacy_pg { ("total_time", "mean_time") } else { ("total_exec_time", "mean_exec_time") };
            format!(
                "SELECT queryid::text AS id, calls::text AS calls, round({total}::numeric, 1)::text AS total_ms, \
                 round({mean}::numeric, 2)::text AS mean_ms, \
                 round((100 * {total} / NULLIF(sum({total}) OVER (), 0))::numeric, 1)::text AS pct_total, \
                 rows::text AS rows, \
                 round((100.0 * shared_blks_hit / NULLIF(shared_blks_hit + shared_blks_read, 0))::numeric, 1)::text AS cache_hit_pct, \
                 left(query, 4000) AS query \
                 FROM pg_stat_statements \
                 WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database()) \
                 ORDER BY {total} DESC LIMIT 50"
            )
        }
        Engine::MySql => "SELECT LEFT(DIGEST, 16) AS id, CAST(COUNT_STAR AS CHAR) AS calls, CAST(ROUND(SUM_TIMER_WAIT / 1e9, 1) AS CHAR) AS total_ms, \
             CAST(ROUND(AVG_TIMER_WAIT / 1e9, 2) AS CHAR) AS mean_ms, NULL AS pct_total, CAST(SUM_ROWS_SENT AS CHAR) AS `rows`, NULL AS cache_hit_pct, \
             LEFT(DIGEST_TEXT, 4000) AS query \
             FROM performance_schema.events_statements_summary_by_digest \
             WHERE SCHEMA_NAME = DATABASE() ORDER BY SUM_TIMER_WAIT DESC LIMIT 50"
            .into(),
    }
}

pub fn cancel_sql(e: Engine, pid: &str, terminate: bool) -> Result<String> {
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        bail!("Invalid process id: {pid}");
    }
    Ok(match (e, terminate) {
        (Engine::Postgres, false) => format!("SELECT pg_cancel_backend({pid})"),
        (Engine::Postgres, true) => format!("SELECT pg_terminate_backend({pid})"),
        (Engine::MySql, false) => format!("KILL QUERY {pid}"),
        (Engine::MySql, true) => format!("KILL {pid}"),
    })
}

/// `$1`, `$2` (pg_stat_statements) and `?` (MySQL digests) → `:p1`, `:p2`, so
/// the SQL editor's parameter bar asks for them.
pub fn placeholders_to_params(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut n = 0;
    let mut in_str = false;
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                in_str = !in_str;
                out.push(c);
            }
            '$' if !in_str && chars.peek().is_some_and(char::is_ascii_digit) => {
                let mut d = String::new();
                while let Some(x) = chars.peek().filter(|x| x.is_ascii_digit()) {
                    d.push(*x);
                    chars.next();
                }
                out.push_str(&format!(":p{d}"));
            }
            '?' if !in_str => {
                n += 1;
                out.push_str(&format!(":p{n}"));
            }
            _ => out.push(c),
        }
    }
    out
}

async fn run(driver: &Arc<dyn Driver>, sql: &str) -> Result<QueryResult> {
    driver.execute(sql, 1000).await
}

pub async fn fetch_sessions(driver: &Arc<dyn Driver>) -> Result<QueryResult> {
    let Some(e) = engine(driver.kind()) else { bail!("Session monitoring supports PostgreSQL and MySQL.") };
    run(driver, sessions_sql(e)).await
}

pub async fn fetch_locks(driver: &Arc<dyn Driver>) -> Result<(QueryResult, Option<QueryResult>)> {
    let Some(e) = engine(driver.kind()) else { bail!("Lock monitoring supports PostgreSQL and MySQL.") };
    let waits = run(driver, lock_waits_sql(e)).await?;
    let all = match locks_sql(e) {
        Some(sql) => Some(run(driver, sql).await?),
        None => None,
    };
    Ok((waits, all))
}

/// `Ok(None)` when the statistics extension / consumer isn't enabled.
pub async fn fetch_top_queries(driver: &Arc<dyn Driver>) -> Result<Option<QueryResult>> {
    let Some(e) = engine(driver.kind()) else { bail!("Top queries support PostgreSQL and MySQL.") };
    let on = run(driver, top_queries_available_sql(e)).await.ok().and_then(|r| r.first_column().first().and_then(|v| v.parse::<i64>().ok())).unwrap_or(0) > 0;
    if !on {
        return Ok(None);
    }
    match run(driver, &top_queries_sql(e, false)).await {
        Ok(r) => Ok(Some(r)),
        Err(err) if e == Engine::Postgres && format!("{err:#}").contains("total_exec_time") => Ok(Some(run(driver, &top_queries_sql(e, true)).await?)),
        Err(err) => Err(err),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Sessions,
    Locks,
    TopQueries,
}

type Loaded = std::result::Result<(Option<QueryResult>, Option<QueryResult>), String>;

pub struct MonitorView {
    session: Arc<Session>,
    mode: Mode,
    data: Option<Loaded>,
    loading: bool,
    auto_refresh: bool,
    hide_idle: bool,
    refreshed_at: Option<chrono::DateTime<chrono::Local>>,
    _poll: Option<Task<()>>,
}

fn col<'a>(r: &'a QueryResult, row: &'a [rexa_drivers::Cell], name: &str) -> Option<&'a str> {
    r.column_index(name).and_then(|i| row.get(i)).and_then(|c| c.as_str())
}

impl MonitorView {
    fn new(session: Arc<Session>, mode: Mode, cx: &mut Context<Self>) -> Self {
        let mut this = MonitorView { session, mode, data: None, loading: false, auto_refresh: mode != Mode::TopQueries, hide_idle: true, refreshed_at: None, _poll: None };
        this.load(cx);
        this.schedule(cx);
        this
    }

    fn schedule(&mut self, cx: &mut Context<Self>) {
        if !self.auto_refresh {
            self._poll = None;
            return;
        }
        self._poll = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let alive = this.update(cx, |this, cx| {
                if this.auto_refresh && !this.loading {
                    this.load(cx);
                }
            });
            if alive.is_err() {
                break;
            }
        }));
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        cx.notify();
        let driver = self.session.driver.clone();
        let mode = self.mode;
        let task = runtime::spawn(async move {
            Ok(match mode {
                Mode::Sessions => fetch_sessions(&driver).await.map(|r| (Some(r), None)),
                Mode::Locks => fetch_locks(&driver).await.map(|(a, b)| (Some(a), b)),
                Mode::TopQueries => fetch_top_queries(&driver).await.map(|r| (r, None)),
            })
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                this.refreshed_at = Some(chrono::Local::now());
                this.data = Some(match r {
                    Ok(Ok(v)) => Ok(v),
                    Ok(Err(e)) | Err(e) => Err(format!("{e:#}")),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn kill(&mut self, pid: String, terminate: bool, cx: &mut Context<Self>) {
        let Some(e) = engine(self.session.driver.kind()) else { return };
        let sql = match cancel_sql(e, &pid, terminate) {
            Ok(s) => s,
            Err(err) => {
                rexa_ui::toast::error(format!("{err:#}"), cx);
                return;
            }
        };
        let driver = self.session.driver.clone();
        let task = runtime::spawn(async move { driver.execute(&sql, 1).await });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                match r {
                    Ok(_) => {
                        rexa_ui::toast::success(format!("{} {pid}", if terminate { "Terminated" } else { "Cancelled query on" }), cx);
                    }
                    Err(e) => {
                rexa_ui::toast::error(format!("{e:#}"), cx);
            }
                };
                this.load(cx);
            })
            .ok();
        })
        .detach();
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let weak = cx.entity().downgrade();
        let (w1, w2) = (weak.clone(), weak.clone());
        div()
            .flex()
            .items_center()
            .gap_4()
            .child(Button::new("monitor-refresh").outline().size(ButtonSize::Sm).icon(IconName::RefreshCw).label(if self.loading { "Refreshing…" } else { "Refresh" }).on_click(cx.listener(|this, _, _, cx| this.load(cx))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Switch::new("monitor-auto").checked(self.auto_refresh).on_change(move |v, _, cx| {
                        w1.update(cx, |s, cx| {
                            s.auto_refresh = v;
                            s.schedule(cx);
                            cx.notify();
                        })
                        .ok();
                    }))
                    .child(div().tw_text_xs().text_color(t.muted_foreground).child("Live (every 3s)")),
            )
            .when(self.mode == Mode::Sessions, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(Switch::new("monitor-idle").checked(self.hide_idle).on_change(move |v, _, cx| {
                            w2.update(cx, |s, cx| {
                                s.hide_idle = v;
                                cx.notify();
                            })
                            .ok();
                        }))
                        .child(div().tw_text_xs().text_color(t.muted_foreground).child("Hide idle")),
                )
            })
            .children(self.refreshed_at.map(|at| div().tw_text_xs().text_color(with_alpha(t.muted_foreground, 0.7)).child(format!("Updated {}", at.format("%H:%M:%S")))))
    }

    fn render_sessions(&self, r: &QueryResult, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = cx.tokens().clone();
        let rows: Vec<&Vec<rexa_drivers::Cell>> = r.rows.iter().filter(|row| !self.hide_idle || col(r, row, "state").is_some_and(|s| s != "idle" && s != "sleep")).collect();
        let active = r.rows.iter().filter(|row| col(r, row, "state") == Some("active")).count();
        let blocked = r.rows.iter().filter(|row| col(r, row, "blocked_by").is_some()).count();
        let long = r.rows.iter().filter(|row| col(r, row, "state") == Some("active") && col(r, row, "duration_s").and_then(|d| d.parse::<f64>().ok()).is_some_and(|d| d > 30.)).count();
        let mut list = div().flex().flex_col().gap_2();
        for row in &rows {
            let pid = col(r, row, "pid").unwrap_or("").to_string();
            let state = col(r, row, "state").unwrap_or("?").to_string();
            let dur = col(r, row, "duration_s").and_then(|d| d.parse::<f64>().ok());
            let state_color = match state.as_str() {
                "active" | "query" | "execute" => tw("emerald-500"),
                s if s.contains("idle in transaction") => tw("amber-500"),
                _ => t.muted_foreground,
            };
            let blocked_by = col(r, row, "blocked_by").map(str::to_string);
            let (p1, p2) = (pid.clone(), pid.clone());
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .border_1()
                    .border_color(if blocked_by.is_some() { with_alpha(tw("red-500"), 0.5) } else { t.studio_border })
                    .tw_rounded_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .tw_text_xs()
                            .child(div().font_family(MONO).font_weight(FontWeight::SEMIBOLD).child(format!("pid {pid}")))
                            .child(div().px_1().tw_rounded_sm().bg(with_alpha(state_color, 0.15)).text_color(state_color).child(state.clone()))
                            .child(div().text_color(t.muted_foreground).child(format!("{}@{}", col(r, row, "user_name").unwrap_or("?"), col(r, row, "database").unwrap_or("?"))))
                            .children(col(r, row, "application").filter(|a| !a.is_empty()).map(|a| div().text_color(t.muted_foreground).child(a.to_string())))
                            .children(dur.map(|d| div().font_family(MONO).text_color(if d > 30. { tw("red-500") } else if d > 5. { tw("amber-500") } else { t.muted_foreground }).child(format!("{d:.1}s"))))
                            .children(col(r, row, "waiting_on").filter(|w| !w.is_empty()).map(|w| div().text_color(rexa_ui::ink("amber-500")).child(format!("waiting: {w}"))))
                            .children(blocked_by.map(|b| div().text_color(tw("red-500")).font_weight(FontWeight::SEMIBOLD).child(format!("blocked by {b}"))))
                            .child(div().flex_1())
                            .child(Button::new(SharedString::from(format!("cancel-{pid}"))).ghost().size(ButtonSize::Xs).label("Cancel").on_click(cx.listener(move |this, _, _, cx| this.kill(p1.clone(), false, cx))))
                            .child(Button::new(SharedString::from(format!("kill-{pid}"))).ghost().size(ButtonSize::Xs).label("Terminate").on_click(cx.listener(move |_this, _, _, cx| {
                                let pid = p2.clone();
                                let ok = rexa_ui::confirm(
                                    rexa_ui::ConfirmOptions::destructive(format!("Terminate session {pid}?"))
                                        .description("Its connection is closed and any open transaction is rolled back.")
                                        .confirm_text("Terminate"),
                                    cx,
                                );
                                cx.spawn(async move |this, cx| {
                                    if ok.await {
                                        this.update(cx, |this, cx| this.kill(pid, true, cx)).ok();
                                    }
                                })
                                .detach();
                            }))),
                    )
                    .children(col(r, row, "query").filter(|q| !q.trim().is_empty()).map(|q| {
                        div().tw_text_xs().font_family(MONO).text_color(with_alpha(t.foreground, 0.85)).max_h(px(72.)).overflow_hidden().child(q.trim().to_string())
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .gap_3()
                    .child(lab_ui::stat("Sessions", r.rows.len().to_string(), None, cx))
                    .child(lab_ui::stat("Active", active.to_string(), Some(tw("emerald-500")), cx))
                    .child(lab_ui::stat("Blocked", blocked.to_string(), (blocked > 0).then(|| tw("red-500")), cx))
                    .child(lab_ui::stat("Running > 30s", long.to_string(), (long > 0).then(|| tw("amber-500")), cx)),
            )
            .child(list)
            .when(rows.is_empty(), |d| d.child(lab_ui::note(if self.hide_idle { "No active sessions (idle ones are hidden)." } else { "No other sessions." }, cx)))
            .into_any_element()
    }

    fn render_top(&self, r: &QueryResult, cx: &mut Context<Self>) -> gpui::AnyElement {
        let t = cx.tokens().clone();
        let mut list = div().flex().flex_col().gap_2();
        for (i, row) in r.rows.iter().enumerate() {
            let q = col(r, row, "query").unwrap_or("").to_string();
            let pct = col(r, row, "pct_total").and_then(|p| p.parse::<f32>().ok());
            let q_open = q.clone();
            let q_plan = q.clone();
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .border_1()
                    .border_color(t.studio_border)
                    .tw_rounded_lg()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_4()
                            .tw_text_xs()
                            .font_family(MONO)
                            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("#{}", i + 1)))
                            .child(format!("{} calls", col(r, row, "calls").unwrap_or("?")))
                            .child(format!("total {} ms", col(r, row, "total_ms").unwrap_or("?")))
                            .child(format!("mean {} ms", col(r, row, "mean_ms").unwrap_or("?")))
                            .child(format!("{} rows", col(r, row, "rows").unwrap_or("?")))
                            .children(col(r, row, "cache_hit_pct").map(|c| format!("cache hit {c}%")))
                            .child(div().flex_1())
                            .child(Button::new(SharedString::from(format!("top-open-{i}"))).ghost().size(ButtonSize::Xs).label("Open in editor").on_click(move |_, _, cx| {
                                rexa_core::open_tab(TabSpec::Query { id: String::new(), title: "Top query".into(), sql: placeholders_to_params(&q_open) }, cx);
                            }))
                            .child(Button::new(SharedString::from(format!("top-plan-{i}"))).ghost().size(ButtonSize::Xs).label("Explain").on_click(move |_, _, cx| {
                                let sql = format!("EXPLAIN (ANALYZE, BUFFERS)\n{}", placeholders_to_params(&q_plan));
                                rexa_core::open_tab(TabSpec::Query { id: String::new(), title: "Explain".into(), sql }, cx);
                            })),
                    )
                    .children(pct.map(|p| {
                        div().h(px(4.)).w_full().tw_rounded_sm().bg(with_alpha(t.muted, 0.3)).child(div().h_full().tw_rounded_sm().bg(if p > 30. { tw("red-500") } else { t.primary }).w(gpui::relative((p / 100.).clamp(0.005, 1.))))
                    }))
                    .child(div().tw_text_xs().font_family(MONO).max_h(px(90.)).overflow_hidden().child(q)),
            );
        }
        list.when(r.rows.is_empty(), |d| d.child(lab_ui::note("No statistics recorded yet for this database.", cx))).into_any_element()
    }
}

impl Render for MonitorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, subtitle) = match self.mode {
            Mode::Sessions => ("Sessions", "Every connection to this server, what it's running and for how long. Cancel a query or terminate the session."),
            Mode::Locks => ("Locks", "Who is blocking whom. Each row is a session waiting on a lock held by another session."),
            Mode::TopQueries => ("Top Queries", "The statements that used the most total time, from pg_stat_statements / performance_schema."),
        };
        let (outer, mut inner) = lab_ui::page("monitor", title, subtitle, cx);
        inner = inner.child(self.toolbar(cx));
        let supported = engine(self.session.driver.kind()).is_some();
        let body: gpui::AnyElement = if !supported {
            lab_ui::note("Activity monitoring is available for PostgreSQL and MySQL connections.", cx).into_any_element()
        } else {
            match self.data.clone() {
                None => lab_ui::note("Loading…", cx).into_any_element(),
                Some(Err(e)) => lab_ui::error_box(e, cx).into_any_element(),
                Some(Ok((main, extra))) => match self.mode {
                    Mode::Sessions => main.map(|r| self.render_sessions(&r, cx)).unwrap_or_else(|| lab_ui::note("No data", cx).into_any_element()),
                    Mode::Locks => {
                        let waits = main.unwrap_or_default();
                        let mut d = div().flex().flex_col().gap_4().child(
                            lab_ui::card(cx)
                                .child(lab_ui::section_title(format!("Lock waits ({})", waits.rows.len()), cx))
                                .child(if waits.rows.is_empty() {
                                    lab_ui::note("No session is waiting on a lock right now.", cx).into_any_element()
                                } else {
                                    let red = tw("red-500");
                                    let hl = move |_: usize, c: usize| (c == 4).then_some(red);
                                    lab_ui::text_table("lock-waits", &waits.columns, &waits.text_rows(), 200, Some(&hl), cx)
                                }),
                        );
                        if let Some(all) = extra {
                            let amber = tw("amber-500");
                            let granted_idx = all.column_index("granted");
                            let rows = all.text_rows();
                            let rows2 = rows.clone();
                            let hl = move |r: usize, _: usize| granted_idx.and_then(|g| rows2.get(r).and_then(|row| row[g].as_deref())).filter(|g| *g == "false").map(|_| amber);
                            d = d.child(lab_ui::card(cx).child(lab_ui::section_title(format!("All locks ({})", all.rows.len()), cx)).child(lab_ui::text_table("all-locks", &all.columns, &rows, 500, Some(&hl), cx)));
                        }
                        d.into_any_element()
                    }
                    Mode::TopQueries => match main {
                        Some(r) => self.render_top(&r, cx),
                        None => lab_ui::card(cx)
                            .child(lab_ui::section_title("Query statistics are not enabled", cx))
                            .child(lab_ui::note(
                                if engine(self.session.driver.kind()) == Some(Engine::Postgres) {
                                    "Add pg_stat_statements to shared_preload_libraries (restart required), then run: CREATE EXTENSION pg_stat_statements;"
                                } else {
                                    "Enable performance_schema and the statements_digest consumer."
                                },
                                cx,
                            ))
                            .when(engine(self.session.driver.kind()) == Some(Engine::Postgres), |d| {
                                d.child(Button::new("enable-pss").outline().size(ButtonSize::Sm).label("Try CREATE EXTENSION").on_click(cx.listener(|this, _, _, cx| {
                                    let driver = this.session.driver.clone();
                                    let task = runtime::spawn(async move { driver.execute("CREATE EXTENSION IF NOT EXISTS pg_stat_statements", 1).await });
                                    cx.spawn(async move |this, cx| {
                                        let r = task.await;
                                        this.update(cx, |this, cx| {
                                            if let Err(e) = r {
                                                rexa_ui::toast::error(format!("{e:#}"), cx);
                                            }
                                            this.load(cx);
                                        })
                                        .ok();
                                    })
                                    .detach();
                                })))
                            })
                            .into_any_element(),
                    },
                },
            }
        };
        outer.child(inner.child(body))
    }
}

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-features-monitor", |spec, session, _window, cx| {
        let TabSpec::View { view, .. } = spec else { return None };
        let mode = match view.as_str() {
            "database-sessions" => Mode::Sessions,
            "database-locks" => Mode::Locks,
            "database-top-queries" => Mode::TopQueries,
            _ => return None,
        };
        Some(cx.new(|cx| MonitorView::new(session, mode, cx)).into())
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_statements() {
        assert_eq!(cancel_sql(Engine::Postgres, "42", false).unwrap(), "SELECT pg_cancel_backend(42)");
        assert_eq!(cancel_sql(Engine::MySql, "7", true).unwrap(), "KILL 7");
        assert!(cancel_sql(Engine::Postgres, "1; DROP TABLE x", true).is_err());
    }

    #[test]
    fn placeholders() {
        assert_eq!(placeholders_to_params("SELECT * FROM t WHERE a = $1 AND b = $12 AND c = '$1'"), "SELECT * FROM t WHERE a = :p1 AND b = :p12 AND c = '$1'");
        assert_eq!(placeholders_to_params("SELECT ? , ?"), "SELECT :p1 , :p2");
    }
}
