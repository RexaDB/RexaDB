//! Port of components/studio/redis/redis-key-details.tsx (+ the TTL popover's
//! redis-ttl-unit-select.tsx).
//!
//! The original receives `keyInfo` from the studio's key list; natively the
//! tab loads it itself (`TYPE` + `TTL`, like `getRedisKeysWithMeta`). A key
//! whose type is `none` has no key info and shows the empty message.
//!
//! Values are shown in one editable textarea (`formatRedisRows` of the
//! `getRedisKeyCommand` result). Save writes strings with `SET`; other types
//! open the command editor, exactly like the original. In review mode every
//! write is queued (`redis_command`) instead of run.

use gpui::{div, prelude::*, px, App, Context, Entity, FontWeight, SharedString, Subscription, Window};
use gpui_component::input::{Textarea, TextareaState};
use rexa_core::{open_tab, review, runtime, Session, StudioEvent, TabSpec};
use rexa_drivers::Driver;
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Align, Button, ButtonSize, IconName, Popover, TextInput, Toast, Tw, MONO};
use std::sync::Arc;

use super::{quote_arg, ttl_unit_select, TTL_UNITS};

#[derive(Clone)]
struct KeyInfo {
    r#type: String,
}

pub struct RedisKeyDetails {
    spec: TabSpec,
    session: Arc<Session>,
    db: Option<String>,
    key: String,
    info: Option<KeyInfo>,
    info_loaded: bool,
    driver: Option<Arc<dyn Driver>>,
    value: Entity<TextareaState>,
    pending_value: Option<String>,
    loading_value: bool,
    shown_loading: Option<bool>,
    saving: bool,
    deleting: bool,
    ttl_seconds: Option<i64>,
    ttl_draft: Entity<InputState>,
    pending_ttl_draft: Option<String>,
    ttl_unit: String,
    ttl_saving: bool,
    _subs: Vec<Subscription>,
}

impl RedisKeyDetails {
    pub fn new(spec: TabSpec, session: Arc<Session>, db: String, key: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = cx.new(|cx| TextareaState::new(window, cx).placeholder("Loading value..."));
        let ttl_draft = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
        let spec2 = spec.clone();
        let subs = vec![cx.subscribe(&rexa_core::studio_bus(cx), move |this, _, e: &StudioEvent, cx| {
            if matches!(e, StudioEvent::TabCommand { tab, command } if tab == &spec2 && command == "REFRESH_CURRENT_TAB") {
                this.load_value(cx);
            }
        })];
        let mut this = Self {
            spec,
            session,
            db: Some(db).filter(|d| !d.is_empty()),
            key,
            info: None,
            info_loaded: false,
            driver: None,
            value,
            pending_value: None,
            loading_value: false,
            shown_loading: None,
            saving: false,
            deleting: false,
            ttl_seconds: None,
            ttl_draft,
            pending_ttl_draft: None,
            ttl_unit: TTL_UNITS[0].0.into(),
            ttl_saving: false,
            _subs: subs,
        };
        this.load_info(cx);
        this
    }

    /// Driver for the selected database (`resolvedConnection`).
    fn with_driver<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(Arc<dyn Driver>) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<T>> + Send>> + Send + 'static,
        done: impl FnOnce(&mut Self, anyhow::Result<T>, &mut Context<Self>) + 'static,
    ) {
        let cached = self.driver.clone();
        let (session, db, vault) = (self.session.clone(), self.db.clone(), rexa_core::credential_vault(cx));
        let task = runtime::spawn(async move {
            let driver = match cached {
                Some(d) => d,
                None => super::driver_for_db(session, vault, db).await?,
            };
            let out = f(driver.clone()).await;
            Ok::<_, anyhow::Error>((driver, out))
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok((driver, out)) => {
                        this.driver = Some(driver);
                        done(this, out, cx);
                    }
                    Err(e) => done(this, Err(e), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// keyInfo: `TYPE` + `TTL` (negative TTL → null, like `getRedisKeysWithMeta`).
    fn load_info(&mut self, cx: &mut Context<Self>) {
        let key = self.key.clone();
        self.with_driver(
            cx,
            move |d| {
                Box::pin(async move {
                    let ty = d.execute(&format!("TYPE {}", quote_arg(&key)), 1).await?;
                    let ty = ty.rows.first().and_then(|r| r.first()).map(|c| c.display().to_string()).unwrap_or_default();
                    let ttl = d.execute(&format!("TTL {}", quote_arg(&key)), 1).await?;
                    let ttl = ttl.rows.first().and_then(|r| r.first()).and_then(|c| c.display().parse::<i64>().ok()).filter(|t| *t >= 0);
                    Ok((ty, ttl))
                })
            },
            |this, result, cx| {
                this.info_loaded = true;
                match result {
                    Ok((ty, ttl)) if ty != "none" && !ty.is_empty() => {
                        this.info = Some(KeyInfo { r#type: ty });
                        this.ttl_seconds = ttl;
                        this.load_value(cx);
                    }
                    Ok(_) => this.info = None,
                    Err(e) => {
                        this.info = None;
                        Toast::error(format!("{e:#}")).show(cx);
                    }
                }
            },
        );
    }

    /// loadValue
    fn load_value(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else { return };
        self.loading_value = true;
        self.pending_value = Some(String::new());
        cx.notify();
        let command = rexa_drivers::redis_key_command(&self.key, &info.r#type);
        self.with_driver(
            cx,
            move |d| Box::pin(async move { d.execute(&command, 100_000).await }),
            |this, result, cx| {
                this.loading_value = false;
                match result {
                    Ok(r) => this.pending_value = Some(super::format_rows(&r)),
                    Err(e) => {
                        let msg = format!("{e:#}");
                        Toast::error(if msg.is_empty() { "Failed to load key value.".into() } else { msg }).show(cx);
                    }
                }
            },
        );
    }

    /// `executionMode === "review"` → queue a `redis_command` and open the review sheet.
    fn queue(&self, command: &str, cx: &mut App) -> bool {
        review::add_review_action(review::ReviewAction::new("redis_command", format!("Redis: {command}"), command), cx)
    }

    fn run_write(&mut self, command: String, fallback: &'static str, cx: &mut Context<Self>, done: impl FnOnce(&mut Self, bool, &mut Context<Self>) + 'static) {
        self.with_driver(
            cx,
            move |d| Box::pin(async move { d.execute(&command, 1).await }),
            move |this, result, cx| match result {
                Ok(_) => done(this, true, cx),
                Err(e) => {
                    let msg = format!("{e:#}");
                    Toast::error(if msg.is_empty() { fallback.to_string() } else { msg }).show(cx);
                    done(this, false, cx);
                }
            },
        );
    }

    /// handleSave
    fn save(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else { return };
        if info.r#type != "string" {
            Toast::info("Non-string values are edited in the command editor.").show(cx);
            let command = rexa_drivers::redis_key_command(&self.key, &info.r#type);
            open_tab(TabSpec::Query { id: String::new(), title: "New Command".into(), sql: command }, cx);
            return;
        }
        let value = self.value.read(cx).value().to_string();
        let command = format!("SET {} {}", quote_arg(&self.key), quote_arg(&value));
        if self.queue(&command, cx) {
            return;
        }
        self.saving = true;
        cx.notify();
        self.run_write(command, "Failed to save value.", cx, |this, ok, cx| {
            this.saving = false;
            if ok {
                Toast::success("Value saved.").show(cx);
            }
        });
    }

    /// handleDelete (no confirmation in the original).
    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.info.is_none() {
            return;
        }
        let command = format!("DEL {}", quote_arg(&self.key));
        if self.queue(&command, cx) {
            return;
        }
        self.deleting = true;
        cx.notify();
        self.run_write(command, "Failed to delete key.", cx, |this, ok, cx| {
            this.deleting = false;
            if ok {
                this.pending_value = Some(String::new());
                Toast::success("Key deleted.").show(cx);
            }
        });
    }

    /// handleApplyTtl
    fn apply_ttl(&mut self, cx: &mut Context<Self>) {
        if self.info.is_none() {
            return;
        }
        let draft = self.ttl_draft.read(cx).value().to_string();
        let Some(seconds) = super::ttl_seconds(&draft, &self.ttl_unit) else {
            Toast::error("Enter a valid TTL value.").show(cx);
            return;
        };
        let command = format!("EXPIRE {} {seconds}", quote_arg(&self.key));
        if self.queue(&command, cx) {
            return;
        }
        self.ttl_saving = true;
        cx.notify();
        self.run_write(command, "Failed to apply TTL.", cx, move |this, ok, cx| {
            this.ttl_saving = false;
            if ok {
                this.ttl_seconds = Some(seconds);
                Toast::success("TTL applied.").show(cx);
            }
        });
    }

    /// handleRemoveTtl
    fn remove_ttl(&mut self, cx: &mut Context<Self>) {
        if self.info.is_none() {
            return;
        }
        let command = format!("PERSIST {}", quote_arg(&self.key));
        if self.queue(&command, cx) {
            return;
        }
        self.ttl_saving = true;
        cx.notify();
        self.run_write(command, "Failed to remove TTL.", cx, |this, ok, cx| {
            this.ttl_saving = false;
            if ok {
                this.ttl_seconds = None;
                Toast::success("TTL removed.").show(cx);
            }
        });
    }

    /// The TTL popover (trigger + content).
    fn render_ttl(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let label = match self.ttl_seconds {
            None => "Forever".to_string(),
            Some(s) => rexa_drivers::format_ttl_human(s),
        };
        let w = cx.entity().downgrade();
        let ttl_seconds = self.ttl_seconds;
        let (draft, unit, saving) = (self.ttl_draft.clone(), self.ttl_unit.clone(), self.ttl_saving);
        let w_open = w.clone();
        Popover::new("redis-ttl")
            .align(Align::End)
            .w(Some(288.))
            .p(16.)
            .trigger_with(move |open| {
                div()
                    .id("redis-ttl-trigger")
                    .flex()
                    .h_7()
                    .items_center()
                    .gap_2()
                    .tw_rounded_lg()
                    .border_1()
                    .border_color(t.border)
                    .bg(t.background)
                    .px_3()
                    .tw_text_xs()
                    .text_color(t.muted_foreground)
                    .cursor_pointer()
                    // onOpenChange(open): reset the draft to the current TTL in seconds.
                    .on_click(move |_, _, cx| {
                        if !open {
                            w_open
                                .update(cx, |s, cx| {
                                    s.pending_ttl_draft = Some(ttl_seconds.map(|v| v.to_string()).unwrap_or_default());
                                    s.ttl_unit = "seconds".into();
                                    cx.notify();
                                })
                                .ok();
                        }
                    })
                    .child(Icon::new(IconName::Clock).size(px(14.)))
                    .child(label)
                    .child(Icon::new(IconName::ChevronDown).size(px(14.)))
            })
            .content(move |_, _, cx| {
                let t = cx.tokens().clone();
                let (w1, w2) = (w.clone(), w.clone());
                div()
                    .bg(t.studio_bg)
                    .text_color(t.foreground)
                    .child(div().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).child("TTL"))
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().tw_rounded_lg().bg(with_alpha(t.muted, 0.2)).child(TextInput::new(&draft).h(28.)))
                            .child(ttl_unit_select("redis-ttl-unit", &unit, w.clone(), |s: &mut RedisKeyDetails, v| s.ttl_unit = v, cx)),
                    )
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .id("redis-ttl-remove")
                                    .tw_text_sm()
                                    .text_color(t.muted_foreground)
                                    .when(!saving, |d| d.cursor_pointer().hover(|d| d.text_color(t.foreground)))
                                    .on_click(move |_, _, cx| {
                                        if !saving {
                                            w1.update(cx, |s, cx| s.remove_ttl(cx)).ok();
                                        }
                                    })
                                    .child("Remove TTL"),
                            )
                            .child(Button::new("redis-ttl-apply").size(ButtonSize::Sm).label(if saving { "Applying..." } else { "Apply" }).disabled(saving).on_click(move |_, _, cx| {
                                w2.update(cx, |s, cx| s.apply_ttl(cx)).ok();
                            })),
                    )
            })
    }
}

impl Render for RedisKeyDetails {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(v) = self.pending_value.take() {
            self.value.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        if let Some(v) = self.pending_ttl_draft.take() {
            self.ttl_draft.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        if self.shown_loading != Some(self.loading_value) {
            self.shown_loading = Some(self.loading_value);
            let placeholder = if self.loading_value { "Loading value..." } else { "Value" };
            self.value.update(cx, |s, cx| s.set_placeholder(placeholder, window, cx));
        }
        let t = cx.tokens().clone();
        let Some(info) = self.info.clone() else {
            return div()
                .flex_1()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(t.muted_foreground)
                .bg(t.studio_bg)
                .tw_text_base()
                .when(self.info_loaded, |d| d.child("Select a key to inspect its metadata."))
                .into_any_element();
        };
        let outline_icon = |id: &'static str| Button::new(id).outline().size(ButtonSize::IconSm);
        let toolbar = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(t.border)
            .bg(t.background)
            .px_4()
            .py(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Button::new("redis-save").size(ButtonSize::Sm).icon(IconName::Save).label(if self.saving { "Saving..." } else { "Save" }).disabled(self.saving || self.loading_value).on_click(cx.listener(|this, _, _, cx| this.save(cx))))
                    // RefreshCcw `animate-spin` while loading: static icon, disabled.
                    .child(outline_icon("redis-reload").icon(IconName::RefreshCcw).disabled(self.loading_value).on_click(cx.listener(|this, _, _, cx| this.load_value(cx))))
                    .child(
                        outline_icon("redis-delete")
                            // Trash2: the bundled Lucide set has no `trash-2`, so the plain `trash` glyph stands in.
                            .child(Icon::new(IconName::Trash).size(px(14.)).text_color(if self.deleting { with_alpha(t.muted_foreground, 0.7) } else { t.muted_foreground }))
                            .disabled(self.deleting)
                            .on_click(cx.listener(|this, _, _, cx| this.delete(cx))),
                    ),
            )
            .child(
                div().flex().items_center().gap_2().child(self.render_ttl(cx)).child(
                    div()
                        .flex()
                        .h_7()
                        .items_center()
                        .tw_rounded_lg()
                        .border_1()
                        .border_color(t.primary)
                        .bg(with_alpha(t.primary, 0.3))
                        .px(px(10.))
                        .tw_text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.primary)
                        .child(info.r#type.to_uppercase()),
                ),
            );
        let key_row = div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(t.border)
            .bg(with_alpha(t.background, 0.6))
            .px_4()
            .py(px(6.))
            .tw_text_sm()
            .text_color(t.muted_foreground)
            .child("Key:")
            .child(div().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child(SharedString::from(self.key.clone())));
        // <Textarea className="h-full w-full resize-none rounded-none border-0 bg-transparent px-4 py-4 font-mono text-xs …">
        let editor = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .px_4()
            .py_4()
            .font_family(MONO)
            .tw_text_xs()
            .text_color(t.foreground)
            .child(Textarea::new(&self.value).appearance(false).h_full());
        let _ = &self.spec;
        div().flex_1().size_full().flex().flex_col().bg(t.studio_bg).text_color(t.foreground).min_h_0().child(toolbar).child(key_row).child(editor).into_any_element()
    }
}
