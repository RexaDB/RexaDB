//! Port of components/studio/ai/ai-settings-section.tsx + the persistence in
//! hooks/use-ai-provider-settings.ts / lib/db/actions-core.ts
//! (getGlobalAiSettings / saveGlobalAiSettings / normalizeGlobalAiSettings):
//! `user_ai_settings` row `user_id = 'global'`. The AI agent (rexa-ai) reads
//! the same row. Also the "Slash AI Trigger" card of settings-view.tsx.

use crate::model::SettingsModel;
use gpui::{div, prelude::*, px, AnyElement, AppContext, Context, Entity, FontWeight, SharedString, Window};
use gpui_component::input::{InputEvent, InputState};
use gpui_component::Icon;
use rexa_ui::{with_alpha, ActiveTokens, Button, ButtonSize, IconName, PasswordInput, Select, SelectOption, Switch, TextInput, Tw};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const PINNED: &[&str] = &["openai", "anthropic", "google", "openrouter", "trustedrouter", "kilo", "ollama"];

fn default_providers() -> Vec<(&'static str, Option<&'static str>)> {
    vec![
        ("openai", None),
        ("google", None),
        ("anthropic", None),
        ("openrouter", Some("https://openrouter.ai/api/v1")),
        ("trustedrouter", Some("https://api.trustedrouter.com/v1")),
        ("kilo", Some("https://api.kilo.ai/api/gateway")),
        ("ollama", Some("http://localhost:11434/v1")),
        ("external", None),
    ]
}

pub fn label_for(id: &str) -> String {
    match id {
        "openai" => "OpenAI",
        "anthropic" => "Anthropic",
        "google" => "Google",
        "openrouter" => "OpenRouter",
        "trustedrouter" => "TrustedRouter",
        "kilo" => "Kilo Code",
        "ollama" => "Ollama",
        "exa" => "Exa (web search)",
        other => catalog().iter().find(|entry| entry.id == other).map_or(other, |entry| entry.name.as_str()),
    }
    .to_string()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CatalogProvider {
    id: String,
    name: String,
    base_url: Option<String>,
    models: Vec<CatalogModel>,
}

#[derive(serde::Deserialize)]
struct CatalogModel {
    id: String,
    name: String,
}

fn catalog() -> &'static [CatalogProvider] {
    static CATALOG: std::sync::OnceLock<Vec<CatalogProvider>> = std::sync::OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut entries: Vec<CatalogProvider> =
            serde_json::from_str(include_str!("../../../assets/ai-provider-catalog.json"))
                .expect("bundled Pi provider catalog");
        for id in PINNED {
            if !entries.iter().any(|entry| entry.id == *id) {
                entries.push(CatalogProvider {
                    id: id.to_string(),
                    name: label_for(id),
                    base_url: default_providers().into_iter().find(|(key, _)| key == id)
                        .and_then(|(_, url)| url.map(str::to_string)),
                    models: Vec::new(),
                });
            }
        }
        entries.sort_by_cached_key(|entry| entry.name.to_lowercase());
        entries
    })
}

/// normalizeGlobalAiSettings.
pub fn normalize(input: &Value) -> Value {
    let providers = input.get("providers").and_then(|p| p.as_object()).cloned().unwrap_or_default();
    let mut ids: Vec<String> = default_providers().iter().map(|(id, _)| id.to_string()).collect();
    for k in providers.keys() {
        if !ids.contains(k) {
            ids.push(k.clone());
        }
    }
    let defaults: HashMap<&str, Option<&str>> = default_providers().into_iter().collect();
    let mut out = Map::new();
    for id in ids {
        let cfg = providers.get(&id).cloned().unwrap_or(Value::Null);
        let mut p = cfg.as_object().cloned().unwrap_or_default();
        p.insert("apiKey".into(), Value::from(cfg.get("apiKey").and_then(|v| v.as_str()).unwrap_or("")));
        let models: Vec<Value> = cfg
            .get("models")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|m| m.as_str()).map(str::trim).filter(|m| !m.is_empty()).map(Value::from).collect())
            .unwrap_or_default();
        p.insert("models".into(), Value::Array(models));
        match cfg.get("baseUrl").and_then(|v| v.as_str()).map(str::to_string).or_else(|| defaults.get(id.as_str()).copied().flatten().map(str::to_string)) {
            Some(b) => p.insert("baseUrl".into(), Value::from(b)),
            None => p.remove("baseUrl"),
        };
        out.insert(id, Value::Object(p));
    }
    json!({
        "permissionMode": if input.get("permissionMode").and_then(|v| v.as_str()) == Some("schema_only") { "schema_only" } else { "schema_with_data" },
        "defaultProvider": input.get("defaultProvider").and_then(|v| v.as_str()).unwrap_or("").trim(),
        "defaultModel": input.get("defaultModel").and_then(|v| v.as_str()).unwrap_or("").trim(),
        "providers": out,
    })
}

pub fn load_settings() -> Value {
    let raw = rexa_store::Store::open().ok().and_then(|s| s.global_ai_settings_json().ok().flatten()).and_then(|j| serde_json::from_str(&j).ok());
    normalize(&raw.unwrap_or(Value::Null))
}

pub fn save_settings(settings: &Value) -> anyhow::Result<()> {
    rexa_store::Store::open()?.save_global_ai_settings_json(&normalize(settings).to_string())
}

fn usable(id: &str, c: &Value) -> bool {
    (id == "ollama" || !c["apiKey"].as_str().unwrap_or("").trim().is_empty()) && c["models"].as_array().is_some_and(|m| !m.is_empty())
}

pub struct AiSection {
    model: Entity<SettingsModel>,
    settings: Value,
    open: Option<String>,
    keys: HashMap<String, Entity<InputState>>,
    drafts: HashMap<String, Entity<InputState>>,
    base_urls: HashMap<String, Entity<InputState>>,
    provider_subs: HashMap<String, Vec<gpui::Subscription>>,
    query: Entity<InputState>,
    _query_sub: gpui::Subscription,
    page: &'static str,
    show_catalog: bool,
    catalog_columns: std::rc::Rc<std::cell::Cell<u16>>,
}

impl AiSection {
    pub(crate) fn navigate(&mut self, page: &'static str, cx: &mut Context<Self>) {
        self.page = page;
        self.show_catalog = false;
        cx.notify();
    }

    pub fn new(model: Entity<SettingsModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = load_settings();
        let query = cx.new(|cx| InputState::new(window, cx).placeholder("Search providers…"));
        let _query_sub = cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        let mut this = Self {
            model, settings, open: None, keys: HashMap::new(), drafts: HashMap::new(),
            base_urls: HashMap::new(), provider_subs: HashMap::new(),
            query, _query_sub, page: "", show_catalog: false,
            catalog_columns: std::rc::Rc::new(std::cell::Cell::new(1)),
        };
        for id in PINNED.iter().copied().chain(["exa"]) {
            this.init_provider_fields(id, window, cx);
        }
        this
    }

    fn init_provider_fields(&mut self, id: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if self.keys.contains_key(id) {
            return;
        }

        let key = self.settings["providers"][id]["apiKey"].as_str().unwrap_or("").to_string();
        let key = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder("sk-...").default_value(key));
        let key_sub = cx.subscribe(&key, move |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                this.update_provider(id, "apiKey", Value::from(value), cx);
            }
        });
        self.keys.insert(id.to_string(), key);

        let draft = cx.new(|cx| InputState::new(window, cx).placeholder("model-id"));
        let draft_sub = cx.subscribe_in(&draft, window, move |this, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                let value = state.read(cx).value().trim().to_string();
                state.update(cx, |input, cx| input.set_value("", window, cx));
                this.add_model(id, value, cx);
            }
        });
        self.drafts.insert(id.to_string(), draft);

        let base = self.settings["providers"][id]["baseUrl"].as_str().unwrap_or("").to_string();
        let base = cx.new(|cx| InputState::new(window, cx).placeholder("Provider default").default_value(base));
        let base_sub = cx.subscribe(&base, move |this, state, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let value = state.read(cx).value().to_string();
                this.update_provider(id, "baseUrl", Value::from(value), cx);
            }
        });
        self.base_urls.insert(id.to_string(), base);
        self.provider_subs.insert(id.to_string(), vec![key_sub, draft_sub, base_sub]);
    }

    fn update_settings(&mut self, next: Value, cx: &mut Context<Self>) {
        self.settings = normalize(&next);
        if let Err(e) = save_settings(&self.settings) {
            rexa_ui::toast::error(format!("Failed to save AI settings: {e}"), cx);
        }
        cx.notify();
    }

    fn update_provider(&mut self, id: &str, field: &str, value: Value, cx: &mut Context<Self>) {
        let mut next = self.settings.clone();
        if !next["providers"][id].is_object() {
            next["providers"][id] = json!({"apiKey": "", "models": []});
        }
        next["providers"][id][field] = value;
        self.update_settings(next, cx);
    }

    fn add_model(&mut self, id: &str, model: String, cx: &mut Context<Self>) {
        if model.is_empty() {
            return;
        }
        let mut models: Vec<Value> = self.settings["providers"][id]["models"].as_array().cloned().unwrap_or_default();
        if !models.iter().any(|m| m.as_str() == Some(model.as_str())) {
            models.push(Value::from(model));
        }
        self.update_provider(id, "models", Value::Array(models), cx);
    }

    fn card(&self, cx: &gpui::App) -> gpui::Div {
        let t = cx.tokens();
        div().border_t_1().border_color(t.border).pt_4()
    }

    fn label(text: &'static str, cx: &gpui::App) -> impl IntoElement {
        div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(cx.tokens().muted_foreground).child(text)
    }

    fn avatar(id: &str, label: &str, cx: &gpui::App) -> AnyElement {
        let t = cx.tokens();
        match rexa_ui::provider_logo::ai_provider_logo(id, 20., t) {
            Some(logo) => logo,
            None => div()
                .size_5()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(t.muted)
                .tw_text_10()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted_foreground)
                .child(label.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default())
                .into_any_element(),
        }
    }

    fn provider_item(&self, id: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let cfg = self.settings["providers"][id].clone();
        let models: Vec<String> = cfg["models"].as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(str::to_string)).collect()).unwrap_or_default();
        let open = self.open.as_deref() == Some(id);
        let label = label_for(id);
        let count = if models.is_empty() { "No models".to_string() } else { format!("{} model{}", models.len(), if models.len() == 1 { "" } else { "s" }) };
        let header = div()
            .id(SharedString::from(format!("ai-prov-{id}")))
            .flex()
            .items_center()
            .gap_3()
            .px_4()
            .py_3()
            .cursor_pointer()
            .hover(|s| s.bg(with_alpha(t.muted, 0.5)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open = if this.open.as_deref() == Some(id) { None } else { Some(id.to_string()) };
                cx.notify();
            }))
            .child(Self::avatar(id, &label, cx))
            .child(div().flex_1().tw_text_sm().font_weight(FontWeight::MEDIUM).child(label))
            .child(div().tw_text_xs().text_color(t.muted_foreground).child(count))
            .child(Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown }).size_4().text_color(t.muted_foreground));
        div().border_b_1().border_color(t.border)
            .child(header)
            .children(open.then(|| self.provider_editor(id, false, cx)))
            .into_any_element()
    }

    fn provider_editor(&self, id: &'static str, full: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let cfg = &self.settings["providers"][id];
        let models = cfg["models"].as_array().into_iter().flatten().filter_map(Value::as_str);
        let entry = catalog().iter().find(|entry| entry.id == id);
        let mut list = div().flex().flex_wrap().gap(px(6.));
        for m in models {
            let mm = m.to_string();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .tw_rounded_md()
                    .border_1()
                    .border_color(t.border)
                    .px_2()
                    .py(px(2.))
                    .tw_text_xs()
                    .font_family(rexa_ui::MONO)
                    .child(m.to_string())
                    .child(
                        div()
                            .id(SharedString::from(format!("rm-model-{id}-{m}")))
                            .cursor_pointer()
                            .text_color(t.muted_foreground)
                            .hover(|s| s.text_color(t.foreground))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let models: Vec<Value> = this.settings["providers"][id]["models"]
                                    .as_array()
                                    .cloned()
                                    .unwrap_or_default()
                                    .into_iter()
                                    .filter(|v| v.as_str() != Some(mm.as_str()))
                                    .collect();
                                this.update_provider(id, "models", Value::Array(models), cx);
                            }))
                            .child(Icon::new(IconName::X).size_3()),
                    ),
            );
        }
        let draft = self.drafts[id].clone();
        let d2 = draft.clone();
        div()
            .when(!full, |d| d.border_t_1().border_color(t.border).px_4().pb_4().pt_3())
            .flex()
            .flex_col()
            .gap_4()
            .child(div().flex().flex_col().gap(px(6.)).child(Self::label("API Key", cx)).child(PasswordInput::new(SharedString::from(format!("ai-key-{id}")), &self.keys[id])))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(Self::label("Models", cx))
                    .child(list)
                    .children(entry.filter(|entry| !entry.models.is_empty()).map(|entry| {
                        let entity = cx.entity();
                        Select::with_search(SharedString::from(format!("ai-catalog-model-{id}")))
                            .w_full()
                            .placeholder("Choose a model")
                            .options(entry.models.iter().filter(|model| {
                                !cfg["models"].as_array().is_some_and(|selected| selected.iter().any(|m| m.as_str() == Some(&model.id)))
                            }).map(|model| SelectOption::new(model.id.clone(), model.name.clone())))
                            .on_change(move |value, _, cx| entity.update(cx, |this, cx| {
                                this.add_model(id, value.to_string(), cx);
                            }))
                    }))
                    .child(
                        div().flex().gap_2().child(div().flex_1().child(TextInput::new(&draft))).child(
                            Button::new(SharedString::from(format!("ai-add-{id}"))).outline().icon(IconName::Plus).label("Add Model").on_click(cx.listener(move |this, _, w, cx| {
                                let v = d2.read(cx).value().trim().to_string();
                                d2.update(cx, |s, cx| s.set_value("", w, cx));
                                this.add_model(id, v, cx);
                            })),
                        ),
                    ),
            )
            .when(full || id == "openrouter" || id == "ollama", |d| {
                d.child(div().flex().flex_col().gap(px(6.))
                    .child(Self::label("Base URL", cx))
                    .child(TextInput::new(&self.base_urls[id])))
            })
            .when(full && !PINNED.contains(&id), |d| {
                d.child(Button::new("ai-remove-provider").outline().label("Remove provider")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut next = this.settings.clone();
                        if let Some(providers) = next["providers"].as_object_mut() {
                            providers.remove(id);
                        }
                        this.provider_subs.remove(id);
                        this.keys.remove(id);
                        this.drafts.remove(id);
                        this.base_urls.remove(id);
                        this.update_settings(next, cx);
                        rexa_ui::close_top(cx);
                    })))
            })
    }

    fn open_provider_dialog(&self, id: &'static str, cx: &mut Context<Self>) {
        let settings = cx.entity();
        let editor = cx.new(|cx: &mut Context<ProviderDialog>| {
            let subscription = cx.observe(&settings, |_, _, cx| cx.notify());
            ProviderDialog { settings, id, _subscription: subscription }
        });
        rexa_ui::open_dialog(cx, move |_, cx| {
            let t = cx.tokens();
            let label = label_for(id);
            rexa_ui::Dialog::new().max_w(384.)
                .header(div().flex().items_center().gap_2()
                    .child(Self::avatar(id, &label, cx))
                    .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).text_color(t.foreground).child(label)))
                .child(editor.clone())
        });
    }

    fn providers_page(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let back = Button::new("ai-providers-back").ghost().icon(IconName::ArrowLeft).label("Back")
            .on_click(cx.listener(|this, _, _, cx| {
                this.show_catalog = false;
                cx.notify();
            }));
        let mut page = div().flex().flex_col().gap_4().child(
            div().flex().items_center().gap_2()
                .child(back)
                .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Providers")),
        );
        let query = self.query.read(cx).value().trim().to_lowercase();
        let columns = self.catalog_columns.clone();
        let view = cx.entity_id();
        let measure = gpui::canvas(
            move |bounds, window, _| {
                let rem = f32::from(window.rem_size());
                let gap = rem * 0.75;
                let width = f32::from(bounds.size.width);
                let count = ((width + gap) / (rem * 9.5 + gap)).floor().clamp(1., 6.) as u16;
                if columns.replace(count) != count {
                    window.on_next_frame(move |_, cx| cx.notify(view));
                }
            },
            |_, _, _, _| {},
        ).absolute().inset_0();
        let mut cards = div().grid().grid_cols(self.catalog_columns.get()).gap_3().w_full();
        let mut found = false;
        for entry in catalog() {
            let id = entry.id.as_str();
            let label = label_for(id);
            if !label.to_lowercase().contains(&query) && !id.contains(&query) {
                continue;
            }
            found = true;
            let config = &self.settings["providers"][id];
            let count = config["models"].as_array().map_or(0, Vec::len);
            cards = cards.child(div()
                .id(SharedString::from(format!("ai-catalog-provider-{id}")))
                .min_w_0().p_3().tw_rounded_lg().border_1().border_color(t.border)
                .bg(t.card).hover(|style| style.bg(t.muted)).cursor_pointer()
                .child(Self::avatar(id, &label, cx))
                .child(div().mt_2().tw_text_sm().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child(match count {
                    0 => "Not configured".to_string(),
                    1 => "1 model".to_string(),
                    n => format!("{n} models"),
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.settings["providers"][id].is_null() {
                        let mut next = this.settings.clone();
                        next["providers"][id] = json!({"apiKey": "", "models": [], "baseUrl": entry.base_url});
                        this.update_settings(next, cx);
                    }
                    this.init_provider_fields(id, window, cx);
                    this.open_provider_dialog(id, cx);
                })));
        }
        page = page.child(TextInput::new(&self.query))
            .child(div().relative().w_full().child(measure).child(cards));
        if !found {
            page = page.child(div().tw_text_sm().text_color(t.muted_foreground).child("No providers match your search."));
        }
        page.into_any_element()
    }
}

struct ProviderDialog {
    settings: Entity<AiSection>,
    id: &'static str,
    _subscription: gpui::Subscription,
}

impl Render for ProviderDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = self.settings.update(cx, |settings, cx| {
            settings.provider_editor(self.id, true, cx).into_any_element()
        });
        div().id("ai-provider-dialog-fields")
            .max_h(window.viewport_size().height * 0.7)
            .overflow_y_scroll()
            .child(editor)
    }
}

impl Render for AiSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.show_catalog {
            return self.providers_page(cx);
        }
        let t = cx.tokens().clone();
        let s = self.settings.clone();
        let providers = s["providers"].as_object().cloned().unwrap_or_default();
        let usable_list: Vec<(String, Vec<String>)> = providers
            .iter()
            .filter(|(id, c)| usable(id, c))
            .map(|(id, c)| (id.clone(), c["models"].as_array().unwrap().iter().filter_map(|m| m.as_str().map(str::to_string)).collect()))
            .collect();
        let dp = s["defaultProvider"].as_str().unwrap_or("").to_string();
        let active_provider = if usable_list.iter().any(|(p, _)| *p == dp) { dp } else { String::new() };
        let active_models = usable_list.iter().find(|(p, _)| *p == active_provider).map(|(_, m)| m.clone()).unwrap_or_default();
        let dm = s["defaultModel"].as_str().unwrap_or("").to_string();
        let active_model = if active_models.contains(&dm) { dm } else { String::new() };
        let this = cx.entity();
        let (t1, t2, t3) = (this.clone(), this.clone(), this.clone());
        let slash = self.model.read(cx).bool("slashAiTrigger");
        let m = self.model.clone();

        let back = || Button::new("ai-home").ghost().pill().size(ButtonSize::Sm)
            .icon(IconName::ArrowLeft).label("AI assistant")
            .on_click(cx.listener(|this, _, _, cx| this.navigate("", cx)));
        let detail = div().flex().flex_col().gap_4().child(div().flex().child(back()));
        match self.page {
            "ai-models" => return detail
                    .child(
                        self.card(cx)
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Default model"))
                            .child(div().mt_1().tw_text_xs().text_color(t.muted_foreground).child("Choose the provider and model for quick actions like AI filters."))
                            .child(
                                div()
                                    .mt_2().flex_wrap()
                                    .flex()
                                    .gap_2()
                                    .child(
                                        Select::new("ai-default-provider")
                                            .w(px(220.))
                                            .placeholder("Select default provider")
                                            .options(usable_list.iter().map(|(p, _)| SelectOption::new(p.clone(), label_for(p))))
                                            .value((!active_provider.is_empty()).then_some(active_provider.clone()))
                                            .on_change(move |v, _, cx| t2.update(cx, |a, cx| {
                                                let mut n = a.settings.clone();
                                                n["defaultProvider"] = Value::from(v.to_string());
                                                n["defaultModel"] = Value::from(if v.starts_with("cli:") { "default" } else { "" });
                                                a.update_settings(n, cx);
                                            })),
                                    )
                                    .child(
                                        Select::new("ai-default-model")
                                            .w(px(220.))
                                            .placeholder("Select default model")
                                            .disabled(active_provider.is_empty())
                                            .options(active_models.iter().map(|m| SelectOption::simple(m.clone())))
                                            .value((!active_model.is_empty()).then_some(active_model))
                                            .on_change(move |v, _, cx| t3.update(cx, |a, cx| {
                                                let mut n = a.settings.clone();
                                                n["defaultModel"] = Value::from(v.to_string());
                                                a.update_settings(n, cx);
                                            })),
                                    ),
                            ),
                    )

                .when(usable_list.is_empty(), |d| d.child(Button::new("ai-connect").outline().pill()
                    .label("Set up a model provider").on_click(cx.listener(|this, _, _, cx| this.navigate("ai-providers", cx)))))
                .into_any_element(),
            "ai-search" => return detail
                    .child(
                        self.card(cx)
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Web search"))
                            .child(div().mt_1().tw_text_xs().text_color(t.muted_foreground).child(
                                "Web search is free, with a daily allowance. Sign in for extra searches, or add your own Exa API key to use your Exa account.",
                            ))
                            .child(div().mt_2().child(PasswordInput::new("ai-key-exa", &self.keys["exa"]))),
                    )
                .into_any_element(),
            "ai-providers" => {
        let mut accordions = div().flex().flex_col().border_t_1().border_color(t.border);
        for id in PINNED {
            if providers.contains_key(*id) {
                accordions = accordions.child(self.provider_item(id, cx));
            }
        }
                return detail
                    .child(
                        div().flex().items_center().justify_between()
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Model providers"))
                            .child(Button::new("ai-configure").outline().pill().size(ButtonSize::Sm).label("All providers").icon_end(IconName::ArrowRight).on_click(cx.listener(|this, _, _, cx| {
                                this.show_catalog = true;
                                cx.notify();
                            }))),
                    )
                    .child(accordions).into_any_element();
            }
            _ => {}
        }
        let mut links = div().flex().gap_3();
        for (id, label, caption, art) in [
            ("ai-models", "Default model", "Provider and model for quick actions", include_str!("../../../assets/ui/settings-model.svg")),
            ("ai-search", "Web search", "Daily allowance and Exa API key", include_str!("../../../assets/ui/settings-search.svg")),
            ("ai-providers", "Model providers", "API keys, endpoints and models", include_str!("../../../assets/ui/settings-providers.svg")),
        ] {
            links = links.child(div().id(id).flex_1().min_w_0().flex().flex_col().p_3().gap_2()
                .tw_rounded_xl().border_1().border_color(t.border).cursor_pointer()
                .hover(|s| s.bg(t.muted).border_color(t.primary))
                .on_click(cx.listener(move |this, _, _, cx| this.navigate(id, cx)))
                .child(div().w_full().tw_rounded_lg().bg(rexa_ui::with_alpha(t.muted, 0.35))
                    .child(crate::artwork::illustration(art, cx)))
                .child(div().flex().items_center().justify_between().tw_text_sm().font_weight(FontWeight::SEMIBOLD)
                    .child(label).child(Icon::new(IconName::ArrowRight).size_4().text_color(t.muted_foreground)))
                .child(div().tw_text_xs().text_color(t.muted_foreground).child(caption)));
        }
        div()
            .flex()
            .flex_col()
            .gap_4()
            .child(crate::rows::section_title("AI assistant"))
            .child(links)
                    .child(
                        div().flex().flex_col().gap_2()
                            .child(div().tw_text_sm().font_weight(FontWeight::SEMIBOLD).child("Database permissions"))
                            .child(rexa_ui::ai_access::choices(
                                s["permissionMode"].as_str().unwrap_or("schema_with_data"),
                                &t,
                                move |value, _, cx| t1.update(cx, |a, cx| {
                                    let mut n = a.settings.clone();
                                    n["permissionMode"] = Value::from(value);
                                    a.update_settings(n, cx);
                                }),
                            )),
                    )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(crate::rows::title_block("Slash AI trigger", "Type / in an empty editor to activate AI mode.", None, cx))
                    .child(Switch::new("slash-ai").checked(slash).on_change(move |v, _, cx| m.update(cx, |m, cx| m.set("slashAiTrigger", v, cx)))),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn normalizes_defaults() {
        let n = super::normalize(&serde_json::Value::Null);
        assert_eq!(n["permissionMode"], "schema_with_data");
        assert_eq!(n["providers"]["ollama"]["baseUrl"], "http://localhost:11434/v1");
        assert_eq!(n["providers"]["openai"]["models"], serde_json::json!([]));
    }

    #[test]
    fn trustedrouter_is_offered_with_its_models() {
        let entry = super::catalog().iter().find(|entry| entry.id == "trustedrouter").unwrap();
        assert_eq!(super::label_for(&entry.id), "TrustedRouter");
        assert_eq!(entry.base_url.as_deref(), Some("https://api.trustedrouter.com/v1"));
        assert!(entry.models.iter().any(|model| model.id == "trustedrouter/auto"));
        let n = super::normalize(&serde_json::Value::Null);
        assert_eq!(n["providers"]["trustedrouter"]["baseUrl"], "https://api.trustedrouter.com/v1");
        assert!(super::PINNED.contains(&"trustedrouter"));
    }
}
