use std::collections::{BTreeMap, VecDeque};

use super::model::{CallTransition, FlowGraph, NodeId};

#[derive(Debug, Clone)]
pub(super) struct ExactPath {
    pub source: NodeId,
    pub sink: NodeId,
    pub edges: Vec<usize>,
}

pub(super) struct PathQuery<'a> {
    pub graph: &'a FlowGraph,
    pub outgoing: &'a BTreeMap<NodeId, Vec<usize>>,
    pub source: NodeId,
    pub sink: NodeId,
    pub max_hops: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SearchState {
    node: NodeId,
    stack: Vec<String>,
    visited_adapter: bool,
}

struct BfsFrontier {
    queue: VecDeque<(SearchState, Vec<usize>)>,
    distances: BTreeMap<SearchState, usize>,
    truncated: usize,
}

impl BfsFrontier {
    fn new(start: SearchState) -> Self {
        Self {
            queue: VecDeque::from([(start.clone(), Vec::new())]),
            distances: BTreeMap::from([(start, 0usize)]),
            truncated: 0,
        }
    }

    fn try_push(&mut self, next: SearchState, path: &[usize], edge_index: usize) {
        let distance = path.len() + 1;
        if self
            .distances
            .get(&next)
            .is_some_and(|known| *known <= distance)
        {
            return;
        }
        self.distances.insert(next.clone(), distance);
        let mut next_path = path.to_vec();
        next_path.push(edge_index);
        self.queue.push_back((next, next_path));
    }
}

enum Advance {
    Next(SearchState),
    Truncated,
    Invalid,
}

pub(super) fn shortest_bypass_path(
    query: &PathQuery<'_>,
    budget: &mut usize,
    is_adapter: impl Fn(NodeId) -> bool,
) -> (Option<ExactPath>, usize) {
    if is_adapter(query.source) || is_adapter(query.sink) {
        return (None, 0);
    }
    let mut frontier = BfsFrontier::new(SearchState {
        node: query.source,
        stack: Vec::new(),
        visited_adapter: false,
    });
    while let Some((state, path)) = frontier.queue.pop_front() {
        if !consume_budget(budget, &mut frontier) {
            break;
        }
        if state.node == query.sink {
            return (Some(found_path(query, path)), frontier.truncated);
        }
        expand_bypass_edges(query, &state, &path, &mut frontier, &is_adapter);
    }
    (None, frontier.truncated)
}

pub(super) fn shortest_conforming_path(
    query: &PathQuery<'_>,
    budget: &mut usize,
    is_adapter: impl Fn(NodeId) -> bool,
) -> (Option<ExactPath>, usize) {
    let mut frontier = BfsFrontier::new(SearchState {
        node: query.source,
        stack: Vec::new(),
        visited_adapter: is_adapter(query.source),
    });
    while let Some((state, path)) = frontier.queue.pop_front() {
        if !consume_budget(budget, &mut frontier) {
            break;
        }
        if state.node == query.sink && state.visited_adapter {
            return (Some(found_path(query, path)), frontier.truncated);
        }
        expand_conforming_edges(query, &state, &path, &mut frontier, &is_adapter);
    }
    (None, frontier.truncated)
}

fn consume_budget(budget: &mut usize, frontier: &mut BfsFrontier) -> bool {
    if *budget == 0 {
        frontier.truncated += 1 + frontier.queue.len();
        return false;
    }
    *budget -= 1;
    true
}

fn found_path(query: &PathQuery<'_>, edges: Vec<usize>) -> ExactPath {
    ExactPath {
        source: query.source,
        sink: query.sink,
        edges,
    }
}

fn expand_bypass_edges(
    query: &PathQuery<'_>,
    state: &SearchState,
    path: &[usize],
    frontier: &mut BfsFrontier,
    is_adapter: &impl Fn(NodeId) -> bool,
) {
    for edge_index in query
        .outgoing
        .get(&state.node)
        .into_iter()
        .flatten()
        .copied()
    {
        let edge = &query.graph.edges[edge_index];
        if is_adapter(edge.to) {
            continue;
        }
        match advance_state(state, edge, query.max_hops, false) {
            Advance::Next(next) => frontier.try_push(next, path, edge_index),
            Advance::Truncated => frontier.truncated += 1,
            Advance::Invalid => {}
        }
    }
}

fn expand_conforming_edges(
    query: &PathQuery<'_>,
    state: &SearchState,
    path: &[usize],
    frontier: &mut BfsFrontier,
    is_adapter: &impl Fn(NodeId) -> bool,
) {
    for edge_index in query
        .outgoing
        .get(&state.node)
        .into_iter()
        .flatten()
        .copied()
    {
        let edge = &query.graph.edges[edge_index];
        let next_visited = state.visited_adapter || is_adapter(edge.to);
        match advance_state(state, edge, query.max_hops, next_visited) {
            Advance::Next(next) => frontier.try_push(next, path, edge_index),
            Advance::Truncated => frontier.truncated += 1,
            Advance::Invalid => {}
        }
    }
}

fn advance_state(
    state: &SearchState,
    edge: &super::model::FlowEdge,
    max_hops: usize,
    visited_adapter: bool,
) -> Advance {
    let mut next = SearchState {
        node: edge.to,
        stack: state.stack.clone(),
        visited_adapter,
    };
    match edge.transition {
        CallTransition::None => {}
        CallTransition::Enter if next.stack.len() >= max_hops => return Advance::Truncated,
        CallTransition::Enter => next.stack.push(edge.call_site.clone().unwrap_or_default()),
        CallTransition::Return => {
            let Some(call_site) = edge.call_site.as_deref() else {
                return Advance::Invalid;
            };
            if next.stack.last().map(String::as_str) != Some(call_site) {
                return Advance::Invalid;
            }
            next.stack.pop();
        }
    }
    Advance::Next(next)
}
