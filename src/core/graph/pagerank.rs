use std::collections::{HashMap, HashSet, VecDeque};

use petgraph::algo::tarjan_scc;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::EdgeRef;

use crate::core::ports::{EdgeKind, GraphEdge, GraphNode, GraphQueryResult};

use super::extractor::FileGraphData;

pub fn build_and_rank(
    files: &HashMap<String, FileGraphData>,
    seeds: &[String],
    depth: usize,
    max_bytes: usize,
    files_indexed: usize,
    reparsed_files: usize,
) -> GraphQueryResult {
    let mut graph = DiGraph::<String, EdgeKind>::new();
    let mut path_to_idx: HashMap<String, NodeIndex> = HashMap::new();

    let mut paths: Vec<&String> = files.keys().collect();
    paths.sort();

    for p in &paths {
        let idx = graph.add_node((*p).clone());
        path_to_idx.insert((*p).clone(), idx);
    }

    // Map defined symbol name -> defining file paths.
    let mut sym_owners: HashMap<&str, Vec<&str>> = HashMap::new();
    for (p, data) in files {
        for def in &data.definitions {
            sym_owners.entry(def.name.as_str()).or_default().push(p.as_str());
        }
    }

    // Build directed dependency edges (Imports & References/Calls).
    let mut seen_edges: HashSet<(NodeIndex, NodeIndex, EdgeKind)> = HashSet::new();
    for (src_path, data) in files {
        let Some(&src_idx) = path_to_idx.get(src_path) else {
            continue;
        };

        // Import-based edges (match stem or module segment).
        for imp in &data.imports {
            let imp_lower = imp.to_ascii_lowercase();
            for (dst_path, &dst_idx) in &path_to_idx {
                if dst_idx == src_idx {
                    continue;
                }
                let stem = std::path::Path::new(dst_path)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if stem.len() >= 3 && stem != "mod" && stem != "index" && imp_lower.contains(&stem) {
                    if seen_edges.insert((src_idx, dst_idx, EdgeKind::Imports)) {
                        graph.add_edge(src_idx, dst_idx, EdgeKind::Imports);
                    }
                }
            }
        }

        // Symbol-reference edges.
        for r in &data.references {
            if let Some(owners) = sym_owners.get(r.as_str()) {
                for &dst_path in owners {
                    if dst_path == src_path {
                        continue;
                    }
                    if let Some(&dst_idx) = path_to_idx.get(dst_path) {
                        if seen_edges.insert((src_idx, dst_idx, EdgeKind::References)) {
                            graph.add_edge(src_idx, dst_idx, EdgeKind::References);
                        }
                    }
                }
            }
        }
    }

    let ranks = personalized_pagerank(&graph, files, seeds, 0.85, 20);

    // Detect cycles via Tarjan SCC.
    let cycles: Vec<Vec<String>> = tarjan_scc(&graph)
        .into_iter()
        .filter(|scc| scc.len() > 1)
        .take(5)
        .map(|scc| scc.into_iter().map(|i| graph[i].clone()).collect())
        .collect();

    // Collect seed neighborhood up to `depth` hops.
    let seed_set = resolve_seed_nodes(&graph, files, seeds);
    let mut reachable: HashSet<NodeIndex> = HashSet::new();
    let mut queue: VecDeque<(NodeIndex, usize)> = VecDeque::new();
    for s in &seed_set {
        if reachable.insert(*s) {
            queue.push_back((*s, 0));
        }
    }
    while let Some((curr, d)) = queue.pop_front() {
        if d >= depth {
            continue;
        }
        for edge in graph.edges_directed(curr, petgraph::Direction::Outgoing) {
            if reachable.insert(edge.target()) {
                queue.push_back((edge.target(), d + 1));
            }
        }
        for edge in graph.edges_directed(curr, petgraph::Direction::Incoming) {
            if reachable.insert(edge.source()) {
                queue.push_back((edge.source(), d + 1));
            }
        }
    }

    // Rank nodes, prioritizing seed neighborhood, then global PageRank.
    let mut ordered: Vec<(NodeIndex, f64, bool)> = graph
        .node_indices()
        .map(|idx| {
            let r = ranks[idx.index()];
            let in_sub = reachable.is_empty() || reachable.contains(&idx);
            (idx, r, in_sub)
        })
        .collect();
    ordered.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
            .then_with(|| graph[a.0].cmp(&graph[b.0]))
    });

    // Pack nodes (up to 65% of budget) and reserve 35% for edges so dependencies always show.
    let mut nodes_out = Vec::new();
    let mut kept_indices = HashSet::new();
    let mut used_bytes = 128usize; // JSON envelope overhead
    let node_budget = ((max_bytes as f64) * 0.65) as usize;

    for (idx, rank, _) in ordered {
        let path = &graph[idx];
        let syms: Vec<String> = files
            .get(path)
            .map(|d| {
                d.definitions
                    .iter()
                    .take(5)
                    .map(|s| format!("{}@L{}", s.name, s.line))
                    .collect()
            })
            .unwrap_or_default();
        let approx = path.len() + 32 + syms.iter().map(|s| s.len() + 3).sum::<usize>();
        if used_bytes + approx > node_budget && !nodes_out.is_empty() {
            break;
        }
        used_bytes += approx;
        kept_indices.insert(idx);
        nodes_out.push(GraphNode {
            path: path.clone(),
            rank: (rank * 10000.0).round() / 10000.0,
            symbols: syms,
        });
    }

    let mut edges_out = Vec::new();
    for edge in graph.edge_references() {
        if kept_indices.contains(&edge.source()) && kept_indices.contains(&edge.target()) {
            let approx = graph[edge.source()].len() + graph[edge.target()].len() + 30;
            if used_bytes + approx > max_bytes {
                break;
            }
            used_bytes += approx;
            edges_out.push(GraphEdge {
                from: graph[edge.source()].clone(),
                to: graph[edge.target()].clone(),
                kind: *edge.weight(),
            });
        }
    }

    GraphQueryResult {
        nodes: nodes_out,
        edges: edges_out,
        cycles,
        files_indexed,
        reparsed_files,
    }
}

fn resolve_seed_nodes(
    graph: &DiGraph<String, EdgeKind>,
    files: &HashMap<String, FileGraphData>,
    seeds: &[String],
) -> Vec<NodeIndex> {
    if seeds.is_empty() {
        return Vec::new();
    }
    let lowered: Vec<String> = seeds
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut out = Vec::new();
    for idx in graph.node_indices() {
        let p = &graph[idx];
        let p_low = p.to_ascii_lowercase();
        let sym_hit = files.get(p).is_some_and(|d| {
            d.definitions
                .iter()
                .any(|s| lowered.iter().any(|q| s.name.to_ascii_lowercase().contains(q)))
        });
        if lowered.iter().any(|q| p_low.contains(q)) || sym_hit {
            out.push(idx);
        }
    }
    out
}

fn personalized_pagerank(
    graph: &DiGraph<String, EdgeKind>,
    files: &HashMap<String, FileGraphData>,
    seeds: &[String],
    damping: f64,
    iterations: usize,
) -> Vec<f64> {
    let n = graph.node_count();
    if n == 0 {
        return Vec::new();
    }

    let seed_nodes = resolve_seed_nodes(graph, files, seeds);
    let mut p_vec = vec![0.0; n];
    if seed_nodes.is_empty() {
        let uniform = 1.0 / (n as f64);
        p_vec.fill(uniform);
    } else {
        let w = 1.0 / (seed_nodes.len() as f64);
        for idx in seed_nodes {
            p_vec[idx.index()] += w;
        }
    }

    let mut ranks = p_vec.clone();
    let out_weights: Vec<f64> = graph
        .node_indices()
        .map(|u| {
            graph
                .edges_directed(u, petgraph::Direction::Outgoing)
                .map(|e| match e.weight() {
                    EdgeKind::Imports | EdgeKind::Calls => 2.0,
                    _ => 1.0,
                })
                .sum()
        })
        .collect();

    for _ in 0..iterations {
        let mut next = vec![0.0; n];
        let mut dangling_mass = 0.0;

        for u in graph.node_indices() {
            let ui = u.index();
            let total_w = out_weights[ui];
            if total_w <= 0.0 {
                dangling_mass += ranks[ui];
            } else {
                for e in graph.edges_directed(u, petgraph::Direction::Outgoing) {
                    let w = match e.weight() {
                        EdgeKind::Imports | EdgeKind::Calls => 2.0,
                        _ => 1.0,
                    };
                    next[e.target().index()] += damping * ranks[ui] * (w / total_w);
                }
            }
        }

        for i in 0..n {
            next[i] += (1.0 - damping + damping * dangling_mass) * p_vec[i];
        }
        ranks = next;
    }

    ranks
}
