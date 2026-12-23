//! Profile name and device avatar editor. Account email is read-only.
use gpui::{div, img, prelude::*, px, AnyElement, App, AppContext, Context, Entity, FontWeight, Image, ObjectFit, Window};
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Button, Dialog, FallbackAvatar, IconName, OverlayId, TextInput, Tw};
use std::sync::Arc;

pub const AVATAR_KEY: &str = "rexa-db-user-avatar";

/// The stored avatar data URL (app_settings first, then the old app's localStorage).
pub fn stored_avatar() -> Option<String> {
    rexa_store::Store::open()
        .ok()
        .and_then(|s| s.setting(AVATAR_KEY).ok().flatten())
        .or_else(|| rexa_store::WebStore::open()?.get(AVATAR_KEY).ok().flatten())
        .map(|v| v.trim_matches('"').to_string())
        .filter(|v| !v.is_empty())
}

pub struct EditProfile {
    name: Entity<InputState>,
    email: Entity<InputState>,
    avatar_url: Option<String>,
    avatar: Option<Arc<Image>>,
    owner: Option<String>,
    saving: bool,
    overlay: Option<OverlayId>,
}

impl EditProfile {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (name, email) = rexa_store::Store::open()
            .ok()
            .and_then(|s| s.stored_user_profile().ok().flatten())
            .map(|(n, e)| (n.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "User".into()), e.unwrap_or_default()))
            .unwrap_or_else(|| ("User".into(), String::new()));
        let owner = rexa_settings::cloud_auth::signed_in_user()
            .filter(|_| rexa_settings::persist::local_get(rexa_settings::profile::LOCAL_MODE_KEY).as_deref()!=Some("1"))
            .map(|user|user.id);
        let avatar_url = stored_avatar();
        let avatar = avatar_url.as_deref().and_then(rexa_ui::images::from_data_url);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
        cx.observe(&name, |_,_,cx| cx.notify()).detach();
        let email = cx.new(|cx| InputState::new(window, cx).default_value(email));
        // The overlay id `open` stashed right after opening the dialog.
        let overlay = PENDING.with(|p| p.take());
        Self { name, email, avatar_url, avatar, owner, saving: false, overlay }
    }

    /// `handleAvatarClick` → file picker → data URL preview.
    fn pick_avatar(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let Ok(bytes) = std::fs::read(&path) else { return };
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("png").to_lowercase();
            let mime = match ext.as_str() {
                "jpg" | "jpeg" => "image/jpeg",
                "gif" => "image/gif",
                "webp" => "image/webp",
                "svg" => "image/svg+xml",
                _ => "image/png",
            };
            use base64::Engine;
            let url = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes));
            this.update(cx, |s, cx| {
                s.avatar = rexa_ui::images::from_data_url(&url);
                s.avatar_url = Some(url);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving { return; }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            rexa_ui::toast::error("Enter your name.",cx);
            return;
        }
        let owner = self.owner.clone();
        let avatar = self.avatar_url.clone();
        self.saving = true;
        cx.notify();
        let task = rexa_core::runtime::spawn(async move {
            if let Some(id) = owner {
                rexa_settings::cloud_auth::rename_profile(&id,&name).await?;
            } else {
                anyhow::ensure!(rexa_settings::cloud_auth::signed_in_user().is_none() ||
                    rexa_settings::persist::local_get(rexa_settings::profile::LOCAL_MODE_KEY).as_deref()==Some("1"),"Account changed. Reopen your profile.");
                rexa_settings::profile::activate_local(&name)?;
            }
            let store = rexa_store::Store::open()?;
            if let Some(url) = avatar {
                store.set_setting(AVATAR_KEY, &url)?;
            } else {
                store.delete_setting(AVATAR_KEY)?;
            }
            Ok(())
        });
        cx.spawn(async move |this,cx| {
            let result = task.await;
            this.update(cx, |this,cx| {
                this.saving = false;
                match result {
                    Ok(()) => this.saved(cx),
                    Err(err) => { rexa_ui::toast::error(format!("{err}"),cx); }
                }
                cx.notify();
            }).ok();
        }).detach();
    }

    fn saved(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.overlay.take() {
            rexa_ui::close_overlay(id, cx);
        }
        // Views keep their loaded avatar (ConnectionsScreen, the studio rail's
        // cached profile): tell them to reload it.
        rexa_core::emit_studio(rexa_core::StudioEvent::ProfileChanged, cx);
        cx.refresh_windows();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.overlay.take() {
            rexa_ui::close_overlay(id, cx);
        }
    }
}

fn field(label: &str, input: AnyElement, t: &rexa_ui::Tokens) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(div().tw_text_xs().text_color(t.muted_foreground).child(label.to_string()))
        .child(input)
        .into_any_element()
}

impl Render for EditProfile {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let name = self.name.read(cx).value().to_string();
        let avatar_el = match &self.avatar {
            Some(image) => img(image.clone()).size(px(96.)).rounded_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => FallbackAvatar::new(if name.is_empty() { "User".into() } else { name.clone() }, 96.).into_any_element(),
        };
        let form = div()
            .flex()
            .flex_col()
            .gap_5()
            .flex_1()
            .min_w_0()
            .border_r_1()
            .border_dashed()
            .border_color(t.border)
            .pr_8()
            .justify_center()
            .child(field("Full name", TextInput::new(&self.name).disabled(self.saving).h(36.).into_any_element(), &t))
            .when(self.owner.is_some(), |d| d.child(field("Email", TextInput::new(&self.email).disabled(true).h(36.).into_any_element(), &t)));
        let preview = div()
            .w(px(196.))
            .flex()
            .flex_col()
            .items_center()
            .pt_1()
            .child(div().mb_3().tw_text_xs().text_color(t.muted_foreground).child("Preview"))
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("profile-avatar")
                            .size(px(96.))
                            .rounded_full()
                            .bg(t.muted)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| if !this.saving { this.pick_avatar(cx) }))
                            .child(avatar_el),
                    )
                    .child(
                        div()
                            .id("profile-avatar-edit")
                            .absolute()
                            .right_0()
                            .bottom_0()
                            .size_7()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .border_1()
                            .border_color(t.border)
                            .bg(t.background)
                            .shadow_sm()
                            .cursor_pointer()
                            .hover(move |s| s.bg(t.accent))
                            .on_click(cx.listener(|this, _, _, cx| if !this.saving { this.pick_avatar(cx) }))
                            .child(Icon::new(IconName::Pencil).size(px(12.))),
                    ),
            )
            .child(
                div()
                    .mt_3()
                    .text_center()
                    .child(div().tw_text_base().font_weight(FontWeight::SEMIBOLD).child(if name.is_empty() { "Your name".to_string() } else { name.clone() }))
                    .max_w(px(196.)).truncate(),
            );
        div()
            .flex()
            .flex_col()
            .child(div().px_8().pt_6().pb_5().child(div().tw_text_base().font_weight(FontWeight::SEMIBOLD).child("Edit your profile")))
            .child(div().flex().gap_8().px_8().pb_8().child(form).child(preview))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .border_t_1()
                    .border_color(t.border)
                    .px_8()
                    .py_5()
                    .child(div())
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(Button::new("profile-cancel").outline().disabled(self.saving).label("Cancel").on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                            .child(
                                Button::new("profile-save")
                                    .disabled(self.saving).label(if self.saving { "Saving…" } else { "Save changes" })
                                    .colors(t.foreground, with_alpha(t.foreground, 0.9), t.background)
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            ),
                    ),
            )
    }
}

/// NavUser → Profile: `setProfileOpen(true)`.
pub fn open(cx: &mut App) {
    let view: std::rc::Rc<std::cell::RefCell<Option<Entity<EditProfile>>>> = Default::default();
    let v2 = view.clone();
    let id = rexa_ui::open_dialog(cx, move |window, cx| {
        let entity = v2.borrow_mut().get_or_insert_with(|| cx.new(|cx| EditProfile::new(window, cx))).clone();
        Dialog::new().max_w(640.).padding(0.).gap(0.).hide_close().child(entity)
    });
    // The view is created on the dialog's first render, after this returns.
    PENDING.with(|p| p.set(Some(id)));
    let _ = view;
}

thread_local! {
    static PENDING: std::cell::Cell<Option<OverlayId>> = const { std::cell::Cell::new(None) };
}

