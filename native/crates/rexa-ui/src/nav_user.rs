//! Port of components/navigation/nav-user.tsx: the avatar button (size-7) that
//! opens the account dropdown (w-60: avatar size-10 + name/email, Profile, Sign in).
//! Shared by the connections home header and the studio rail's bottom slot.

use crate::{ActiveTokens, Align, DropdownMenu, FallbackAvatar, IconName, MenuItem, Side, Tw};
use gpui::{div, img, prelude::*, px, AnyElement, ElementId, FontWeight, Image, ObjectFit};
use std::sync::Arc;

pub struct NavUser {
    id: ElementId,
    name: String,
    email: String,
    avatar: Option<Arc<Image>>,
    align: Align,
    side: Option<Side>,
    connection_sync: Option<(IconName, String)>,
}

impl NavUser {
    pub fn new(id: impl Into<ElementId>, name: impl Into<String>, email: impl Into<String>, avatar: Option<Arc<Image>>) -> Self {
        Self { id: id.into(), name: name.into(), email: email.into(), avatar, align: Align::End, side: None, connection_sync: None }
    }
    /// The connections manager exposes its backup page through the profile menu.
    pub fn with_connection_sync(mut self, icon: IconName, summary: String) -> Self {
        self.connection_sync = Some((icon,summary));
        self
    }
    /// `dropdownAlign`.
    pub fn align(mut self, a: Align) -> Self {
        self.align = a;
        self
    }
    /// `dropdownSide`.
    pub fn side(mut self, s: Side) -> Self {
        self.side = Some(s);
        self
    }

    pub fn render(self, cx: &gpui::App) -> AnyElement {
        let t = cx.tokens().clone();
        let (avatar, name, email) = (self.avatar, self.name, self.email);
        let avatar_el = move |size: f32, avatar: &Option<Arc<Image>>, name: &str| match avatar {
            Some(image) => img(image.clone()).size(px(size)).rounded_full().object_fit(ObjectFit::Cover).into_any_element(),
            None => FallbackAvatar::new(name.to_string(), size).into_any_element(),
        };
        let sync = self.connection_sync;
        let trigger = div().relative().cursor_pointer().child(avatar_el(28., &avatar, &name))
            .when_some(sync.as_ref(), |d,(icon,_)| d.child(
                div()
                    .absolute()
                    .bottom(px(-3.))
                    .right(px(-4.))
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(t.background)
                    .border_1()
                    .border_color(t.border)
                    .child(crate::widgets::Icon::new(icon.clone()).size(px(12.)).text_color(t.foreground)),
            ));
        let (fg, muted) = (t.foreground, t.muted_foreground);
        let mut menu = DropdownMenu::new(self.id).align(self.align).trigger(trigger);
        if let Some(s) = self.side {
            menu = menu.side(s);
        }
        menu.menu(move |menu, _, _| {
            let menu = menu.w(240.)
                .custom(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .px(px(6.))
                        .py_1()
                        .child(avatar_el(40., &avatar, &name))
                        .child(
                            div()
                                .min_w_0()
                                .child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(fg).child(name.clone()))
                                .child(div().tw_text_xs().text_color(muted).overflow_hidden().text_ellipsis().whitespace_nowrap().child(email.clone())),
                        ),
                )
                .separator()
                .item(MenuItem::new("Profile").icon(IconName::User).on_select(|_, cx| {
                    rexa_core_nav(cx, "profile");
                }));
            let menu = if let Some((icon,summary))=&sync {
                menu.item(MenuItem::new("Cloud sync").icon(icon.clone()).on_select(|_, cx| {
                    rexa_core_nav(cx, "cloud-sync");
                })).custom(div().pl_8().pr_2().pb_2().tw_text_xs().text_color(muted).child(summary.clone()))
            } else {
                menu
            };
            menu.separator()
                .item(MenuItem::new("Sign in").icon(IconName::LogIn).on_select(|_, cx| rexa_core_nav(cx, "auth")))
        })
        .into_any_element()
    }
}

/// rexa-ui can't depend on rexa-core; navigation goes through a hook it installs.
fn rexa_core_nav(cx: &mut gpui::App, target: &str) {
    if let Some(h) = cx.try_global::<NavUserActions>().copied() {
        (h.navigate)(target, cx);
    }
}

/// Installed by rexa-core: `navigate` receives "profile", "cloud-sync" or "auth".
#[derive(Clone, Copy)]
pub struct NavUserActions {
    pub navigate: fn(&str, &mut gpui::App),
}
impl gpui::Global for NavUserActions {}
