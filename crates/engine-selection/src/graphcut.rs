//! Minimum s-t cut on a 4-connected pixel grid: the Boykov–Kolmogorov
//! max-flow algorithm ("An Experimental Comparison of Min-Cut/Max-Flow
//! Algorithms for Energy Minimization in Vision", PAMI 2004), with the
//! timestamp and distance heuristics of their reference implementation.

use std::collections::VecDeque;

/// Neighbor directions: +x, +y, −x, −y.
const DIRS: [(i32, i32); 4] = [(1, 0), (0, 1), (-1, 0), (0, -1)];

#[inline]
fn opposite(d: u8) -> u8 {
    (d + 2) & 3
}

const FREE: u8 = 0;
const SOURCE: u8 = 1;
const SINK: u8 = 2;

/// Parent link: a direction 0–3 towards the parent, or one of these.
const TERMINAL: u8 = 4;
const ORPHAN: u8 = 5;
const NO_PARENT: u8 = 6;

/// A grid graph with terminal links (`source`, `sink`) per pixel and
/// symmetric neighbor links.
pub struct GridGraph {
    w: usize,
    h: usize,
    /// Residual terminal capacity: positive towards the source, negative
    /// towards the sink.
    tr: Vec<f32>,
    /// Residual capacity of the link from a node to its neighbor in each
    /// direction.
    cap: Vec<[f32; 4]>,
    flow: f64,
}

impl GridGraph {
    pub fn new(w: usize, h: usize) -> Self {
        GridGraph {
            w,
            h,
            tr: vec![0.0; w * h],
            cap: vec![[0.0; 4]; w * h],
            flow: 0.0,
        }
    }

    pub fn width(&self) -> usize {
        self.w
    }

    pub fn height(&self) -> usize {
        self.h
    }

    /// Adds terminal capacities (cost of labelling the pixel sink, resp.
    /// source). Only their difference matters for the cut; the common part
    /// is counted as flow.
    pub fn add_terminal(&mut self, i: usize, source: f32, sink: f32) {
        let t = self.tr[i];
        let (s, k) = if t > 0.0 {
            (source + t, sink)
        } else {
            (source, sink - t)
        };
        self.flow += s.min(k) as f64;
        self.tr[i] = s - k;
    }

    /// Sets the capacity between pixel `i` and its neighbor in direction
    /// `d` (both ways).
    pub fn set_edge(&mut self, i: usize, d: u8, c: f32) {
        if let Some(j) = self.neighbor(i, d) {
            self.cap[i][d as usize] = c;
            self.cap[j][opposite(d) as usize] = c;
        }
    }

    #[inline]
    fn neighbor(&self, i: usize, d: u8) -> Option<usize> {
        let (x, y) = ((i % self.w) as i32, (i / self.w) as i32);
        let (dx, dy) = DIRS[d as usize];
        let (nx, ny) = (x + dx, y + dy);
        (nx >= 0 && ny >= 0 && (nx as usize) < self.w && (ny as usize) < self.h)
            .then(|| ny as usize * self.w + nx as usize)
    }

    /// Runs max-flow; returns its value and, per pixel, whether it is on
    /// the source side of the minimum cut.
    pub fn solve(mut self) -> (f64, Vec<bool>) {
        let mut bk = Bk::new(&self);
        bk.run(&mut self);
        let side = bk.tree.iter().map(|&t| t == SOURCE).collect();
        (self.flow, side)
    }
}

struct Bk {
    tree: Vec<u8>,
    parent: Vec<u8>,
    ts: Vec<u32>,
    dist: Vec<u32>,
    active: VecDeque<usize>,
    queued: Vec<bool>,
    orphans: VecDeque<usize>,
    time: u32,
}

impl Bk {
    fn new(g: &GridGraph) -> Bk {
        let n = g.w * g.h;
        let mut bk = Bk {
            tree: vec![FREE; n],
            parent: vec![NO_PARENT; n],
            ts: vec![0; n],
            dist: vec![0; n],
            active: VecDeque::new(),
            queued: vec![false; n],
            orphans: VecDeque::new(),
            time: 0,
        };
        for i in 0..n {
            if g.tr[i] != 0.0 {
                bk.tree[i] = if g.tr[i] > 0.0 { SOURCE } else { SINK };
                bk.parent[i] = TERMINAL;
                bk.dist[i] = 1;
                bk.activate(i);
            }
        }
        bk
    }

    fn activate(&mut self, i: usize) {
        if !self.queued[i] {
            self.queued[i] = true;
            self.active.push_back(i);
        }
    }

    fn run(&mut self, g: &mut GridGraph) {
        let mut current: Option<usize> = None;
        loop {
            // Growth: find an edge from the source tree to the sink tree.
            let mut meet: Option<(usize, u8)> = None;
            let mut p_keep = current.take();
            loop {
                let p = match p_keep.take() {
                    Some(p) if self.parent[p] != NO_PARENT => p,
                    _ => match self.active.pop_front() {
                        Some(p) => {
                            self.queued[p] = false;
                            if self.parent[p] == NO_PARENT {
                                continue;
                            }
                            p
                        }
                        None => break,
                    },
                };
                if self.tree[p] == SOURCE {
                    for d in 0..4u8 {
                        if g.cap[p][d as usize] <= 0.0 {
                            continue;
                        }
                        let Some(q) = g.neighbor(p, d) else { continue };
                        match self.tree[q] {
                            FREE => {
                                self.tree[q] = SOURCE;
                                self.parent[q] = opposite(d);
                                self.ts[q] = self.ts[p];
                                self.dist[q] = self.dist[p] + 1;
                                self.activate(q);
                            }
                            SINK => {
                                meet = Some((p, d));
                                break;
                            }
                            _ => {
                                if self.ts[q] <= self.ts[p] && self.dist[q] > self.dist[p] {
                                    self.parent[q] = opposite(d);
                                    self.ts[q] = self.ts[p];
                                    self.dist[q] = self.dist[p] + 1;
                                }
                            }
                        }
                    }
                } else {
                    for d in 0..4u8 {
                        let Some(q) = g.neighbor(p, d) else { continue };
                        if g.cap[q][opposite(d) as usize] <= 0.0 {
                            continue;
                        }
                        match self.tree[q] {
                            FREE => {
                                self.tree[q] = SINK;
                                self.parent[q] = opposite(d);
                                self.ts[q] = self.ts[p];
                                self.dist[q] = self.dist[p] + 1;
                                self.activate(q);
                            }
                            SOURCE => {
                                meet = Some((q, opposite(d)));
                                break;
                            }
                            _ => {
                                if self.ts[q] <= self.ts[p] && self.dist[q] > self.dist[p] {
                                    self.parent[q] = opposite(d);
                                    self.ts[q] = self.ts[p];
                                    self.dist[q] = self.dist[p] + 1;
                                }
                            }
                        }
                    }
                }
                if meet.is_some() {
                    // Keep growing from this node after the augmentation.
                    current = Some(p);
                    break;
                }
            }
            let Some((p, d)) = meet else { break };
            self.time += 1;
            self.augment(g, p, d);
            self.adopt(g);
        }
    }

    fn augment(&mut self, g: &mut GridGraph, p: usize, d: u8) {
        let q = g.neighbor(p, d).expect("meeting edge");
        // Bottleneck.
        let mut b = g.cap[p][d as usize];
        let mut i = p;
        while self.parent[i] != TERMINAL {
            let pd = self.parent[i];
            let par = g.neighbor(i, pd).expect("parent");
            b = b.min(g.cap[par][opposite(pd) as usize]);
            i = par;
        }
        b = b.min(g.tr[i]);
        let mut i = q;
        while self.parent[i] != TERMINAL {
            let pd = self.parent[i];
            b = b.min(g.cap[i][pd as usize]);
            i = g.neighbor(i, pd).expect("parent");
        }
        b = b.min(-g.tr[i]);
        // Push.
        g.cap[p][d as usize] -= b;
        g.cap[q][opposite(d) as usize] += b;
        let mut i = p;
        while self.parent[i] != TERMINAL {
            let pd = self.parent[i];
            let par = g.neighbor(i, pd).expect("parent");
            g.cap[i][pd as usize] += b;
            g.cap[par][opposite(pd) as usize] -= b;
            if g.cap[par][opposite(pd) as usize] <= 0.0 {
                self.parent[i] = ORPHAN;
                self.orphans.push_front(i);
            }
            i = par;
        }
        g.tr[i] -= b;
        if g.tr[i] <= 0.0 {
            self.parent[i] = ORPHAN;
            self.orphans.push_front(i);
        }
        let mut i = q;
        while self.parent[i] != TERMINAL {
            let pd = self.parent[i];
            let next = g.neighbor(i, pd).expect("parent");
            g.cap[next][opposite(pd) as usize] += b;
            g.cap[i][pd as usize] -= b;
            if g.cap[i][pd as usize] <= 0.0 {
                self.parent[i] = ORPHAN;
                self.orphans.push_front(i);
            }
            i = next;
        }
        g.tr[i] += b;
        if g.tr[i] >= 0.0 {
            self.parent[i] = ORPHAN;
            self.orphans.push_front(i);
        }
        g.flow += b as f64;
    }

    /// Distance from `j` to its terminal through valid parents, or `None`
    /// when the chain ends at an orphan.
    fn origin(&mut self, g: &GridGraph, start: usize) -> Option<u32> {
        let mut d = 0u32;
        let mut j = start;
        loop {
            if self.ts[j] == self.time {
                d += self.dist[j];
                break;
            }
            match self.parent[j] {
                TERMINAL => {
                    self.ts[j] = self.time;
                    self.dist[j] = 1;
                    d += 1;
                    break;
                }
                ORPHAN | NO_PARENT => return None,
                pd => {
                    d += 1;
                    j = g.neighbor(j, pd)?;
                }
            }
        }
        // Mark the path with the current time and distances.
        let mut j = start;
        let mut dd = d;
        while self.ts[j] != self.time {
            self.ts[j] = self.time;
            self.dist[j] = dd;
            dd -= 1;
            j = g.neighbor(j, self.parent[j])?;
        }
        Some(d)
    }

    fn adopt(&mut self, g: &GridGraph) {
        while let Some(o) = self.orphans.pop_front() {
            let side = self.tree[o];
            // Find a new parent in the same tree with a residual link.
            let mut best: Option<(u8, u32)> = None;
            for d in 0..4u8 {
                let Some(q) = g.neighbor(o, d) else { continue };
                if self.tree[q] != side {
                    continue;
                }
                let residual = if side == SOURCE {
                    g.cap[q][opposite(d) as usize]
                } else {
                    g.cap[o][d as usize]
                };
                if residual <= 0.0 {
                    continue;
                }
                if let Some(dist) = self.origin(g, q)
                    && best.is_none_or(|(_, b)| dist < b)
                {
                    best = Some((d, dist));
                }
            }
            if let Some((d, dist)) = best {
                self.parent[o] = d;
                self.ts[o] = self.time;
                self.dist[o] = dist + 1;
                continue;
            }
            // No parent: the node becomes free; its children become orphans
            // and neighbors that could adopt it later become active.
            for d in 0..4u8 {
                let Some(q) = g.neighbor(o, d) else { continue };
                if self.tree[q] != side {
                    continue;
                }
                let residual = if side == SOURCE {
                    g.cap[q][opposite(d) as usize]
                } else {
                    g.cap[o][d as usize]
                };
                if residual > 0.0 {
                    self.activate(q);
                }
                let qp = self.parent[q];
                if qp < 4 && g.neighbor(q, qp) == Some(o) {
                    self.parent[q] = ORPHAN;
                    self.orphans.push_back(q);
                }
            }
            self.tree[o] = FREE;
            self.parent[o] = NO_PARENT;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine_core::rng::SplitMix64;

    /// Reference max-flow (Edmonds–Karp on an explicit graph).
    fn reference(w: usize, h: usize, src: &[f32], snk: &[f32], edges: &[(usize, u8, f32)]) -> f64 {
        let n = w * h + 2;
        let (s, t) = (w * h, w * h + 1);
        let mut c = vec![vec![0.0f64; n]; n];
        for i in 0..w * h {
            c[s][i] += src[i] as f64;
            c[i][t] += snk[i] as f64;
        }
        for &(i, d, cap) in edges {
            let (x, y) = (
                (i % w) as i32 + DIRS[d as usize].0,
                (i / w) as i32 + DIRS[d as usize].1,
            );
            let j = y as usize * w + x as usize;
            c[i][j] += cap as f64;
            c[j][i] += cap as f64;
        }
        let mut flow = 0.0;
        loop {
            let mut prev = vec![usize::MAX; n];
            prev[s] = s;
            let mut q = VecDeque::from([s]);
            while let Some(u) = q.pop_front() {
                for v in 0..n {
                    if prev[v] == usize::MAX && c[u][v] > 1e-9 {
                        prev[v] = u;
                        q.push_back(v);
                    }
                }
            }
            if prev[t] == usize::MAX {
                return flow;
            }
            let mut b = f64::INFINITY;
            let mut v = t;
            while v != s {
                b = b.min(c[prev[v]][v]);
                v = prev[v];
            }
            let mut v = t;
            while v != s {
                c[prev[v]][v] -= b;
                c[v][prev[v]] += b;
                v = prev[v];
            }
            flow += b;
        }
    }

    #[test]
    fn matches_a_reference_max_flow_on_random_grids() {
        let mut rng = SplitMix64::new(7);
        for case in 0..150 {
            let (w, h) = (2 + case % 11, 2 + (case / 11) % 9);
            let mut g = GridGraph::new(w, h);
            let mut src = vec![0.0; w * h];
            let mut snk = vec![0.0; w * h];
            let mut edges = Vec::new();
            for i in 0..w * h {
                // Integer capacities keep the comparison exact.
                src[i] = if rng.next_f32() < 0.4 {
                    (rng.next_f32() * 8.0).floor()
                } else {
                    0.0
                };
                snk[i] = if rng.next_f32() < 0.4 {
                    (rng.next_f32() * 8.0).floor()
                } else {
                    0.0
                };
                g.add_terminal(i, src[i], snk[i]);
                for d in 0..2u8 {
                    if g.neighbor(i, d).is_some() {
                        let c = (rng.next_f32() * 6.0).floor();
                        g.set_edge(i, d, c);
                        edges.push((i, d, c));
                    }
                }
            }
            let want = reference(w, h, &src, &snk, &edges);
            let (got, side) = g.solve();
            assert!((got - want).abs() < 1e-6, "case {case}: {got} vs {want}");
            // The cut's capacity equals the flow.
            let mut cut = 0.0f64;
            for i in 0..w * h {
                if side[i] {
                    cut += snk[i] as f64;
                } else {
                    cut += src[i] as f64;
                }
            }
            for &(i, d, c) in &edges {
                let (x, y) = (
                    (i % w) as i32 + DIRS[d as usize].0,
                    (i / w) as i32 + DIRS[d as usize].1,
                );
                let j = y as usize * w + x as usize;
                if side[i] != side[j] {
                    cut += c as f64;
                }
            }
            assert!(
                (cut - want).abs() < 1e-6,
                "case {case}: cut {cut} vs flow {want}"
            );
        }
    }

    #[test]
    fn separates_two_regions_along_the_weak_edge() {
        // Left column tied to the source, right column to the sink; the
        // links between x = 2 and x = 3 are weak.
        let (w, h) = (6, 4);
        let mut g = GridGraph::new(w, h);
        for y in 0..h {
            g.add_terminal(y * w, 100.0, 0.0);
            g.add_terminal(y * w + w - 1, 0.0, 100.0);
            for x in 0..w - 1 {
                g.set_edge(y * w + x, 0, if x == 2 { 1.0 } else { 10.0 });
            }
            if y + 1 < h {
                for x in 0..w {
                    g.set_edge(y * w + x, 1, 10.0);
                }
            }
        }
        let (flow, side) = g.solve();
        assert!((flow - 4.0).abs() < 1e-9);
        for y in 0..h {
            for x in 0..w {
                assert_eq!(side[y * w + x], x <= 2, "({x}, {y})");
            }
        }
    }
}
