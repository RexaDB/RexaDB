//! Port of app/studio/[id]/agents/AgentsClient.tsx (threads sidebar + chat
//! card) with components/studio/agents/agents-command-menu.tsx (⌘K) and the
//! DeleteConfirmDialog for threads. Hosted inside the studio as the `agents`
//! view (status bar "Agents") rather than the original's separate window
//! (lib/agents/open-agents-window.ts is intentionally not ported).
//!
//! Notes: rexa-ui's dialog layer is shared by every window, so the command
//! palette and the delete confirmation are drawn in this view's own modal
//! layer (same `Command` / `AlertDialog` primitives). The threads column keeps
//! the default 256px width (the drag-to-resize sash is not ported).

use crate::agents_chat_input::AgentsChatInput;
use crate::agents_chat_messages::AgentsChatMessages;
use crate::agents_harness::{AgentThread, AgentsHarness};
use crate::chat_store::now_ms;
use crate::chat_timestamp::{format_relative_short, format_working_duration};
use crate::provider_icons::{db_logo, provider_icon};
use gpui::{div, prelude::*, px, AnimationExt, AnyElement, AppContext, Context, Entity, FocusHandle, FontWeight, KeyDownEvent, MouseButton, SharedString, Subscription, Window};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::Icon;
use rexa_core::Session;
use rexa_ui::{tw, with_alpha, ActiveTokens, AlertDialog, AlertDialogSize, Button, Command, CommandGroup, CommandItem, IconName, Kbd, Tw};
use std::sync::Arc;
use std::time::Duration;

pub struct AgentsPanel {
    harness: Entity<AgentsHarness>,
    messages: Entity<AgentsChatMessages>,
    input: Entity<AgentsChatInput>,
    focus: FocusHandle,
    sidebar_width: f32,
    command_open: bool,
    pending_delete: Option<String>,
    renaming: Option<(String, Entity<InputState>)>,
    _subs: Vec<Subscription>,
}

impl AgentsPanel {
    pub fn new(session: Arc<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let harness = cx.new(|cx| AgentsHarness::new(session, cx));
        let messages = cx.new(|cx| AgentsChatMessages::new(harness.clone(), cx));
        let input = cx.new(|cx| AgentsChatInput::new(harness.clone(), window, cx));
        let subs = vec![cx.observe(&harness, |_, _, cx| cx.notify())];
        let focus = cx.focus_handle();
        let draft = input.read(cx).draft();
        draft.update(cx, |s, cx| s.focus(window, cx));
        Self { harness, messages, input, focus, sidebar_width: 256., command_open: false, pending_delete: None, renaming: None, _subs: subs }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        if (k.modifiers.platform || k.modifiers.control) && k.key.eq_ignore_ascii_case("k") {
            cx.stop_propagation();
            self.command_open = !self.command_open;
            cx.notify();
            return;
        }
        if k.key == "escape" && (self.command_open || self.pending_delete.is_some()) {
            cx.stop_propagation();
            self.command_open = false;
            self.pending_delete = None;
            let draft = self.input.read(cx).draft();
            draft.update(cx, |s, cx| s.focus(window, cx));
            cx.notify();
        }
    }

    fn start_rename(&mut self, thread: &AgentThread, window: &mut Window, cx: &mut Context<Self>) {
        let state = cx.new(|cx| InputState::new(window, cx).placeholder("Thread title"));
        state.update(cx, |s, cx| {
            s.set_value(thread.title.clone(), window, cx);
            s.focus(window, cx);
        });
        let id = thread.id.clone();
        let sub = cx.subscribe_in(&state, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.commit_rename(window, cx),
            _ => {}
        });
        self._subs.push(sub);
        self.renaming = Some((id, state));
        cx.notify();
    }

    fn commit_rename(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some((id, state)) = self.renaming.take() {
            let title = state.read(cx).value().trim().to_string();
            if !title.is_empty() {
                self.harness.update(cx, |h, cx| h.rename_thread(&id, &title, cx));
            }
        }
        cx.notify();
    }

    // ---- threads sidebar ----------------------------------------------------------------------

    /// `DotmCircular12`: 12 dots on a ring, a highlight running round (speed 1.7).
    fn dotm(color: gpui::Hsla) -> AnyElement {
        let r = 5.;
        let dots = (0..12).map(move |i| {
            let a = i as f32 / 12. * std::f32::consts::TAU;
            let (x, y) = (7. + r * a.sin() - 1., 7. - r * a.cos() - 1.);
            div().absolute().left(px(x)).top(px(y)).size(px(2.)).rounded_full().bg(color).with_animation(
                SharedString::from(format!("dotm-{i}")),
                gpui::Animation::new(Duration::from_millis((1000. / 1.7) as u64)).repeat(),
                move |d, p| {
                    let dist = ((p * 12. - i as f32).rem_euclid(12.)) / 12.;
                    d.opacity(1. - 0.8 * dist)
                },
            )
        });
        div().relative().size(px(14.)).flex_shrink_0().children(dots).into_any_element()
    }

    fn thread_row(&self, thread: &AgentThread, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let h = self.harness.read(cx);
        let active = h.active_thread.as_deref() == Some(thread.id.as_str());
        let streaming = active && h.is_streaming;
        let started = h.streaming_started_at;
        let preview = h.previews.get(&thread.id).cloned();
        let provider_id = thread.provider_id.clone().or(active.then(|| h.active_provider.clone())).unwrap_or_else(|| "rexadb".into());
        let conn_name = h.session.connection.name.clone();
        let db_type = h.db_type.clone();
        let group: SharedString = format!("thread-{}", thread.id).into();
        let fg = t.foreground;
        let renaming = self.renaming.as_ref().filter(|(id, _)| *id == thread.id).map(|(_, s)| s.clone());

        let status: AnyElement = if streaming {
            div().flex().items_center().gap(px(6.)).text_color(rexa_ui::ink("sky-400")).child(Self::dotm(tw("sky-500"))).child(format_working_duration(started, now_ms())).into_any_element()
        } else {
            let (id1, id2) = (thread.id.clone(), thread.id.clone());
            let th = thread.clone();
            div()
                .relative()
                .flex()
                .h_full()
                .items_center()
                .child(div().flex().items_center().text_color(if active { t.muted_foreground } else { with_alpha(t.muted_foreground, 0.6) }).group_hover(group.clone(), |s| s.opacity(0.)).child(format_relative_short(thread.updated_at, now_ms())))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .right_0()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .invisible()
                        .group_hover(group.clone(), |s| s.visible())
                        .child(
                            div()
                                .id(SharedString::from(format!("rename-{id1}")))
                                .flex()
                                .size_6()
                                .items_center()
                                .justify_center()
                                .tw_rounded_md()
                                .text_color(with_alpha(t.muted_foreground, 0.6))
                                .cursor_pointer()
                                .hover(move |s| s.bg(rexa_ui::veil(0.1)).text_color(fg))
                                .child(Icon::new(IconName::Pencil).size(px(12.)))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.start_rename(&th, window, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("delete-{id2}")))
                                .flex()
                                .size_6()
                                .mr(px(-6.))
                                .items_center()
                                .justify_center()
                                .tw_rounded_md()
                                .text_color(with_alpha(rexa_ui::ink("red-400"), 0.8))
                                .cursor_pointer()
                                .hover(|s| s.bg(with_alpha(tw("red-500"), 0.1)).text_color(rexa_ui::ink("red-400")))
                                .child(Icon::new(IconName::Trash).size(px(12.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.pending_delete = Some(id2.clone());
                                    cx.notify();
                                })),
                        ),
                )
                .into_any_element()
        };

        let second: AnyElement = match renaming {
            Some(state) => div()
                .min_w_0()
                .flex_1()
                .rounded(px(2.))
                .border_1()
                .border_color(rexa_ui::veil(0.1))
                .bg(gpui::hsla(0., 0., 0., 0.2))
                .px_1()
                .tw_text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.foreground)
                .child(Input::new(&state).appearance(false))
                .into_any_element(),
            None => div()
                .min_w_0()
                .flex_1()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .tw_text_sm()
                .when(active, |d| d.font_weight(FontWeight::MEDIUM).text_color(t.foreground))
                .when(!active, |d| d.text_color(with_alpha(t.foreground, 0.9)).group_hover(group.clone(), |s| s.text_color(fg)))
                .child(preview.unwrap_or_else(|| "master".into()))
                .into_any_element(),
        };

        let (id, th) = (thread.id.clone(), thread.clone());
        let muted = t.muted_foreground;
        div()
            .py(px(2.))
            .child(
                div()
                    .id(SharedString::from(format!("thread-{}", thread.id)))
                    .group(group.clone())
                    .relative()
                    .w_full()
                    .cursor_pointer()
                    .overflow_hidden()
                    .tw_rounded_md()
                    .border_1()
                    .when(active, |d| d.bg(rexa_ui::veil(0.08)).border_color(rexa_ui::veil(0.06)).text_color(t.foreground))
                    .when(!active, move |d| d.border_color(gpui::transparent_black()).text_color(muted).hover(move |s| s.bg(rexa_ui::veil(0.05)).border_color(rexa_ui::veil(0.04)).text_color(fg)))
                    .on_click(cx.listener(move |this, e: &gpui::ClickEvent, window, cx| {
                        if this.renaming.as_ref().is_some_and(|(r, _)| *r == id) {
                            return;
                        }
                        if e.click_count() == 2 {
                            this.start_rename(&th, window, cx);
                            return;
                        }
                        this.harness.update(cx, |h, cx| h.select_thread(Some(id.clone()), cx));
                    }))
                    .child(
                        div()
                            .px(px(10.))
                            .py_2()
                            .child(
                                div()
                                    .flex()
                                    .h_5()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().rounded(px(2.)).overflow_hidden().child(db_logo(&db_type, 12.)))
                                    .child(div().min_w_0().flex_1().overflow_hidden().text_ellipsis().whitespace_nowrap().tw_text_xs().when(active, |d| d.font_weight(FontWeight::MEDIUM).text_color(with_alpha(t.foreground, 0.8))).when(!active, |d| d.text_color(with_alpha(t.muted_foreground, 0.7))).child(conn_name))
                                    .child(div().relative().ml_auto().flex().h_5().min_w_8().flex_shrink_0().items_center().justify_end().tw_text_xs().child(status)),
                            )
                            .child(div().mt_1().flex().min_w_0().items_center().gap(px(6.)).child(second).child(provider_icon(&provider_id, 14., t.dark))),
                    ),
            )
            .into_any_element()
    }

    fn threads_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let threads = self.harness.read(cx).sorted_threads();
        let fg = t.foreground;
        let mut list = div().id("agents-thread-list").flex_1().min_h_0().overflow_y_scroll().px_1();
        if threads.is_empty() {
            list = list.child(
                div()
                    .px_2()
                    .py_12()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(div().mb_3().flex().size_10().items_center().justify_center().rounded_full().bg(rexa_ui::veil(0.04)).border_1().border_color(rexa_ui::veil(0.06)).child(Icon::new(IconName::FileText).size(px(20.)).text_color(with_alpha(t.muted_foreground, 0.3))))
                    .child(div().tw_text_xs().font_weight(FontWeight::MEDIUM).text_color(t.muted_foreground).child("No threads yet"))
                    .child(div().mt_1().text_center().text_size(px(11.)).line_height(px(17.875)).text_color(with_alpha(t.muted_foreground, 0.5)).child("Start a new thread to chat with the agent about this database.")),
            );
        }
        for th in &threads {
            list = list.child(self.thread_row(th, cx));
        }
        let muted = t.muted_foreground;
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py_2()
                    .child(div().px_1().tw_text_xs().font_weight(FontWeight::SEMIBOLD).text_color(t.muted_foreground).child("Threads"))
                    .child(
                        div()
                            .id("agents-new-thread")
                            .p_1()
                            .tw_rounded_md()
                            .text_color(with_alpha(t.muted_foreground, 0.5))
                            .cursor_pointer()
                            .hover(move |s| s.text_color(muted).bg(rexa_ui::veil(0.05)))
                            .child(Icon::new(IconName::Plus).size(px(14.)))
                            .on_click(cx.listener(|this, _, _, cx| this.harness.update(cx, |h, cx| h.create_thread(cx)))),
                    ),
            )
            .child(list)
            .child(
                div().flex_shrink_0().px_2().py_2().border_t_1().border_color(rexa_ui::veil(0.06)).child(
                    div()
                        .id("agents-new-chat")
                        .flex()
                        .w_full()
                        .items_center()
                        .gap_2()
                        .px(px(10.))
                        .py_2()
                        .tw_rounded_md()
                        .tw_text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted_foreground)
                        .border_1()
                        .border_dashed()
                        .border_color(rexa_ui::veil(0.1))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rexa_ui::veil(0.05)).text_color(fg).border_color(rexa_ui::veil(0.15)))
                        .child(Icon::new(IconName::Plus).size(px(14.)))
                        .child("New Chat")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.harness.update(cx, |h, cx| {
                                h.select_thread(None, cx);
                                h.clear_messages(cx);
                            })
                        })),
                ),
            )
            .into_any_element()
    }

    // ---- modal layer --------------------------------------------------------------------------

    fn command_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let this = cx.entity();
        let threads = self.harness.read(cx).sorted_threads();
        let mut groups = vec![CommandGroup::new("Actions").item(
            CommandItem::new("New Thread").value("new-thread").keywords(["new", "thread", "session", "chat"]).icon(IconName::Plus).on_select({
                let this = this.clone();
                move |_, cx| {
                    this.update(cx, |w, cx| {
                        w.command_open = false;
                        w.harness.update(cx, |h, cx| h.create_thread(cx));
                    })
                }
            }),
        )];
        if !threads.is_empty() {
            groups.push(CommandGroup::new("Threads").separator_before().items(threads.into_iter().map(|th| {
                let (this, id) = (this.clone(), th.id.clone());
                CommandItem::new(th.title.clone()).value(format!("thread-{}", th.id)).keywords([th.title.clone()]).icon(IconName::FileText).on_select(move |_, cx| {
                    this.update(cx, |w, cx| {
                        w.command_open = false;
                        w.harness.update(cx, |h, cx| h.select_thread(Some(id.clone()), cx));
                    })
                })
            })));
        }
        let studio_bg = t.studio_bg;
        div()
            .id("agents-command-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::hsla(0., 0., 0., 0.8))
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.command_open = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("agents-command")
                    .relative()
                    .w(px(512.))
                    .overflow_hidden()
                    .tw_rounded_lg()
                    .border_1()
                    .border_color(t.studio_border)
                    .bg(studio_bg)
                    .pb_10()
                    .shadow_2xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(Command::new("agents-command-menu").placeholder("Search threads...").empty_text("No matching threads.").max_h(320.).groups(groups))
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .flex()
                            .h_10()
                            .items_center()
                            .gap_2()
                            .border_t_1()
                            .border_color(t.studio_border)
                            .bg(studio_bg)
                            .px_4()
                            .tw_text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.muted_foreground)
                            .child(Kbd::new("Enter"))
                            .child("Select"),
                    ),
            )
            .into_any_element()
    }

    fn delete_dialog(&self, id: &str, cx: &mut Context<Self>) -> AnyElement {
        let t = cx.tokens().clone();
        let title = self.harness.read(cx).threads.iter().find(|th| th.id == id).map(|th| th.title.clone());
        let description = match title {
            Some(title) => format!("\"{title}\" and its conversation will be permanently removed. This cannot be undone."),
            None => "This thread and its conversation will be permanently removed. This cannot be undone.".into(),
        };
        div()
            .id("agents-delete-backdrop")
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::hsla(0., 0., 0., 0.1))
            .occlude()
            .child(
                AlertDialog::new()
                    .size(AlertDialogSize::Sm)
                    .plain_footer()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().flex().items_center().gap_2().child(Icon::new(IconName::CircleAlert).size(px(20.)).text_color(tw("red-500"))).child(div().tw_text_sm().font_weight(FontWeight::MEDIUM).text_color(t.foreground).child("Delete thread?")))
                            .child(div().tw_text_sm().text_color(t.muted_foreground).child(description)),
                    )
                    .footer(Button::new("agents-delete-cancel").ghost().label("Cancel").on_click({
                        let this = cx.entity();
                        move |_, _, cx| {
                            this.update(cx, |w, cx| {
                                w.pending_delete = None;
                                cx.notify();
                            })
                        }
                    }))
                    .footer(Button::new("agents-delete-confirm").destructive().colors(tw("red-600"), tw("red-500"), gpui::white()).label("Delete").on_click({
                        let this = cx.entity();
                        move |_, _, cx| {
                            this.update(cx, |w, cx| {
                                if let Some(id) = w.pending_delete.take() {
                                    w.harness.update(cx, |h, cx| h.delete_thread(&id, cx));
                                }
                                cx.notify();
                            })
                        }
                    })),
            )
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .into_any_element()
    }
}

impl Render for AgentsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = cx.tokens().clone();
        let content_bg = t.var("--shell-content-bg").unwrap_or(t.studio_bg);
        if self.harness.read(cx).is_streaming {
            window.request_animation_frame();
        }
        // AppSidebar threads column + the chat column, inside the studio tab.
        let sidebar = div()
            .flex()
            .flex_shrink_0()
            .h_full()
            .w(px(self.sidebar_width))
            .border_r_1()
            .border_color(t.border)
            .bg(content_bg)
            .p_1()
            .child(self.threads_sidebar(cx));
        let chat = div().flex().flex_1().flex_col().min_h_0().min_w_0().bg(content_bg).child(div().flex_1().min_h_0().child(self.messages.clone())).child(self.input.clone());
        let mut root = div()
            .id("agents-root")
            .track_focus(&self.focus)
            .capture_key_down(cx.listener(Self::on_key))
            .relative()
            .size_full()
            .flex()
            .min_h_0()
            .min_w_0()
            .text_color(t.foreground)
            .child(sidebar)
            .child(chat);
        if self.command_open {
            root = root.child(self.command_menu(cx));
        }
        if let Some(id) = self.pending_delete.clone() {
            root = root.child(self.delete_dialog(&id, cx));
        }
        root
    }
}
