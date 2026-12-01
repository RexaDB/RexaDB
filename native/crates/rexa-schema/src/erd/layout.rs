//! Layout for the schema diagram: `getLayoutedElementsViaDagre` (rankdir LR,
//! align UR, nodesep 25, ranksep 50, 24px padding around each node) and
//! `getLayoutedElementsViaGrid` (dagre ranks become columns 400px apart, rows
//! ordered by dagre y with a 120px gap) from schema-diagram.tsx, on top of the
//! dagre port in [`super::dagre`].

use super::dagre::{layout_lr, Options};
use std::collections::HashMap;

pub const NODE_WIDTH: f32 = 160.;
pub const ROW_HEIGHT: f32 = 22.;
pub const HEADER_HEIGHT: f32 = 22.;
const NODE_SEP: f64 = 25.;
const RANK_SEP: f64 = 50.;

#[derive(Clone, Debug, PartialEq)]
pub struct LayoutNode {
    pub id: String,
    pub height: f32,
}

/// `estimateTableHeight`.
pub fn estimate_height(columns: usize) -> f32 {
    HEADER_HEIGHT + columns as f32 * ROW_HEIGHT + 1.
}

/// `getLayoutedElementsViaDagre`: top-left positions keyed by table name.
pub fn dagre(nodes: &[LayoutNode], edges: &[(String, String)]) -> HashMap<String, (f32, f32)> {
    let pad = 24.;
    let input: Vec<(String, f64, f64)> = nodes.iter().map(|n| (n.id.clone(), NODE_WIDTH as f64 + pad, n.height as f64 + pad)).collect();
    let placed = layout_lr(&input, edges, Options { nodesep: NODE_SEP, ranksep: RANK_SEP, align: Some("UR") });
    let mut out: HashMap<String, (f32, f32)> = HashMap::new();
    let (mut min_x, mut min_y) = (f32::INFINITY, f32::INFINITY);
    for (id, w, h) in &input {
        let Some(p) = placed.get(id) else { continue };
        let (x, y) = ((p.x - w / 2.) as f32, (p.y - h / 2.) as f32);
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        out.insert(id.clone(), (x, y));
    }
    let ox = if min_x.is_finite() { (-min_x).max(0.) } else { 0. };
    let oy = if min_y.is_finite() { (-min_y).max(0.) } else { 0. };
    for p in out.values_mut() {
        p.0 += ox;
        p.1 += oy;
    }
    out
}

/// `getLayoutedElementsViaGrid`.
pub fn grid(nodes: &[LayoutNode], edges: &[(String, String)]) -> HashMap<String, (f32, f32)> {
    const COL_SEP: f32 = 240.;
    const ROW_SEP: f32 = 120.;
    let input: Vec<(String, f64, f64)> = nodes.iter().map(|n| (n.id.clone(), NODE_WIDTH as f64, n.height as f64)).collect();
    let placed = layout_lr(&input, edges, Options { nodesep: NODE_SEP, ranksep: RANK_SEP, align: None });
    let mut by_rank: Vec<(i64, Vec<String>)> = Vec::new();
    for n in nodes {
        let r = placed.get(&n.id).map_or(0, |p| p.rank);
        match by_rank.iter_mut().find(|(k, _)| *k == r) {
            Some((_, v)) => v.push(n.id.clone()),
            None => by_rank.push((r, vec![n.id.clone()])),
        }
    }
    by_rank.sort_by_key(|(r, _)| *r);
    let y = |id: &String| placed.get(id).map_or(0., |p| p.y);
    for (_, col) in by_rank.iter_mut() {
        col.sort_by(|a, b| y(a).partial_cmp(&y(b)).unwrap_or(std::cmp::Ordering::Equal));
    }
    let h: HashMap<&str, f32> = nodes.iter().map(|n| (n.id.as_str(), n.height)).collect();
    let mut row_h: Vec<f32> = Vec::new();
    for (_, col) in &by_rank {
        for (i, v) in col.iter().enumerate() {
            if row_h.len() <= i {
                row_h.push(0.);
            }
            row_h[i] = row_h[i].max(h[v.as_str()]);
        }
    }
    let mut off = vec![0.; row_h.len()];
    for i in 1..row_h.len() {
        off[i] = off[i - 1] + row_h[i - 1] + ROW_SEP;
    }
    let mut out = HashMap::new();
    for (ci, (_, col)) in by_rank.iter().enumerate() {
        for (ri, v) in col.iter().enumerate() {
            out.insert(v.clone(), (ci as f32 * (NODE_WIDTH + COL_SEP), off[ri]));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn referencing_tables_sit_left_of_referenced() {
        let n = |id: &str| LayoutNode { id: id.into(), height: 60. };
        let nodes = vec![n("items"), n("lonely"), n("orders"), n("users")];
        let edges = vec![("orders".into(), "users".into()), ("items".into(), "orders".into()), ("users".into(), "users".into())];
        let p = dagre(&nodes, &edges);
        assert!(p["items"].0 < p["orders"].0 && p["orders"].0 < p["users"].0);
        let g = grid(&nodes, &edges);
        assert_eq!(g["items"].0, 0.);
        assert_eq!(g["users"].0, 2. * 400.);
    }
}
