//! Port of the studio-level review queue of hooks/use-studio.ts: `addReviewAction`
//! (only when `executionMode === "review"`), `pendingActions`, and the flag that
//! opens the review sheet. DDL from the schema views is queued here; the studio
//! shell shows and commits it.

use gpui::{App, Global};

#[derive(Debug, Clone, PartialEq)]
pub struct ReviewAction {
    pub id: u64,
    /// The original's `type` ("add_fk", "enable_rls", "create_table", …).
    pub kind: String,
    pub description: String,
    pub sql: String,
}

impl ReviewAction {
    pub fn new(kind: impl Into<String>, description: impl Into<String>, sql: impl Into<String>) -> Self {
        Self { id: 0, kind: kind.into(), description: description.into(), sql: sql.into() }
    }
}

/// One queue per connection. The original keeps `pendingActions` in the studio
/// page's state, which is remounted per connection, so actions queued for one
/// database can never be committed through another one's driver. Here the queue
/// outlives the studio view, so it is keyed by the connection that queued the
/// actions, and commits are bound to that connection's session.
#[derive(Default)]
struct ReviewQueue {
    queues: std::collections::HashMap<i64, ConnectionQueue>,
    next: u64,
}

#[derive(Default)]
struct ConnectionQueue {
    actions: Vec<ReviewAction>,
    open: bool,
}

impl ReviewQueue {
    fn push(&mut self, connection_id: i64, actions: Vec<ReviewAction>) {
        let q = self.queues.entry(connection_id).or_default();
        for mut a in actions {
            self.next += 1;
            a.id = self.next;
            q.actions.push(a);
        }
        q.open = true;
    }

    fn actions(&self, connection_id: i64) -> Vec<ReviewAction> {
        self.queues.get(&connection_id).map(|q| q.actions.clone()).unwrap_or_default()
    }

    fn is_open(&self, connection_id: i64) -> bool {
        self.queues.get(&connection_id).is_some_and(|q| q.open)
    }

    fn set_open(&mut self, connection_id: i64, open: bool) {
        self.queues.entry(connection_id).or_default().open = open;
    }

    fn remove(&mut self, connection_id: i64, ids: &[u64]) {
        if let Some(q) = self.queues.get_mut(&connection_id) {
            q.actions.retain(|a| !ids.contains(&a.id));
        }
    }

    fn clear(&mut self, connection_id: i64) {
        if let Some(q) = self.queues.get_mut(&connection_id) {
            q.actions.clear();
        }
    }
}

impl Global for ReviewQueue {}

/// The connection whose studio is showing (the one schema views queue for).
pub fn current_connection(cx: &App) -> Option<i64> {
    let nav = cx.try_global::<crate::NavigatorGlobal>()?.0.read(cx);
    match nav.route {
        crate::Route::Studio(id) => Some(id),
        _ => None,
    }
}

/// `executionMode === "review"` (studio_settings).
pub fn review_mode() -> bool {
    rexa_store::Store::open()
        .ok()
        .and_then(|s| s.setting("studio_settings").ok().flatten())
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("executionMode").and_then(|m| m.as_str()).map(|m| m == "review"))
        .unwrap_or(false)
}

/// `addReviewAction`: queue and open the review sheet; false in direct mode.
pub fn add_review_action(action: ReviewAction, cx: &mut App) -> bool {
    add_review_actions(vec![action], cx)
}

/// Queues for the connection whose studio is showing. Without one (no studio
/// open) nothing is queued and the caller runs the change directly.
pub fn add_review_actions(actions: Vec<ReviewAction>, cx: &mut App) -> bool {
    let Some(connection_id) = current_connection(cx) else { return false };
    add_review_actions_for(connection_id, actions, cx)
}

/// Queue actions for `connection_id`; false in direct mode.
pub fn add_review_actions_for(connection_id: i64, actions: Vec<ReviewAction>, cx: &mut App) -> bool {
    if !review_mode() {
        return false;
    }
    cx.default_global::<ReviewQueue>().push(connection_id, actions);
    crate::emit_studio(crate::StudioEvent::ReviewQueueChanged, cx);
    true
}

/// Pending actions of the current studio connection.
pub fn actions(cx: &App) -> Vec<ReviewAction> {
    current_connection(cx).map(|id| actions_for(id, cx)).unwrap_or_default()
}

pub fn actions_for(connection_id: i64, cx: &App) -> Vec<ReviewAction> {
    cx.try_global::<ReviewQueue>().map(|q| q.actions(connection_id)).unwrap_or_default()
}

pub fn is_open(cx: &App) -> bool {
    current_connection(cx).is_some_and(|id| is_open_for(id, cx))
}

pub fn is_open_for(connection_id: i64, cx: &App) -> bool {
    cx.try_global::<ReviewQueue>().is_some_and(|q| q.is_open(connection_id))
}

pub fn set_open(open: bool, cx: &mut App) {
    if let Some(id) = current_connection(cx) {
        set_open_for(id, open, cx);
    }
}

pub fn set_open_for(connection_id: i64, open: bool, cx: &mut App) {
    cx.default_global::<ReviewQueue>().set_open(connection_id, open);
    crate::emit_studio(crate::StudioEvent::ReviewQueueChanged, cx);
}

pub fn remove(id: u64, cx: &mut App) {
    if let Some(conn) = current_connection(cx) {
        remove_for(conn, &[id], cx);
    }
}

/// Remove specific actions (e.g. the ones a commit just ran) from a connection's queue.
pub fn remove_for(connection_id: i64, ids: &[u64], cx: &mut App) {
    cx.default_global::<ReviewQueue>().remove(connection_id, ids);
    crate::emit_studio(crate::StudioEvent::ReviewQueueChanged, cx);
}

pub fn clear(cx: &mut App) {
    if let Some(id) = current_connection(cx) {
        clear_for(id, cx);
    }
}

pub fn clear_for(connection_id: i64, cx: &mut App) {
    cx.default_global::<ReviewQueue>().clear(connection_id);
    crate::emit_studio(crate::StudioEvent::ReviewQueueChanged, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queues_are_per_connection() {
        let mut q = ReviewQueue::default();
        q.push(1, vec![ReviewAction::new("drop_table", "Drop a", "DROP TABLE a")]);
        q.push(2, vec![ReviewAction::new("create_table", "Create b", "CREATE TABLE b()")]);
        assert_eq!(q.actions(1).len(), 1);
        assert_eq!(q.actions(1)[0].sql, "DROP TABLE a");
        assert_eq!(q.actions(2)[0].sql, "CREATE TABLE b()");
        assert!(q.actions(3).is_empty());
        assert!(q.is_open(1) && q.is_open(2) && !q.is_open(3));
        q.set_open(1, false);
        assert!(!q.is_open(1) && q.is_open(2));
        q.clear(2);
        assert!(q.actions(2).is_empty());
        assert_eq!(q.actions(1).len(), 1);
    }

    #[test]
    fn remove_only_committed_ids() {
        let mut q = ReviewQueue::default();
        q.push(1, vec![ReviewAction::new("a", "a", "A"), ReviewAction::new("b", "b", "B")]);
        let committed: Vec<u64> = q.actions(1).iter().map(|a| a.id).collect();
        q.push(1, vec![ReviewAction::new("c", "c", "C")]);
        // Removing another connection's ids is a no-op.
        q.remove(2, &committed);
        assert_eq!(q.actions(1).len(), 3);
        q.remove(1, &committed);
        assert_eq!(q.actions(1).iter().map(|a| a.sql.as_str()).collect::<Vec<_>>(), vec!["C"]);
    }
}
