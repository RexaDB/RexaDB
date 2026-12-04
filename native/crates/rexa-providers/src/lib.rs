//! Provider-specific studio views (storage, edge functions, auth, payments,
//! SpacetimeDB, Redis, Neon, team).

use gpui::{AnyView, App, AppContext, Window};
use rexa_core::{Registry, Session, TabSpec};
use std::sync::Arc;

mod auth;
mod common;
mod data_table;
mod edge;
mod neon;
mod payments;
mod redis;
mod spacetime;
mod storage;
mod supabase;
mod team;
mod ui;
#[cfg(test)]
mod standin_tests;

pub fn init(cx: &mut App) {
    Registry::tab(cx, "rexa-providers", build_tab);
    redis::init(cx);
    Registry::screen(cx, "rexa-providers", team::build_screen);
    Registry::sidebar(cx, "rexa-providers", build_sidebar);
}

/// Studio sidebar sections owned here (storage-panel.tsx, edge-functions-panel.tsx).
fn build_sidebar(section: &str, session: Arc<Session>, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    match section {
        "storage" => Some(cx.new(|cx| storage::StorageSidebarPanel::new(session, window, cx)).into()),
        "edge-functions" => Some(cx.new(|cx| edge::EdgeSidebarPanel::new(session, cx)).into()),
        _ => None,
    }
}

fn build_tab(spec: &TabSpec, session: Arc<Session>, window: &mut Window, cx: &mut App) -> Option<AnyView> {
    if let Some(tab) = redis::build_tab(spec, session.clone(), window, cx) { return Some(tab); }
    let TabSpec::View { view, params } = spec else { return None };
    if let Some(tab) = storage::build_tab(view, params, session.clone(), window, cx) { return Some(tab); }
    if let Some(tab) = edge::build_tab(view, params, session.clone(), window, cx) { return Some(tab); }
    if let Some(tab) = auth::build_tab(view, params, session.clone(), window, cx) { return Some(tab); }
    if let Some(tab) = payments::build_tab(view, params, session.clone(), window, cx) { return Some(tab); }
    if let Some(tab) = spacetime::build_tab(view, params, session.clone(), window, cx) { return Some(tab); }
    if view == "manage-workspaces" {
        return Some(cx.new(|cx| team::Workspaces::new(window, cx)).into());
    }
    if view == "connect-studio" {
        // The desktop "Workspace Studio" tab is the same workspace admin
        // surface as the Team route; new workspace links use accept-invite.
        return Some(cx.new(|cx| team::TeamScreen::new(window, cx)).into());
    }
    None
}
