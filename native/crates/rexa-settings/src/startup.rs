//! First-window flows: components/gates/settings-migration-gate.tsx +
//! components/studio/settings-migration-dialog.tsx, and
//! the first-run onboarding screen (shown when there is no stored user profile
//! and `rexa-db-onboarding-complete` is not "1"). Both are skipped when the app starts on a `REXA_ROUTE` (dev /
//! screenshot runs) so they never cover another screen's capture.

use crate::model::SettingsModel;
use gpui::{div, prelude::*, px, App, AppContext, Entity, FontWeight};
use gpui_component::Icon;
use rexa_ui::{close_top, open_dialog, tw, with_alpha, ActiveTokens, Button, Dialog, IconName, Tw};

pub const ONBOARDING_COMPLETE_KEY: &str = "rexa-db-onboarding-complete";

pub fn init(cx: &mut App) {
    if std::env::var("REXA_ROUTE").is_ok_and(|v| !v.is_empty()) {
        return;
    }
    if !crate::persist::is_migration_needed() {
        // Before the window opens, so onboarding is the first thing drawn.
        maybe_open_onboarding(cx);
        return;
    }
    // Wait for the first window (opened right after the crates' init).
    cx.spawn(async move |cx| {
        for _ in 0..100 {
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            if cx.update(|cx| !cx.windows().is_empty()) {
                break;
            }
        }
        cx.background_executor().timer(std::time::Duration::from_millis(200)).await;
        cx.update(open_migration_dialog);
    })
    .detach();
}

// ---- settings migration -------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Pending,
    Done,
    Error,
}

struct Migration {
    status: Status,
    error: Option<String>,
}

pub fn open_migration_dialog(cx: &mut App) {
    let state = cx.new(|_| Migration { status: Status::Pending, error: None });
    open_dialog(cx, move |_, cx| {
        let t = cx.tokens().clone();
        let st = state.read(cx);
        let (status, error) = (st.status, st.error.clone());
        let steps = ["Reading settings from database...", "Writing settings file...", "Verifying migration...", "Migration complete!"];
        let mut list = div().flex().flex_col().gap(px(10.)).py_2();
        for (i, label) in steps.iter().enumerate() {
            let s = match status {
                Status::Done => Status::Done,
                Status::Error if i == 0 => Status::Error,
                _ => Status::Pending,
            };
            let icon = match s {
                Status::Done => Icon::new(IconName::CircleCheck).size_4().text_color(rexa_ui::ink("green-500")).into_any_element(),
                Status::Error => Icon::new(IconName::CircleX).size_4().text_color(tw("red-500")).into_any_element(),
                Status::Pending => div().size_4().rounded_full().border_2().border_color(t.muted).into_any_element(),
            };
            let color = match s {
                Status::Done => rexa_ui::ink("green-400"),
                Status::Error => rexa_ui::ink("red-400"),
                Status::Pending => t.muted_foreground,
            };
            list = list.child(div().flex().items_center().gap_3().child(icon).child(div().tw_text_xs().text_color(color).child(*label)));
        }
        let (s1, s2) = (state.clone(), state.clone());
        let mut d = Dialog::new()
            .max_w(448.)
            .hide_close()
            .header(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .tw_text_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(Icon::new(IconName::Database).size_4().text_color(tw("blue-500")))
                    .child("Settings Migration"),
            )
            // `.header()` replaces the title block, so the description is a child.
            .child(div().tw_text_sm().text_color(t.muted_foreground).child("We've moved settings to a JSON file for better performance and editability. Your settings will be migrated automatically."))
            .child(list);
        if let Some(e) = error {
            d = d.child(
                div()
                    .tw_rounded_lg()
                    .bg(with_alpha(tw("red-500"), 0.1))
                    .border_1()
                    .border_color(with_alpha(tw("red-500"), 0.2))
                    .p_3()
                    .child(div().tw_text_xs().text_color(rexa_ui::ink("red-400")).child(e))
                    .child(div().mt_1().tw_text_xs().text_color(t.muted_foreground).child("Your settings are still safely stored in the database. You can try again or continue using the app as before.")),
            );
        }
        if status == Status::Done {
            d = d.child(
                div().tw_rounded_lg().bg(with_alpha(t.muted, 0.5)).border_1().border_color(t.border).p_3().child(
                    div()
                        .flex()
                        .items_start()
                        .gap_2()
                        .child(Icon::new(IconName::FileBraces).size(px(14.)).text_color(t.muted_foreground))
                        .child(
                            div()
                                .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).child("Settings stored at:"))
                                .child(div().mt(px(2.)).tw_text_xs().font_family(rexa_ui::MONO).text_color(t.muted_foreground).child("~/.config/Rexa DB/settings.json")),
                        ),
                ),
            );
        }
        let migrate = move |s: Entity<Migration>, cx: &mut App| {
            let res = crate::persist::migrate_settings_to_file().and_then(|_| crate::persist::clear_migrated_sqlite_settings());
            s.update(cx, |m, _| match res {
                Ok(()) => m.status = Status::Done,
                Err(e) => {
                    m.status = Status::Error;
                    m.error = Some(e.to_string());
                }
            });
            cx.refresh_windows();
        };
        match status {
            Status::Pending => {
                d = d
                    .footer(Button::new("mig-later").outline().label("Not now").on_click(|_, _, cx| {
                        close_top(cx);
                        maybe_open_onboarding(cx);
                    }))
                    .footer(Button::new("mig-go").icon(IconName::ArrowRight).label("Migrate Settings").on_click(move |_, _, cx| migrate(s1.clone(), cx)));
            }
            Status::Error => {
                d = d
                    .footer(Button::new("mig-retry").outline().label("Retry Migration").on_click(move |_, _, cx| migrate(s2.clone(), cx)))
                    .footer(Button::new("mig-skip").ghost().label("Continue without migrating").on_click(|_, _, cx| close_top(cx)));
            }
            Status::Done => {
                d = d.footer(Button::new("mig-continue").icon(IconName::CircleCheck).label("Continue").on_click(|_, _, cx| {
                    close_top(cx);
                    // window.location.reload(): re-read everything from the new file.
                    SettingsModel::global(cx).update(cx, |m, cx| m.reload(cx));
                }));
            }
        }
        d
    });
}

// ---- onboarding -------------------------------------------------------------------------

/// No profile yet, and the flow was never finished.
pub fn should_onboard() -> bool {
    let has_profile = rexa_store::Store::open().ok().and_then(|s| s.stored_user_profile().ok().flatten()).is_some();
    !has_profile && crate::persist::local_get(ONBOARDING_COMPLETE_KEY).as_deref() != Some("1")
}

/// The screen itself lives in rexa-connections (onboarding.rs).
pub fn maybe_open_onboarding(cx: &mut App) {
    if should_onboard() {
        rexa_core::navigate(rexa_core::Route::ConnectionScreen("onboarding".into()), cx);
    }
}
