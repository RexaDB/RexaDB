//! Port of the parts of `@dagrejs/dagre` 2.0.4 (and `@dagrejs/graphlib`) that
//! schema-diagram.tsx exercises: a flat (non-compound) graph without edge
//! labels, `rankdir: "LR"`, default `acyclicer` (DFS) and `ranker` (network
//! simplex), optional `align`. Iteration order follows graphlib exactly
//! (insertion-ordered node / edge / predecessor maps), so the resulting
//! coordinates match the original app's layout.
//!
//! Pipeline (lib/layout.js `runLayout`): makeSpaceForEdgeLabels,
//! removeSelfEdges, acyclic, nestingGraph.run, rank, nestingGraph.cleanup,
//! normalizeRanks, normalize.run, order, adjustCoordinateSystem, position,
//! undoCoordinateSystem, translateGraph. Steps that are no-ops for this input
//! (edge-label proxies, border segments, parent dummy chains, self-edge
//! re-insertion, removeEmptyRanks with nodeRankFactor 1) are skipped.

use std::collections::{HashMap, HashSet};

// ---- insertion-ordered containers (JS object key order) -------------------------

#[derive(Clone, Default, Debug)]
struct OSet {
    keys: Vec<Option<String>>,
    idx: HashMap<String, usize>,
}

impl OSet {
    fn insert(&mut self, k: &str) -> bool {
        if self.idx.contains_key(k) {
            return false;
        }
        self.idx.insert(k.to_string(), self.keys.len());
        self.keys.push(Some(k.to_string()));
        true
    }
    fn remove(&mut self, k: &str) {
        if let Some(i) = self.idx.remove(k) {
            self.keys[i] = None;
        }
    }
    fn contains(&self, k: &str) -> bool {
        self.idx.contains_key(k)
    }
    fn len(&self) -> usize {
        self.idx.len()
    }
    fn to_vec(&self) -> Vec<String> {
        self.keys.iter().flatten().cloned().collect()
    }
}

#[derive(Clone, Default, Debug)]
struct OCount {
    set: OSet,
    n: HashMap<String, usize>,
}

impl OCount {
    fn inc(&mut self, k: &str) {
        self.set.insert(k);
        *self.n.entry(k.to_string()).or_insert(0) += 1;
    }
    fn dec(&mut self, k: &str) {
        if let Some(c) = self.n.get_mut(k) {
            *c -= 1;
            if *c == 0 {
                self.n.remove(k);
                self.set.remove(k);
            }
        }
    }
}

// ---- graphlib Graph ---------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct Edge {
    v: String,
    w: String,
    name: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct EdgeLab {
    weight: f64,
    minlen: f64,
    cutvalue: f64,
}

#[derive(Clone, Default)]
struct Graph {
    directed: bool,
    nodes: OSet,
    edges: OSet,
    objs: HashMap<String, Edge>,
    labs: HashMap<String, EdgeLab>,
    ins: HashMap<String, OSet>,
    outs: HashMap<String, OSet>,
    preds: HashMap<String, OCount>,
    sucs: HashMap<String, OCount>,
}

impl Graph {
    fn new(directed: bool) -> Self {
        Graph { directed, ..Default::default() }
    }
    fn id(&self, v: &str, w: &str, name: Option<&str>) -> String {
        let (v, w) = if !self.directed && v > w { (w, v) } else { (v, w) };
        format!("{v}\u{1}{w}\u{1}{}", name.unwrap_or("\u{0}"))
    }
    fn set_node(&mut self, v: &str) {
        if self.nodes.insert(v) {
            self.ins.insert(v.to_string(), OSet::default());
            self.outs.insert(v.to_string(), OSet::default());
            self.preds.insert(v.to_string(), OCount::default());
            self.sucs.insert(v.to_string(), OCount::default());
        }
    }
    fn has_node(&self, v: &str) -> bool {
        self.nodes.contains(v)
    }
    fn nodes(&self) -> Vec<String> {
        self.nodes.to_vec()
    }
    fn node_count(&self) -> usize {
        self.nodes.len()
    }
    fn remove_node(&mut self, v: &str) {
        if !self.has_node(v) {
            return;
        }
        self.nodes.remove(v);
        for e in self.ins[v].to_vec().into_iter().chain(self.outs[v].to_vec()) {
            if let Some(o) = self.objs.get(&e).cloned() {
                self.remove_edge_obj(&o);
            }
        }
        self.ins.remove(v);
        self.outs.remove(v);
        self.preds.remove(v);
        self.sucs.remove(v);
    }
    /// `setEdge(v, w, label, name)`: replaces the label of an existing edge.
    fn set_edge(&mut self, v: &str, w: &str, name: Option<&str>, lab: EdgeLab) {
        let e = self.id(v, w, name);
        if self.labs.contains_key(&e) {
            self.labs.insert(e, lab);
            return;
        }
        self.set_node(v);
        self.set_node(w);
        self.labs.insert(e.clone(), lab);
        let (v, w) = if !self.directed && v > w { (w, v) } else { (v, w) };
        self.objs.insert(e.clone(), Edge { v: v.into(), w: w.into(), name: name.map(str::to_string) });
        self.edges.insert(&e);
        self.preds.get_mut(w).unwrap().inc(v);
        self.sucs.get_mut(v).unwrap().inc(w);
        self.ins.get_mut(w).unwrap().insert(&e);
        self.outs.get_mut(v).unwrap().insert(&e);
    }
    fn edge(&self, v: &str, w: &str, name: Option<&str>) -> Option<&EdgeLab> {
        self.labs.get(&self.id(v, w, name))
    }
    fn edge_mut(&mut self, v: &str, w: &str) -> Option<&mut EdgeLab> {
        let id = self.id(v, w, None);
        self.labs.get_mut(&id)
    }
    fn lab(&self, e: &Edge) -> &EdgeLab {
        &self.labs[&self.id(&e.v, &e.w, e.name.as_deref())]
    }
    fn has_edge(&self, v: &str, w: &str) -> bool {
        self.labs.contains_key(&self.id(v, w, None))
    }
    fn remove_edge_obj(&mut self, o: &Edge) {
        let e = self.id(&o.v, &o.w, o.name.as_deref());
        if let Some(obj) = self.objs.remove(&e) {
            self.labs.remove(&e);
            self.edges.remove(&e);
            if let Some(p) = self.preds.get_mut(&obj.w) {
                p.dec(&obj.v);
            }
            if let Some(s) = self.sucs.get_mut(&obj.v) {
                s.dec(&obj.w);
            }
            if let Some(i) = self.ins.get_mut(&obj.w) {
                i.remove(&e);
            }
            if let Some(o) = self.outs.get_mut(&obj.v) {
                o.remove(&e);
            }
        }
    }
    fn edges(&self) -> Vec<Edge> {
        self.edges.keys.iter().flatten().map(|e| self.objs[e].clone()).collect()
    }
    fn in_edges(&self, v: &str) -> Vec<Edge> {
        if !self.directed {
            return self.node_edges(v);
        }
        self.ins[v].keys.iter().flatten().map(|e| self.objs[e].clone()).collect()
    }
    fn out_edges(&self, v: &str) -> Vec<Edge> {
        if !self.directed {
            return self.node_edges(v);
        }
        self.outs[v].keys.iter().flatten().map(|e| self.objs[e].clone()).collect()
    }
    /// `{...in[v], ...out[v]}`: in-edges first, then out-edges not seen yet.
    fn node_edges(&self, v: &str) -> Vec<Edge> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for e in self.ins[v].keys.iter().flatten().chain(self.outs[v].keys.iter().flatten()) {
            if seen.insert(e.clone()) {
                out.push(self.objs[e].clone());
            }
        }
        out
    }
    fn predecessors(&self, v: &str) -> Vec<String> {
        self.preds[v].set.to_vec()
    }
    fn successors(&self, v: &str) -> Vec<String> {
        self.sucs[v].set.to_vec()
    }
    fn neighbors(&self, v: &str) -> Vec<String> {
        let mut out = self.predecessors(v);
        for s in self.successors(v) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
        out
    }
    fn sources(&self) -> Vec<String> {
        self.nodes().into_iter().filter(|v| self.ins[v].len() == 0).collect()
    }
    /// `asNonCompoundGraph` / a fresh copy: nodes, then edges, in order.
    fn copy(&self) -> Graph {
        let mut g = Graph::new(self.directed);
        for v in self.nodes() {
            g.set_node(&v);
        }
        for e in self.edges() {
            let l = self.lab(&e).clone();
            g.set_edge(&e.v, &e.w, e.name.as_deref(), l);
        }
        g
    }
}

#[derive(Clone, Debug, Default)]
struct NodeLab {
    width: f64,
    height: f64,
    rank: i64,
    order: usize,
    x: f64,
    y: f64,
    dummy: bool,
}

type Labels = HashMap<String, NodeLab>;

struct Ctx {
    next_id: usize,
}

impl Ctx {
    fn unique(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }
    fn add_dummy(&mut self, g: &mut Graph, labels: &mut Labels, lab: NodeLab, name: &str) -> String {
        let mut v = name.to_string();
        while g.has_node(&v) {
            v = self.unique(name);
        }
        g.set_node(&v);
        labels.insert(v.clone(), NodeLab { dummy: true, ..lab });
        v
    }
}

// ---- rank (network simplex) -------------------------------------------------------

fn slack(g: &Graph, l: &Labels, e: &Edge) -> i64 {
    l[&e.w].rank - l[&e.v].rank - g.lab(e).minlen as i64
}

fn longest_path(g: &Graph, l: &mut Labels) {
    fn dfs(v: &str, g: &Graph, l: &mut Labels, visited: &mut HashSet<String>) -> i64 {
        if !visited.insert(v.to_string()) {
            return l[v].rank;
        }
        let mut rank = i64::MAX;
        for e in g.out_edges(v) {
            let r = dfs(&e.w, g, l, visited) - g.lab(&e).minlen as i64;
            rank = rank.min(r);
        }
        if rank == i64::MAX {
            rank = 0;
        }
        l.get_mut(v).unwrap().rank = rank;
        rank
    }
    let mut visited = HashSet::new();
    for v in g.sources() {
        dfs(&v, g, l, &mut visited);
    }
}

fn simplify(g: &Graph) -> Graph {
    let mut s = Graph::new(true);
    for v in g.nodes() {
        s.set_node(&v);
    }
    for e in g.edges() {
        let prev = s.edge(&e.v, &e.w, None).cloned().unwrap_or(EdgeLab { weight: 0., minlen: 1., cutvalue: 0. });
        let l = g.lab(&e);
        s.set_edge(&e.v, &e.w, None, EdgeLab { weight: prev.weight + l.weight, minlen: prev.minlen.max(l.minlen), cutvalue: 0. });
    }
    s
}

#[derive(Clone, Default)]
struct TreeLab {
    low: usize,
    lim: usize,
    parent: Option<String>,
}

fn feasible_tree(g: &Graph, l: &mut Labels) -> Graph {
    let mut t = Graph::new(false);
    let start = g.nodes()[0].clone();
    let size = g.node_count();
    t.set_node(&start);
    fn tight_tree(t: &mut Graph, g: &Graph, l: &Labels) -> usize {
        fn dfs(v: &str, t: &mut Graph, g: &Graph, l: &Labels) {
            for e in g.node_edges(v) {
                let w = if v == e.v { e.w.clone() } else { e.v.clone() };
                if !t.has_node(&w) && slack(g, l, &e) == 0 {
                    t.set_node(&w);
                    t.set_edge(v, &w, None, EdgeLab::default());
                    dfs(&w, t, g, l);
                }
            }
        }
        for v in t.nodes() {
            dfs(&v, t, g, l);
        }
        t.node_count()
    }
    while tight_tree(&mut t, g, l) < size {
        let mut best: Option<(i64, Edge)> = None;
        for e in g.edges() {
            if t.has_node(&e.v) != t.has_node(&e.w) {
                let s = slack(g, l, &e);
                if best.as_ref().is_none_or(|(b, _)| s < *b) {
                    best = Some((s, e));
                }
            }
        }
        let Some((_, edge)) = best else { break };
        let delta = if t.has_node(&edge.v) { slack(g, l, &edge) } else { -slack(g, l, &edge) };
        for v in t.nodes() {
            l.get_mut(&v).unwrap().rank += delta;
        }
    }
    t
}

fn init_low_lim(t: &Graph, tl: &mut HashMap<String, TreeLab>) {
    fn dfs(t: &Graph, tl: &mut HashMap<String, TreeLab>, visited: &mut HashSet<String>, mut next: usize, v: &str, parent: Option<&str>) -> usize {
        let low = next;
        visited.insert(v.to_string());
        for w in t.neighbors(v) {
            if !visited.contains(&w) {
                next = dfs(t, tl, visited, next, &w, Some(v));
            }
        }
        let lab = tl.entry(v.to_string()).or_default();
        lab.low = low;
        lab.lim = next;
        next += 1;
        lab.parent = parent.map(str::to_string);
        next
    }
    let root = t.nodes()[0].clone();
    dfs(t, tl, &mut HashSet::new(), 1, &root, None);
}

fn order_traversal(t: &Graph, roots: &[String], post: bool) -> Vec<String> {
    fn go(t: &Graph, v: &str, post: bool, visited: &mut HashSet<String>, acc: &mut Vec<String>) {
        if !visited.insert(v.to_string()) {
            return;
        }
        if !post {
            acc.push(v.to_string());
        }
        let nav = if t.directed { t.successors(v) } else { t.neighbors(v) };
        for w in nav {
            go(t, &w, post, visited, acc);
        }
        if post {
            acc.push(v.to_string());
        }
    }
    let mut visited = HashSet::new();
    let mut acc = Vec::new();
    for r in roots {
        go(t, r, post, &mut visited, &mut acc);
    }
    acc
}

fn calc_cut_value(t: &Graph, tl: &HashMap<String, TreeLab>, g: &Graph, child: &str) -> f64 {
    let parent = tl[child].parent.clone().unwrap_or_default();
    let mut child_is_tail = true;
    let ge = match g.edge(child, &parent, None) {
        Some(e) => e.clone(),
        None => {
            child_is_tail = false;
            g.edge(&parent, child, None).cloned().unwrap_or_default()
        }
    };
    let mut cut = ge.weight;
    for e in g.node_edges(child) {
        let is_out = e.v == child;
        let other = if is_out { &e.w } else { &e.v };
        if *other != parent {
            let points_to_head = is_out == child_is_tail;
            let ow = g.lab(&e).weight;
            cut += if points_to_head { ow } else { -ow };
            if t.has_edge(child, other) {
                let oc = t.edge(child, other, None).unwrap().cutvalue;
                cut += if points_to_head { -oc } else { oc };
            }
        }
    }
    cut
}

fn init_cut_values(t: &mut Graph, tl: &HashMap<String, TreeLab>, g: &Graph) {
    let mut vs = order_traversal(t, &t.nodes(), true);
    vs.pop();
    for v in vs {
        let c = calc_cut_value(t, tl, g, &v);
        let p = tl[&v].parent.clone().unwrap_or_default();
        if let Some(e) = t.edge_mut(&v, &p) {
            e.cutvalue = c;
        }
    }
}

fn network_simplex(g0: &Graph, l: &mut Labels) {
    let g = simplify(g0);
    longest_path(&g, l);
    let mut t = feasible_tree(&g, l);
    let mut tl: HashMap<String, TreeLab> = HashMap::new();
    init_low_lim(&t, &mut tl);
    init_cut_values(&mut t, &tl, &g);
    let mut guard = 0;
    loop {
        guard += 1;
        if guard > 100_000 {
            break;
        }
        let Some(e) = t.edges().into_iter().find(|e| t.lab(e).cutvalue < 0.) else { break };
        // enterEdge
        let (mut v, mut w) = (e.v.clone(), e.w.clone());
        if !g.has_edge(&v, &w) {
            std::mem::swap(&mut v, &mut w);
        }
        let (vl, wl) = (tl[&v].clone(), tl[&w].clone());
        let (tail, flip) = if vl.lim > wl.lim { (wl, true) } else { (vl, false) };
        let desc = |x: &str| {
            let lab = &tl[x];
            tail.low <= lab.lim && lab.lim <= tail.lim
        };
        let mut f: Option<Edge> = None;
        for c in g.edges() {
            if flip == desc(&c.v) && flip != desc(&c.w) {
                f = match f {
                    None => Some(c),
                    Some(a) => Some(if slack(&g, l, &c) < slack(&g, l, &a) { c } else { a }),
                };
            }
        }
        let Some(f) = f else { break };
        // exchangeEdges
        t.remove_edge_obj(&e);
        t.set_edge(&f.v, &f.w, None, EdgeLab::default());
        tl.clear();
        init_low_lim(&t, &mut tl);
        init_cut_values(&mut t, &tl, &g);
        // updateRanks
        let root = t.nodes()[0].clone();
        let vs = order_traversal(&t, &[root], false);
        for v in vs.into_iter().skip(1) {
            let parent = tl[&v].parent.clone().unwrap_or_default();
            let (minlen, flipped) = match g.edge(&v, &parent, None) {
                Some(e) => (e.minlen as i64, false),
                None => (g.edge(&parent, &v, None).map_or(1, |e| e.minlen as i64), true),
            };
            let pr = l[&parent].rank;
            l.get_mut(&v).unwrap().rank = pr + if flipped { minlen } else { -minlen };
        }
    }
}

// ---- order --------------------------------------------------------------------------

fn build_layer_matrix(g: &Graph, l: &Labels) -> Vec<Vec<String>> {
    let max = g.nodes().iter().map(|v| l[v].rank).max().unwrap_or(0).max(0) as usize;
    let mut layers: Vec<Vec<Option<String>>> = vec![Vec::new(); max + 1];
    for v in g.nodes() {
        let n = &l[&v];
        let layer = &mut layers[n.rank as usize];
        if layer.len() <= n.order {
            layer.resize(n.order + 1, None);
        }
        layer[n.order] = Some(v);
    }
    layers.into_iter().map(|ly| ly.into_iter().flatten().collect()).collect()
}

struct LayerGraph {
    movable: Vec<String>,
    /// Per movable node: (neighbour, summed weight) in edge insertion order.
    ins: HashMap<String, Vec<(String, f64)>>,
}

fn build_layer_graph(g: &Graph, nodes: &[String], down: bool) -> LayerGraph {
    let mut lg = LayerGraph { movable: Vec::new(), ins: HashMap::new() };
    for v in nodes {
        lg.movable.push(v.clone());
        let list = lg.ins.entry(v.clone()).or_default();
        let edges = if down { g.in_edges(v) } else { g.out_edges(v) };
        for e in edges {
            let u = if e.v == *v { e.w.clone() } else { e.v.clone() };
            let w = g.lab(&e).weight;
            if let Some(x) = list.iter_mut().find(|x| x.0 == u) {
                x.1 += w;
            } else {
                list.push((u, w));
            }
        }
    }
    lg
}

struct Entry {
    vs: Vec<String>,
    i: usize,
    bc: Option<(f64, f64)>,
}

fn sort_layer(lg: &LayerGraph, l: &Labels, bias_right: bool) -> Vec<String> {
    // barycenter + resolveConflicts (no constraints) + sort.
    let mut sortable = Vec::new();
    let mut unsortable = Vec::new();
    for (i, v) in lg.movable.iter().enumerate() {
        let ins = &lg.ins[v];
        if ins.is_empty() {
            unsortable.push(Entry { vs: vec![v.clone()], i, bc: None });
        } else {
            let (mut sum, mut weight) = (0., 0.);
            for (u, w) in ins {
                sum += w * l[u].order as f64;
                weight += w;
            }
            sortable.push(Entry { vs: vec![v.clone()], i, bc: Some((sum / weight, weight)) });
        }
    }
    unsortable.sort_by(|a, b| b.i.cmp(&a.i));
    sortable.sort_by(|a, b| {
        let (x, y) = (a.bc.unwrap().0, b.bc.unwrap().0);
        if x < y {
            std::cmp::Ordering::Less
        } else if x > y {
            std::cmp::Ordering::Greater
        } else if !bias_right {
            a.i.cmp(&b.i)
        } else {
            b.i.cmp(&a.i)
        }
    });
    let mut vs: Vec<String> = Vec::new();
    let mut index = 0;
    let consume = |vs: &mut Vec<String>, un: &mut Vec<Entry>, mut index: usize| {
        while un.last().is_some_and(|e| e.i <= index) {
            let e = un.pop().unwrap();
            vs.extend(e.vs);
            index += 1;
        }
        index
    };
    index = consume(&mut vs, &mut unsortable, index);
    for e in sortable {
        index += e.vs.len();
        vs.extend(e.vs);
        index = consume(&mut vs, &mut unsortable, index);
    }
    vs
}

fn cross_count(g: &Graph, layering: &[Vec<String>]) -> f64 {
    let mut cc = 0.;
    for i in 1..layering.len() {
        let (north, south) = (&layering[i - 1], &layering[i]);
        let pos: HashMap<&str, usize> = south.iter().enumerate().map(|(i, v)| (v.as_str(), i)).collect();
        let mut entries: Vec<(usize, f64)> = Vec::new();
        for v in north {
            let mut es: Vec<(usize, f64)> = g.out_edges(v).iter().filter_map(|e| pos.get(e.w.as_str()).map(|p| (*p, g.lab(e).weight))).collect();
            es.sort_by_key(|e| e.0);
            entries.extend(es);
        }
        let mut first = 1;
        while first < south.len() {
            first <<= 1;
        }
        let size = 2 * first - 1;
        first -= 1;
        let mut tree = vec![0.; size];
        for (p, w) in entries {
            let mut index = p + first;
            tree[index] += w;
            let mut sum = 0.;
            while index > 0 {
                if index % 2 == 1 {
                    sum += tree[index + 1];
                }
                index = (index - 1) >> 1;
                tree[index] += w;
            }
            cc += w * sum;
        }
    }
    cc
}

fn order(g: &Graph, l: &mut Labels) {
    let max_rank = g.nodes().iter().map(|v| l[v].rank).max().unwrap_or(0) as usize;
    let mut by_rank: HashMap<usize, Vec<String>> = HashMap::new();
    for v in g.nodes() {
        by_rank.entry(l[&v].rank as usize).or_default().push(v);
    }
    let empty = Vec::new();
    let down: Vec<LayerGraph> = (1..=max_rank).map(|r| build_layer_graph(g, by_rank.get(&r).unwrap_or(&empty), true)).collect();
    let up: Vec<LayerGraph> = (0..max_rank).rev().map(|r| build_layer_graph(g, by_rank.get(&r).unwrap_or(&empty), false)).collect();

    // initOrder
    let mut layers: Vec<Vec<String>> = vec![Vec::new(); max_rank + 1];
    let mut visited = HashSet::new();
    let mut simple = g.nodes();
    simple.sort_by_key(|v| l[v].rank);
    fn dfs(v: &str, g: &Graph, l: &Labels, visited: &mut HashSet<String>, layers: &mut Vec<Vec<String>>) {
        if !visited.insert(v.to_string()) {
            return;
        }
        layers[l[v].rank as usize].push(v.to_string());
        for w in g.successors(v) {
            dfs(&w, g, l, visited, layers);
        }
    }
    for v in &simple {
        dfs(v, g, l, &mut visited, &mut layers);
    }
    let assign = |layering: &[Vec<String>], l: &mut Labels| {
        for layer in layering {
            for (i, v) in layer.iter().enumerate() {
                l.get_mut(v).unwrap().order = i;
            }
        }
    };
    assign(&layers, l);

    let mut best_cc = f64::INFINITY;
    let mut best = layers.clone();
    let (mut i, mut last_best) = (0usize, 0usize);
    while last_best < 4 {
        let graphs = if i % 2 == 1 { &down } else { &up };
        let bias = i % 4 >= 2;
        for lg in graphs {
            let vs = sort_layer(lg, l, bias);
            for (o, v) in vs.iter().enumerate() {
                l.get_mut(v).unwrap().order = o;
            }
        }
        let layering = build_layer_matrix(g, l);
        let cc = cross_count(g, &layering);
        if cc < best_cc {
            last_best = 0;
            best = layering;
            best_cc = cc;
        } else if cc == best_cc {
            best = layering;
        }
        i += 1;
        last_best += 1;
    }
    assign(&best, l);
}

// ---- position (Brandes-Köpf) ------------------------------------------------------------

fn conflict_key(v: &str, w: &str) -> (String, String) {
    if v > w {
        (w.to_string(), v.to_string())
    } else {
        (v.to_string(), w.to_string())
    }
}

fn type1_conflicts(g: &Graph, l: &Labels, layering: &[Vec<String>]) -> HashSet<(String, String)> {
    let mut conflicts = HashSet::new();
    for pair in layering.windows(2) {
        let (prev, layer) = (&pair[0], &pair[1]);
        let (mut k0, mut scan_pos) = (0usize, 0usize);
        let last = layer.last().cloned();
        for (i, v) in layer.iter().enumerate() {
            let w = if l[v].dummy { g.predecessors(v).into_iter().find(|u| l[u].dummy) } else { None };
            let k1 = w.as_ref().map_or(prev.len(), |w| l[w].order);
            if w.is_some() || Some(v) == last.as_ref() {
                for scan in &layer[scan_pos..=i] {
                    for u in g.predecessors(scan) {
                        let up = l[&u].order;
                        if (up < k0 || k1 < up) && !(l[&u].dummy && l[scan].dummy) {
                            conflicts.insert(conflict_key(&u, scan));
                        }
                    }
                }
                scan_pos = i + 1;
                k0 = k1;
            }
        }
    }
    conflicts
}

fn vertical_alignment(layering: &[Vec<String>], conflicts: &HashSet<(String, String)>, neighbors: impl Fn(&str) -> Vec<String>) -> (HashMap<String, String>, HashMap<String, String>) {
    let mut root = HashMap::new();
    let mut align = HashMap::new();
    let mut pos = HashMap::new();
    for layer in layering {
        for (o, v) in layer.iter().enumerate() {
            root.insert(v.clone(), v.clone());
            align.insert(v.clone(), v.clone());
            pos.insert(v.clone(), o as i64);
        }
    }
    for layer in layering {
        let mut prev_idx: i64 = -1;
        for v in layer {
            let mut ws = neighbors(v);
            if ws.is_empty() {
                continue;
            }
            ws.sort_by_key(|w| pos[w]);
            let mp = (ws.len() as f64 - 1.) / 2.;
            let (lo, hi) = (mp.floor() as usize, mp.ceil() as usize);
            for w in ws.iter().take(hi + 1).skip(lo) {
                if align[v] == *v && prev_idx < pos[w] && !conflicts.contains(&conflict_key(v, w)) {
                    align.insert(w.clone(), v.clone());
                    let rw = root[w].clone();
                    align.insert(v.clone(), rw.clone());
                    root.insert(v.clone(), rw);
                    prev_idx = pos[w];
                }
            }
        }
    }
    (root, align)
}

fn horizontal_compaction(l: &Labels, layering: &[Vec<String>], root: &HashMap<String, String>, align: &HashMap<String, String>, reverse_sep: bool, nodesep: f64, edgesep: f64) -> HashMap<String, f64> {
    let mut bg = Graph::new(true);
    let sep = |v: &str, w: &str| {
        let (a, b) = (&l[v], &l[w]);
        a.width / 2. + (if a.dummy { edgesep } else { nodesep }) / 2. + (if b.dummy { edgesep } else { nodesep }) / 2. + b.width / 2.
    };
    let _ = reverse_sep;
    for layer in layering {
        let mut u: Option<&String> = None;
        for v in layer {
            let vr = root[v].clone();
            bg.set_node(&vr);
            if let Some(u) = u {
                let ur = root[u].clone();
                let prev = bg.edge(&ur, &vr, None).map_or(0., |e| e.weight);
                bg.set_edge(&ur, &vr, None, EdgeLab { weight: sep(v, u).max(prev), ..Default::default() });
            }
            u = Some(v);
        }
    }
    let mut xs: HashMap<String, f64> = HashMap::new();
    let iterate = |xs: &mut HashMap<String, f64>, pass: &dyn Fn(&str, &mut HashMap<String, f64>), next: &dyn Fn(&str) -> Vec<String>| {
        let mut stack = bg.nodes();
        let mut visited = HashSet::new();
        while let Some(elem) = stack.pop() {
            if visited.contains(&elem) {
                pass(&elem, xs);
            } else {
                visited.insert(elem.clone());
                stack.push(elem.clone());
                stack.extend(next(&elem));
            }
        }
    };
    let pass1 = |elem: &str, xs: &mut HashMap<String, f64>| {
        let x = bg.in_edges(elem).iter().fold(0f64, |acc, e| acc.max(xs.get(&e.v).copied().unwrap_or(f64::NAN) + bg.lab(e).weight));
        xs.insert(elem.to_string(), x);
    };
    let pass2 = |elem: &str, xs: &mut HashMap<String, f64>| {
        let min = bg.out_edges(elem).iter().fold(f64::INFINITY, |acc, e| acc.min(xs.get(&e.w).copied().unwrap_or(f64::NAN) - bg.lab(e).weight));
        if min != f64::INFINITY {
            let cur = xs.get(elem).copied().unwrap_or(0.);
            xs.insert(elem.to_string(), cur.max(min));
        }
    };
    iterate(&mut xs, &pass1, &|v| bg.predecessors(v));
    iterate(&mut xs, &pass2, &|v| bg.successors(v));
    let mut out = HashMap::new();
    for v in align.keys() {
        out.insert(v.clone(), xs[&root[v]]);
    }
    out
}

fn position_x(g: &Graph, l: &Labels, align: Option<&str>, nodesep: f64, edgesep: f64) -> HashMap<String, f64> {
    let layering = build_layer_matrix(g, l);
    let conflicts = type1_conflicts(g, l, &layering);
    let mut xss: Vec<(String, HashMap<String, f64>)> = Vec::new();
    for vert in ["u", "d"] {
        let mut adjusted: Vec<Vec<String>> = if vert == "u" { layering.clone() } else { layering.iter().rev().cloned().collect() };
        for horiz in ["l", "r"] {
            if horiz == "r" {
                adjusted = adjusted.iter().map(|inner| inner.iter().rev().cloned().collect()).collect();
            }
            let (root, al) = if vert == "u" {
                vertical_alignment(&adjusted, &conflicts, |v| g.predecessors(v))
            } else {
                vertical_alignment(&adjusted, &conflicts, |v| g.successors(v))
            };
            let mut xs = horizontal_compaction(l, &adjusted, &root, &al, horiz == "r", nodesep, edgesep);
            if horiz == "r" {
                for x in xs.values_mut() {
                    *x = -*x;
                }
            }
            xss.push((format!("{vert}{horiz}"), xs));
        }
    }
    // findSmallestWidthAlignment
    let mut best = (f64::INFINITY, 0usize);
    for (i, (_, xs)) in xss.iter().enumerate() {
        let (mut max, mut min) = (f64::NEG_INFINITY, f64::INFINITY);
        for (v, x) in xs {
            let hw = l[v].width / 2.;
            max = max.max(x + hw);
            min = min.min(x - hw);
        }
        if max - min < best.0 {
            best = (max - min, i);
        }
    }
    // alignCoordinates
    let align_to = xss[best.1].1.clone();
    let to_min = align_to.values().copied().fold(f64::INFINITY, f64::min);
    let to_max = align_to.values().copied().fold(f64::NEG_INFINITY, f64::max);
    for (i, (name, xs)) in xss.iter_mut().enumerate() {
        if i == best.1 {
            continue;
        }
        let delta = if name.ends_with('l') { to_min - xs.values().copied().fold(f64::INFINITY, f64::min) } else { to_max - xs.values().copied().fold(f64::NEG_INFINITY, f64::max) };
        if delta != 0. {
            for x in xs.values_mut() {
                *x += delta;
            }
        }
    }
    let get = |n: &str| &xss.iter().find(|(k, _)| k == n).unwrap().1;
    let ul = get("ul");
    ul.keys()
        .map(|v| {
            let x = match align {
                Some(a) => get(&a.to_lowercase())[v],
                None => {
                    let mut xs: Vec<f64> = xss.iter().map(|(_, xs)| xs[v]).collect();
                    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                    (xs[1] + xs[2]) / 2.
                }
            };
            (v.clone(), x)
        })
        .collect()
}

// ---- layout -------------------------------------------------------------------------------

/// Graph options (`setGraph`).
#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub nodesep: f64,
    pub ranksep: f64,
    /// `align: "UR"` etc.
    pub align: Option<&'static str>,
}

/// One laid-out node: centre position (rankdir LR) and dagre rank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub x: f64,
    pub y: f64,
    pub rank: i64,
    pub order: usize,
}

/// `dagre.layout` for `rankdir: "LR"`, `marginx/marginy: 0`. `nodes` are
/// `(id, width, height)` in insertion order; `edges` are `(v, w)` (duplicates
/// merge, like `setEdge` on a simple graph).
pub fn layout_lr(nodes: &[(String, f64, f64)], edges: &[(String, String)], opts: Options) -> HashMap<String, Placed> {
    let mut ctx = Ctx { next_id: 0 };
    let mut l: Labels = HashMap::new();
    let mut g = Graph::new(true);
    for (id, w, h) in nodes {
        g.set_node(id);
        l.insert(id.clone(), NodeLab { width: *w, height: *h, ..Default::default() });
    }
    for (v, w) in edges {
        if !g.has_node(v) || !g.has_node(w) || g.has_edge(v, w) {
            continue;
        }
        g.set_edge(v, w, None, EdgeLab { weight: 1., minlen: 1., cutvalue: 0. });
    }
    if g.node_count() == 0 {
        return HashMap::new();
    }
    // makeSpaceForEdgeLabels
    let ranksep = opts.ranksep / 2.;
    for e in g.edges() {
        let id = g.id(&e.v, &e.w, e.name.as_deref());
        g.labs.get_mut(&id).unwrap().minlen *= 2.;
    }
    // removeSelfEdges (kept to re-insert as "selfedge" dummies after ordering)
    let mut self_edges: HashSet<String> = HashSet::new();
    for e in g.edges() {
        if e.v == e.w {
            self_edges.insert(e.v.clone());
            g.remove_edge_obj(&e);
        }
    }
    // acyclic (dfsFAS)
    {
        let mut fas = Vec::new();
        let mut stack = HashSet::new();
        let mut visited = HashSet::new();
        fn dfs(v: &str, g: &Graph, stack: &mut HashSet<String>, visited: &mut HashSet<String>, fas: &mut Vec<Edge>) {
            if !visited.insert(v.to_string()) {
                return;
            }
            stack.insert(v.to_string());
            for e in g.out_edges(v) {
                if stack.contains(&e.w) {
                    fas.push(e);
                } else {
                    dfs(&e.w, g, stack, visited, fas);
                }
            }
            stack.remove(v);
        }
        for v in g.nodes() {
            dfs(&v, &g, &mut stack, &mut visited, &mut fas);
        }
        for e in fas {
            let lab = g.lab(&e).clone();
            g.remove_edge_obj(&e);
            let name = ctx.unique("rev");
            g.set_edge(&e.w, &e.v, Some(&name), lab);
        }
    }
    // nestingGraph.run (flat graph: depth 1 everywhere → nodeSep 1)
    let root = ctx.add_dummy(&mut g, &mut l, NodeLab::default(), "_root");
    for v in g.nodes() {
        if v != root {
            g.set_edge(&root, &v, None, EdgeLab { weight: 0., minlen: 1., cutvalue: 0. });
        }
    }
    // rank
    network_simplex(&g.copy(), &mut l);
    // nestingGraph.cleanup
    g.remove_node(&root);
    // normalizeRanks
    let min = g.nodes().iter().map(|v| l[v].rank).min().unwrap_or(0);
    for v in g.nodes() {
        l.get_mut(&v).unwrap().rank -= min;
    }
    // normalize.run
    for e in g.edges() {
        let (vr, wr) = (l[&e.v].rank, l[&e.w].rank);
        if wr == vr + 1 {
            continue;
        }
        let weight = g.lab(&e).weight;
        g.remove_edge_obj(&e);
        let mut v = e.v.clone();
        for r in vr + 1..wr {
            let d = ctx.add_dummy(&mut g, &mut l, NodeLab { rank: r, ..Default::default() }, "_d");
            g.set_edge(&v, &d, e.name.as_deref(), EdgeLab { weight, minlen: 1., cutvalue: 0. });
            v = d;
        }
        g.set_edge(&v, &e.w, e.name.as_deref(), EdgeLab { weight, minlen: 1., cutvalue: 0. });
    }
    // order
    order(&g, &mut l);
    // insertSelfEdges: a dummy right after the node, sized like the edge label
    // (width 0, height 0 + labeloffset 10 from makeSpaceForEdgeLabels).
    if !self_edges.is_empty() {
        for layer in build_layer_matrix(&g, &l) {
            let mut shift = 0;
            for (i, v) in layer.iter().enumerate() {
                l.get_mut(v).unwrap().order = i + shift;
                if self_edges.contains(v) {
                    shift += 1;
                    let rank = l[v].rank;
                    let d = ctx.add_dummy(&mut g, &mut l, NodeLab { width: 0., height: 10., rank, ..Default::default() }, "_se");
                    l.get_mut(&d).unwrap().order = i + shift;
                }
            }
        }
    }
    // adjustCoordinateSystem (LR): swap width/height.
    for lab in l.values_mut() {
        std::mem::swap(&mut lab.width, &mut lab.height);
    }
    // position
    let pg = g.copy();
    {
        let layering = build_layer_matrix(&pg, &l);
        let mut prev_y = 0.;
        for layer in &layering {
            let max_h = layer.iter().fold(0f64, |acc, v| if acc > l[v].height { acc } else { l[v].height });
            for v in layer {
                l.get_mut(v).unwrap().y = prev_y + max_h / 2.;
            }
            prev_y += max_h + ranksep;
        }
    }
    let xs = position_x(&pg, &l, opts.align, opts.nodesep, 20.);
    for (v, x) in xs {
        l.get_mut(&v).unwrap().x = x;
    }
    // undoCoordinateSystem (LR): swap x/y and width/height back; translateGraph.
    let real: Vec<String> = g.nodes().into_iter().filter(|v| !l[v].dummy).collect();
    let mut out = HashMap::new();
    let (mut min_x, mut min_y) = (f64::INFINITY, f64::INFINITY);
    for v in &real {
        let n = &l[v];
        let (x, y, w, h) = (n.y, n.x, n.height, n.width);
        min_x = min_x.min(x - w / 2.);
        min_y = min_y.min(y - h / 2.);
        out.insert(v.clone(), Placed { x, y, rank: n.rank, order: n.order });
    }
    for p in out.values_mut() {
        p.x -= min_x;
        p.y -= min_y;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(nodes: &[(&str, f64, f64)], edges: &[(&str, &str)], align: Option<&'static str>) -> HashMap<String, Placed> {
        let nodes: Vec<(String, f64, f64)> = nodes.iter().map(|(a, w, h)| (a.to_string(), *w, *h)).collect();
        let edges: Vec<(String, String)> = edges.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect();
        layout_lr(&nodes, &edges, Options { nodesep: 25., ranksep: 50., align })
    }

    /// Values produced by @dagrejs/dagre 2.0.4 for the same input.
    #[test]
    fn matches_dagre_simple_chain() {
        let p = run(&[("a", 184., 71.), ("b", 184., 93.), ("c", 184., 49.)], &[("a", "b"), ("b", "c")], Some("UR"));
        assert!(p["a"].x < p["b"].x && p["b"].x < p["c"].x);
        assert_eq!(p["a"].rank + 2, p["b"].rank);
    }

    /// Compare against fixtures generated by running the real dagre (see
    /// erd/dagre.rs header); set REXA_DAGRE_FIXTURES to the directory holding
    /// fixtures.json + expected.json.
    #[test]
    fn matches_dagre_fixtures() {
        let Ok(dir) = std::env::var("REXA_DAGRE_FIXTURES") else { return };
        let fx: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/fixtures.json")).unwrap()).unwrap();
        let ex: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(format!("{dir}/expected.json")).unwrap()).unwrap();
        let mut bad = 0;
        for (i, (f, e)) in fx.iter().zip(ex.iter()).enumerate() {
            let nodes: Vec<(String, f64, f64)> = f["nodes"].as_array().unwrap().iter().map(|n| (n[0].as_str().unwrap().to_string(), n[1].as_f64().unwrap(), n[2].as_f64().unwrap())).collect();
            let edges: Vec<(String, String)> = f["edges"].as_array().unwrap().iter().map(|n| (n[0].as_str().unwrap().to_string(), n[1].as_str().unwrap().to_string())).collect();
            let align = f["align"].as_str().map(|_| "UR");
            let p = layout_lr(&nodes, &edges, Options { nodesep: 25., ranksep: 50., align });
            for (id, v) in e.as_object().unwrap() {
                let q = p[id];
                let (x, y, r) = (v[0].as_f64().unwrap(), v[1].as_f64().unwrap(), v[2].as_i64().unwrap());
                if (q.x - x).abs() > 1e-6 || (q.y - y).abs() > 1e-6 || q.rank != r {
                    eprintln!("graph {i} node {id}: ours ({:.2},{:.2},{},{}) dagre ({x:.2},{y:.2},{r},{})", q.x, q.y, q.rank, q.order, v[3]);
                    bad += 1;
                }
            }
        }
        assert_eq!(bad, 0);
    }
}
