//! Port of components/studio/redis/{redis-keys-list,redis-keys-header,
//! redis-keys-toolbar,redis-keys-database-select,redis-keys-actions,
//! redis-keys-table}.tsx inside `DbListPage` (db-list-layout.tsx).
//!
//! The studio hook's `redisKeys` (`fetchRedisKeys(cs, { db, limit: 500 })`)
//! and `schemas` (`getRedisDatabases`) are loaded by this view. A key click is
//! `handleTableClick` → a `table` tab (`RedisKeyDetails`); "New Key" is
//! `openCreateKeyTab`.

use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window};
use gpui_component::scroll::ScrollableElement;
use rexa_core::{open_tab, runtime, Session, StudioEvent, TabSpec};
use rexa_drivers::RedisKeyInfo;
use rexa_ui::widgets::{InputEvent, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Align, Button, ButtonSize, DropdownMenu, IconName, MenuItem, Tw};
use std::sync::Arc;

pub struct RedisKeysList {
    session: Arc<Session>,
    keys: Vec<RedisKeyInfo>,
    databases: Vec<String>,
    selected_db: Option<String>,
    search: Entity<InputState>,
    loading: bool,
    _subs: Vec<Subscription>,
}

impl RedisKeysList {
    pub fn new(spec: TabSpec, session: Arc<Session>, db: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search keys"));
        let spec2 = spec.clone();
        let subs = vec![
            cx.subscribe(&search, |_, _, e: &InputEvent, cx| {
                if matches!(e, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.subscribe(&rexa_core::studio_bus(cx), move |this, _, e: &StudioEvent, cx| match e {
                StudioEvent::TabCommand { tab, command } if tab == &spec2 && command == "REFRESH_CURRENT_TAB" => this.load_keys(cx),
                StudioEvent::SchemaChanged => this.load_keys(cx),
                _ => {}
            }),
        ];
        let mut this = Self { session, keys: vec![], databases: vec![], selected_db: db, search, loading: false, _subs: subs };
        this.load_databases(cx);
        this
    }

    fn load_databases(&mut self, cx: &mut Context<Self>) {
        let session = self.session.clone();
        let vault = rexa_core::credential_vault(cx);
        let need_label = self.selected_db.is_none();
        let task = runtime::spawn(async move {
            let dbs = session.driver.databases().await.unwrap_or_default();
            let label = if need_label { Some(super::connection_db_label(session, vault).await) } else { None };
            anyhow::Ok((dbs, label))
        });
        cx.spawn(async move |this, cx| {
            let Ok((dbs, label)) = task.await else { return };
            this.update(cx, |this, cx| {
                this.databases = dbs;
                if let Some(label) = label {
                    this.selected_db = Some(label);
                }
                this.load_keys(cx);
            })
            .ok();
        })
        .detach();
    }

    /// `refreshTablesSidebar` for Redis: `fetchRedisKeys(cs, { db, limit: 500 })`.
    fn load_keys(&mut self, cx: &mut Context<Self>) {
        let Some(db) = self.selected_db.clone() else { return };
        self.loading = true;
        cx.notify();
        let driver = self.session.driver.clone();
        let task = runtime::spawn(async move { driver.redis_keys("*", 500, Some(&db)).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(keys) => this.keys = keys,
                    Err(e) => {
                        this.keys.clear();
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_database(&mut self, db: String, cx: &mut Context<Self>) {
        self.selected_db = Some(db);
        self.load_keys(cx);
    }

    fn db(&self) -> String {
        self.selected_db.clone().unwrap_or_else(|| "db0".into())
    }

    /// RedisKeysHeader
    fn render_header(&self, cx: &App) -> AnyElement {
        let t = cx.tokens();
        div()
            .p_8()
            .pb_4()
            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(rexa_ui::tight("Redis Keys")))
            .child(
                div()
                    .mt_1()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .tw_text_sm()
                    .text_color(t.muted_foreground)
                    .child("Browse keys in")
                    // <code className="bg-muted px-1 rounded"> (inline code inherits text-sm in a monospace face)
                    .child(div().bg(t.muted).px_1().rounded(px(4.)).font_family(rexa_ui::MONO).child(self.db())),
            )
            .into_any_element()
    }

    /// RedisKeysToolbar (database select, search, actions).
    fn render_toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let w = cx.entity().downgrade();
        let selected = self.db();
        let databases = self.databases.clone();
        let db_select = DropdownMenu::new("redis-db-select")
            .align(Align::Start)
            .trigger(
                Button::new("redis-db-trigger").outline().size(ButtonSize::Sm).child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .child(div().opacity(0.5).child("database"))
                        .child(div().text_color(t.foreground).font_weight(FontWeight::MEDIUM).child(rexa_ui::tight(selected.clone()))),
                ),
            )
            .menu(move |m, _, _| {
                let m = m.w(192.);
                if databases.is_empty() {
                    return m.item(MenuItem::new("No databases found").text_xs().text_color(t.muted_foreground));
                }
                databases.iter().fold(m, |m, db| {
                    let (w, db2) = (w.clone(), db.clone());
                    // `bg-primary/10 text-primary` on the selected entry: only the text colour is expressible on MenuItem.
                    let item = MenuItem::new(db.clone()).text_xs().on_select(move |_, cx| {
                        w.update(cx, |s, cx| s.set_database(db2.clone(), cx)).ok();
                    });
                    m.item(if *db == selected { item.text_color(t.primary) } else { item })
                })
            });
        let actions = div()
            .flex()
            .items_center()
            .gap_2()
            .child(Button::new("redis-new-key").outline().size(ButtonSize::Sm).icon(IconName::Plus).label("New Key").on_click(cx.listener(|this, _, _, cx| {
                open_tab(TabSpec::Create { object: "key".into(), schema: this.selected_db.clone() }, cx);
            })))
            // RefreshCw `animate-spin` while loading: static icon, disabled.
            .child(Button::new("redis-refresh").size(ButtonSize::Sm).icon(IconName::RefreshCw).label("Refresh").disabled(self.loading).on_click(cx.listener(|this, _, _, cx| this.load_keys(cx))));
        div()
            .px_8()
            .py_4()
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .flex_1()
                    .child(db_select)
                    .child(div().flex_1().max_w(px(384.)).child(crate::ui::search_box(&self.search, 28., cx))),
            )
            .child(actions)
            .into_any_element()
    }

    /// RedisKeysTable
    fn render_table(&self, keys: Vec<RedisKeyInfo>, search: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let header_cell = |text: &'static str| {
            div().tw_text_xs().font_weight(FontWeight::BOLD).text_color(with_alpha(t.foreground, 0.8)).child(rexa_ui::tracked_text::tracked(text.to_string(), 0.1))
        };
        let db = self.db();
        let empty = keys.is_empty();
        let rows = keys.into_iter().enumerate().map(|(i, entry)| {
            let key = entry.key.clone();
            let db = db.clone();
            let muted = with_alpha(t.muted_foreground, 0.7);
            div()
                .id(SharedString::from(format!("redis-key-row-{i}")))
                .flex()
                .items_center()
                .py_4()
                .px_4()
                .when(i > 0, |d| d.border_t_1().border_color(with_alpha(t.border, 0.6)))
                .cursor_pointer()
                .hover(|d| d.bg(t.studio_row_hover))
                .on_click(move |_, _, cx| open_tab(TabSpec::Table { schema: db.clone(), table: key.clone() }, cx))
                .child(div().flex_1().min_w_0().pr_2().tw_text_xs().font_weight(FontWeight::BOLD).text_color(t.foreground).child(div().truncate().child(rexa_ui::tight(entry.key.clone()))))
                .child(div().w(px(120.)).flex_shrink_0().tw_text_xs().text_color(muted).child(entry.r#type.to_uppercase()))
                .child(div().w(px(120.)).flex_shrink_0().tw_text_xs().text_color(muted).child(format_ttl(entry.ttl_seconds)))
                .child(div().w(px(120.)).flex_shrink_0().tw_text_xs().text_color(muted).child(entry.size.map_or("—".to_string(), |n| n.to_string())))
        });
        let body = div()
            .id("redis-keys-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .children(rows)
            .when(empty, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .py_20()
                        .text_center()
                        .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("No keys found"))
                        .child(div().mt_1().max_w(px(220.)).tw_text_xs().text_color(t.muted_foreground).child(if search.is_empty() {
                            "This database has no keys yet.".to_string()
                        } else {
                            format!("No keys matching \"{search}\"")
                        })),
                )
            });
        div()
            .px_8()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .border_1()
                    .border_color(t.border)
                    .tw_rounded_lg()
                    .bg(with_alpha(t.card, 0.4))
                    .shadow_sm()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .bg(with_alpha(t.muted, 0.3))
                            .border_b_1()
                            .border_color(t.border)
                            .py_3()
                            .px_4()
                            .child(div().flex_1().min_w_0().child(header_cell("Key")))
                            .child(div().w(px(120.)).flex_shrink_0().child(header_cell("Type")))
                            .child(div().w(px(120.)).flex_shrink_0().child(header_cell("TTL")))
                            .child(div().w(px(120.)).flex_shrink_0().child(header_cell("Size"))),
                    )
                    .child(body),
            )
            .child(div().h_8().flex_shrink_0())
            .into_any_element()
    }
}

/// `formatTtl` (redis-keys-table.tsx): no TTL → ∞.
pub fn format_ttl(ttl: Option<i64>) -> String {
    match ttl {
        None => "∞".into(),
        Some(s) if s < 0 => "—".into(),
        Some(s) => rexa_drivers::format_ttl_human(s),
    }
}

impl Render for RedisKeysList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let search = self.search.read(cx).value().to_string();
        let q = search.trim().to_lowercase();
        let filtered: Vec<RedisKeyInfo> = if q.is_empty() { self.keys.clone() } else { self.keys.iter().filter(|k| k.key.to_lowercase().contains(&q)).cloned().collect() };
        let header = self.render_header(cx);
        let toolbar = self.render_toolbar(cx);
        let table = self.render_table(filtered, &search, cx);
        // DbListPage
        div().flex_1().size_full().flex().flex_col().bg(t.studio_bg).overflow_hidden().child(header).child(toolbar).child(table)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ttl_cells() {
        assert_eq!(super::format_ttl(None), "∞");
        assert_eq!(super::format_ttl(Some(90)), "1m 30s");
    }
}
