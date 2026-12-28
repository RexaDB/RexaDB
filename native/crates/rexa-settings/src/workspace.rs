//! Port of the "workspace" section of components/studio/settings-view.tsx and
//! lib/studio-backend/auth-store.ts: saved workspaces (`app_settings.workspace_list`),
//! the active workspace config (`app_settings.studio_backend_config`), and the
//! invite / sign-in (+ TOTP) forms that talk to `<url>/studio-api/api/*` (what
//! the sidecar's /api/studio-proxy forwards to).
mod local;
pub(crate) use local::restore;

use gpui::{div, prelude::*, px, AnyElement, App, AppContext, Context, Entity, FontWeight, SharedString, Window};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::Icon;
use rexa_ui::{with_alpha, ActiveTokens, Align, Button, ButtonSize, DropdownMenu, IconName, MenuItem, PasswordInput, TextInput, Tw};
use serde_json::{json, Value};


pub const WORKSPACE_LIST_KEY: &str = "workspace_list";
pub const STUDIO_CONFIG_KEY: &str = "studio_backend_config";

#[derive(Clone, Debug, PartialEq)]
pub struct WorkspaceInfo {
    pub studio_url: String,
    pub studio_token: String,
    pub user_id: String,
    pub name: String,
}

fn store_json(key: &str) -> Option<Value> {
    rexa_store::Store::open().ok()?.setting(key).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
}

pub fn list() -> Vec<WorkspaceInfo> {
    store_json(WORKSPACE_LIST_KEY)
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|w| {
            Some(WorkspaceInfo {
                studio_url: w.get("studioUrl")?.as_str()?.to_string(),
                studio_token: w.get("studioToken").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                user_id: w.get("userId").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
                name: w.get("name").and_then(|v| v.as_str()).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

fn save_list(list: &[WorkspaceInfo]) -> anyhow::Result<()> {
    let v: Vec<Value> = list.iter().map(|w| json!({"studioUrl": w.studio_url, "studioToken": w.studio_token, "userId": w.user_id, "name": w.name})).collect();
    rexa_store::Store::open()?.set_setting(WORKSPACE_LIST_KEY, &Value::Array(v).to_string())
}

/// `studio_backend_config` → (url, token, userId).
pub fn active_config() -> Option<(String, String, String)> {
    let v = store_json(STUDIO_CONFIG_KEY)?;
    Some((v["studioUrl"].as_str()?.to_string(), v["studioToken"].as_str()?.to_string(), v["userId"].as_str().unwrap_or_default().to_string()))
}

fn set_config(url: &str, token: &str, user: &str) -> anyhow::Result<()> {
    rexa_store::Store::open()?.set_setting(STUDIO_CONFIG_KEY, &json!({"studioUrl": url, "studioToken": token, "userId": user}).to_string())
}

fn clear_config() {
    if let Ok(s) = rexa_store::Store::open() {
        s.delete_setting(STUDIO_CONFIG_KEY).ok();
    }
}

pub fn add(w: WorkspaceInfo) -> bool {
    let mut l = list();
    match l.iter().position(|x| x.studio_url == w.studio_url) {
        Some(i) => l[i] = w,
        None => l.push(w),
    }
    save_list(&l).is_ok()
}

pub fn remove(url: &str) {
    let mut l = list();
    l.retain(|w| w.studio_url != url);
    save_list(&l).ok();
    if active_config().is_some_and(|(u, _, _)| u == url) {
        clear_config();
    }
}

/// disconnectStudioWorkspace (deactivate).
pub fn deactivate() {
    clear_config();
}

/// Reset Everything: disconnectStudioWorkspace + clearAllStudioData.
pub fn forget_all() {
    deactivate();
}

/// switchWorkspace.
pub fn switch(url: &str) -> bool {
    let Some(w) = list().into_iter().find(|w| w.studio_url == url) else { return false };
    if set_config(&w.studio_url, &w.studio_token, &w.user_id).is_err() {
        return false;
    }
    true
}

/// studioApi.{get,post} against the workspace.
async fn studio_api(url: String, token: Option<String>, method: &'static str, path: &'static str, body: Option<Value>) -> anyhow::Result<Value> {
    let client = reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build()?;
    let target = format!("{}/studio-api/api{}", url.trim_end_matches('/'), path);
    let mut req = if method == "POST" { client.post(&target) } else { client.get(&target) };
    if let Some(t) = token {
        req = req.bearer_auth(t);
    }
    if let Some(b) = body {
        req = req.json(&b);
    }
    let resp = req.send().await?;
    let ok = resp.status().is_success();
    let v: Value = resp.json().await.unwrap_or(Value::Null);
    if !ok {
        anyhow::bail!("{}", v.get("error").and_then(|e| e.as_str()).unwrap_or("Studio API error"));
    }
    Ok(v)
}

#[derive(Clone, Copy, PartialEq)]
enum LoginMode {
    Create,
    Invite,
    Login,
}

pub struct WorkspaceSection {
    local_name: Entity<InputState>,
    admin_email: Entity<InputState>,
    admin_password: Entity<InputState>,
    add_page: bool,
    mode: LoginMode,
    totp_step: bool,
    temp_token: String,
    busy: bool,
    url: Entity<InputState>,
    invite: Entity<InputState>,
    name: Entity<InputState>,
    email: Entity<InputState>,
    login_email: Entity<InputState>,
    password: Entity<InputState>,
    totp: Entity<InputState>,
    _subs: Vec<gpui::Subscription>,
}

impl WorkspaceSection {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mk = |ph: &str, v: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>| {
            let (ph, v) = (ph.to_string(), v.to_string());
            cx.new(|cx| InputState::new(window, cx).placeholder(ph).masked(masked).default_value(v))
        };
        let url = mk("http://localhost:3000", "http://localhost:3000", false, window, cx);
        let invite = mk("Paste your invite token", "", true, window, cx);
        let name = mk("Your name", "", false, window, cx);
        let email = mk("you@example.com", "", false, window, cx);
        let login_email = mk("you@example.com", "", false, window, cx);
        let password = mk("Your password", "", true, window, cx);
        let totp = mk("000000", "", false, window, cx);
        let local_name = mk("My workspace", "", false, window, cx);
        let admin_email = mk("you@example.com", "", false, window, cx);
        let admin_password = mk("At least 8 characters", "", true, window, cx);
        let mut subs = Vec::new();
        for s in [&url, &invite, &name, &email, &login_email, &password, &local_name, &admin_email, &admin_password] {
            subs.push(cx.observe(s, |_, _, cx| cx.notify()));
        }
        // TOTP: digits only, max 6.
        subs.push(cx.subscribe_in(&totp, window, |_, s, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Change) {
                let v = s.read(cx).value().to_string();
                let d: String = v.chars().filter(|c| c.is_ascii_digit()).take(6).collect();
                if d != v {
                    s.update(cx, |s, cx| s.set_value(d, window, cx));
                }
                cx.notify();
            }
        }));
        Self { local_name, admin_email, admin_password, add_page: false, mode: LoginMode::Invite, totp_step: false, temp_token: String::new(), busy: false, url, invite, name, email, login_email, password, totp, _subs: subs }
    }

    pub fn set_add_page(&mut self, add: bool, cx: &mut Context<Self>) {
        if !add {
            self.mode = LoginMode::Invite;
            self.totp_step = false;
            self.temp_token.clear();
        }
        self.add_page = add;
        cx.notify();
    }

    fn val(s: &Entity<InputState>, cx: &App) -> String {
        s.read(cx).value().to_string()
    }

    fn base_url(&self, cx: &App) -> String {
        Self::val(&self.url, cx).trim().trim_end_matches('/').to_string()
    }

    /// activateWorkspace + loginSuccess tail.
    fn finish(url: String, token: String, user: String, message: &'static str, this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp) {
        let (u2, t2) = (url.clone(), token.clone());
        let name_task = rexa_core::runtime::spawn(async move { studio_api(u2, Some(t2), "GET", "/studio", None).await });
        cx.spawn(async move |cx| {
            let name = name_task.await.ok().and_then(|v| v["data"]["name"].as_str().map(str::to_string)).unwrap_or_else(|| url.clone());
            cx.update(|cx| {
                set_config(&url, &token, &user).ok();
                if !add(WorkspaceInfo { studio_url: url.clone(), studio_token: token.clone(), user_id: user.clone(), name }) {
                    rexa_ui::toast::warning("Connected but failed to save to workspace list", cx);
                }
                rexa_ui::toast::success(message, cx);
                this.update(cx, |s, cx| {
                    s.busy = false;
                    s.set_add_page(false, cx);
                    cx.notify();
                })
                .ok();
            });
        })
        .detach();
    }

    fn accept_invite(&mut self, cx: &mut Context<Self>) {
        let url = self.base_url(cx);
        let body = json!({"token": Self::val(&self.invite, cx).trim(), "name": Self::val(&self.name, cx).trim(), "email": Self::val(&self.email, cx).trim().to_lowercase()});
        self.busy = true;
        cx.notify();
        let u = url.clone();
        let task = rexa_core::runtime::spawn(async move { studio_api(u, None, "POST", "/invites/accept", Some(body)).await });
        cx.spawn(async move |this, cx| {
            match task.await {
                Ok(v) => {
                    let token = v["data"]["studioToken"].as_str().unwrap_or_default().to_string();
                    let user = v["data"]["userId"].as_str().unwrap_or_default().to_string();
                    Self::finish(url, token, user, "Connected to workspace!", this, cx);
                }
                Err(e) => {
                    cx.update(|cx| {
                        rexa_ui::toast::error(e.to_string(), cx);
                        this.update(cx, |s, cx| {
                            s.busy = false;
                            cx.notify();
                        })
                        .ok();
                    });
                }
            }
        })
        .detach();
    }

    fn login_success(url: String, token: String, this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp) {
        let (u2, t2) = (url.clone(), token.clone());
        let me = rexa_core::runtime::spawn(async move { studio_api(u2, Some(t2), "GET", "/auth/me", None).await });
        cx.spawn(async move |cx| match me.await {
            Ok(v) => {
                let user = v["data"]["id"].as_str().unwrap_or_default().to_string();
                Self::finish(url, token, user, "Connected to workspace via sign-in!", this, cx);
            }
            Err(e) => cx.update(|cx| {
                rexa_ui::toast::error(e.to_string(), cx);
                this.update(cx, |s, cx| {
                    s.busy = false;
                    cx.notify();
                })
                .ok();
            }),
        })
        .detach();
    }

    fn login(&mut self, cx: &mut Context<Self>) {
        let email = Self::val(&self.login_email, cx).trim().to_lowercase();
        let pw = Self::val(&self.password, cx);
        if email.is_empty() || pw.is_empty() {
            return;
        }
        let valid = email.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.') && !email.contains(' '));
        if !valid {
            rexa_ui::toast::error("Please enter a valid email address", cx);
            return;
        }
        let url = self.base_url(cx);
        self.busy = true;
        cx.notify();
        let u = url.clone();
        let task = rexa_core::runtime::spawn(async move { studio_api(u, None, "POST", "/auth/login", Some(json!({"email": email, "password": pw}))).await });
        cx.spawn(async move |this, cx| match task.await {
            Ok(v) if v["data"]["step"] == "totp" && v["data"]["tempToken"].is_string() => cx.update(|cx| {
                this.update(cx, |s, cx| {
                    s.temp_token = v["data"]["tempToken"].as_str().unwrap_or_default().to_string();
                    s.totp_step = true;
                    s.busy = false;
                    cx.notify();
                })
                .ok();
            }),
            Ok(v) if v["data"]["studioToken"].is_string() => {
                let token = v["data"]["studioToken"].as_str().unwrap_or_default().to_string();
                Self::login_success(url, token, this, cx);
            }
            other => cx.update(|cx| {
                rexa_ui::toast::error(other.err().map_or("Unexpected login response.".to_string(), |e| e.to_string()), cx);
                this.update(cx, |s, cx| {
                    s.busy = false;
                    cx.notify();
                })
                .ok();
            }),
        })
        .detach();
    }

    fn verify_totp(&mut self, cx: &mut Context<Self>) {
        let code = Self::val(&self.totp, cx).trim().to_string();
        let url = self.base_url(cx);
        let temp = self.temp_token.clone();
        self.busy = true;
        cx.notify();
        let u = url.clone();
        let task = rexa_core::runtime::spawn(async move { studio_api(u, None, "POST", "/auth/login/totp", Some(json!({"tempToken": temp, "code": code}))).await });
        cx.spawn(async move |this, cx| match task.await {
            Ok(v) if v["data"]["studioToken"].is_string() => {
                let token = v["data"]["studioToken"].as_str().unwrap_or_default().to_string();
                Self::login_success(url, token, this, cx);
            }
            other => cx.update(|cx| {
                rexa_ui::toast::error(other.err().map_or("Unexpected TOTP response.".to_string(), |e| e.to_string()), cx);
                this.update(cx, |s, cx| {
                    s.busy = false;
                    cx.notify();
                })
                .ok();
            }),
        })
        .detach();
    }

    fn field(label: &'static str, input: AnyElement, cx: &App) -> AnyElement {
        div().flex().flex_col().gap(px(6.)).child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(with_alpha(cx.tokens().foreground, 0.82)).child(label)).child(input).into_any_element()
    }

    fn card(cx: &App) -> gpui::Div {
        let t = cx.tokens();
        div().p_4().flex().flex_col().gap_4().tw_rounded_xl().border_1().border_color(t.studio_border).bg(with_alpha(t.studio_bg, 0.5))
    }

    fn render_add(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let body: AnyElement = if self.mode == LoginMode::Create {
            self.render_create(cx)
        } else if self.totp_step {
            let code_len = Self::val(&self.totp, cx).len();
            Self::card(cx)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap_2()
                        .child(Icon::new(IconName::Shield).size_8().text_color(t.primary))
                        .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Two-Factor Authentication"))
                        .child(div().tw_text_xs().text_color(t.muted_foreground).child("Enter the 6-digit code from your authenticator app")),
                )
                .child(TextInput::new(&self.totp).h(40.))
                .child(
                    Button::new("ws-totp")
                        .w_full()
                        .label(if self.busy { "Verifying..." } else { "Verify & Connect" })
                        .disabled(self.busy || code_len != 6)
                        .on_click(cx.listener(|this, _, _, cx| this.verify_totp(cx))),
                )
                .child(
                    div()
                        .id("ws-back-signin")
                        .w_full()
                        .flex()
                        .justify_center()
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .hover(|s| s.text_color(t.foreground))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, w, cx| {
                            this.totp_step = false;
                            this.temp_token.clear();
                            this.totp.update(cx, |s, cx| s.set_value("", w, cx));
                            cx.notify();
                        }))
                        .child("Back to sign in"),
                )
                .into_any_element()
        } else {
            let invite = self.mode == LoginMode::Invite;
            let (title, hint, switch_hint, switch_label, next) = if invite {
                ("Join a workspace", "Use the URL and token from your invitation.", "Already a member?", "Sign in", LoginMode::Login)
            } else {
                ("Sign in to your workspace", "Use the email and password for this workspace.", "Have an invitation?", "Accept invite", LoginMode::Invite)
            };
            let text = |state: &Entity<InputState>| TextInput::new(state).h(36.).into_any_element();
            let mut form = div().w_full().max_w(px(396.)).flex().flex_col().gap_3()
                .child(div().flex().flex_col().items_center().text_center().gap_1().mb_2()
                    .child(gpui::svg().path(if invite { "ui/workspace-letter.svg" } else { "ui/workspace.svg" })
                        .text_color(t.foreground).w(px(184.)).h(px(84.)).mb_2())
                    .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().tw_text_xs().text_color(with_alpha(t.foreground, 0.65)).child(hint)))
                .child(Self::field("Workspace URL", text(&self.url), cx));
            let has_url = !self.base_url(cx).is_empty();
            let submit = if invite {
                form = form
                    .child(Self::field("Invite token", PasswordInput::new("ws-token", &self.invite).into_any_element(), cx))
                    .child(div().flex().flex_wrap().gap_3()
                        .child(div().flex_1().min_w(px(170.)).child(Self::field("Display name", text(&self.name), cx)))
                        .child(div().flex_1().min_w(px(200.)).child(Self::field("Email", text(&self.email), cx))));
                let ready = [&self.invite, &self.name, &self.email].iter().all(|s| !Self::val(s, cx).trim().is_empty());
                Button::new("ws-connect").label(if self.busy { "Joining…" } else { "Join workspace" })
                    .disabled(self.busy || !has_url || !ready)
                    .on_click(cx.listener(|this, _, _, cx| this.accept_invite(cx)))
            } else {
                form = form
                    .child(Self::field("Email", text(&self.login_email), cx))
                    .child(Self::field("Password", PasswordInput::new("ws-password", &self.password).into_any_element(), cx));
                let ready = !Self::val(&self.login_email, cx).trim().is_empty() && !Self::val(&self.password, cx).is_empty();
                Button::new("ws-login").label(if self.busy { "Signing in…" } else { "Sign in" })
                    .disabled(self.busy || !has_url || !ready)
                    .on_click(cx.listener(|this, _, _, cx| this.login(cx)))
            };
            form.child(div().mt_1().child(submit.w_full()))
                .child(div().flex().justify_center().items_center().gap_1().tw_text_xs()
                    .text_color(with_alpha(t.foreground, 0.65)).child(switch_hint)
                    .child(div().id(if invite { "ws-tab-login" } else { "ws-tab-invite" })
                        .text_color(t.foreground).font_weight(FontWeight::MEDIUM)
                        .when(!self.busy, |d| d.cursor_pointer().hover(|s| s.underline())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.mode = next;
                                cx.notify();
                            })))
                        .child(switch_label)))
                .child(div().flex().justify_center().child(Button::new("ws-create-link").ghost().size(ButtonSize::Sm)
                    .icon(IconName::Plus).label("Create local workspace").disabled(self.busy)
                    .on_click(cx.listener(|this,_,_,cx| this.show_create(cx)))))
                .into_any_element()
        };
        body
    }

    fn render_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let saved = list();
        let active_url = active_config().map(|c| c.0);
        let servers = local::SERVERS.list();
        let busy = self.busy;
        let mut rows: Vec<AnyElement> = Vec::new();

        // Saved workspaces, then local servers this app runs that were never signed in to.
        let mut entries: Vec<(String, String, Option<bool>, bool)> = saved
            .iter()
            .map(|ws| (ws.name.clone(), ws.studio_url.clone(), servers.iter().find(|(s, _)| s.url() == ws.studio_url).map(|(_, r)| *r), true))
            .collect();
        entries.extend(servers.iter().filter(|(s, _)| !saved.iter().any(|w| w.studio_url == s.url())).map(|(s, r)| (s.name.clone(), s.url(), Some(*r), false)));

        for (name, url, server, signed_in) in entries {
            let is_active = signed_in && active_url.as_deref() == Some(url.as_str());
            let primary = if !signed_in {
                let endpoint = url.clone();
                if server == Some(true) {
                    Button::new(SharedString::from(format!("ws-login-{url}"))).outline().size(ButtonSize::Sm).label("Sign in").disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| this.sign_in_local(endpoint.clone(), window, cx)))
                } else {
                    Button::new(SharedString::from(format!("ws-start-{url}"))).outline().size(ButtonSize::Sm).label("Start").disabled(busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_server(endpoint.clone(), true, cx)))
                }
            } else if is_active {
                Button::new(SharedString::from(format!("ws-deact-{url}"))).outline().size(ButtonSize::Sm).label("Disconnect").on_click(cx.listener(|_, _, _, cx| {
                    deactivate();
                    rexa_ui::toast::success("Switched to local connections", cx);
                    cx.notify();
                }))
            } else if server == Some(false) {
                let endpoint = url.clone();
                Button::new(SharedString::from(format!("ws-start-{url}"))).outline().size(ButtonSize::Sm).label("Start").disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_server(endpoint.clone(), true, cx)))
            } else {
                let target = url.clone();
                Button::new(SharedString::from(format!("ws-switch-{url}"))).outline().size(ButtonSize::Sm).label("Connect").disabled(busy).on_click(cx.listener(move |_, _, _, cx| {
                    if switch(&target) {
                        rexa_ui::toast::success("Connected to workspace", cx);
                        rexa_core::navigate(rexa_core::Route::Connections, cx);
                    } else {
                        rexa_ui::toast::error("Failed to connect to workspace", cx);
                    }
                    cx.notify();
                }))
            };

            let weak = cx.entity().downgrade();
            let target = url.clone();
            let menu = DropdownMenu::new(SharedString::from(format!("ws-menu-{url}")))
                .align(Align::End)
                .trigger_with({
                    let (muted, hover, fg) = (t.muted_foreground, with_alpha(t.foreground, 0.08), t.foreground);
                    let id = SharedString::from(format!("ws-more-{url}"));
                    move |open| {
                        div()
                            .id(id)
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .tw_rounded_md()
                            .cursor_pointer()
                            .text_color(if open { fg } else { muted })
                            .when(open, |d| d.bg(hover))
                            .hover(move |s| s.bg(hover).text_color(fg))
                            .child(Icon::new(IconName::Ellipsis).size(px(16.)))
                    }
                })
                .menu(move |mut menu, _, _| {
                    menu = menu.w(192.);
                    let copy = target.clone();
                    menu = menu.item(MenuItem::new("Copy address").icon(IconName::Copy).on_select(move |_, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone()));
                        rexa_ui::toast::success("Address copied", cx);
                    }));
                    if server == Some(true) {
                        let (weak, endpoint) = (weak.clone(), target.clone());
                        menu = menu.item(MenuItem::new("Stop server").icon(IconName::CirclePause).on_select(move |_, cx| {
                            weak.update(cx, |this, cx| this.toggle_server(endpoint.clone(), false, cx)).ok();
                        }));
                    }
                    if signed_in {
                        let (weak, target) = (weak.clone(), target.clone());
                        menu = menu.separator().item(MenuItem::new(if is_active { "Forget workspace" } else { "Remove workspace" }).icon(IconName::Trash).destructive().on_select(move |_, cx| {
                            remove(&target);
                            if is_active {
                                forget_all();
                                rexa_ui::toast::success("Forgotten workspace credentials", cx);
                            }
                            weak.update(cx, |_, cx| cx.notify()).ok();
                        }));
                    }
                    menu
                });

            let success = t.var_or("--success", rexa_ui::tw("emerald-500"));
            let (dot, status): (Option<gpui::Hsla>, &str) = match (server, is_active) {
                (_, true) => (Some(success), "Connected"),
                (Some(true), false) if signed_in => (Some(with_alpha(success, 0.6)), "Running"),
                (Some(true), false) => (Some(with_alpha(success, 0.6)), "Running · not signed in"),
                (Some(false), _) => (None, "Stopped"),
                (None, false) => (None, "Shared"),
            };
            let host = url.trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/').to_string();
            let art = if server.is_some() { "ui/workspace-local.svg" } else { "ui/workspace.svg" };
            let dim = server == Some(false);
            let border = t.border;
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .tw_rounded_lg()
                    .border_1()
                    .border_color(border)
                    .overflow_hidden()
                    .child(
                        div()
                            .relative()
                            .h(px(132.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(with_alpha(t.muted, 0.25))
                            .child(gpui::svg().path(art).w(px(240.)).h(px(116.)).text_color(with_alpha(t.foreground, if dim { 0.3 } else { 0.7 })))
                            .child(div().absolute().top_2().right_2().child(menu)),
                    )
                    .child(div().h(px(1.)).bg(border))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .px_4()
                            .py_3()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(3.))
                                    .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.))
                                            .tw_text_xs()
                                            .text_color(t.muted_foreground)
                                            .child(match dot {
                                                Some(c) => div().size(px(6.)).flex_shrink_0().rounded_full().bg(c),
                                                None => div().size(px(6.)).flex_shrink_0().rounded_full().border_1().border_color(with_alpha(t.muted_foreground, 0.7)),
                                            })
                                            .child(div().flex_shrink_0().when(is_active, |d| d.text_color(t.foreground)).child(status))
                                            .child(div().flex_shrink_0().text_color(with_alpha(t.muted_foreground, 0.5)).child("·"))
                                            .child(div().min_w_0().truncate().child(host)),
                                    ),
                            )
                            .child(div().flex_shrink_0().child(primary)),
                    )
                    .into_any_element(),
            );
        }

        // The last tile starts a new workspace.
        rows.push(
            div()
                .id("ws-new-tile")
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .min_h(px(196.))
                .tw_rounded_lg()
                .border_1()
                .border_dashed()
                .border_color(t.border)
                .text_color(t.muted_foreground)
                .when(!busy, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.bg(with_alpha(t.muted, 0.35)).text_color(t.foreground))
                        .on_click(cx.listener(|this, _, _, cx| this.show_create(cx)))
                })
                .child(gpui::svg().path("ui/workspace-create.svg").w(px(184.)).h(px(84.)).text_color(with_alpha(t.foreground, 0.5)))
                .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).child("New workspace"))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child("Runs on this computer"))
                .into_any_element(),
        );
        div().grid().grid_cols(2).gap_3().children(rows).into_any_element()
    }
}

impl Render for WorkspaceSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        if self.add_page {
            return div().w_full().flex().flex_col().gap_2()
                .child(div().flex().child(Button::new("ws-back").ghost().size(ButtonSize::Sm)
                    .icon(IconName::ArrowLeft).label("Workspaces").disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.set_add_page(false, cx)))))
                .child(div().flex().justify_center().child(self.render_add(cx)));
        }
        let header_btn = Button::new("ws-add").outline().size(ButtonSize::Sm).label("Join workspace").disabled(self.busy)
            .on_click(cx.listener(|this, _, _, cx| this.set_add_page(true, cx)));
        let body = self.render_list(cx);
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between().flex_wrap()
                    .gap_3()
                    .child(
                        div()
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Workspaces"))
                            .child(div().tw_text_xs().text_color(t.muted_foreground).child("Manage local and shared workspaces.")),
                    )
                    .child(div().flex().flex_wrap().gap_2()
                        .child(header_btn)
),
            )
            .child(body)
    }
}
