use super::*;
use rexa_local_studio::Manager;
use std::sync::LazyLock;

pub(super) static SERVERS: LazyLock<Manager> = LazyLock::new(Manager::default);

fn root() -> std::path::PathBuf {
    rexa_store::app_data_dir().join("rexadb-studio")
}

pub(crate) fn restore(cx: &mut App) {
    let task = rexa_core::runtime::spawn(async { SERVERS.restore(&root()).await });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            if let Err(e) = result {
                rexa_ui::toast::error(format!("Could not restore local workspaces: {e}"), cx);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

impl WorkspaceSection {
    pub(crate) fn show_create(&mut self, cx: &mut Context<Self>) {
        self.mode = LoginMode::Create;
        self.totp_step = false;
        self.temp_token.clear();
        self.set_add_page(true, cx);
    }

    fn create_local(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = Self::val(&self.local_name, cx);
        let email = Self::val(&self.admin_email, cx);
        let password = Self::val(&self.admin_password, cx);
        self.admin_password
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.busy = true;
        cx.notify();
        let task = rexa_core::runtime::spawn(async move {
            SERVERS.create(&root(), name, email, password).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| {
                let created = result.is_ok();
                match result {
                    Ok(s) => {
                        let saved = add(WorkspaceInfo {
                            studio_url: s.url.clone(),
                            studio_token: s.token.clone(),
                            user_id: s.user.clone(),
                            name: s.name,
                        });
                        if let Err(e) = set_config(&s.url, &s.token, &s.user) {
                            rexa_ui::toast::warning(
                                format!("Workspace created, but activation failed: {e}"),
                                cx,
                            );
                        } else {
                            if saved {
                                rexa_ui::toast::success(
                                    "Local workspace created and connected",
                                    cx,
                                );
                            } else {
                                rexa_ui::toast::warning(
                                    "Workspace created, but sign-in could not be saved",
                                    cx,
                                );
                            }
                        }
                    }
                    Err(e) => {
                        rexa_ui::toast::error(e.to_string(), cx);
                    }
                }
                this.update(cx, |s, cx| {
                    s.busy = false;
                    if created {
                        s.set_add_page(false, cx);
                    }
                    cx.notify();
                })
                .ok();
                cx.refresh_windows();
            });
        })
        .detach();
    }

    pub(super) fn render_create(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let ready = !Self::val(&self.local_name, cx).trim().is_empty()
            && Self::val(&self.admin_email, cx).contains('@')
            && Self::val(&self.admin_password, cx).chars().count() >= 8;
        div()
            .w_full()
            .max_w(px(396.))
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap_1()
                    .mb_2()
                    .child(
                        gpui::svg()
                            .path("ui/workspace-create.svg")
                            .text_color(t.foreground)
                            .w(px(184.))
                            .h(px(84.))
                            .mb_2(),
                    )
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Create a workspace"),
                    )
                    .child(
                        div()
                            .tw_text_xs()
                            .text_color(with_alpha(t.foreground, 0.65))
                            .child("Run a local workspace on this computer only."),
                    ),
            )
            .child(Self::field(
                "Workspace name",
                TextInput::new(&self.local_name)
                    .h(36.)
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            ))
            .child(Self::field(
                "Admin email",
                TextInput::new(&self.admin_email)
                    .h(36.)
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            ))
            .child(Self::field(
                "Admin password",
                PasswordInput::new("ws-admin-password", &self.admin_password)
                    .disabled(self.busy)
                    .into_any_element(),
                cx,
            ))
            .child(
                div().mt_1().child(
                    Button::new("ws-create-submit")
                        .w_full()
                        .label(if self.busy {
                            "Creating…"
                        } else {
                            "Create workspace"
                        })
                        .disabled(!ready || self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.create_local(window, cx))),
                ),
            )
            .child(
                div().flex().justify_center().child(
                    Button::new("ws-create-join")
                        .ghost()
                        .size(ButtonSize::Sm)
                        .label("Join an existing workspace")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.mode = LoginMode::Invite;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    pub(super) fn toggle_server(&mut self, url: String, start: bool, cx: &mut Context<Self>) {
        self.busy = true;
        cx.notify();
        let endpoint = url.clone();
        let task =
            rexa_core::runtime::spawn(async move { SERVERS.set_running(&endpoint, start).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            cx.update(|cx| {
                if let Err(e) = result {
                    rexa_ui::toast::error(e.to_string(), cx);
                } else if !start && active_config().is_some_and(|a| a.0 == url) {
                    deactivate();
                }
                this.update(cx, |s, cx| {
                    s.busy = false;
                    cx.notify();
                })
                .ok();
                cx.refresh_windows();
            });
        })
        .detach();
    }

    /// Opens the sign-in form with this server's address filled in.
    pub(super) fn sign_in_local(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        self.url.update(cx, |s, cx| s.set_value(url, window, cx));
        self.password.update(cx, |s, cx| s.set_value("", window, cx));
        self.mode = LoginMode::Login;
        self.totp_step = false;
        self.set_add_page(true, cx);
    }
}
