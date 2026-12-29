use super::{api, Tab, TeamScreen};
use crate::common;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, SharedString};
use gpui_component::scroll::ScrollableElement;
use rexa_ui::{theme::mix, widgets::Icon, ActiveTokens, Button, ButtonSize, IconName, Tokens, Tw};
use serde_json::Value;

const PREVIEW_ROWS: usize = 5;

impl TeamScreen {
    pub(super) fn render_dashboard(&self, cx: &Context<Self>) -> AnyElement {
        let t = cx.tokens();
        let roles = &self.loaded.roles;
        let connections = &self.loaded.connections;
        let (users, preview) = role_breakdown(roles);
        let stats = [
            (Tab::Users, users),
            (Tab::Roles, roles.len() as u64),
            (Tab::Connections, connections.len() as u64),
        ];

        let metrics = div()
            .flex()
            .flex_wrap()
            .gap_3()
            .children(stats.into_iter().map(|(tab, count)| metric(tab, count, cx)));

        let details = div()
            .flex()
            .flex_wrap()
            .gap_4()
            .child(
                panel(
                    "Recent connections",
                    Tab::Connections,
                    (!connections.is_empty()).then_some("View all"),
                    cx,
                )
                .flex_basis(px(340.))
                .flex_grow(2.)
                .when(connections.is_empty(), |d| d.child(empty_connections(t)))
                .children(
                    connections
                        .iter()
                        .take(PREVIEW_ROWS)
                        .enumerate()
                        .map(|(index, connection)| connection_row(index, connection, t)),
                ),
            )
            .child(
                panel("Users by role", Tab::Roles, Some("Manage"), cx)
                    .flex_basis(px(260.))
                    .flex_grow(1.)
                    .when(roles.is_empty(), |d| {
                        d.child(crate::ui::empty_state(
                            IconName::Shield,
                            "No roles yet",
                            Some("Create a role to set permissions for your team.".into()),
                            None,
                            cx,
                        ))
                    })
                    .children(
                        preview
                            .into_iter()
                            .enumerate()
                            .map(|(index, (role, count))| role_row(index, role, count, t)),
                    ),
            );

        div()
            .id("team-dashboard")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .w_full()
                    .max_w(px(1080.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .px_6()
                    .pb_6()
                    .gap_5()
                    .child(metrics)
                    .child(details),
            )
            .into_any_element()
    }
}

fn surface(t: &Tokens) -> Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .tw_rounded_lg()
        .border_1()
        .border_color(t.studio_border)
        .bg(mix(t.foreground, 0.025, t.studio_bg))
}

fn metric(tab: Tab, count: u64, cx: &Context<TeamScreen>) -> impl IntoElement {
    let t = cx.tokens();
    surface(t)
        .id(SharedString::from(format!("team-stat-{}", tab.label())))
        .aria_label(format!("{}: {count}", tab.label()))
        .flex_basis(px(160.))
        .flex_grow(1.)
        .p_4()
        .gap_2()
        .cursor_pointer()
        .hover(|d| {
            d.bg(t.studio_row_hover)
                .border_color(mix(t.foreground, 0.25, t.studio_border))
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .tw_text_13()
                .font_weight(FontWeight::MEDIUM)
                .child(Icon::new(tab.icon()).size(px(16.)).text_color(mix(
                    t.foreground,
                    0.55,
                    t.muted_foreground,
                )))
                .child(div().min_w_0().flex_1().truncate().child(tab.label()))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .size(px(14.))
                        .text_color(t.muted_foreground),
                ),
        )
        .child(
            div()
                .tw_text_2xl()
                .font_weight(FontWeight::SEMIBOLD)
                .child(count.to_string()),
        )
        .on_click(cx.listener(move |this, _, window, cx| this.switch(tab, window, cx)))
}

fn panel(
    title: &'static str,
    tab: Tab,
    action: Option<&'static str>,
    cx: &Context<TeamScreen>,
) -> Div {
    let t = cx.tokens();
    surface(t).child(
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .pl_4()
            .pr_2()
            .h_12()
            .flex_none()
            .border_b_1()
            .border_color(t.studio_border)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .tw_text_13()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .when_some(action, |d, action| {
                d.child(
                    Button::new(SharedString::from(format!("team-view-{}", tab.label())))
                        .ghost()
                        .size(ButtonSize::Xs)
                        .label(action)
                        .icon_end(IconName::ArrowRight)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.switch(tab, window, cx)),
                        ),
                )
            }),
    )
}

fn empty_connections(t: &Tokens) -> Div {
    div()
        .flex_auto()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .text_center()
        .p_4()
        .gap_1()
        .child(
            gpui::svg()
                .path("ui/workspace.svg")
                .w(px(200.))
                .max_w_full()
                .h(px(96.))
                .mb_2()
                .text_color(mix(t.foreground, 0.72, t.muted_foreground)),
        )
        .child(
            div()
                .tw_text_sm()
                .font_weight(FontWeight::MEDIUM)
                .child("No shared connections"),
        )
        .child(
            div()
                .tw_text_xs()
                .text_color(mix(t.foreground, 0.35, t.muted_foreground))
                .child("Databases shared with this workspace will appear here."),
        )
}

fn connection_row(index: usize, connection: &Value, t: &Tokens) -> Div {
    let created = api::text(connection, "createdAt");
    div()
        .flex()
        .items_center()
        .gap_3()
        .px_4()
        .h(px(54.))
        .when(index > 0, |d| d.border_t_1().border_color(t.studio_border))
        .child(Icon::new(IconName::Database).size(px(16.)).text_color(mix(
            t.foreground,
            0.55,
            t.muted_foreground,
        )))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .truncate()
                        .tw_text_13()
                        .child(api::text(connection, "name")),
                )
                .child(
                    div()
                        .truncate()
                        .tw_text_xs()
                        .text_color(t.muted_foreground)
                        .child(api::text(connection, "type")),
                ),
        )
        .when(!created.is_empty(), |d| {
            d.child(
                div()
                    .truncate()
                    .tw_text_xs()
                    .text_color(t.muted_foreground)
                    .child(common::time_ago(&created)),
            )
        })
}

fn role_breakdown(roles: &[Value]) -> (u64, Vec<(&Value, u64)>) {
    let mut rows: Vec<_> = roles
        .iter()
        .map(|r| (r, api::num(r, "userCount")))
        .collect();
    let total = rows.iter().map(|(_, count)| count).sum();
    rows.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    rows.truncate(PREVIEW_ROWS);
    (total, rows)
}

fn role_row(index: usize, role: &Value, count: u64, t: &Tokens) -> Div {
    let secondary = mix(t.foreground, 0.35, t.muted_foreground);
    let description = api::text(role, "description");
    div()
        .flex()
        .items_center()
        .px_4()
        .gap_3()
        .h(px(54.))
        .when(index > 0, |d| d.border_t_1().border_color(t.studio_border))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .truncate()
                        .tw_text_13()
                        .font_weight(FontWeight::MEDIUM)
                        .child(api::text(role, "name")),
                )
                .when(!description.is_empty(), |d| {
                    d.child(
                        div()
                            .truncate()
                            .tw_text_xs()
                            .text_color(secondary)
                            .child(description),
                    )
                }),
        )
        .child(
            div()
                .flex_none()
                .tw_text_xs()
                .text_color(secondary)
                .child(if count == 1 {
                    "1 user".to_string()
                } else {
                    format!("{count} users")
                }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn role_preview_handles_empty_workspaces() {
        assert_eq!(role_breakdown(&[]), (0, vec![]));
        let roles = [json!({"name": "viewer", "userCount": 0})];
        assert_eq!(role_breakdown(&roles), (0, vec![(&roles[0], 0)]));
    }

    #[test]
    fn role_preview_ranks_roles_and_counts_users_outside_the_preview() {
        let mut roles = vec![json!({"userCount": 1}); PREVIEW_ROWS];
        roles.push(json!({"name": "developer", "userCount": "5"}));
        let (total, rows) = role_breakdown(&roles);
        assert_eq!(total, PREVIEW_ROWS as u64 + 5);
        assert_eq!(rows.len(), PREVIEW_ROWS);
        assert_eq!(rows[0].0["name"], "developer");
        assert_eq!(rows[0].1, 5);
    }
}
