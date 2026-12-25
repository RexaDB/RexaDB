//! Local profiles and Neon Auth email sign-in for GPUI.

use gpui::{div, prelude::*, px, AppContext, Context, Entity, FontWeight, Window};
use gpui_component::input::InputState;

use rexa_ui::{with_alpha, ActiveTokens, Button, ButtonSize, IconName, TextInput, Tw};

pub const LOCAL_MODE_KEY: &str = "rexa-db-local-mode";
pub const LOCAL_NAME_KEY: &str = "rexa-db-local-name";
pub const DISPLAY_NAME_KEY: &str = "rexa-db-display-name";

/// useAuthState().localDisplayName: the stored local profile name.
pub fn local_display_name() -> String {
    let stored = rexa_store::Store::open().ok().and_then(|s| s.stored_user_profile().ok().flatten()).and_then(|(n, _)| n);
    stored
        .or_else(|| crate::persist::local_get(DISPLAY_NAME_KEY))
        .or_else(|| crate::persist::local_get(LOCAL_NAME_KEY))
        .map(|s| s.trim().trim_matches('"').to_string())
        .unwrap_or_default()
}

/// activateLocalUserProfile.
pub fn activate_local(name: &str) -> anyhow::Result<()> {
    let name = if name.trim().is_empty() { "Local" } else { name.trim() };
    crate::persist::local_set(LOCAL_MODE_KEY, "1")?;
    crate::persist::local_set(LOCAL_NAME_KEY, name)?;
    rexa_store::Store::open()?.activate_local_user(name)
}

pub struct ProfileSettingsView {
    /// Rendered as a connections-home screen (adds the Back row).
    standalone: bool,
}

impl ProfileSettingsView {
    pub fn new(standalone: bool) -> Self {
        Self { standalone }
    }
}

impl Render for ProfileSettingsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let account = crate::cloud_auth::signed_in_user();
        let name = local_display_name();
        let initial = name.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_else(|| "L".into());
        let secondary = t.var_or("--secondary", t.muted);
        div()
            .id("profile-settings")
            .size_full()
            .overflow_y_scroll()
            .bg(t.background)
            .text_color(t.foreground)
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(896.))
                    .flex()
                    .flex_col()
                    .px_6()
                    .py_8()
                    .when(self.standalone, |d| {
                        d.child(div().mb_4().child(
                            Button::new("profile-back").ghost().icon(IconName::ArrowLeft).label("Back").on_click(|_, _, cx| rexa_core::go_back(cx)),
                        ))
                    })
                    .child(
                        div()
                            .mx_auto()
                            .w_full()
                            .max_w(px(576.))
                            .flex()
                            .flex_col()
                            .px_2()
                            .pt_10()
                            .gap_6()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .size_20()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .rounded(px(16.))
                                            .border_1()
                                            .border_color(with_alpha(t.border, 0.6))
                                            .bg(t.primary)
                                            .tw_text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.var_or("--primary-foreground", t.background))
                                            .child(initial),
                                    )
                                    .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child(if name.is_empty() { "Local User".to_string() } else { name }))
                                    .child(
                                        div()
                                            .h_8()
                                            .flex()
                                            .items_center()
                                            .tw_rounded_lg()
                                            .border_1()
                                            .border_color(t.studio_border)
                                            .bg(with_alpha(secondary, 0.4))
                                            .px_3()
                                            .tw_text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(t.muted_foreground)
                                            .child(if account.is_some() { "Signed In" } else { "Local Mode" }),
                                    )
                                    .child(div().tw_text_xs().text_color(t.muted_foreground).child(match &account {
                                        Some(a) => a.email.clone().unwrap_or_default(),
                                        None => "Local data only \u{2022} Cloud disabled".to_string(),
                                    })),
                            )
                            .child(
                                div()
                                    .tw_rounded_lg()
                                    .border_1()
                                    .border_color(t.studio_border)
                                    .bg(with_alpha(t.studio_bg, 0.4))
                                    .p_6()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .gap_3()
                                    .when(account.is_none(), |d| {
                                        d.child(div().tw_text_xs().text_color(t.muted_foreground).child("Sign in to use Cloud sync."))
                                            .child(Button::new("profile-signin").label("Sign In").on_click(|_, _, cx| {
                                                crate::persist::local_remove(LOCAL_MODE_KEY).ok();
                                                rexa_core::navigate(rexa_core::Route::Auth, cx);
                                            }))
                                    })
                                    .when(account.is_some(), |d| {
                                        d.child(div().tw_text_xs().text_color(t.muted_foreground).child("You're signed in to your RexaDB account on this device."))
                                            .child(Button::new("profile-signout").outline().label("Sign Out").on_click(cx.listener(|_, _, _, cx| {
                                                let task = rexa_core::runtime::spawn(crate::cloud_auth::sign_out());
                                                cx.spawn(async move |this, cx| {
                                                    let r = task.await;
                                                    this.update(cx, |_, cx| {
                                                        match r {
                                                            Ok(()) => {
                                                                let name = local_display_name();
                                                                activate_local(&name).ok();
                                                                rexa_ui::toast::success("Signed out. You're in local mode.", cx);
                                                            }
                                                            Err(e) => {
                                                                rexa_ui::toast::error(format!("Sign out failed: {e:#}"), cx);
                                                            }
                                                        }
                                                        rexa_core::emit_studio(rexa_core::StudioEvent::ProfileChanged, cx);
                                                        cx.notify();
                                                    })
                                                    .ok();
                                                })
                                                .detach();
                                            })))
                                    }),
                            ),
                    ),
            )
    }
}

pub struct AuthPage {
    sign_up: bool,
    local: bool,
    logo: std::sync::Arc<gpui::Image>,
    email: Entity<InputState>,
    name: Entity<InputState>,
    local_name: Entity<InputState>,
    code: Entity<InputState>,
    /// The address a code was sent to (shows the code step).
    code_sent_to: Option<String>,
    busy: bool,
}

impl AuthPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let stored = local_display_name();
        Self {
            sign_up: false,
            local: false,
            logo: std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../../../../public/logo.png").to_vec())),
            email: cx.new(|cx| InputState::new(window, cx).placeholder("you@example.com")),
            name: cx.new(|cx| InputState::new(window, cx).placeholder("Your name")),
            local_name: cx.new(|cx| InputState::new(window, cx).placeholder("Your name").default_value(stored)),
            code: cx.new(|cx| InputState::new(window, cx).placeholder("Enter code")),
            code_sent_to: None,
            busy: false,
        }
    }

    fn continue_local(&mut self, cx: &mut Context<Self>) {
        let name = self.local_name.read(cx).value().trim().to_string();
        if name.is_empty() {
            rexa_ui::toast::error("Enter a display name to continue locally.", cx);
            return;
        }
        match activate_local(&name) {
            Ok(()) => rexa_core::navigate(rexa_core::Route::Connections, cx),
            Err(e) => {
                rexa_ui::toast::error(format!("Failed to switch to local mode. {e}"), cx);
            }
        }
    }

    fn request_otp(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let email = crate::cloud_auth::normalize_email(&self.email.read(cx).value());
        if email.is_empty() {
            rexa_ui::toast::error("Please enter your email.", cx);
            return;
        }
        if !crate::cloud_auth::valid_email(&email) {
            rexa_ui::toast::error("Enter a valid email address.", cx);
            return;
        }
        let name = self.name.read(cx).value().trim().to_string();
        if self.sign_up && name.is_empty() {
            rexa_ui::toast::error("Please enter your name.", cx);
            return;
        }

        self.busy = true;
        cx.notify();
        let task = rexa_core::runtime::spawn(async move {
            crate::cloud_auth::request_code(&email).await.map(|_| email)
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(email) => {
                        rexa_ui::toast::success(format!("We sent a sign-in code to {email}."), cx);
                        this.code_sent_to = Some(email);
                    }
                    Err(e) => {
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn verify_otp(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(email) = self.code_sent_to.clone() else { return };
        let code: String = self.code.read(cx).value().chars().filter(|c| !c.is_whitespace()).collect();
        if !crate::cloud_auth::valid_code(&code) {
            rexa_ui::toast::error("Enter the code from your email.", cx);
            return;
        }
        let name = self.sign_up.then(||self.name.read(cx).value().trim().to_string());
        self.busy = true;
        cx.notify();
        let task = rexa_core::runtime::spawn(async move { crate::cloud_auth::verify_code(&email, &code, name).await });
        let code_input = self.code.clone();
        cx.spawn_in(window, async move |this, cx| {
            let r = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                let sync_failed = r.as_ref().is_ok_and(|(session,_)|session["profile_sync_failed"] == true);
                match r.and_then(|(session, user)| crate::cloud_auth::complete_sign_in(&session, &user)) {
                    Ok(name) => {
                        code_input.update(cx, |s, cx| s.set_value("", window, cx));
                        this.code_sent_to = None;
                        if sync_failed {
                            rexa_ui::toast::error("Signed in. Your name was saved locally. Open Profile to retry syncing it.", cx);
                        } else {
                            rexa_ui::toast::success(format!("Signed in. Welcome, {name}."), cx);
                        }
                        crate::persist::local_set(crate::startup::ONBOARDING_COMPLETE_KEY, "1").ok();
                        rexa_core::emit_studio(rexa_core::StudioEvent::ProfileChanged, cx);
                        rexa_core::navigate(rexa_core::Route::Connections, cx);
                    }
                    Err(e) => {
                        rexa_ui::toast::error(format!("{e:#}"), cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl AuthPage {
    fn back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return; }
        if self.code_sent_to.take().is_some() {
            self.code.update(cx, |s,cx| s.set_value("",window,cx));
        } else if self.local {
            self.local = false;
        } else if self.sign_up {
            self.sign_up = false;
        } else if crate::startup::should_onboard() {
            crate::startup::maybe_open_onboarding(cx);
        } else {
            rexa_core::navigate(rexa_core::Route::Connections, cx);
        }
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy { return; }
        if self.local {
            self.continue_local(cx);
        } else if self.code_sent_to.is_some() {
            self.verify_otp(window,cx);
        } else {
            self.request_otp(cx);
        }
    }
}

impl Render for AuthPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let verifying = self.code_sent_to.is_some();
        let (title, detail, action) = if let Some(email) = &self.code_sent_to {
            ("Check your inbox", format!("Enter the code we sent to {email}"), if self.busy { "Verifying…" } else { "Verify code" })
        } else if self.local {
            ("Work locally", "Choose a display name for this device. Cloud sync will stay off.".into(), "Continue locally")
        } else {
            (if self.sign_up { "Create your account" } else { "Sign in to RexaDB" },
             "We’ll email you a one-time code.".into(),
             if self.busy { "Sending code…" } else { "Send code" })
        };
        let field = |label: &'static str, input: &Entity<InputState>| {
            div().flex().flex_col().gap_2()
                .child(div().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(label))
                .child(TextInput::new(input).h(40.))
        };
        let link = |id: &'static str, label: &'static str| {
            Button::new(id).ghost().size(ButtonSize::Sm).label(label).disabled(self.busy)
        };
        let fields = div().flex().flex_col().gap_4()
            .when(self.local, |d| d.child(field("Display name", &self.local_name)))
            .when(verifying, |d| d.child(field("Verification code", &self.code)))
            .when(!verifying && !self.local, |d| d
                .when(self.sign_up, |d| d.child(field("Full name", &self.name)))
                .child(field("Email address", &self.email)))
            .child(Button::new("auth-submit").ghost().size(ButtonSize::Lg).w_full()
                .colors(t.foreground,with_alpha(t.foreground,0.85),t.background)
                .label(action).disabled(self.busy)
                .on_click(cx.listener(|this,_,w,cx| this.submit(w,cx))));
        let form = div().w_full().max_w(px(344.)).flex().flex_col().gap_6().flex_shrink_0()
            .child(div().flex().flex_col().items_center().gap_2()
                .child(div().size(px(52.)).rounded(px(13.)).overflow_hidden().mb_2()
                    .child(gpui::img(self.logo.clone()).size_full()))
                .child(div().text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().w_full().text_center().tw_text_sm().line_height(px(20.))
                    .text_color(with_alpha(t.foreground,0.7)).child(detail)))
            .child(fields)
            .when(verifying, |d| d.child(div().flex().justify_between()
                .child(link("auth-change","Change email").on_click(cx.listener(|this,_,w,cx|this.back(w,cx))))
                .child(link("auth-resend","Resend code").on_click(cx.listener(|this,_,_,cx|this.request_otp(cx))))))
            .when(!verifying && !self.local, |d| d
                .child(div().flex().justify_center().items_center().text_size(px(13.))
                    .child(div().text_color(with_alpha(t.foreground,0.7)).child(if self.sign_up { "Already have an account?" } else { "New to RexaDB?" }))
                    .child(link("auth-switch",if self.sign_up { "Sign in" } else { "Create account" })
                        .on_click(cx.listener(|this,_,_,cx| {this.sign_up = !this.sign_up; cx.notify();}))))
                .child(div().border_t_1().border_color(t.studio_border).pt_4()
                    .child(link("auth-local","Continue locally").w_full()
                        .on_click(cx.listener(|this,_,_,cx| {this.local = true; cx.notify();})))))
            .when(self.local, |d| d.child(link("auth-email","Use email instead").w_full()
                .on_click(cx.listener(|this,_,w,cx|this.back(w,cx)))));
        div().size_full().flex().flex_col().bg(t.studio_bg).text_color(t.foreground)
            .on_key_down(cx.listener(|this,e:&gpui::KeyDownEvent,w,cx| match e.keystroke.key.as_str() {
                "enter" => this.submit(w,cx),
                "escape" => this.back(w,cx),
                _ => {}
            }))
            // Clear of the window buttons, which sit in the top-left corner.
            .child(div().flex().px_3().pt(px(40.)).flex_shrink_0()
                .child(link("auth-back","Back")
                    .icon(IconName::ArrowLeft).on_click(cx.listener(|this,_,w,cx| this.back(w,cx)))))
            .child(div().id("auth-scroll").flex_1().min_h_0().overflow_y_scroll()
                .child(div().min_h_full().flex().flex_col().items_center().justify_center().px_6().pt_4().pb(px(68.)).child(form)))
    }
}
