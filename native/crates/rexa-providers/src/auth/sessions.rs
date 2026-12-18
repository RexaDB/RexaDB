//! Auth Sessions, laid out like the Users screen: title header, a toolbar
//! (search, status filter, refresh, sort) and a five-column `DataTable`.

use super::neon_users::relative_date;
use super::{is_neon, on_refresh, ui, user_avatar, AuthUser};
use crate::common::Grid;
use crate::data_table::{Column, DataTable, Row, TableState};
use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, SharedString, Window};
use rexa_core::Session;
use rexa_ui::widgets::{Icon, InputEvent, InputState};
use rexa_ui::{
    with_alpha, ActiveTokens, Align, Button, ButtonSize, DropdownMenu, IconName, MenuItem, Select,
    SelectOption, Spinner, TextInput, Tooltip, Tw,
};
use std::sync::Arc;

const SESSIONS_LIMIT: usize = 200;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    All,
    Active,
    Expired,
}

impl Status {
    const OPTIONS: [(Self, &'static str, &'static str); 3] =
        [(Self::All, "all", "All"), (Self::Active, "active", "Active"), (Self::Expired, "expired", "Expired")];
}

const SORT_OPTIONS: [(&str, &str, &str, &str); 5] = [
    ("active", "Last active", "oldest first", "newest first"),
    ("user", "User", "A to Z", "Z to A"),
    ("status", "Status", "expired first", "active first"),
    ("device", "Device", "A to Z", "Z to A"),
    ("ip", "IP address", "A to Z", "Z to A"),
];

#[derive(Clone, Debug, Default, PartialEq)]
struct AuthSession {
    id: String,
    user_id: String,
    name: Option<String>,
    email: Option<String>,
    avatar_url: Option<String>,
    created: Option<chrono::DateTime<chrono::Local>>,
    last_active: Option<chrono::DateTime<chrono::Local>>,
    expires: Option<chrono::DateTime<chrono::Local>>,
    ip: Option<String>,
    user_agent: Option<String>,
}

impl AuthSession {
    fn from_row(g: &Grid, r: &[String]) -> Self {
        let opt = |c: &str| Some(g.get(r, c).trim().to_string()).filter(|v| !v.is_empty() && v != "NULL");
        let created = opt("created_at").as_deref().and_then(ui::parse_ts);
        AuthSession {
            id: g.get(r, "id").to_string(),
            user_id: g.get(r, "user_id").to_string(),
            name: opt("user_name"),
            email: opt("user_email"),
            avatar_url: opt("user_avatar"),
            last_active: opt("refreshed_at").as_deref().and_then(ui::parse_ts).or(created),
            created,
            expires: opt("not_after").as_deref().and_then(ui::parse_ts),
            ip: opt("ip"),
            user_agent: opt("user_agent"),
        }
    }

    fn active(&self) -> bool {
        self.expires.is_none_or(|e| e > chrono::Local::now())
    }

    fn device(&self) -> String {
        describe_user_agent(self.user_agent.as_deref().unwrap_or(""))
    }
}

fn sessions_query(neon: bool) -> String {
    if neon {
        return format!(
            "SELECT s.id, s.\"userId\" AS user_id, s.\"createdAt\" AS created_at, s.\"updatedAt\" AS refreshed_at, \
             s.\"expiresAt\" AS not_after, s.\"ipAddress\" AS ip, s.\"userAgent\" AS user_agent, \
             u.name AS user_name, u.email AS user_email, u.image AS user_avatar \
             FROM neon_auth.session s LEFT JOIN neon_auth.\"user\" u ON u.id = s.\"userId\" \
             ORDER BY s.\"updatedAt\" DESC NULLS LAST LIMIT {SESSIONS_LIMIT};"
        );
    }
    format!(
        "SELECT s.id, s.user_id, s.created_at, COALESCE(s.refreshed_at, s.updated_at) AS refreshed_at, s.not_after, \
         host(s.ip) AS ip, s.user_agent, \
         COALESCE(u.raw_user_meta_data->>'full_name', u.raw_user_meta_data->>'name') AS user_name, \
         COALESCE(u.email, u.phone) AS user_email, \
         COALESCE(u.raw_user_meta_data->>'avatar_url', u.raw_user_meta_data->>'picture') AS user_avatar \
         FROM auth.sessions s LEFT JOIN auth.users u ON u.id = s.user_id \
         ORDER BY COALESCE(s.refreshed_at, s.updated_at, s.created_at) DESC NULLS LAST LIMIT {SESSIONS_LIMIT};"
    )
}

/// "Chrome on macOS" from a user-agent string; tools like `node` or `curl`
/// keep their own name.
fn describe_user_agent(ua: &str) -> String {
    let ua = ua.trim();
    if ua.is_empty() {
        return "Unknown device".into();
    }
    let has = |s: &str| ua.contains(s);
    let browser = if has("Edg/") {
        Some("Edge")
    } else if has("OPR/") || has("Opera") {
        Some("Opera")
    } else if has("Firefox/") || has("FxiOS/") {
        Some("Firefox")
    } else if has("Chrome/") || has("CriOS/") {
        Some("Chrome")
    } else if has("Safari/") && has("Version/") {
        Some("Safari")
    } else {
        None
    };
    let os = if has("iPhone") || has("iPad") || has("iOS") {
        Some("iOS")
    } else if has("Android") {
        Some("Android")
    } else if has("Windows") {
        Some("Windows")
    } else if has("Mac OS X") || has("Macintosh") {
        Some("macOS")
    } else if has("CrOS") {
        Some("ChromeOS")
    } else if has("Linux") {
        Some("Linux")
    } else {
        None
    };
    match (browser, os) {
        (Some(b), Some(o)) => format!("{b} on {o}"),
        (Some(b), None) => b.into(),
        (None, Some(o)) => o.into(),
        (None, None) => ua.split(['/', ' ']).next().unwrap_or(ua).to_string(),
    }
}

pub struct AuthSessionsView {
    session: Arc<Session>,
    neon: bool,
    sessions: Vec<AuthSession>,
    loading: bool,
    error: Option<String>,
    search: Entity<InputState>,
    status: Status,
    table: Entity<TableState>,
}

impl AuthSessionsView {
    pub(super) fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search by user, IP, device or session ID"));
        cx.subscribe(&search, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let table = cx.new(|_| TableState { sort: Some(("active", false)), ..TableState::default() });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        on_refresh("auth-sessions", cx, Self::refresh);
        let neon = is_neon(&session);
        let mut this = Self { session, neon, sessions: Vec::new(), loading: false, error: None, search, status: Status::All, table };
        this.refresh(cx);
        this
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = None;
        cx.notify();
        let sql = sessions_query(self.neon);
        let driver = self.session.driver.clone();
        ui::run(cx, async move { Ok(Grid::from_result(driver.execute(&sql, SESSIONS_LIMIT).await?)) }, |this, r, _| {
            this.loading = false;
            match r {
                Ok(g) => this.sessions = g.rows.iter().map(|r| AuthSession::from_row(&g, r)).collect(),
                Err(e) => this.error = Some(ui::err_text(&e)),
            }
        });
    }

    fn filtered(&self, cx: &App) -> Vec<&AuthSession> {
        let q = self.search.read(cx).value().trim().to_lowercase();
        self.sessions
            .iter()
            .filter(|s| match self.status {
                Status::All => true,
                Status::Active => s.active(),
                Status::Expired => !s.active(),
            })
            .filter(|s| {
                q.is_empty()
                    || [Some(&s.id), Some(&s.user_id), s.name.as_ref(), s.email.as_ref(), s.ip.as_ref()]
                        .into_iter()
                        .flatten()
                        .any(|v| v.to_lowercase().contains(&q))
                    || s.device().to_lowercase().contains(&q)
            })
            .collect()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let search = TextInput::new(&self.search)
            .h(28.)
            .xs()
            .bg(t.studio_bg)
            .prefix(Icon::new(IconName::Search).size(px(14.)).text_color(t.muted_foreground));
        let search = if self.search.read(cx).value().is_empty() {
            search
        } else {
            search.suffix(
                Button::new("auth-sessions-clear-search")
                    .ghost()
                    .size(ButtonSize::IconXs)
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, win, cx| this.search.update(cx, |s, cx| s.set_value("", win, cx)))),
            )
        };
        let weak = cx.entity().downgrade();
        let status = Select::new("auth-sessions-status")
            .small()
            .xs()
            .w(px(96.))
            .bg(t.studio_bg)
            .options(Status::OPTIONS.map(|(_, key, label)| SelectOption::new(key, label)))
            .value(Status::OPTIONS.iter().find(|(v, _, _)| *v == self.status).map(|(_, key, _)| *key))
            .on_change(move |key, _, cx| {
                if let Some((value, _, _)) = Status::OPTIONS.into_iter().find(|(_, k, _)| *k == key.as_ref()) {
                    let _ = weak.update(cx, |this, cx| {
                        this.status = value;
                        cx.notify();
                    });
                }
            });
        let sort = self.table.read(cx).sort;
        let sort_label = sort
            .and_then(|(key, _)| SORT_OPTIONS.iter().find(|(k, _, _, _)| *k == key))
            .map_or("Last active", |(_, label, _, _)| *label);
        let table = self.table.clone();
        let sort_menu = DropdownMenu::new("auth-sessions-sort")
            .align(Align::End)
            .trigger(
                Button::new("auth-sessions-sort-button")
                    .outline()
                    .size(ButtonSize::Sm)
                    .icon(IconName::ChevronsUpDown)
                    .label(format!("Sort: {sort_label}")),
            )
            .menu(move |mut menu, _, _| {
                menu = menu.w(224.);
                for (key, title, ascending, descending) in SORT_OPTIONS {
                    for (asc, direction) in [(false, descending), (true, ascending)] {
                        let table = table.clone();
                        menu = menu.item(MenuItem::radio(format!("{title} · {direction}"), sort == Some((key, asc))).on_select(
                            move |_, cx| {
                                table.update(cx, |state, cx| {
                                    state.sort = Some((key, asc));
                                    cx.notify();
                                })
                            },
                        ));
                    }
                }
                menu
            });
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .px_6()
            .pb_3()
            .child(div().w_full().max_w(px(320.)).min_w_0().child(search))
            .child(status)
            .child(
                Button::new("auth-sessions-refresh")
                    .outline()
                    .size(ButtonSize::Sm)
                    .icon(IconName::RefreshCw)
                    .label("Refresh")
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(div().ml_auto().child(sort_menu))
    }

    fn table(&self, sessions: &[&AuthSession], cx: &App) -> impl IntoElement {
        let t = cx.tokens();
        let searching = !self.search.read(cx).value().trim().is_empty();
        let empty = if self.loading && self.sessions.is_empty() {
            Spinner::new(24.).into_any_element()
        } else if let Some(error) = &self.error {
            div().tw_text_xs().text_color(t.muted_foreground).child(error.clone()).into_any_element()
        } else {
            let (title, message) = if searching {
                ("No sessions found", "There are currently no sessions based on the filters applied")
            } else {
                match self.status {
                    Status::All => ("No sessions", "Nobody is signed in to your project right now"),
                    Status::Active => ("No active sessions", "There are no active sessions. Change the status filter to see expired ones."),
                    Status::Expired => ("No expired sessions", "There are no expired sessions. Change the status filter to see active ones."),
                }
            };
            div()
                .py_8()
                .text_center()
                .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().mt_1().tw_text_xs().text_color(t.muted_foreground).child(message))
                .into_any_element()
        };
        DataTable::new("auth-sessions", &self.table)
            .fill()
            .columns([
                Column::new("user", "User").fr(1.4).sortable(),
                Column::new("status", "Status").fr(0.6).sortable(),
                Column::new("device", "Device").fr(0.9).sortable(),
                Column::new("ip", "IP address").fr(0.8).sortable(),
                Column::new("active", "Last active").fr(0.8).right().sortable(),
                Column::new("id", "Session ID").fr(1.0).sortable(),
            ])
            .rows(sessions.iter().map(|s| session_row(s, cx)))
            .empty(empty)
    }
}

fn dated(date: Option<chrono::DateTime<chrono::Local>>, prefix: &str) -> AnyElement {
    let cell = div().min_w_0().truncate().child(date.as_ref().map(relative_date).unwrap_or_else(|| "—".into()));
    match date {
        Some(d) => Tooltip::new(format!("{prefix}{}", d.format("%b %-d, %Y, %-I:%M %p"))).child(cell).into_any_element(),
        None => cell.into_any_element(),
    }
}

fn session_row(s: &AuthSession, cx: &App) -> Row {
    let t = cx.tokens();
    let label = s.name.clone().or_else(|| s.email.clone()).unwrap_or_else(|| "Unknown user".into());
    let initials = label
        .split(|c: char| c.is_whitespace() || "@._-".contains(c))
        .filter_map(|p| p.chars().next())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect::<String>();
    let initials = if initials.is_empty() { "U".into() } else { initials };
    let user = AuthUser { display_name: label.clone(), avatar_url: s.avatar_url.clone(), email: s.email.clone(), ..AuthUser::default() };
    let avatar = user_avatar(&user, 32., move || div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).child(initials.clone()).into_any_element(), cx);
    let secondary = if s.name.is_some() { s.email.clone() } else { None }.unwrap_or_else(|| s.user_id.clone());
    let active = s.active();
    let success = t.var_or("--success", rexa_ui::tw("emerald-500"));
    let device = s.device();
    let device_cell = div().min_w_0().truncate().child(device.clone());
    let device_cell = match &s.user_agent {
        Some(ua) => Tooltip::new(ua.clone()).child(device_cell).into_any_element(),
        None => device_cell.into_any_element(),
    };
    let id = s.id.clone();
    Row::new(s.id.clone())
        .sort("user", label.clone())
        .sort("status", i64::from(active))
        .sort("device", device)
        .sort("ip", s.ip.clone().unwrap_or_default())
        .sort("active", s.last_active.map_or(i64::MIN, |d| d.timestamp_millis()))
        .sort("id", s.id.clone())
        .cell(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap_3()
                .child(avatar)
                .child(
                    div()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(label))
                        .child(div().truncate().tw_text_xs().text_color(t.muted_foreground).child(secondary)),
                ),
        )
        .cell(
            div()
                .tw_rounded_md()
                .border_1()
                .px_2()
                .py(px(2.))
                .tw_text_xs()
                .whitespace_nowrap()
                .map(|d| {
                    if active {
                        d.border_color(with_alpha(success, 0.2)).bg(with_alpha(success, 0.1)).text_color(success)
                    } else {
                        d.border_color(t.border).bg(t.muted).text_color(t.muted_foreground)
                    }
                })
                .child(if active { "Active" } else { "Expired" }),
        )
        .cell(device_cell)
        .cell(
            div()
                .min_w_0()
                .truncate()
                .font_family(rexa_ui::MONO)
                .tw_text_xs()
                .text_color(if s.ip.is_some() { t.foreground } else { t.muted_foreground })
                .child(s.ip.clone().unwrap_or_else(|| "—".into())),
        )
        .cell(dated(s.last_active, "Last active "))
        .cell(
            div()
                .flex()
                .min_w_0()
                .w_full()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .font_family(rexa_ui::MONO)
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .child(SharedString::from(s.id.clone())),
                )
                .child(
                    Tooltip::new("Copy session ID").child(
                        Button::new(SharedString::from(format!("auth-session-copy-{}", s.id)))
                            .ghost()
                            .size(ButtonSize::IconXs)
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| ui::copy(id.clone(), "Session ID copied", cx)),
                    ),
                ),
        )
}

impl Render for AuthSessionsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let sessions = self.filtered(cx);
        let header = div()
            .px_6()
            .pt_5()
            .pb_4()
            .child(div().tw_text_xl().font_weight(FontWeight::SEMIBOLD).child("Sessions"))
            .child(div().mt_1().tw_text_sm().text_color(t.muted_foreground).child(if self.neon {
                "See who is signed in to your Neon Auth project, and from where."
            } else {
                "See who is signed in to your Supabase project, and from where."
            }));
        let status = if let Some(err) = &self.error {
            format!("Unable to refresh sessions: {err}")
        } else if self.loading {
            "Refreshing sessions…".into()
        } else {
            format!("Showing {} of {} sessions", sessions.len(), self.sessions.len())
        };
        let table = self.table(&sessions, cx);
        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(t.background)
            .text_color(t.foreground)
            .child(header)
            .child(self.toolbar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .mx_6()
                    .mb_3()
                    .child(div().flex_1().min_h_0().child(table))
                    .child(
                        div()
                            .flex()
                            .h_8()
                            .flex_shrink_0()
                            .items_center()
                            .justify_between()
                            .gap_4()
                            .px_3()
                            .tw_text_xs()
                            .text_color(t.muted_foreground)
                            .child(div().min_w_0().truncate().when(self.error.is_some(), |d| d.text_color(t.destructive)).child(status))
                            .when(self.sessions.len() >= SESSIONS_LIMIT, |d| {
                                d.child(div().flex_shrink_0().child(format!("Showing the {SESSIONS_LIMIT} most recent sessions")))
                            }),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::describe_user_agent;

    #[test]
    fn user_agents() {
        let mac_chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
        assert_eq!(describe_user_agent(mac_chrome), "Chrome on macOS");
        let iphone_safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1";
        assert_eq!(describe_user_agent(iphone_safari), "Safari on iOS");
        assert_eq!(describe_user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/131.0 Safari/537.36 Edg/131.0"), "Edge on Windows");
        assert_eq!(describe_user_agent("node"), "node");
        assert_eq!(describe_user_agent("curl/8.4.0"), "curl");
        assert_eq!(describe_user_agent(""), "Unknown device");
    }
}
