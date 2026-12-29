use super::{open_workspace_settings, Tab, TeamScreen};
use crate::ui;
use gpui::{div, prelude::*, px, Context, Div, FontWeight, SharedString};
use rexa_ui::{
    theme::mix, widgets::Icon, with_alpha, ActiveTokens, Align, Button, ButtonSize, IconName,
    Popover, Tooltip, Tw,
};

impl Tab {
    fn description(self) -> &'static str {
        match self {
            Tab::Dashboard => "See connections and team access",
            Tab::Connections => "Manage shared databases",
            Tab::Users => "View members and invite people",
            Tab::Roles => "Set permissions for your team",
            Tab::Invites => "Track sent invitations",
            Tab::Pending => "Approve or reject queries",
            Tab::Audit => "Review workspace changes",
            Tab::QueryLog => "Inspect past queries and run times",
        }
    }
}

impl TeamScreen {
    fn section_picker(&self, cx: &Context<Self>) -> Popover {
        let tab = self.tab;
        let screen = cx.entity();
        let t = cx.tokens();
        let hover = with_alpha(t.foreground, 0.055);
        let secondary = mix(t.foreground, 0.32, t.muted_foreground);
        Popover::new("team-section")
            .align(Align::Start)
            .side_offset(5.)
            .p(5.)
            .w(Some(266.))
            .trigger_with(move |open| {
                div()
                    .id("team-section-title")
                    .role(gpui::Role::Button)
                    .aria_label(format!("{} · Switch workspace section", tab.label()))
                    .flex()
                    .items_center()
                    .gap_2()
                    .h(px(32.))
                    .px_2()
                    .tw_rounded_md()
                    .cursor_pointer()
                    .tw_text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(open, |d| d.bg(hover))
                    .hover(|s| s.bg(hover))
                    .child(tab.label())
                    .child(
                        Icon::new(IconName::ChevronDown)
                            .size(px(14.))
                            .text_color(secondary),
                    )
            })
            .content(move |ctl, window, cx| {
                let fg = cx.tokens().foreground;
                div()
                    .id("team-section-options")
                    .max_h(px(
                        (f32::from(window.viewport_size().height) - 160.).max(108.)
                    ))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(Tab::ALL.into_iter().map(|target| {
                        let selected = target == tab;
                        let ctl = ctl.clone();
                        let screen = screen.clone();
                        div()
                            .id(SharedString::from(format!("team-tab-{}", target.label())))
                            .aria_label(target.label())
                            .aria_selected(selected)
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .px(px(10.))
                            .py_2()
                            .tw_rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(hover))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(div().tw_text_sm().text_color(fg).child(target.label()))
                                    .child(
                                        div()
                                            .tw_text_xs()
                                            .text_color(secondary)
                                            .child(target.description()),
                                    ),
                            )
                            .when(selected, |d| {
                                d.child(
                                    Icon::new(IconName::Check)
                                        .size(px(16.))
                                        .flex_none()
                                        .text_color(fg),
                                )
                            })
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                ctl.close(window, cx);
                                screen.update(cx, |this, cx| this.switch(target, window, cx));
                            })
                    }))
            })
    }

    pub(super) fn heading(&self, cx: &Context<Self>) -> Div {
        let tab = self.tab;
        let settings_hint = self
            .auth
            .as_ref()
            .map(|a| format!("Workspace settings · {}", a.url))
            .unwrap_or_else(|| "Workspace settings".into());
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap_2()
            .flex_none()
            .child(self.section_picker(cx))
            .child(div().flex_1())
            .when(tab != Tab::Dashboard, |d| {
                d.child(
                    div()
                        .w(px(210.))
                        .max_w_full()
                        .child(ui::search_box(&self.search, 28., cx)),
                )
            })
            .child(
                Tooltip::studio("Refresh").child(
                    Button::new("team-refresh")
                        .ghost()
                        .size(ButtonSize::IconSm)
                        .aria_label("Refresh")
                        .when(self.loading, |b| b.child(rexa_ui::Spinner::new(14.)))
                        .when(!self.loading, |b| b.icon(IconName::RefreshCw))
                        .disabled(self.loading)
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                ),
            )
            .child(
                Tooltip::studio(settings_hint).child(
                    Button::new("team-settings")
                        .ghost()
                        .size(ButtonSize::IconSm)
                        .aria_label("Workspace settings")
                        .icon(IconName::Settings)
                        .on_click(|_, _, cx| open_workspace_settings(cx)),
                ),
            )
            .when(tab == Tab::Dashboard, |d| {
                d.child(
                    Button::new("team-dashboard-invite")
                        .outline()
                        .size(ButtonSize::Sm)
                        .icon(IconName::UserPlus)
                        .label("Invite user")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.switch(Tab::Users, window, cx);
                            this.invite_email
                                .update(cx, |input, cx| input.focus(window, cx));
                        })),
                )
            })
    }
}
