//! Port of components/studio/agents/agents-chat-input.tsx with
//! agents-model-picker.tsx (provider rail + searchable model list, legacy
//! section) and agents-mode-picker.tsx (RexaDB app modes + provider modes).
//!
//! CSS emulation notes: the textarea auto-grows by rows (2 → 8 lines of 24px,
//! i.e. the original's 48–200px clamp); the trigger buttons are ghost `sm`
//! buttons with the `!h-8 rounded-md` overrides drawn directly.

use crate::agents_harness::AgentsHarness;
use crate::provider_icons::{provider_icon, sub_provider_icon_id};
use crate::provider_types::{AgentMode, AgentModel};
use gpui::{div, prelude::*, px, AnyElement, App, Context, Entity, FontWeight, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::Icon;
use rexa_ui::{white, with_alpha, ActiveTokens, Align, IconName, Popover, PopoverCtl, Side, Tokens, Tw};

pub struct AgentsChatInput {
    harness: Entity<AgentsHarness>,
    draft: Entity<TextareaState>,
    search: Entity<InputState>,
    legacy_expanded: bool,
    _subs: Vec<Subscription>,
}

fn truncate(d: gpui::Div) -> gpui::Div {
    d.overflow_hidden().text_ellipsis().whitespace_nowrap()
}

/// `hover:bg-[color-mix(in_srgb,var(--popover)_90%,var(--foreground))]`.
fn mix_hover(t: &Tokens) -> gpui::Hsla {
    with_alpha(t.foreground, 0.1)
}

fn ghost_trigger(id: &str, max_w: f32, t: &Tokens, open: bool) -> gpui::Stateful<gpui::Div> {
    let hover_bg = if t.dark { white(0.06) } else { with_alpha(t.muted, 0.6) };
    let fg = t.foreground;
    div()
        .id(SharedString::from(id.to_string()))
        .flex()
        .flex_shrink_0()
        .min_w_0()
        .max_w(px(max_w))
        .h_8()
        .items_center()
        .justify_between()
        .gap(px(6.))
        .px(px(10.))
        .tw_rounded_md()
        .whitespace_nowrap()
        .tw_text_xs()
        .text_color(t.muted_foreground)
        .cursor_pointer()
        .when(open, move |d| d.bg(hover_bg).text_color(fg))
        .hover(move |s| s.bg(hover_bg).text_color(fg))
}

fn chevron(t: &Tokens) -> impl IntoElement {
    Icon::new(IconName::ChevronDown).size(px(14.)).text_color(t.muted_foreground).opacity(0.5)
}

/// t3code's ordering: default first, then current / legacy split.
pub fn split_models(models: &[AgentModel]) -> (Vec<AgentModel>, Vec<AgentModel>) {
    let mut sorted = models.to_vec();
    sorted.sort_by_key(|m| !m.default_flag());
    let (legacy, current): (Vec<_>, Vec<_>) = sorted.into_iter().partition(|m| m.legacy());
    (current, legacy)
}

pub fn filter_models(models: &[AgentModel], q: &str) -> Vec<AgentModel> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return models.to_vec();
    }
    models.iter().filter(|m| m.label.to_lowercase().contains(&q) || m.id.to_lowercase().contains(&q) || m.description.as_ref().is_some_and(|d| d.to_lowercase().contains(&q))).cloned().collect()
}

impl AgentsChatInput {
    pub fn new(harness: Entity<AgentsHarness>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let draft = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 8).submit_on_enter(true).placeholder("Ask anything about this database…"));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search models..."));
        let subs = vec![
            cx.subscribe_in(&draft, window, |this, _, ev: &InputEvent, window, cx| match ev {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe(&search, |_, _, ev: &InputEvent, cx| {
                if matches!(ev, InputEvent::Change) {
                    cx.notify();
                }
            }),
            cx.observe(&harness, |_, _, cx| cx.notify()),
        ];
        Self { harness, draft, search, legacy_expanded: false, _subs: subs }
    }

    pub fn draft(&self) -> Entity<TextareaState> {
        self.draft.clone()
    }

    fn draft_text(&self, cx: &App) -> String {
        self.draft.read(cx).value().to_string()
    }

    /// `handleSend`.
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.draft_text(cx);
        if text.trim().is_empty() || self.harness.read(cx).is_streaming {
            return;
        }
        self.draft.update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.harness.update(cx, |h, cx| h.send_message(text, cx));
    }

    // ---- model picker -----------------------------------------------------------------------

    fn model_row(model: &AgentModel, selected: bool, provider_id: &str, provider_name: &str, t: &Tokens, on_select: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
        let icon_id = model.sub_provider.as_deref().and_then(sub_provider_icon_id).unwrap_or(provider_id).to_string();
        let hover = mix_hover(t);
        div()
            .id(SharedString::from(format!("model-{}", model.id)))
            .w_full()
            .min_w_0()
            .tw_rounded_md()
            .px_2()
            .py_2()
            .cursor_pointer()
            .text_color(t.foreground)
            .when(selected, |d| d.bg(with_alpha(t.foreground, 0.08)))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .on_click(move |_, w, cx| on_select(w, cx))
            .child(
                div()
                    .flex()
                    .w_full()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(truncate(div().min_w_0().tw_text_xs().line_height(px(16.5)).font_weight(FontWeight::MEDIUM)).child(model.label.clone()))
                            .child(
                                div()
                                    .mt_1()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(provider_icon(&icon_id, 12., t.dark))
                                    .child(truncate(div().min_w_0().tw_text_xs().line_height(px(16.5)).text_color(with_alpha(t.muted_foreground, 0.7))).child(model.description.clone().unwrap_or_else(|| provider_name.to_string()))),
                            ),
                    )
                    .when(selected, |d| d.child(Icon::new(IconName::Check).size(px(14.)).text_color(t.primary))),
            )
            .into_any_element()
    }

    fn model_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let h = self.harness.read(cx);
        let active = h.active_provider.clone();
        let models = h.provider_models(&active);
        let selected = h.selected_model.clone();
        let name = h.active_provider_meta().map(|p| p.name.clone()).unwrap_or_else(|| "Agent".into());
        let label = models.iter().find(|m| m.id == selected).map(|m| m.label.clone()).unwrap_or_else(|| if selected.is_empty() { name.clone() } else { selected.clone() });
        let this = cx.entity();
        let dark = t.dark;
        let trigger_icon = provider_icon(&active, 16., dark);
        Popover::new("agents-model-picker")
            .side(Side::Top)
            .align(Align::Start)
            .side_offset(8.)
            .w(Some(360.))
            .p(0.)
            .trigger_with({
                let t = t.clone();
                move |open| {
                    ghost_trigger("agents-model-trigger", 224., &t, open)
                        .child(div().flex().min_w_0().flex_1().items_center().gap(px(6.)).child(trigger_icon).child(truncate(div().min_w_0().flex_1()).child(label)))
                        .child(chevron(&t))
                }
            })
            .content(move |ctl, window, cx| this.update(cx, |this, cx| this.model_picker_content(ctl.clone(), window, cx)))
            .into_any_element()
    }

    fn model_picker_content(&mut self, ctl: PopoverCtl, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let h = self.harness.read(cx);
        let active = h.active_provider.clone();
        let providers = h.providers.clone();
        let detecting = h.is_detecting;
        let models = h.provider_models(&active);
        let selected = h.selected_model.clone();
        let name = h.active_provider_meta().map(|p| p.name.clone()).unwrap_or_else(|| "Agent".into());
        let query = self.search.read(cx).value().to_string();
        let (current, legacy) = split_models(&models);
        let fc = filter_models(&current, &query);
        let fl = filter_models(&legacy, &query);
        let searching = !query.trim().is_empty();
        let hover = mix_hover(&t);

        let mut rail = div().flex().flex_col().gap_1().p_1();
        if detecting {
            rail = rail.child(div().px_2().py_3().text_center().tw_text_xs().text_color(t.muted_foreground).child("Detecting..."));
        } else {
            for p in &providers {
                let ok = p.status == "installed";
                let (pid, harness, search) = (p.id.clone(), self.harness.clone(), self.search.clone());
                let this = cx.entity();
                rail = rail.child(
                    div()
                        .id(SharedString::from(format!("prov-{}", p.id)))
                        .flex()
                        .w_full()
                        .h(px(36.))
                        .items_center()
                        .justify_center()
                        .tw_rounded_md()
                        .when(ok, |d| {
                            d.cursor_pointer().hover(move |s| s.bg(hover)).on_click(move |_, window, cx| {
                                harness.update(cx, |h, cx| h.set_active_provider(&pid, cx));
                                search.update(cx, |s, cx| s.set_value("", window, cx));
                                this.update(cx, |this, cx| {
                                    this.legacy_expanded = false;
                                    cx.notify();
                                });
                            })
                        })
                        .when(!ok, |d| d.opacity(0.5))
                        .child(provider_icon(&p.id, 20., t.dark)),
                );
            }
        }

        let row = |m: &AgentModel| {
            let (id, harness, ctl) = (m.id.clone(), self.harness.clone(), ctl.clone());
            div()
                .child(Self::model_row(m, m.id == selected, &active, &name, &t, move |w, cx| {
                    harness.update(cx, |h, cx| h.set_selected_model(&id, cx));
                    ctl.close(w, cx);
                }))
                .child(div().h(px(2.)))
        };
        let mut list = div().pl_2().pr_2();
        if fc.is_empty() && (fl.is_empty() || (!self.legacy_expanded && !searching)) {
            list = list.child(div().px_2().py_6().text_center().tw_text_xs().text_color(t.muted_foreground).child("No models found"));
        } else {
            list = list.children(fc.iter().map(row));
            if !legacy.is_empty() && !fl.is_empty() {
                if !searching {
                    let expanded = self.legacy_expanded;
                    list = list.child(
                        div()
                            .id("legacy-models")
                            .w_full()
                            .tw_rounded_md()
                            .px_2()
                            .py_2()
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.legacy_expanded = !this.legacy_expanded;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_3()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .flex_1()
                                            .child(div().tw_text_xs().line_height(px(16.5)).font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Legacy models"))
                                            .child(div().mt_1().tw_text_xs().line_height(px(16.5)).text_color(with_alpha(t.muted_foreground, 0.7)).child(format!("{} models", fl.len()))),
                                    )
                                    .child(Icon::new(if expanded { IconName::ChevronLeft } else { IconName::ChevronDown }).size(px(16.)).text_color(t.foreground)),
                            ),
                    );
                }
                if self.legacy_expanded || searching {
                    list = list.children(fl.iter().map(row));
                }
            }
        }

        div()
            .flex()
            .h(px(346.))
            .overflow_hidden()
            .child(div().id("model-rail").w(px(44.)).flex_shrink_0().overflow_y_scroll().bg(with_alpha(t.muted, 0.3)).child(rail))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .flex_1()
                    .overflow_hidden()
                    .border_l_1()
                    .border_color(with_alpha(t.border, 0.7))
                    .bg(with_alpha(t.muted, 0.4))
                    .child(
                        div().px_2().pt_2().child(
                            div()
                                .border_b_1()
                                .border_color(with_alpha(t.border, 0.7))
                                .pb(px(10.))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(Icon::new(IconName::Search).size(px(16.)).text_color(t.muted_foreground).opacity(0.7))
                                        .child(div().h(px(26.)).flex_1().tw_text_sm().child(Input::new(&self.search).appearance(false))),
                                ),
                        ),
                    )
                    .child(div().id("model-list").min_h_0().flex_1().overflow_y_scroll().py(px(6.)).child(list)),
            )
            .into_any_element()
    }

    // ---- mode picker --------------------------------------------------------------------------

    fn mode_option(id: String, label: String, extra: Option<&'static str>, desc: Option<String>, selected: bool, t: &Tokens, on_select: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
        let hover = mix_hover(t);
        div()
            .id(SharedString::from(format!("mode-{id}")))
            .flex()
            .w_full()
            .items_start()
            .gap_2()
            .tw_rounded_md()
            .px_2()
            .py(px(6.))
            .cursor_pointer()
            .text_color(t.foreground)
            .when(selected, |d| d.bg(with_alpha(t.foreground, 0.08)))
            .when(!selected, |d| d.hover(move |s| s.bg(hover)))
            .on_click(move |_, w, cx| on_select(w, cx))
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .child(
                        truncate(div().tw_text_xs().line_height(px(16.5)).font_weight(FontWeight::MEDIUM))
                            .child(label)
                            .children(extra.map(|e| div().ml_1().text_size(px(10.)).font_weight(FontWeight::NORMAL).text_color(t.muted_foreground).child(e))),
                    )
                    .children(desc.map(|d| truncate(div().mt(px(2.)).text_size(px(11.)).line_height(px(15.125)).text_color(with_alpha(t.muted_foreground, 0.7))).child(d))),
            )
            .when(selected, |d| d.child(div().mt(px(2.)).child(Icon::new(IconName::Check).size(px(14.)).text_color(t.primary))))
            .into_any_element()
    }

    fn group_title(title: &str, t: &Tokens) -> AnyElement {
        div().px_2().py(px(6.)).text_size(px(10.)).font_weight(FontWeight::MEDIUM).text_color(with_alpha(t.muted_foreground, 0.7)).child(rexa_ui::tight(title.to_uppercase())).into_any_element()
    }

    fn mode_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let t = cx.tokens().clone();
        let h = self.harness.read(cx);
        let app_modes = h.app_modes.clone();
        let modes: Vec<AgentMode> = h.active_modes();
        if app_modes.is_empty() && modes.is_empty() {
            return None;
        }
        let active_app = app_modes.iter().find(|m| m.id == h.app_mode_id).or(app_modes.iter().find(|m| m.kind == "plan")).or(app_modes.first()).cloned();
        let active_mode = modes.iter().find(|m| m.id == h.selected_mode).or(modes.iter().find(|m| m.is_default == Some(true))).or(modes.first()).cloned();
        let label = active_app.as_ref().map(|m| m.label.clone()).or(active_mode.as_ref().map(|m| m.label.clone())).unwrap_or_else(|| "Mode".into());
        let harness = self.harness.clone();
        Some(
            Popover::new("agents-mode-picker")
                .side(Side::Top)
                .align(Align::Start)
                .side_offset(8.)
                .w(Some(256.))
                .p(4.)
                .trigger_with({
                    let t = t.clone();
                    move |open| ghost_trigger("agents-mode-trigger", 176., &t, open).child(truncate(div().min_w_0().flex_1()).child(label)).child(chevron(&t))
                })
                .content(move |ctl, _, cx| {
                    let t = cx.tokens().clone();
                    let mut col = div().flex().flex_col();
                    if !app_modes.is_empty() {
                        let mut g = div().py(px(2.)).child(Self::group_title("RexaDB", &t));
                        for m in &app_modes {
                            let (id, harness, ctl) = (m.id.clone(), harness.clone(), ctl.clone());
                            g = g.child(Self::mode_option(m.id.clone(), m.label.clone(), (!m.allow_sql_write).then_some("· propose only"), m.description.clone(), active_app.as_ref().map(|a| &a.id) == Some(&m.id), &t, move |w, cx| {
                                harness.update(cx, |h, cx| h.set_app_mode_id(&id, cx));
                                ctl.close(w, cx);
                            }));
                        }
                        col = col.child(g);
                    }
                    for (title, custom) in [(if app_modes.is_empty() { None } else { Some("Provider") }, false), (Some("Provider custom"), true)] {
                        let group: Vec<&AgentMode> = modes.iter().filter(|m| m.custom() == custom).collect();
                        if group.is_empty() {
                            continue;
                        }
                        let mut g = div().py(px(2.)).children(title.map(|t2| Self::group_title(t2, &t)));
                        for m in group {
                            let (id, harness, ctl) = (m.id.clone(), harness.clone(), ctl.clone());
                            g = g.child(Self::mode_option(m.id.clone(), m.label.clone(), None, m.description.clone(), active_mode.as_ref().map(|a| &a.id) == Some(&m.id), &t, move |w, cx| {
                                harness.update(cx, |h, cx| h.set_selected_mode(&id, cx));
                                ctl.close(w, cx);
                            }));
                        }
                        col = col.child(g);
                    }
                    col
                })
                .into_any_element(),
        )
    }
}

impl Render for AgentsChatInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let streaming = self.harness.read(cx).is_streaming;
        let can_send = !self.draft_text(cx).trim().is_empty();
        let primary_fg = t.var_or("--primary-foreground", t.background);
        let button: AnyElement = if streaming {
            let harness = self.harness.clone();
            let destructive = t.destructive;
            div()
                .id("agents-stop")
                .flex()
                .size_8()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(with_alpha(destructive, 0.9))
                .cursor_pointer()
                .hover(move |s| s.bg(destructive))
                .child(div().size(px(8.)).rounded(px(1.5)).bg(gpui::white()))
                .on_click(move |_, _, cx| harness.update(cx, |h, cx| h.stop_streaming(cx)))
                .into_any_element()
        } else {
            let primary = t.primary;
            div()
                .id("agents-send")
                .flex()
                .size_8()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(primary)
                .text_color(primary_fg)
                .when(!can_send, |d| d.opacity(0.3))
                .when(can_send, |d| d.cursor_pointer().hover(move |s| s.bg(with_alpha(primary, 0.9))).on_click(cx.listener(|this, _, window, cx| this.send(window, cx))))
                .child(Icon::new(IconName::ArrowUp).size(px(14.)).text_color(primary_fg))
                .into_any_element()
        };
        let draft = self.draft.clone();
        div().px_4().pb_4().child(
            div().mx_auto().w_full().min_w_0().max_w(px(768.)).child(
                div().rounded(px(22.)).bg(with_alpha(t.border, 0.5)).p_px().child(
                    div()
                        .rounded(px(20.))
                        .bg(t.card)
                        .child(
                            div()
                                .id("agents-editor")
                                .relative()
                                .cursor_text()
                                .px(px(14.))
                                .pt_4()
                                .on_click(move |_, window, cx| draft.update(cx, |s, cx| s.focus(window, cx)))
                                .child(div().min_h(px(48.)).tw_text_sm().line_height(px(24.)).text_color(t.foreground).child(Textarea::new(&self.draft).appearance(false))),
                        )
                        .child(
                            div()
                                .flex()
                                .h_10()
                                .min_w_0()
                                .items_end()
                                .justify_between()
                                .gap_2()
                                .px_2()
                                .pb_2()
                                .child(div().flex().h_8().min_w_0().flex_1().items_end().gap(px(2.)).child(self.model_picker(cx)).children(self.mode_picker(cx)))
                                .child(div().flex().h_8().flex_shrink_0().items_end().justify_end().child(button)),
                        ),
                ),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_split() {
        let mut a = AgentModel::new("a", "A");
        a.is_legacy = Some(true);
        let mut b = AgentModel::new("b", "Bee");
        b.is_default = Some(true);
        let (cur, leg) = split_models(&[AgentModel::new("c", "C"), a, b]);
        assert_eq!(cur[0].id, "b");
        assert_eq!(leg.len(), 1);
        assert_eq!(filter_models(&cur, "bee").len(), 1);
    }
}
