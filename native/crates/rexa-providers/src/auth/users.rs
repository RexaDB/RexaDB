//! The Users tab, shared by Neon Auth and Supabase Auth.

use super::{email_ok, provider_name, ui, user_avatar, AuthUser, AuthUsersView, AUTH_USERS_LIMIT};
use crate::data_table::{Column, DataTable, Row};
use gpui::{
    div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, SharedString, WeakEntity, Window,
};
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{
    with_alpha, ActiveTokens, Align, Button, ButtonSize, Dialog, DropdownMenu, IconName, Label,
    MenuItem, Select, SelectOption, Spinner, TextInput, Toast, Tooltip, Tw,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Status {
    All,
    Verified,
    Unverified,
}

impl Status {
    const OPTIONS: [(Self, &'static str, &'static str); 3] = [
        (Self::All, "all", "All"),
        (Self::Verified, "verified", "Verified"),
        (Self::Unverified, "unverified", "Unverified"),
    ];

    pub(super) fn matches(self, verified: bool) -> bool {
        self == Self::All || (self == Self::Verified) == verified
    }
}

const SORT_OPTIONS: [(&str, &str, &str, &str); 5] = [
    ("created", "Created", "oldest first", "newest first"),
    ("user", "User", "A to Z", "Z to A"),
    ("status", "Status", "unverified first", "verified first"),
    ("method", "Sign-in method", "A to Z", "Z to A"),
    ("id", "User ID", "A to Z", "Z to A"),
];

impl AuthUsersView {
    pub(super) fn render_users(&self, users: &[AuthUser], cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let add = if self.neon { self.neon_add_button(cx) } else { self.supabase_add_menu(cx) };
        let header = div()
            .flex()
            .items_start()
            .justify_between()
            .gap_4()
            .px_6()
            .pt_5()
            .pb_4()
            .child(
                div()
                    .min_w_0()
                    .child(
                        div()
                            .tw_text_xl()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Users"),
                    )
                    .child(
                        div()
                            .mt_1()
                            .tw_text_sm()
                            .text_color(t.muted_foreground)
                            .child(if self.neon {
                                "Manage users who have signed up for your Neon Auth project."
                            } else {
                                "Manage users who have signed up for your Supabase project."
                            }),
                    ),
            )
            .child(div().flex_shrink_0().child(add));
        let searching = !self.search.read(cx).value().trim().is_empty();
        let delete = (!self.neon).then(|| cx.entity().downgrade());
        let status = if let Some(err) = &self.error {
            format!("Unable to refresh users: {err}")
        } else if self.loading {
            "Refreshing users…".into()
        } else {
            format!("Showing {} of {} users", users.len(), self.users.len())
        };

        div()
            .size_full()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(t.studio_bg)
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
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(self.users_table(users, searching, delete, cx)),
                    )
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
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .when(self.error.is_some(), |d| d.text_color(t.destructive))
                                    .child(status),
                            )
                            .when(self.users.len() >= AUTH_USERS_LIMIT, |d| {
                                d.child(div().flex_shrink_0().child(format!(
                                    "Showing the {AUTH_USERS_LIMIT} most recent users"
                                )))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn neon_add_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let can_add = crate::neon::pointer(&self.session).is_some();
        let add = Button::new("neon-auth-add")
            .size(ButtonSize::Sm)
            .icon(IconName::UserPlus)
            .label("Add user")
            .disabled(!can_add || self.busy)
            .on_click(cx.listener(|this, _, window, cx| this.open_neon_user_dialog(window, cx)));
        if can_add {
            add.into_any_element()
        } else {
            Tooltip::new("User creation is not available through the Neon database connection.")
                .child(add)
                .into_any_element()
        }
    }

    fn supabase_add_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let weak = cx.entity().downgrade();
        DropdownMenu::new("auth-add")
            .align(Align::End)
            .trigger(
                Button::new("auth-add-button")
                    .size(ButtonSize::Sm)
                    .icon(IconName::UserPlus)
                    .label("Add user")
                    .icon_end(IconName::ChevronDown)
                    .disabled(self.busy),
            )
            .menu(move |menu, _, _| {
                let (invite, create) = (weak.clone(), weak.clone());
                menu.w(176.)
                    .item(MenuItem::new("Send invitation").icon(IconName::Mail).on_select(move |window, cx| {
                        invite.update(cx, |this, cx| this.open_user_dialog(true, window, cx)).ok();
                    }))
                    .item(MenuItem::new("Create new user").icon(IconName::UserPlus).on_select(move |window, cx| {
                        create.update(cx, |this, cx| this.open_user_dialog(false, window, cx)).ok();
                    }))
            })
            .into_any_element()
    }

    fn toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let search = TextInput::new(&self.search)
            .h(28.)
            .xs()
            .bg(t.studio_bg)
            .prefix(
                Icon::new(IconName::Search)
                    .size(px(14.))
                    .text_color(t.muted_foreground),
            );
        let search = if self.search.read(cx).value().is_empty() {
            search
        } else {
            search.suffix(
                Button::new("neon-auth-clear-search")
                    .ghost()
                    .size(ButtonSize::IconXs)
                    .icon(IconName::X)
                    .on_click(cx.listener(|this, _, win, cx| {
                        this.search.update(cx, |s, cx| s.set_value("", win, cx));
                    })),
            )
        };

        let weak = cx.entity().downgrade();
        let status = Select::new("neon-auth-status")
            .small()
            .xs()
            .w(px(96.))
            .bg(t.studio_bg)
            .options(Status::OPTIONS.map(|(_, key, label)| SelectOption::new(key, label)))
            .value(
                Status::OPTIONS
                    .iter()
                    .find(|(value, _, _)| *value == self.status)
                    .map(|(_, key, _)| *key),
            )
            .on_change(move |key, _, cx| {
                if let Some((value, _, _)) = Status::OPTIONS
                    .into_iter()
                    .find(|(_, option, _)| *option == key.as_ref())
                {
                    let _ = weak.update(cx, |this, cx| {
                        this.status = value;
                        cx.notify();
                    });
                }
            });

        let sort = self.table.read(cx).sort;
        let sort_label = sort
            .and_then(|(key, _)| SORT_OPTIONS.iter().find(|(k, _, _, _)| *k == key))
            .map_or("Created", |(_, label, _, _)| *label);
        let table = self.table.clone();
        let sort_menu = DropdownMenu::new("neon-auth-sort")
            .align(Align::End)
            .trigger(
                Button::new("neon-auth-sort-button")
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
                        menu = menu.item(
                            MenuItem::radio(
                                format!("{title} · {direction}"),
                                sort == Some((key, asc)),
                            )
                            .on_select(move |_, cx| {
                                table.update(cx, |state, cx| {
                                    state.sort = Some((key, asc));
                                    cx.notify();
                                })
                            }),
                        );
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
                Button::new("neon-auth-refresh")
                    .outline()
                    .size(ButtonSize::Sm)
                    .icon(IconName::RefreshCw)
                    .label("Refresh")
                    .disabled(self.loading)
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
            .child(div().ml_auto().child(sort_menu))
    }

    fn users_table(&self, users: &[AuthUser], searching: bool, delete: Option<WeakEntity<Self>>, cx: &App) -> impl IntoElement {
        let empty = if self.loading && self.users.is_empty() {
            Spinner::new(24.).into_any_element()
        } else if let Some(error) = &self.error {
            div()
                .tw_text_xs()
                .text_color(cx.tokens().muted_foreground)
                .child(error.clone())
                .into_any_element()
        } else {
            let (title, message) = if searching {
                (
                    "No users found",
                    "There are currently no users based on the filters applied",
                )
            } else {
                match self.status {
                    Status::All => ("No users in your project", "There are currently no users who signed up to your project"),
                    Status::Verified => ("No verified users", "There are currently no verified users in your project. Change the status filter to see the other accounts."),
                    Status::Unverified => ("No unverified users", "There are currently no unverified users in your project. Change the status filter to see the other accounts."),
                }
            };
            div()
                .py_8()
                .text_center()
                .child(
                    div()
                        .tw_text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(title),
                )
                .child(
                    div()
                        .mt_1()
                        .tw_text_xs()
                        .text_color(cx.tokens().muted_foreground)
                        .child(message),
                )
                .into_any_element()
        };

        DataTable::new("auth-users", &self.table)
            .fill()
            .columns([
                Column::new("user", "User").fr(1.4).sortable(),
                Column::new("status", "Status").fr(0.7).sortable(),
                Column::new("method", "Sign-in method").fr(0.8).sortable(),
                Column::new("created", "Created").fr(0.8).right().sortable(),
                Column::new("id", "User ID").fr(1.1).sortable(),
            ])
            .rows(users.iter().map(|user| user_row(user, delete.clone(), cx)))
            .empty(empty)
    }

    fn open_neon_user_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || crate::neon::pointer(&self.session).is_none() {
            return;
        }
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Jane Doe"));
        self.email.update(cx, |s, cx| s.set_value("", window, cx));
        self.form_errors = (None, None);
        let view = cx.entity().downgrade();
        let email = self.email.clone();
        self.dialog = Some(rexa_ui::open_dialog(cx, move |_, cx| {
            let Some(view) = view.upgrade() else {
                return Dialog::new();
            };
            let this = view.read(cx);
            let busy = this.busy;
            let error = this.form_errors.0.clone();
            let t = cx.tokens().clone();
            let field = |label, state: &Entity<InputState>, icon| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(Label::new(label))
                    .child(
                        TextInput::new(state)
                            .disabled(busy)
                            .prefix(Icon::new(icon).size(px(18.)).text_color(t.muted_foreground)),
                    )
            };
            let name_input = name.clone();
            Dialog::new().max_w(440.).title("Create a new user")
                .description("Add a user to this branch’s Neon Auth directory. They sign in with the branch’s configured auth providers.")
                .child(
                    div().flex().flex_col().gap_4().py_4()
                        .child(
                            field("Email address", &email, IconName::Mail)
                                .children(error.map(|error| div().tw_text_sm().text_color(t.destructive).child(error))),
                        )
                        .child(field("Name (optional)", &name, IconName::User)),
                )
                .footer(
                    div().flex().justify_end().gap_2()
                        .child(Button::new("neon-user-cancel").outline().label("Cancel").disabled(busy)
                            .on_click(|_, _, cx| rexa_ui::close_top(cx)))
                        .child(Button::new("neon-user-create").label(if busy { "Creating…" } else { "Create user" })
                            .disabled(busy).on_click(move |_, _, cx| {
                                let name = name_input.read(cx).value().trim().to_string();
                                view.update(cx, |this, cx| this.submit_neon_user(name, cx));
                            })),
                )
        }));
        self.email.update(cx, |input, cx| input.focus(window, cx));
    }

    fn submit_neon_user(&mut self, name: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(pointer) = crate::neon::pointer(&self.session) else {
            return;
        };
        let email = self.email.read(cx).value().trim().to_string();
        self.form_errors.0 = if email.is_empty() {
            Some("Email is required".into())
        } else if !email_ok(&email) {
            Some("Must be a valid email address".into())
        } else {
            None
        };
        cx.notify();
        if self.form_errors.0.is_some() {
            return;
        }
        self.busy = true;
        let dialog = self.dialog;
        let request_email = email.clone();
        ui::run(
            cx,
            async move { crate::neon::create_auth_user(&pointer, &request_email, &name).await },
            move |this, result, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        Toast::success(format!("Successfully created user: {email}")).show(cx);
                        if let Some(id) = dialog {
                            rexa_ui::close_overlay(id, cx);
                        }
                        this.refresh(cx);
                    }
                    Err(error) => {
                        Toast::error(format!("Failed to create user: {}", ui::err_text(&error)))
                            .show(cx);
                    }
                }
            },
        );
    }
}

fn user_row(user: &AuthUser, delete: Option<WeakEntity<AuthUsersView>>, cx: &App) -> Row {
    let t = cx.tokens();
    let name = if user.display_name == "—" {
        "Unnamed user"
    } else {
        &user.display_name
    };
    let initials = user
        .display_name
        .split(|c: char| c.is_whitespace() || "@._-".contains(c))
        .filter_map(|part| part.chars().next().filter(|c| *c != '—'))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect::<String>();
    let initials = if initials.is_empty() {
        "U".into()
    } else {
        initials
    };
    let avatar = user_avatar(
        user,
        32.,
        move || {
            div()
                .tw_text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .child(initials.clone())
                .into_any_element()
        },
        cx,
    );
    let status = if user.confirmed {
        "Verified"
    } else {
        "Unverified"
    };
    let success = t.var_or("--success", rexa_ui::tw("emerald-500"));
    let method = sign_in_method(user);
    let created = user.created_raw.as_deref().and_then(ui::parse_ts);
    let created_label = created
        .as_ref()
        .map(relative_date)
        .unwrap_or_else(|| "—".into());
    let created_cell = div().min_w_0().truncate().child(created_label);
    let created_cell = match &created {
        Some(date) => Tooltip::new(date.format("%b %-d, %Y, %-I:%M %p").to_string())
            .child(created_cell)
            .into_any_element(),
        None => created_cell.into_any_element(),
    };
    let uid = user.uid.clone();

    Row::new(user.uid.clone())
        .sort("user", user.display_name.clone())
        .sort("status", i64::from(user.confirmed))
        .sort("method", method.clone())
        .sort(
            "created",
            created.map_or(i64::MIN, |date| date.timestamp_millis()),
        )
        .sort("id", user.uid.clone())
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
                        .child(
                            div()
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .child(name.to_string()),
                        )
                        .child(
                            div()
                                .truncate()
                                .tw_text_xs()
                                .text_color(t.muted_foreground)
                                .child(
                                    user.email
                                        .clone()
                                        .or_else(|| user.phone.clone())
                                        .unwrap_or_else(|| "No email address".into()),
                                ),
                        ),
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
                    if user.confirmed {
                        d.border_color(with_alpha(success, 0.2))
                            .bg(with_alpha(success, 0.1))
                            .text_color(success)
                    } else {
                        d.border_color(t.border)
                            .bg(t.muted)
                            .text_color(t.muted_foreground)
                    }
                })
                .child(status),
        )
        .cell(div().min_w_0().truncate().child(method))
        .cell(created_cell)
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
                        .child(SharedString::from(user.uid.clone())),
                )
                .child(
                    Tooltip::new("Copy user ID").child(
                        Button::new(SharedString::from(format!("neon-copy-id-{}", user.uid)))
                            .ghost()
                            .size(ButtonSize::IconXs)
                            .icon(IconName::Copy)
                            .on_click(move |_, _, cx| ui::copy(uid.clone(), "User ID copied", cx)),
                    ),
                )
                .children(delete.map(|view| {
                    let id = user.uid.clone();
                    let label = user.email.clone().or_else(|| user.phone.clone()).unwrap_or_else(|| "this user".into());
                    Tooltip::new("Delete user").child(
                        Button::new(SharedString::from(format!("auth-delete-{}", user.uid)))
                            .ghost()
                            .size(ButtonSize::IconXs)
                            .icon(IconName::Trash)
                            .on_click(move |_, _, cx| {
                                let (id, label) = (id.clone(), label.clone());
                                view.update(cx, |this, cx| this.delete_user(id, label, cx)).ok();
                            }),
                    )
                })),
        )
}

/// "Email", "GitHub, Google", "Anonymous": how the user signs in.
fn sign_in_method(user: &AuthUser) -> String {
    if user.anonymous {
        return "Anonymous".into();
    }
    let names: Vec<String> = user
        .providers
        .iter()
        .filter(|p| p.as_str() != "unknown")
        .map(|p| p.strip_prefix("custom:").map_or_else(|| provider_name(p), str::to_string))
        .collect();
    match (names.is_empty(), &user.email, &user.phone) {
        (false, _, _) => names.join(", "),
        (true, None, Some(_)) => "Phone".into(),
        _ => "Email".into(),
    }
}

pub(super) fn relative_date(date: &chrono::DateTime<chrono::Local>) -> String {
    let seconds = (chrono::Local::now() - *date).num_seconds();
    let minutes = ((seconds.unsigned_abs() as f64) / 60.).round() as u64;
    let duration = match minutes {
        0 => "less than a minute".into(),
        1 => "1 minute".into(),
        2..=44 => format!("{minutes} minutes"),
        45..=89 => "about 1 hour".into(),
        90..=1439 => format!("about {} hours", (minutes + 30) / 60),
        1440..=2519 => "1 day".into(),
        2520..=43199 => format!("{} days", (minutes + 720) / 1440),
        43200..=86399 => "about 1 month".into(),
        86400..=525599 => format!("{} months", (minutes + 21600) / 43200),
        525600..=788399 => "about 1 year".into(),
        _ => format!("about {} years", (minutes + 262800) / 525600),
    };
    if seconds < 0 {
        format!("in {duration}")
    } else {
        format!("{duration} ago")
    }
}

#[cfg(test)]
mod tests {
    use super::{sign_in_method, AuthUser};

    #[test]
    fn sign_in_methods() {
        let user = |providers: &[&str], email: Option<&str>, phone: Option<&str>, anonymous: bool| AuthUser {
            providers: providers.iter().map(|p| p.to_string()).collect(),
            email: email.map(str::to_string),
            phone: phone.map(str::to_string),
            anonymous,
            ..AuthUser::default()
        };
        assert_eq!(sign_in_method(&user(&["email"], Some("a@b.co"), None, false)), "Email");
        assert_eq!(sign_in_method(&user(&["github", "google"], Some("a@b.co"), None, false)), "GitHub, Google");
        assert_eq!(sign_in_method(&user(&["custom:acme", "SAML"], None, None, false)), "acme, SAML");
        assert_eq!(sign_in_method(&user(&["unknown"], None, Some("+4912"), false)), "Phone");
        assert_eq!(sign_in_method(&user(&[], None, None, true)), "Anonymous");
    }
}
