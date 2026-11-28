//! Port of components/studio/redis/{redis-create-key-view,redis-create-key-fields}.tsx,
//! lib/db/redis-create-commands.ts and the studio's `createRedisKey`.

use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, SharedString, Window};
use gpui_component::input::TextareaState;
use rexa_core::{emit_studio, review, runtime, Session, StudioEvent, TabSpec};
use rexa_ui::widgets::{Icon, InputState};
use rexa_ui::{with_alpha, ActiveTokens, Align, Button, ButtonSize, IconName, Popover, Select, SelectOption, TextArea, TextInput, Toast, Tw};
use std::sync::Arc;

use super::{ttl_unit_select, TTL_UNITS};

/// `RedisKeyType`
pub const KEY_TYPES: [&str; 5] = ["string", "hash", "list", "set", "zset"];

/// `typeHelp`
pub fn type_help(ty: &str) -> &'static str {
    match ty {
        "hash" => "Use field=value pairs, separated by commas or new lines.",
        "list" | "set" => "Enter values separated by commas or new lines.",
        "zset" => "Use score member pairs, separated by commas or new lines.",
        _ => "Enter the value as plain text.",
    }
}

// ---- lib/db/redis-create-commands.ts ---------------------------------------------------

fn quote(v: &str) -> String {
    format!("\"{}\"", v.replace('\\', "\\\\").replace('"', "\\\""))
}

/// `raw.split(/\r?\n|,/).map(trim).filter(Boolean)`
fn split_values(raw: &str) -> Vec<String> {
    raw.split(['\n', ',']).map(|v| v.trim_end_matches('\r').trim().to_string()).filter(|v| !v.is_empty()).collect()
}

fn parse_hash_pairs(raw: &str) -> Result<String, String> {
    let mut out = Vec::new();
    for entry in split_values(raw) {
        match entry.find('=') {
            Some(idx) if idx > 0 => {
                out.push(quote(&entry[..idx]));
                out.push(quote(&entry[idx + 1..]));
            }
            _ => return Err("Hash values must be in field=value format.".into()),
        }
    }
    if out.is_empty() {
        return Err("Provide at least one hash field=value pair.".into());
    }
    Ok(out.join(" "))
}

/// JS `String(Number(x))` for the finite scores ZADD receives.
fn js_number(n: f64) -> String {
    if n.fract() == 0. && n.abs() < 1e21 { format!("{}", n as i64) } else { format!("{n}") }
}

fn parse_zset_pairs(raw: &str) -> Result<String, String> {
    let mut out = Vec::new();
    for entry in split_values(raw) {
        let parts: Vec<&str> = entry.split_whitespace().collect();
        if parts.len() < 2 {
            return Err("ZSET values must be in score member format.".into());
        }
        let score: f64 = parts[0].parse().ok().filter(|n: &f64| n.is_finite()).ok_or("ZSET score must be a number.")?;
        out.push(format!("{} {}", js_number(score), quote(&parts[1..].join(" "))));
    }
    if out.is_empty() {
        return Err("Provide at least one ZSET score member pair.".into());
    }
    Ok(out.join(" "))
}

/// `buildRedisCreateCommands`
pub fn build_create_commands(key: &str, ty: &str, raw_value: &str, ttl: Option<i64>) -> Result<Vec<String>, String> {
    let key = key.trim();
    if key.is_empty() {
        return Err("Key name is required.".into());
    }
    let mut commands = Vec::new();
    match ty {
        "string" => {
            let value = raw_value.trim();
            if value.is_empty() {
                return Err("Value is required for string keys.".into());
            }
            commands.push(format!("SET {} {}", quote(key), quote(value)));
        }
        "hash" => commands.push(format!("HSET {} {}", quote(key), parse_hash_pairs(raw_value)?)),
        "list" | "set" => {
            let values = split_values(raw_value);
            if values.is_empty() {
                return Err(format!("Provide at least one {ty} value."));
            }
            let cmd = if ty == "list" { "RPUSH" } else { "SADD" };
            commands.push(format!("{cmd} {} {}", quote(key), values.iter().map(|v| quote(v)).collect::<Vec<_>>().join(" ")));
        }
        _ => commands.push(format!("ZADD {} {}", quote(key), parse_zset_pairs(raw_value)?)),
    }
    if let Some(ttl) = ttl.filter(|t| *t > 0) {
        commands.push(format!("EXPIRE {} {ttl}", quote(key)));
    }
    Ok(commands)
}

// ---- view -------------------------------------------------------------------------------

pub struct RedisCreateKeyView {
    spec: TabSpec,
    session: Arc<Session>,
    db: Option<String>,
    key: Entity<InputState>,
    key_type: String,
    raw_value: Entity<TextareaState>,
    ttl_seconds: String,
    ttl_draft: Entity<InputState>,
    pending_ttl_draft: Option<String>,
    ttl_unit: String,
    saving: bool,
}

impl RedisCreateKeyView {
    pub fn new(spec: TabSpec, session: Arc<Session>, db: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            spec,
            session,
            db,
            key: cx.new(|cx| InputState::new(window, cx)),
            key_type: "string".into(),
            raw_value: cx.new(|cx| TextareaState::new(window, cx).auto_grow(4, 20)),
            ttl_seconds: String::new(),
            ttl_draft: cx.new(|cx| InputState::new(window, cx).placeholder("Value")),
            pending_ttl_draft: None,
            ttl_unit: TTL_UNITS[0].0.into(),
            saving: false,
        }
    }

    fn close(&self, cx: &mut App) {
        emit_studio(StudioEvent::CloseTab(self.spec.clone()), cx);
    }

    /// handleCreate → studio.createRedisKey
    fn create(&mut self, cx: &mut Context<Self>) {
        let key = self.key.read(cx).value().trim().to_string();
        let raw = self.raw_value.read(cx).value().to_string();
        let ttl = self.ttl_seconds.parse::<i64>().ok();
        let commands = match build_create_commands(&key, &self.key_type, &raw, ttl) {
            Ok(c) => c,
            Err(e) => {
                Toast::error(e).show(cx);
                return;
            }
        };
        let actions = commands.iter().map(|c| review::ReviewAction::new("redis_command", format!("Redis: {c}"), c.clone())).collect();
        if review::add_review_actions(actions, cx) {
            self.close(cx);
            return;
        }
        self.saving = true;
        cx.notify();
        let (session, db, vault) = (self.session.clone(), self.db.clone(), rexa_core::credential_vault(cx));
        let task = runtime::spawn(async move {
            let driver = super::driver_for_db(session, vault, db).await?;
            for command in commands {
                driver.execute(&command, 1).await?;
            }
            anyhow::Ok(())
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => {
                        Toast::success(format!("Created key {key}.")).show(cx);
                        emit_studio(StudioEvent::SchemaChanged, cx);
                        this.close(cx);
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        Toast::error(if msg.is_empty() { "Failed to create Redis key.".into() } else { msg }).show(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn field(label: &'static str, body: AnyElement, cx: &App) -> AnyElement {
        let t = cx.tokens();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child(label))
            .child(body)
            .into_any_element()
    }

    /// The TTL popover of RedisCreateKeyFields.
    fn render_ttl(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let w = cx.entity().downgrade();
        let current = self.ttl_seconds.clone();
        let label = if current.is_empty() { "Optional".to_string() } else { format!("{current}s") };
        let (draft, unit) = (self.ttl_draft.clone(), self.ttl_unit.clone());
        let w_open = w.clone();
        Popover::new("redis-create-ttl")
            .align(Align::Start)
            .side_offset(6.)
            .w(Some(288.))
            .p(16.)
            .trigger_with(move |open| {
                div()
                    .id("redis-create-ttl-trigger")
                    .flex()
                    .h_8()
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
                    .on_click(move |_, _, cx| {
                        if !open {
                            let current = current.clone();
                            w_open
                                .update(cx, |s, cx| {
                                    s.pending_ttl_draft = Some(current);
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().min_w_0().tw_rounded_lg().bg(with_alpha(t.muted, 0.2)).child(TextInput::new(&draft).h(28.)))
                            .child(ttl_unit_select("redis-create-ttl-unit", &unit, w.clone(), |s: &mut RedisCreateKeyView, v| s.ttl_unit = v, cx)),
                    )
                    .child(
                        div()
                            .mt_3()
                            .flex()
                            .justify_end()
                            .gap_2()
                            .child(Button::new("redis-create-ttl-remove").ghost().size(ButtonSize::Sm).child(div().tw_text_xs().text_color(t.muted_foreground).child("Remove")).on_click(move |_, _, cx| {
                                w1.update(cx, |s, cx| {
                                    s.ttl_seconds.clear();
                                    cx.notify();
                                })
                                .ok();
                            }))
                            .child(Button::new("redis-create-ttl-apply").size(ButtonSize::Sm).child(div().tw_text_xs().child("Apply")).on_click(move |_, _, cx| {
                                w2.update(cx, |s, cx| {
                                    let raw = s.ttl_draft.read(cx).value().to_string();
                                    let num: f64 = raw.trim().parse().unwrap_or(0.);
                                    if num.is_finite() && num > 0. {
                                        let secs = num * super::ttl_multiplier(&s.ttl_unit);
                                        s.ttl_seconds = js_number(secs);
                                        cx.notify();
                                    }
                                })
                                .ok();
                            })),
                    )
            })
            .into_any_element()
    }
}

impl Render for RedisCreateKeyView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(v) = self.pending_ttl_draft.take() {
            self.ttl_draft.update(cx, |s, cx| s.set_value(v, window, cx));
        }
        let t = cx.tokens().clone();
        let w = cx.entity().downgrade();
        let type_select = Select::with_search("redis-create-type")
            .w_full()
            .options(KEY_TYPES.iter().map(|v| SelectOption::new(*v, v.to_uppercase())))
            .value(Some(SharedString::from(self.key_type.clone())))
            .placeholder("Select type")
            .search_placeholder("Search types...")
            .empty_text("No types found.")
            .search_threshold(3)
            .on_change(move |v, _, cx| {
                w.update(cx, |s, cx| {
                    s.key_type = v.to_string();
                    cx.notify();
                })
                .ok();
            });
        let fields = div()
            .flex()
            .flex_col()
            .gap_4()
            .child(Self::field("Key", div().tw_text_xs().child(TextInput::new(&self.key)).into_any_element(), cx))
            .child(Self::field("Type", type_select.into_any_element(), cx))
            .child(Self::field(
                "Value",
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().tw_text_xs().child(TextArea::new(&self.raw_value).min_h(88.)))
                    .child(div().tw_text_xs().text_color(t.muted_foreground).child(type_help(&self.key_type)))
                    .into_any_element(),
                cx,
            ))
            .child(Self::field("TTL", div().flex().child(self.render_ttl(cx)).into_any_element(), cx));
        let saving = self.saving;
        div()
            .flex_1()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.studio_bg)
            .overflow_hidden()
            .child(
                div()
                    .p_8()
                    .pb_4()
                    .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(rexa_ui::tight("New Redis Key")))
                    .child(div().mt_1().tw_text_sm().text_color(t.muted_foreground).child("Create a key with value and optional TTL.")),
            )
            .child(
                div()
                    .px_8()
                    .pb_8()
                    .max_w(px(672.))
                    .w_full()
                    .child(fields)
                    .child(
                        div()
                            .mt_6()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(Button::new("redis-create-cancel").ghost().size(ButtonSize::Sm).label("Cancel").disabled(saving).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                            .child(Button::new("redis-create-submit").size(ButtonSize::Sm).label(if saving { "Creating..." } else { "Create Key" }).disabled(saving).on_click(cx.listener(|this, _, _, cx| this.create(cx)))),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_commands_match_the_original() {
        assert_eq!(build_create_commands(" k ", "string", " v ", Some(60)).unwrap(), vec!["SET \"k\" \"v\"", "EXPIRE \"k\" 60"]);
        assert_eq!(build_create_commands("h", "hash", "a=1, b=x=y", None).unwrap(), vec!["HSET \"h\" \"a\" \"1\" \"b\" \"x=y\""]);
        assert_eq!(build_create_commands("l", "list", "a\nb,c", None).unwrap(), vec!["RPUSH \"l\" \"a\" \"b\" \"c\""]);
        assert_eq!(build_create_commands("s", "set", "a", None).unwrap(), vec!["SADD \"s\" \"a\""]);
        assert_eq!(build_create_commands("z", "zset", "1 one, 2.5 two words", None).unwrap(), vec!["ZADD \"z\" 1 \"one\" 2.5 \"two words\""]);
        assert_eq!(build_create_commands("", "string", "v", None).unwrap_err(), "Key name is required.");
        assert_eq!(build_create_commands("h", "hash", "=1", None).unwrap_err(), "Hash values must be in field=value format.");
        assert_eq!(build_create_commands("z", "zset", "x one", None).unwrap_err(), "ZSET score must be a number.");
        assert_eq!(build_create_commands("l", "list", " , ", None).unwrap_err(), "Provide at least one list value.");
    }
}
