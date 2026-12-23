mod data;
mod index;
use crate::cloud_auth;
use gpui::{div, prelude::*, px, AppContext, Context, Entity, FontWeight, Window};
use gpui_component::{input::InputState, Icon};
pub use index::check_sync;
use rexa_store::{ConnectionRow, Store};
use rexa_ui::data_table::{Column, DataTable, Row, TableState};
use rexa_ui::{with_alpha, ActiveTokens, Button, ButtonSize, IconName, PasswordInput, Tw};
use std::collections::BTreeSet;
use zeroize::Zeroizing;

enum Outcome {
    Saved,
    Listed(Vec<data::Row>),
    Preview(Vec<data::Item>),
    Restored(usize),
    Deleted,
}
#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Save,
    List,
    Unlock,
    Restore,
    Delete,
}

type Identify = fn(&str, &str) -> (String, Option<&'static str>);

pub struct Page {
    table: Entity<TableState>,
    identify: Identify,
    single: Option<(String, Option<&'static str>)>,
    account: Option<cloud_auth::CloudUser>,
    avatar: Option<std::sync::Arc<gpui::Image>>,
    local: Vec<ConnectionRow>,
    rows: Vec<data::Row>,
    inventory: Option<index::Inventory>,
    preview: Vec<data::Item>,
    pass: Entity<InputState>,
    confirm: Entity<InputState>,
    selected: BTreeSet<usize>,
    mode: Mode,
    index: usize,
    busy: bool,
    error: String,
    notice: String,
}
impl Page {
    pub fn new(
        window: &mut Window,
        identify: Identify,
        avatar: Option<std::sync::Arc<gpui::Image>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let account = cloud_auth::signed_in_user().filter(|_| {
            crate::persist::local_get(crate::profile::LOCAL_MODE_KEY).as_deref() != Some("1")
        });
        let table = cx.new(|_| TableState {
            sort: None,
            page: 1,
        });
        cx.observe(&table, |_, _, cx| cx.notify()).detach();
        let mut page = Self {
            table,
            identify,
            single: None,
            account,
            avatar,
            local: vec![],
            rows: vec![],
            inventory: None,
            preview: vec![],
            pass: cx.new(|cx| InputState::new(window, cx).masked(true)),
            confirm: cx.new(|cx| InputState::new(window, cx).masked(true)),
            selected: BTreeSet::new(),
            mode: Mode::Save,
            index: 0,
            busy: false,
            error: String::new(),
            notice: String::new(),
        };
        page.load_local();
        page.refresh_index(cx);
        page
    }
    fn refresh_index(&mut self, cx: &mut Context<Self>) {
        let Some(user) = &self.account else {
            return;
        };
        let owner = user.id.clone();
        let task = rexa_core::runtime::spawn(async move {
            let rows = data::list(&owner).await?;
            index::Inventory::read(&owner, &rows)
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                if !s.busy && s.mode == Mode::Save {
                    s.inventory = result.ok();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn load_local(&mut self) {
        match Store::open().and_then(|s| s.connection_rows()) {
            Ok(rows) => self.local = rows,
            Err(_) => self.error = "Could not load saved connections.".into(),
        }
    }
    fn reset(&mut self, mode: Mode, w: &mut Window, cx: &mut Context<Self>) {
        self.table.update(cx, |state, _| state.reset_page());
        self.mode = mode;
        self.error.clear();
        self.notice.clear();
        self.preview.clear();
        self.selected.clear();
        self.pass = cx.new(|cx| InputState::new(w, cx).masked(true));
        self.confirm = cx.new(|cx| InputState::new(w, cx).masked(true));
        cx.notify();
    }
    fn submit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(account) = &self.account else { return };
        let owner = account.id.clone();
        let mode = self.mode;
        let pass = Zeroizing::new(self.pass.read(cx).value().to_string());
        let fail = if mode == Mode::Save && pass.trim().chars().count() < 12 {
            Some("Use at least 12 characters.")
        } else if mode == Mode::Save && self.confirm.read(cx).value().as_ref() != pass.as_str() {
            Some("Passphrases don’t match.")
        } else if mode == Mode::Unlock && pass.is_empty() {
            Some("Enter the backup passphrase.")
        } else {
            None
        };
        if let Some(msg) = fail {
            self.error = msg.into();
            cx.notify();
            return;
        }
        let vault = rexa_core::credential_vault(cx);
        let rows = if self.single.is_some() {
            self.local.clone()
        } else if mode == Mode::Save {
            self.selected
                .iter()
                .map(|i| self.local[*i].clone())
                .collect()
        } else {
            vec![]
        };
        let items = std::mem::take(&mut self.preview)
            .into_iter()
            .enumerate()
            .filter_map(|(i, item)| self.selected.contains(&i).then_some(item))
            .collect();
        let id = self
            .rows
            .get(self.index)
            .map(|row| row.id.clone())
            .unwrap_or_default();
        self.reset(mode, w, cx);
        self.busy = true;
        let task = rexa_core::runtime::spawn(async move {
            Ok(match mode {
                Mode::Save => {
                    data::save(&owner, &pass, rows, vault.as_deref()).await?;
                    Outcome::Saved
                }
                Mode::List => Outcome::Listed(data::list(&owner).await?),
                Mode::Unlock => Outcome::Preview(data::preview(&owner, &pass, id.parse()?).await?),
                Mode::Delete => {
                    data::delete(&owner, id.parse()?).await?;
                    Outcome::Deleted
                }
                Mode::Restore => {
                    Outcome::Restored(data::restore(&owner, items, vault.as_deref()).await?)
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |s, cx| {
                s.busy = false;
                if matches!(
                    &result,
                    Ok(Outcome::Saved | Outcome::Deleted | Outcome::Restored(_))
                ) {
                    rexa_core::emit_studio(rexa_core::StudioEvent::ProfileChanged, cx);
                }
                match result {
                    Ok(Outcome::Saved) => {
                        s.refresh_index(cx);
                        s.notice =
                            "Encrypted backup saved. See Restore for your backup history.".into()
                    }
                    Ok(Outcome::Listed(rows)) => {
                        s.inventory = s
                            .account
                            .as_ref()
                            .and_then(|u| index::Inventory::read(&u.id, &rows).ok());
                        s.rows = rows;
                    }
                    Ok(Outcome::Preview(items)) => {
                        if s.rows[s.index].ids.is_empty() {
                            s.rows[s.index].ids =
                                items.iter().filter_map(|item| item.sync_id).collect();
                            s.inventory = s
                                .account
                                .as_ref()
                                .and_then(|u| index::Inventory::read(&u.id, &s.rows).ok());
                        }
                        s.preview = items;
                        s.mode = Mode::Restore;
                    }
                    Ok(Outcome::Deleted) => {
                        s.rows.remove(s.index);
                        s.inventory = s
                            .account
                            .as_ref()
                            .and_then(|u| index::Inventory::read(&u.id, &s.rows).ok());
                        s.mode = Mode::List;
                        s.notice = "Cloud copy deleted. Local connections are unchanged.".into();
                    }
                    Ok(Outcome::Restored(n)) => {
                        s.mode = Mode::Save;
                        s.load_local();
                        s.refresh_index(cx);
                        s.notice = format!("Restored {n} connections to this device.");
                    }
                    Err(e) => {
                        if mode == Mode::Restore {
                            s.mode = Mode::Unlock;
                            s.load_local()
                        }
                        s.error = e.to_string()
                    }
                }
                cx.notify()
            })
            .ok();
        })
        .detach()
    }
}
impl Render for Page {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.single.is_some() {
            return self.connection_dialog(window, cx).into_any_element();
        }
        let t = cx.tokens().clone();
        let mode = self.mode;
        let save = mode == Mode::Save;
        let muted = |text: String| {
            div()
                .tw_text_sm()
                .text_color(t.muted_foreground)
                .child(text)
        };
        let panel = || {
            div()
                .flex()
                .flex_col()
                .rounded_xl()
                .border_1()
                .border_color(t.border)
                .bg(t.card)
                .overflow_hidden()
        };
        let narrow = f32::from(window.viewport_size().width) < 800.;
        let action = |id: &'static str| {
            Button::new(id).ghost().colors(
                t.foreground,
                with_alpha(t.foreground, 0.84),
                t.background,
            )
        };
        let hint = |text: &str| {
            div()
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(t.muted_foreground)
                .child(text.to_owned())
        };
        let mut tabs = div()
            .flex()
            .gap(px(2.))
            .p(px(3.))
            .rounded(px(10.))
            .bg(with_alpha(t.foreground, 0.045))
            .border_1()
            .border_color(t.border);
        for (label, icon, target, active) in [
            ("Back up", "icons/cloud-upload.svg", Mode::Save, save),
            ("Restore", "icons/cloud-download.svg", Mode::List, !save),
        ] {
            tabs =
                tabs.child(
                    div()
                        .id(label)
                        .w(px(112.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(px(7.))
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(active, |d| {
                            d.bg(if t.dark { t.muted } else { t.background })
                                .border_1()
                                .border_color(with_alpha(t.foreground, 0.09))
                        })
                        .when(!active, |d| d.text_color(with_alpha(t.foreground, 0.68)))
                        .when(!self.busy && !active, |d| {
                            d.cursor_pointer().hover(|h| {
                                h.text_color(t.foreground)
                                    .bg(with_alpha(t.foreground, 0.05))
                            })
                        })
                        // GPUI only paints SVGs with an explicit foreground.
                        .child(gpui::svg().path(icon).size_4().flex_shrink_0().text_color(
                            if active {
                                t.foreground
                            } else {
                                with_alpha(t.foreground, 0.68)
                            },
                        ))
                        .child(label)
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.busy || (s.mode == Mode::Save && target == Mode::Save) {
                                return;
                            }
                            s.reset(target, w, cx);
                            if target == Mode::List {
                                s.submit(w, cx)
                            } else {
                                s.load_local();
                                s.refresh_index(cx);
                            }
                        })),
                );
        }
        let mut body = div()
            .mx_auto()
            .w_full()
            .max_w(px(988.))
            .px_6()
            .py_8()
            .flex()
            .flex_col()
            .gap_5()
            .tw_text_sm()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("back")
                            .ghost()
                            .icon(IconName::ArrowLeft)
                            .label("Connections")
                            .disabled(self.busy)
                            .on_click(|_, _, cx| {
                                rexa_core::navigate(rexa_core::Route::Connections, cx)
                            }),
                    )
                    .when_some(self.account.as_ref(), |d, account| {
                        let email = account.email.as_deref().unwrap_or_default();
                        let avatar_size = 18.;
                        let avatar = match &self.avatar {
                            Some(image) => gpui::img(image.clone())
                                .size(px(avatar_size))
                                .flex_shrink_0()
                                .rounded_full()
                                .object_fit(gpui::ObjectFit::Cover)
                                .into_any_element(),
                            None => rexa_ui::FallbackAvatar::new(
                                account.name.as_deref().unwrap_or(email).to_owned(),
                                avatar_size,
                            )
                            .into_any_element(),
                        };
                        d.child(
                            div()
                                .flex()
                                .min_w_0()
                                .items_center()
                                .gap(px(7.))
                                .child(avatar)
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .line_height(px(avatar_size))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(with_alpha(t.foreground, 0.8))
                                        .truncate()
                                        .child(email.to_owned()),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .flex_1()
                            .child(
                                div()
                                    .text_size(px(26.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Cloud sync"),
                            )
                            .child(muted(
                                self.inventory.as_ref().map(|inv|inv.summary()).unwrap_or_else(||"Save encrypted connections and restore them on another device.".into()),
                            ))
                            .when(self.account.is_some(), |d| {
                                d.child(div().flex().mt_2().child(tabs))
                            }),
                    )
                    .when(!narrow, |d| {
                        d.child(div().w(px(182.)).child(crate::artwork::illustration(
                            include_str!("../../../assets/ui/connection-backup.svg"),
                            cx,
                        )))
                    }),
            );
        if self.account.is_none() {
            body=body.child(panel().p_5().gap_3().child("Access your connections on another device").child(muted("Sign in to save or restore encrypted copies. Your local connections stay here.".into())).child(action("login").label("Sign in to RexaDB").on_click(|_,_,cx|rexa_core::navigate(rexa_core::Route::Auth,cx))));
        } else {
            if self.busy {
                body = body.child(panel().p_5().child(match mode {
                    Mode::Save => "Encrypting and saving…",
                    Mode::List => "Loading backups…",
                    Mode::Unlock => "Unlocking backup…",
                    Mode::Restore => "Restoring connections…",
                    Mode::Delete => "Deleting cloud copy…",
                }));
            } else {
                if mode == Mode::List {
                    let mut list = panel();
                    if !self.rows.is_empty() {
                        list=list.child(muted("Match IDs with the other device. Unlock to see names and choose connections.".into()).p_3().border_b_1().border_color(t.border));
                    }
                    if self.rows.is_empty() && self.error.is_empty() {
                        list = list.child(
                            muted(
                                "No backups yet. Save one from a device with connections.".into(),
                            )
                            .p_5(),
                        )
                    }
                    for (i, row) in self.rows.iter().enumerate() {
                        let date = row
                            .updated_at
                            .chars()
                            .take(19)
                            .collect::<String>()
                            .replace('T', " ");
                        list = list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .p_3()
                                .border_b_1()
                                .border_color(t.border)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap_2()
                                        .child(
                                            div()
                                                .font_weight(FontWeight::MEDIUM)
                                                .child(date + " UTC"),
                                        )
                                        .when(row.ids.is_empty(), |d| {
                                            d.child(muted(format!(
                                                "Backup #{} · Unlock to see connections",
                                                row.id.chars().take(8).collect::<String>()
                                            )))
                                        })
                                        .children(row.ids.iter().map(|id| {
                                            let state = match &self.inventory {
                                                Some(inv) if inv.here.contains(id) => {
                                                    "On this device"
                                                }
                                                Some(_) => "Available to restore",
                                                None => "Encrypted",
                                            };
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_3()
                                                .child(div().tw_text_xs().child(format!(
                                                    "#{}",
                                                    &id.simple().to_string()[..8]
                                                )))
                                                .child(muted(state.to_owned()).tw_text_xs())
                                        })),
                                )
                                .child(
                                    Button::new(("unlock", i))
                                        .outline()
                                        .label("Unlock")
                                        .on_click(cx.listener(move |s, _, w, cx| {
                                            s.index = i;
                                            s.reset(Mode::Unlock, w, cx)
                                        })),
                                )
                                .child(
                                    Button::new(("delete", i)).ghost().label("Delete").on_click(
                                        cx.listener(move |s, _, w, cx| {
                                            s.index = i;
                                            s.reset(Mode::Delete, w, cx)
                                        }),
                                    ),
                                ),
                        );
                    }
                    body = body.child(list);
                } else {
                    if !save {
                        body = body.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(format!(
                                    "Backup from {}",
                                    self.rows[self.index]
                                        .updated_at
                                        .chars()
                                        .take(19)
                                        .collect::<String>()
                                        .replace('T', " ")
                                ))
                                .child(
                                    Button::new("cancel")
                                        .ghost()
                                        .label("Back to backups")
                                        .on_click(
                                            cx.listener(|s, _, w, cx| s.reset(Mode::List, w, cx)),
                                        ),
                                ),
                        );
                    }
                    if mode == Mode::Delete {
                        body = body.child(
                            panel()
                                .p_4()
                                .gap_2()
                                .child("Permanently delete this cloud copy?")
                                .child(muted(
                                    "Connections on this device will stay intact.".into(),
                                )),
                        );
                    }
                    let column_header = || div().flex().items_center().h(px(28.)).flex_shrink_0();
                    let mut layout = div()
                        .flex()
                        .items_start()
                        .gap_5()
                        .when(narrow, |d| d.flex_col());
                    if save || mode == Mode::Restore {
                        let items: Vec<_> = if save {
                            self.local
                                .iter()
                                .map(|r| {
                                    (
                                        &r.conn.name,
                                        r.conn.kind.as_str(),
                                        &r.conn.connection_string,
                                        false,
                                    )
                                })
                                .collect()
                        } else {
                            self.preview
                                .iter()
                                .map(|r| {
                                    (
                                        &r.name,
                                        r.connection_type.as_deref().unwrap_or_default(),
                                        &r.connection_string,
                                        r.sync_id.is_some_and(|id| {
                                            self.inventory
                                                .as_ref()
                                                .is_some_and(|inv| inv.here.contains(&id))
                                        }),
                                    )
                                })
                                .collect()
                        };
                        let allowed: BTreeSet<_> = items
                            .iter()
                            .enumerate()
                            .filter_map(|(i, (_, _, _, skip))| (!skip).then_some(i))
                            .collect();
                        let all = !allowed.is_empty() && self.selected == allowed;
                        let count = items.len();
                        let weak = cx.entity().downgrade();
                        let rows =
                            items
                                .into_iter()
                                .enumerate()
                                .map(|(i, (name, kind, url, skip))| {
                                    let checked = self.selected.contains(&i);
                                    let badge = if save {
                                        self.inventory.as_ref().and_then(|inv| {
                                            inv.local.get(&self.local[i].conn.id).map(
                                                |(id, _, saved)| {
                                                    let state = if *saved && inv.cloud.contains(id)
                                                    {
                                                        "Synced"
                                                    } else {
                                                        "Not synced"
                                                    };
                                                    format!(
                                                        "{state} · #{}",
                                                        &id.simple().to_string()[..8]
                                                    )
                                                },
                                            )
                                        })
                                    } else {
                                        self.preview[i]
                                            .sync_id
                                            .map(|id| format!("#{}", &id.simple().to_string()[..8]))
                                    };
                                    let (provider, path) = (self.identify)(kind, url);
                                    let check = div()
                                        .size_4()
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(with_alpha(t.foreground, 0.36))
                                        .when(checked, |d| {
                                            d.bg(t.foreground).child(
                                                Icon::new(IconName::Check)
                                                    .size_3()
                                                    .text_color(t.background),
                                            )
                                        })
                                        .when(skip, |d| d.opacity(0.35));
                                    let row = Row::new(format!("connection-{i}"))
                                        .sort("name", name.clone())
                                        .sort("provider", provider.clone())
                                        .cell(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap_3()
                                                .pl_2()
                                                .min_w_0()
                                                .w_full()
                                                .child(check)
                                                .child(
                                                    div()
                                                        .size_5()
                                                        .flex_shrink_0()
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .child(provider_mark(path, 18., &t)),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .child(name.clone()),
                                                )
                                                .when_some(badge, |d, label| {
                                                    d.child(hint(&label).flex_shrink_0().pr_2())
                                                })
                                                .when(skip, |d| d.opacity(0.6)),
                                        )
                                        .cell(
                                            hint(if skip {
                                                "Already on device"
                                            } else if !save
                                                && self
                                                    .local
                                                    .iter()
                                                    .any(|row| row.conn.name == *name)
                                            {
                                                "Restore as copy"
                                            } else {
                                                &provider
                                            })
                                            .pr_2()
                                            .truncate(),
                                        );
                                    if skip {
                                        return row;
                                    }
                                    let weak = weak.clone();
                                    // Sort and page display order independently of the original connection indices.
                                    row.on_click(move |_, cx| {
                                        weak.update(cx, |s, cx| {
                                            if s.busy || s.mode != mode {
                                                return;
                                            }
                                            if !s.selected.insert(i) {
                                                s.selected.remove(&i);
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                    })
                                });
                        let table = DataTable::new("backup-connections", &self.table)
                            .columns([
                                Column::new("name", "Connection").fr(1.).sortable(),
                                Column::new("provider", "Provider")
                                    .px(152.)
                                    .right()
                                    .sortable(),
                            ])
                            .rows(rows)
                            .empty(muted("No saved connections on this device.".into()))
                            .paginate(7, "connections");
                        let toolbar = column_header()
                            .justify_between()
                            .child(hint(&format!(
                                "{} of {count} selected",
                                self.selected.len()
                            )))
                            .child(
                                Button::new("all")
                                    .ghost()
                                    .size(ButtonSize::Sm)
                                    .disabled(allowed.is_empty())
                                    .label(if all { "Clear selection" } else { "Select all" })
                                    .on_click(cx.listener(move |s, _, _, cx| {
                                        s.selected = if all {
                                            BTreeSet::new()
                                        } else {
                                            allowed.clone()
                                        };
                                        cx.notify();
                                    })),
                            );
                        layout = layout.child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .when(narrow, |d| d.w_full())
                                .when(!narrow, |d| d.flex_1().min_w_0())
                                .child(toolbar)
                                .child(table),
                        );
                    }
                    let form_column = div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when(
                            narrow || mode == Mode::Unlock || mode == Mode::Delete,
                            |d| d.w_full(),
                        )
                        .when(!narrow && (save || mode == Mode::Restore), |d| {
                            d.w(px(334.)).flex_shrink_0()
                        });
                    let mut form = panel().w_full().p_5().gap_4();
                    if save || mode == Mode::Unlock {
                        form=form.when(!save, |d|d.child(div().flex().items_center().gap_2().font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::new(IconName::Lock).size_4()).child("Unlock backup")))
                            .child(hint(if save{"Names and credentials are encrypted here. Database contents stay out of the backup."}else{"Enter the passphrase you used to save this backup."}))
                            .child(div().flex().flex_col().gap_2().child(div().flex().justify_between().child("Passphrase").when(save,|d|d.child(hint("12+ characters")))).child(PasswordInput::new("backup-pass",&self.pass)))
                            .when(save,|d|d.child(div().flex().flex_col().gap_2().child("Confirm passphrase").child(PasswordInput::new("backup-repeat",&self.confirm)))
                                .child(hint("Keep this passphrase safe. RexaDB can’t recover it.")));
                    } else if mode == Mode::Restore {
                        form = form.child("Restore to this device").child(hint(
                            "Matching IDs are skipped. Duplicate names are restored as separate copies.",
                        ));
                    }
                    let label = match mode {
                        Mode::Save => "Encrypt and save",
                        Mode::Unlock => "Unlock and preview",
                        Mode::Restore => "Restore selected",
                        Mode::Delete => "Delete cloud backup",
                        _ => "",
                    };
                    let submit = if mode == Mode::Delete {
                        Button::new("submit").destructive()
                    } else {
                        action("submit")
                    };
                    let form = form.child(
                        submit
                            .w_full()
                            .label(label)
                            .disabled((save || mode == Mode::Restore) && self.selected.is_empty())
                            .on_click(cx.listener(|s, _, w, cx| s.submit(w, cx))),
                    );
                    layout = layout.child(
                        form_column
                            .when(save, |d| d.child(column_header().child(hint("Encryption"))))
                            .child(form),
                    );
                    body = body.child(layout);
                }
            }
            if !self.error.is_empty() {
                body = body
                    .child(div().text_color(t.destructive).child(self.error.clone()))
                    .child(
                        Button::new("reauth")
                            .ghost()
                            .label("Sign in again")
                            .on_click(|_, _, cx| rexa_core::navigate(rexa_core::Route::Auth, cx)),
                    )
            }
            if !self.notice.is_empty() {
                body = body.child(panel().p_3().child(self.notice.clone()))
            }
        }
        div()
            .id("cloud-backup-page")
            .size_full()
            .overflow_y_scroll()
            .bg(t.background)
            .text_color(t.foreground)
            .child(body)
            .into_any_element()
    }
}

/// Keep this dialog scoped to the clicked connection, including after a retry.
pub fn open_connection_backup(id: i64, identify: Identify, cx: &mut gpui::App) {
    let view = std::cell::OnceCell::new();
    rexa_ui::open_dialog(cx, move |w, cx| {
        let entity = view.get_or_init(|| {
            cx.new(|cx| {
                let mut page = Page::new(w, identify, None, cx);

                page.local.retain(|row| row.conn.id == id);
                page.single = Some(
                    page.local
                        .first()
                        .map(|row| identify(&row.conn.kind, &row.conn.connection_string))
                        .unwrap_or_default(),
                );
                page
            })
        });
        rexa_ui::Dialog::new()
            .max_w(630.)
            .padding(0.)
            .gap(0.)
            .child(entity.clone())
    });
}
impl Page {
    fn connection_dialog(&self, w: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let done = !self.notice.is_empty();
        let signed_in = self.account.is_some();
        let narrow = f32::from(w.viewport_size().width) < 620.;
        let hint = |text: &str| {
            div()
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(t.muted_foreground)
                .child(text.to_owned())
        };
        let mut info = div()
            .flex()
            .flex_col()
            .justify_center()
            .gap_4()
            .p_5()
            .bg(with_alpha(t.foreground, 0.035))
            .border_color(t.border)
            .when(!narrow, |d| {
                d.w(px(222.))
                    .flex_shrink_0()
                    .border_r_1()
                    .child(crate::artwork::illustration(
                        include_str!("../../../assets/ui/connection-backup.svg"),
                        cx,
                    ))
            })
            .when(narrow, |d| d.border_b_1());
        if let (Some(row), Some((provider, mark))) = (self.local.first(), self.single.as_ref()) {
            let symbol = provider_mark(*mark, 23., &t);
            info = info.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .size_8()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(symbol),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .truncate()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(row.conn.name.clone()),
                            )
                            .child(hint(provider).truncate()),
                    ),
            );
            if let Some(email) = self.account.as_ref().and_then(|a| a.email.as_ref()) {
                info = info.child(
                    div()
                        .border_t_1()
                        .border_color(t.border)
                        .pt_3()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(hint("Cloud account"))
                        .child(div().text_size(px(12.)).truncate().child(email.clone())),
                );
            }
        }
        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .justify_center()
            .gap_4()
            .p_6();
        let title = if done {
            "Backup saved"
        } else if self.busy {
            "Saving backup…"
        } else {
            "Cloud sync"
        };
        let desc = if self.local.is_empty() {
            "This connection is no longer available."
        } else if done {
            "Open Cloud sync → Restore on your other device and enter your passphrase."
        } else if !signed_in {
            "Sign in to save this connection and restore it on another device."
        } else if self.busy {
            "Encrypting your connection on this device."
        } else {
            "Save settings and credentials. Database contents are excluded."
        };
        body = body.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_size(px(19.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(hint(desc)),
        );
        if !self.local.is_empty() && signed_in && !done && !self.busy {
            let field = || {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
            };
            body = body
                .child(
                    field()
                        .child(
                            div()
                                .flex()
                                .justify_between()
                                .items_center()
                                .child("Passphrase")
                                .child(hint("12+ characters")),
                        )
                        .child(PasswordInput::new("single-pass", &self.pass)),
                )
                .child(
                    field()
                        .child("Confirm passphrase")
                        .child(PasswordInput::new("single-repeat", &self.confirm)),
                )
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(
                            Icon::new(IconName::KeyRound)
                                .size(px(14.))
                                .mt(px(2.))
                                .text_color(t.muted_foreground),
                        )
                        .child(
                            hint("You’ll need this passphrase to restore.")
                                .min_w_0()
                                .flex_1(),
                        ),
                );
        }
        if !self.error.is_empty() {
            body = body.child(hint(&self.error).text_color(t.destructive))
        }
        let mut footer = div()
            .flex()
            .justify_end()
            .items_center()
            .gap_2()
            .pt_1()
            .child(
                Button::new("dismiss-backup")
                    .ghost()
                    .label(if done || self.local.is_empty() {
                        "Done"
                    } else {
                        "Cancel"
                    })
                    .disabled(self.busy)
                    .on_click(|_, _, cx| rexa_ui::close_top(cx)),
            );
        if !done && !self.local.is_empty() {
            footer = footer.child(if signed_in {
                Button::new("backup-one")
                    .ghost()
                    .colors(t.foreground, with_alpha(t.foreground, 0.84), t.background)
                    .icon(IconName::Lock)
                    .label(if self.busy {
                        "Saving…"
                    } else {
                        "Encrypt and save"
                    })
                    .disabled(self.busy)
                    .on_click(cx.listener(|s, _, w, cx| s.submit(w, cx)))
            } else {
                Button::new("backup-login")
                    .ghost()
                    .colors(t.foreground, with_alpha(t.foreground, 0.84), t.background)
                    .label("Sign in")
                    .on_click(|_, _, cx| {
                        rexa_ui::close_top(cx);
                        rexa_core::navigate(rexa_core::Route::Auth, cx)
                    })
            });
        }
        div()
            .id("single-backup")
            .max_h(w.viewport_size().height - px(48.))
            .overflow_y_scroll()
            .rounded_lg()
            .child(
                div()
                    .flex()
                    .tw_text_sm()
                    .when(narrow, |d| d.flex_col())
                    .child(info)
                    .child(body.child(footer)),
            )
    }
}

fn provider_mark(mark: Option<&'static str>, size: f32, t: &rexa_ui::Tokens) -> gpui::AnyElement {
    match mark {
        Some(path)
            if path.starts_with("brand/")
                || matches!(
                    path,
                    "providers/postgresql-brand.svg" | "providers/cloudflare.svg"
                ) =>
        {
            gpui::svg()
                .path(path)
                .size(px(size))
                .text_color(t.foreground)
                .into_any_element()
        }
        Some(path) => gpui::img(path)
            .grayscale(true)
            .rounded(px(4.))
            .size(px(size))
            .object_fit(gpui::ObjectFit::Contain)
            .into_any_element(),
        None => Icon::new(IconName::Database)
            .size(px(size))
            .text_color(t.foreground)
            .into_any_element(),
    }
}
