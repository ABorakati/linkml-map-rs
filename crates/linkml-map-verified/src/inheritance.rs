//! Verified `is_a` and `mixins` inheritance graph resolution for `linkml-map-core::normalize::inheritance`.
//!
//! Performs cycle-safe depth-first ancestor resolution over an index-based
//! class-derivation graph, visiting `mixins` in order before `is_a`.
//!
//! The specification is `upstream_ancestors`, a line-by-line transcription of
//! upstream `Transformer._class_derivation_ancestors` (recursion without a
//! visited set, Python dictionary insertion order, `KeyError`, and a recursion
//! budget standing for Python's recursion limit). `resolve_ancestors` is
//! proved to return exactly upstream's keys in upstream's order, the same
//! `KeyError`, or `Cycle` exactly where upstream recurses forever; the DFS
//! itself shares no code with the specification. Minimality, closure,
//! acyclicity and the genuineness of a reported cycle follow as theorems.
//!
//! [`resolve_named_ancestors`] takes the class derivations as a list of
//! interned names and builds the graph itself (first-match name lookup
//! included); it is proved against `named_ancestors`, which transcribes
//! `_class_derivation_ancestors` together with `_find_class_derivation_by_name`
//! over that list, keyed by name. [`resolve_ancestors_by_name`], the entry point
//! production uses, takes the names as strings and interns them first.
//!
//! The DFS keeps upstream's recursion on an explicit stack, so its use of the
//! Rust call stack does not grow with the depth of the hierarchy.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

use crate::interner::Interner;
#[cfg(verus_keep_ghost)]
use crate::interner::{distinct_names, names_with};

/// A single parent edge from a class derivation.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParentRef {
    /// Resolved parent class index (`idx < graph.len()`).
    Node(usize),
    /// Unresolved parent name carrying a caller-supplied opaque identifier.
    Missing(usize),
}

/// Parent edges of a single class derivation in the inheritance graph.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassParents {
    /// `mixins` parent references, traversed in order before `is_a`.
    pub mixins: Vec<ParentRef>,
    /// Optional `is_a` parent reference, traversed after `mixins`.
    pub is_a: Option<ParentRef>,
}

/// One class derivation as upstream's inheritance walk reads it, with every
/// name interned to an integer by the caller (equal names, equal ids).
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassDecl {
    /// `cd.name`.
    pub name: usize,
    /// `cd.mixins`, in order.
    pub mixins: Vec<usize>,
    /// `cd.is_a`, or `None` where upstream's `if cd.is_a` is false (unset or
    /// the empty string).
    pub is_a: Option<usize>,
}

/// Error returned when inheritance graph resolution fails.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InheritanceError {
    /// A cycle was detected when reaching node `usize` (`< graph.len()`)
    /// already on the active DFS stack.
    Cycle(usize),
    /// A reachable class referenced an unresolved parent (`ParentRef::Missing(id)`).
    MissingParent(usize),
}

/// Three-color DFS visit state for each node in the inheritance graph.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum VisitState {
    Unvisited,
    Visiting,
    Visited,
}

/// One active call of upstream's recursion on `resolve_ancestors`'s explicit
/// stack: the class derivation it walks and how far through its parents it is.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The class derivation this call walks.
    pub node: usize,
    /// How many of its `mixins` the call has handled.
    pub mixins_done: usize,
    /// Whether the call has handled `is_a` (only after every mixin).
    pub is_a_done: bool,
}

crate::verus_only! {
    pub open spec fn edge_valid(edge: ParentRef, n: nat) -> bool {
        match edge {
            ParentRef::Node(p) => (p as nat) < n,
            ParentRef::Missing(_) => true,
        }
    }

    pub open spec fn class_parents_valid(cp: ClassParents, n: nat) -> bool {
        (forall|j: int| 0 <= j < cp.mixins@.len() ==> edge_valid(cp.mixins@[j], n))
            && match cp.is_a {
                Some(e) => edge_valid(e, n),
                None => true,
            }
    }

    pub open spec fn graph_valid(graph: Seq<ClassParents>) -> bool {
        forall|i: int| 0 <= i < graph.len() ==> class_parents_valid(graph[i], graph.len())
    }

    pub open spec fn no_duplicates(s: Seq<usize>) -> bool {
        forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] != s[j]
    }

    pub open spec fn count_unvisited(state: Seq<VisitState>) -> nat
        decreases state.len(),
    {
        if state.len() == 0 {
            0
        } else {
            let rest = count_unvisited(state.drop_last());
            if state.last() == VisitState::Unvisited {
                rest + 1
            } else {
                rest
            }
        }
    }

    pub open spec fn edge_visited(edge: ParentRef, state: Seq<VisitState>, root: usize) -> bool {
        match edge {
            ParentRef::Node(p) =>
                (p as int) < state.len() && p != root && state[p as int] == VisitState::Visited,
            ParentRef::Missing(_) => false,
        }
    }

    pub open spec fn node_edges_visited(
        cp: ClassParents,
        state: Seq<VisitState>,
        root: usize,
    ) -> bool {
        (forall|j: int| 0 <= j < cp.mixins@.len() ==> edge_visited(cp.mixins@[j], state, root))
            && match cp.is_a {
                Some(e) => edge_visited(e, state, root),
                None => true,
            }
    }

    pub open spec fn visited_closed(
        graph: Seq<ClassParents>,
        state: Seq<VisitState>,
        root: usize,
    ) -> bool {
        forall|u: int|
            0 <= u < graph.len() && state[u] == VisitState::Visited
                ==> node_edges_visited(graph[u], state, root)
    }

    pub open spec fn order_inv(
        state: Seq<VisitState>,
        order: Seq<usize>,
        root: usize,
    ) -> bool {
        no_duplicates(order)
            && (forall|i: int|
                0 <= i < order.len()
                    ==> (order[i] as int) < state.len()
                        && order[i] != root
                        && state[order[i] as int] != VisitState::Unvisited)
            && (forall|x: int|
                0 <= x < state.len() && x != root as int && state[x] != VisitState::Unvisited
                    ==> exists|i: int| 0 <= i < order.len() && order[i] == x)
    }

    pub open spec fn state_monotone(old_s: Seq<VisitState>, new_s: Seq<VisitState>) -> bool {
        old_s.len() == new_s.len()
            && (forall|k: int|
                0 <= k < old_s.len() && old_s[k] != VisitState::Unvisited
                    ==> new_s[k] != VisitState::Unvisited)
            && (forall|k: int|
                0 <= k < old_s.len() && old_s[k] == VisitState::Visited
                    ==> new_s[k] == VisitState::Visited)
    }

    pub open spec fn contains_node(order: Seq<usize>, target: usize) -> bool {
        exists|i: int| 0 <= i < order.len() && order[i] == target
    }

    pub open spec fn edge_in_order(edge: ParentRef, order: Seq<usize>) -> bool {
        match edge {
            ParentRef::Node(p) => contains_node(order, p),
            ParentRef::Missing(_) => false,
        }
    }

    pub open spec fn node_edges_in_order(cp: ClassParents, order: Seq<usize>) -> bool {
        (forall|j: int| 0 <= j < cp.mixins@.len() ==> edge_in_order(cp.mixins@[j], order))
            && match cp.is_a {
                Some(e) => edge_in_order(e, order),
                None => true,
            }
    }

    pub open spec fn init_state_inv(
        state: Seq<VisitState>,
        i: usize,
        n: usize,
        graph_len: nat,
    ) -> bool {
        i <= n
            && (n as nat) == graph_len
            && state.len() == i
            && (forall|k: int| 0 <= k < i ==> state[k] == VisitState::Unvisited)
            && count_unvisited(state) == i
    }

    proof fn lemma_count_unvisited_all_unvisited(state: Seq<VisitState>)
        requires
            forall|k: int| 0 <= k < state.len() ==> state[k] == VisitState::Unvisited,
        ensures
            count_unvisited(state) == state.len(),
        decreases state.len(),
    {
        if state.len() > 0 {
            lemma_count_unvisited_all_unvisited(state.drop_last());
        }
    }

    proof fn lemma_count_unvisited_update(
        state: Seq<VisitState>,
        idx: int,
        new_val: VisitState,
    )
        requires
            0 <= idx < state.len(),
        ensures
            (state[idx] == VisitState::Unvisited && new_val != VisitState::Unvisited)
                ==> count_unvisited(state.update(idx, new_val)) + 1 == count_unvisited(state),
            (state[idx] != VisitState::Unvisited && new_val != VisitState::Unvisited)
                ==> count_unvisited(state.update(idx, new_val)) == count_unvisited(state),
        decreases state.len(),
    {
        let updated = state.update(idx, new_val);
        if idx == state.len() - 1 {
            assert(updated.drop_last() =~= state.drop_last());
        } else {
            assert(updated.drop_last() =~= state.drop_last().update(idx, new_val));
            lemma_count_unvisited_update(state.drop_last(), idx, new_val);
        }
    }

    proof fn lemma_visited_closed_monotone(
        graph: Seq<ClassParents>,
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
        root: usize,
    )
        requires
            graph.len() == old_s.len(),
            state_monotone(old_s, new_s),
            visited_closed(graph, old_s, root),
            forall|u: int| 0 <= u < graph.len() && new_s[u] == VisitState::Visited
                ==> old_s[u] == VisitState::Visited,
        ensures
            visited_closed(graph, new_s, root),
    {
        assert forall|u: int|
            0 <= u < graph.len() && new_s[u] == VisitState::Visited
            implies node_edges_visited(graph[u], new_s, root)
        by {
            assert(old_s[u] == VisitState::Visited);
            assert(node_edges_visited(graph[u], old_s, root));
            assert forall|j: int| 0 <= j < graph[u].mixins@.len()
                implies edge_visited(graph[u].mixins@[j], new_s, root)
            by {
                assert(edge_visited(graph[u].mixins@[j], old_s, root));
            };
        };
    }

    proof fn lemma_mark_visited_closes_node(
        graph: Seq<ClassParents>,
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
        node: usize,
        root: usize,
    )
        requires
            graph.len() == old_s.len(),
            (node as int) < graph.len(),
            old_s[node as int] == VisitState::Visiting,
            new_s =~= old_s.update(node as int, VisitState::Visited),
            visited_closed(graph, old_s, root),
            node_edges_visited(graph[node as int], old_s, root),
        ensures
            visited_closed(graph, new_s, root),
    {
        assert forall|u: int|
            0 <= u < graph.len() && new_s[u] == VisitState::Visited
            implies node_edges_visited(graph[u], new_s, root)
        by {
            if u == node as int {
                assert forall|j: int| 0 <= j < graph[u].mixins@.len()
                    implies edge_visited(graph[u].mixins@[j], new_s, root)
                by {
                    assert(edge_visited(graph[u].mixins@[j], old_s, root));
                };
            } else {
                assert(old_s[u] == VisitState::Visited);
                assert(node_edges_visited(graph[u], old_s, root));
                assert forall|j: int| 0 <= j < graph[u].mixins@.len()
                    implies edge_visited(graph[u].mixins@[j], new_s, root)
                by {
                    assert(edge_visited(graph[u].mixins@[j], old_s, root));
                };
            }
        };
    }

    proof fn lemma_order_inv_push(
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
        old_order: Seq<usize>,
        new_order: Seq<usize>,
        root: usize,
        node: usize,
    )
        requires
            old_s.len() == new_s.len(),
            (node as int) < old_s.len(),
            node != root,
            old_s[node as int] == VisitState::Unvisited,
            new_s =~= old_s.update(node as int, VisitState::Visiting),
            new_order =~= old_order.push(node),
            order_inv(old_s, old_order, root),
        ensures
            order_inv(new_s, new_order, root),
    {
        assert forall|i: int, j: int| 0 <= i < j < new_order.len() implies new_order[i] != new_order[j] by {
            if j < old_order.len() {
                assert(new_order[i] == old_order[i]);
                assert(new_order[j] == old_order[j]);
            } else {
                assert(j == old_order.len());
                assert(new_order[j] == node);
                assert(old_s[old_order[i] as int] != VisitState::Unvisited);
            }
        };
        assert forall|i: int|
            0 <= i < new_order.len()
            implies (new_order[i] as int) < new_s.len()
                && new_order[i] != root
                && new_s[new_order[i] as int] != VisitState::Unvisited
        by {
            if i < old_order.len() {
                assert(new_order[i] == old_order[i]);
                assert(old_s[old_order[i] as int] != VisitState::Unvisited);
            } else {
                assert(new_order[i] == node);
                assert(new_s[node as int] == VisitState::Visiting);
            }
        };
        assert forall|x: int|
            0 <= x < new_s.len() && x != root as int && new_s[x] != VisitState::Unvisited
            implies exists|i: int| 0 <= i < new_order.len() && new_order[i] == x
        by {
            if x == node as int {
                assert(new_order[old_order.len() as int] == node);
            } else {
                assert(old_s[x] == new_s[x]);
                let i = choose|i: int| 0 <= i < old_order.len() && old_order[i] == x;
                assert(new_order[i] == x);
            }
        };
    }

    proof fn lemma_order_inv_same_support(
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
        order: Seq<usize>,
        root: usize,
    )
        requires
            old_s.len() == new_s.len(),
            order_inv(old_s, order, root),
            forall|k: int|
                0 <= k < old_s.len() && k != root as int
                    ==> ((old_s[k] != VisitState::Unvisited) == (new_s[k] != VisitState::Unvisited)),
        ensures
            order_inv(new_s, order, root),
    {
        assert forall|x: int|
            0 <= x < new_s.len() && x != root as int && new_s[x] != VisitState::Unvisited
            implies exists|i: int| 0 <= i < order.len() && order[i] == x
        by {
            assert(old_s[x] != VisitState::Unvisited);
        };
    }

    proof fn lemma_visited_edges_in_order(
        cp: ClassParents,
        state: Seq<VisitState>,
        order: Seq<usize>,
        root: usize,
    )
        requires
            node_edges_visited(cp, state, root),
            order_inv(state, order, root),
        ensures
            node_edges_in_order(cp, order),
    {
        assert forall|j: int| 0 <= j < cp.mixins@.len()
            implies edge_in_order(cp.mixins@[j], order)
        by {
            assert(edge_visited(cp.mixins@[j], state, root));
            match cp.mixins@[j] {
                ParentRef::Node(p) => {
                    assert(state[p as int] == VisitState::Visited);
                    assert(state[p as int] != VisitState::Unvisited);
                    assert(p != root);
                    let idx = choose|i: int| 0 <= i < order.len() && order[i] == p;
                    assert(order[idx] == p);
                }
                ParentRef::Missing(_) => {}
            }
        };
        match cp.is_a {
            Some(e) => {
                assert(edge_visited(e, state, root));
                match e {
                    ParentRef::Node(p) => {
                        assert(state[p as int] == VisitState::Visited);
                        assert(state[p as int] != VisitState::Unvisited);
                        assert(p != root);
                        let idx = choose|i: int| 0 <= i < order.len() && order[i] == p;
                        assert(order[idx] == p);
                    }
                    ParentRef::Missing(_) => {}
                }
            }
            None => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Upstream model: `_class_derivation_ancestors`, transcribed from the Python.
//
// UPSTREAM: transformer/transformer.py::Transformer._class_derivation_ancestors
//
//     ancestors = {}
//     parents = cd.mixins + ([cd.is_a] if cd.is_a else [])
//     for parent in parents:
//         parent_cd = self._find_class_derivation_by_name(parent)   # KeyError if absent
//         ancestors[parent] = parent_cd
//         ancestors.update(self._class_derivation_ancestors(parent_cd))
//     return ancestors
//
// Modelling choices, each a statement about the caller rather than this kernel:
// - A class derivation is its index; a `Node(p)` edge is the first derivation
//   with that name (`_find_class_derivation_by_name` returns the first match) and
//   a `Missing(id)` edge is a name with no derivation. The dictionary is keyed by
//   name, so two edges to the same index are the same key. For the graph that
//   `resolve_named_ancestors` builds, this choice is proved rather than assumed:
//   see the model by name below.
// - Only the keys of `ancestors` are modelled, as a sequence in insertion order;
//   each value is `graph[key]`, so the keys determine the dictionary.
// - `depth` is Python's remaining recursion budget. Upstream has no visited set,
//   so a reachable cycle recurses until `RecursionError`; with a large enough
//   budget an acyclic walk always finishes.
// ---------------------------------------------------------------------------
crate::verus_only! {
    /// What one call of upstream `_class_derivation_ancestors` does.
    pub enum UpstreamResult {
        /// Returns a dictionary whose keys, in insertion order, are these.
        Returns(Seq<usize>),
        /// `_find_class_derivation_by_name` raises `KeyError` for this parent.
        KeyError(usize),
        /// The recursion budget ran out (Python's `RecursionError`).
        RecursionError,
    }

    /// `parents = cd.mixins + ([cd.is_a] if cd.is_a else [])`.
    pub open spec fn upstream_parents(mixins: Seq<ParentRef>, is_a: Option<ParentRef>) -> Seq<ParentRef> {
        match is_a {
            Some(e) => mixins.push(e),
            None => mixins,
        }
    }

    /// The `parents` list of every class derivation in the graph.
    pub open spec fn parent_graph(graph: Seq<ClassParents>) -> Seq<Seq<ParentRef>> {
        Seq::new(graph.len(), |i: int| upstream_parents(graph[i].mixins@, graph[i].is_a))
    }

    /// `k in d`, for a dictionary with keys `keys` in insertion order.
    pub open spec fn dict_has(keys: Seq<usize>, k: usize) -> bool
        decreases keys.len(),
    {
        if keys.len() == 0 {
            false
        } else {
            keys.last() == k || dict_has(keys.drop_last(), k)
        }
    }

    /// `d[k] = v`: a new key goes last; an existing key keeps its position.
    pub open spec fn dict_set(keys: Seq<usize>, k: usize) -> Seq<usize> {
        if dict_has(keys, k) {
            keys
        } else {
            keys.push(k)
        }
    }

    /// `d.update(other)`: `d[k] = other[k]` for each key of `other`, in its order.
    pub open spec fn dict_update(keys: Seq<usize>, other: Seq<usize>) -> Seq<usize>
        decreases other.len(),
    {
        if other.len() == 0 {
            keys
        } else {
            dict_set(dict_update(keys, other.drop_last()), other.last())
        }
    }

    /// `_class_derivation_ancestors(graph[cd])` with `depth` levels of recursion left.
    pub open spec fn upstream_ancestors(pg: Seq<Seq<ParentRef>>, cd: usize, depth: nat) -> UpstreamResult
        decreases depth, 0nat,
    {
        if depth == 0 {
            UpstreamResult::RecursionError
        } else {
            upstream_loop(pg, pg[cd as int], (depth - 1) as nat)
        }
    }

    /// The state after `for parent in parents` has run over `parents` (a left fold:
    /// earlier parents first, the first exception wins).
    pub open spec fn upstream_loop(pg: Seq<Seq<ParentRef>>, parents: Seq<ParentRef>, depth: nat) -> UpstreamResult
        decreases depth, parents.len(),
    {
        if parents.len() == 0 {
            UpstreamResult::Returns(Seq::empty())
        } else {
            match upstream_loop(pg, parents.drop_last(), depth) {
                UpstreamResult::Returns(ancestors) => match parents.last() {
                    ParentRef::Missing(id) => UpstreamResult::KeyError(id),
                    ParentRef::Node(p) => match upstream_ancestors(pg, p, depth) {
                        UpstreamResult::Returns(sub) =>
                            UpstreamResult::Returns(dict_update(dict_set(ancestors, p), sub)),
                        err => err,
                    },
                },
                err => err,
            }
        }
    }

    /// Upstream returns `ancestors` given a deep enough recursion limit.
    pub open spec fn upstream_returns(pg: Seq<Seq<ParentRef>>, cd: usize, ancestors: Seq<usize>) -> bool {
        exists|depth: nat| upstream_ancestors(pg, cd, depth) == UpstreamResult::Returns(ancestors)
    }

    pub open spec fn upstream_ok(pg: Seq<Seq<ParentRef>>, cd: usize) -> bool {
        exists|ancestors: Seq<usize>| upstream_returns(pg, cd, ancestors)
    }

    /// Upstream raises `KeyError` for the missing parent `id` given a deep enough recursion limit.
    pub open spec fn upstream_key_error(pg: Seq<Seq<ParentRef>>, cd: usize, id: usize) -> bool {
        exists|depth: nat| upstream_ancestors(pg, cd, depth) == UpstreamResult::KeyError(id)
    }

    /// Upstream raises `RecursionError` whatever the recursion limit.
    pub open spec fn upstream_diverges(pg: Seq<Seq<ParentRef>>, cd: usize) -> bool {
        forall|depth: nat| upstream_ancestors(pg, cd, depth) == UpstreamResult::RecursionError
    }

    pub open spec fn loop_returns(pg: Seq<Seq<ParentRef>>, parents: Seq<ParentRef>, ancestors: Seq<usize>) -> bool {
        exists|depth: nat| upstream_loop(pg, parents, depth) == UpstreamResult::Returns(ancestors)
    }

    // ---- Graph vocabulary --------------------------------------------------

    /// `v` is one of `u`'s `parents`.
    pub open spec fn parent_edge(pg: Seq<Seq<ParentRef>>, u: usize, v: usize) -> bool {
        exists|i: int| 0 <= i < pg[u as int].len() && pg[u as int][i] == ParentRef::Node(v)
    }

    /// The `j`-th link of `path` is a parent edge.
    pub open spec fn edge_at(pg: Seq<Seq<ParentRef>>, path: Seq<usize>, j: int) -> bool {
        parent_edge(pg, path[j], path[j + 1])
    }

    pub open spec fn edge_path(pg: Seq<Seq<ParentRef>>, path: Seq<usize>) -> bool {
        forall|j: int| 0 <= j < path.len() - 1 ==> #[trigger] edge_at(pg, path, j)
    }

    /// `b` is a proper ancestor of `a`: a path of one or more parent edges leads from `a` to `b`.
    pub open spec fn reaches(pg: Seq<Seq<ParentRef>>, a: usize, b: usize) -> bool {
        exists|path: Seq<usize>| path.len() >= 2 && path[0] == a && path.last() == b && #[trigger] edge_path(pg, path)
    }

    /// No ancestor of `root`, nor `root`, is its own ancestor.
    pub open spec fn acyclic_from(pg: Seq<Seq<ParentRef>>, root: usize) -> bool {
        forall|x: usize| (x == root || reaches(pg, root, x)) ==> !#[trigger] reaches(pg, x, x)
    }

    /// Upstream recursion steps from `u` into `v`: `v` is parent `i` of `u` and the
    /// parents before it returned normally.
    pub open spec fn descent_step(pg: Seq<Seq<ParentRef>>, u: usize, v: usize) -> bool {
        exists|i: int|
            0 <= i < pg[u as int].len() && pg[u as int][i] == ParentRef::Node(v)
                && (exists|a: Seq<usize>| loop_returns(pg, pg[u as int].take(i), a))
    }

    pub open spec fn step_at(pg: Seq<Seq<ParentRef>>, path: Seq<usize>, j: int) -> bool {
        descent_step(pg, path[j], path[j + 1])
    }

    pub open spec fn descent_path(pg: Seq<Seq<ParentRef>>, path: Seq<usize>) -> bool {
        path.len() >= 1 && forall|j: int| 0 <= j < path.len() - 1 ==> #[trigger] step_at(pg, path, j)
    }

    pub open spec fn descends_to(pg: Seq<Seq<ParentRef>>, a: usize, b: usize) -> bool {
        exists|path: Seq<usize>| #[trigger] descent_path(pg, path) && path[0] == a && path.last() == b
    }

    pub open spec fn on_descent_cycle(pg: Seq<Seq<ParentRef>>, c: usize) -> bool {
        exists|path: Seq<usize>| path.len() >= 2 && path[0] == c && path.last() == c && #[trigger] descent_path(pg, path)
    }

    // ---- DFS bookkeeping in upstream terms ---------------------------------

    /// Every finished node is one on which upstream returns.
    pub open spec fn visited_upstream_ok(graph: Seq<ClassParents>, state: Seq<VisitState>) -> bool {
        forall|v: int|
            0 <= v < state.len() && state[v] == VisitState::Visited
                ==> #[trigger] upstream_ok(parent_graph(graph), v as usize)
    }

    pub open spec fn edges_visited(ps: Seq<ParentRef>, state: Seq<VisitState>, root: usize) -> bool {
        forall|j: int| 0 <= j < ps.len() ==> edge_visited(ps[j], state, root)
    }

    pub open spec fn edges_into(ps: Seq<ParentRef>, order: Seq<usize>) -> bool {
        forall|j: int| 0 <= j < ps.len() ==> edge_in_order(ps[j], order)
    }

    // ---- Dictionary lemmas ---------------------------------------------------

    proof fn lemma_dict_has_contains(keys: Seq<usize>, k: usize)
        ensures
            dict_has(keys, k) <==> keys.contains(k),
        decreases keys.len(),
    {
        if keys.len() > 0 {
            lemma_dict_has_contains(keys.drop_last(), k);
            if keys.contains(k) && keys.last() != k {
                let i = choose|i: int| 0 <= i < keys.len() && keys[i] == k;
                assert(i < keys.len() - 1);
                assert(keys.drop_last()[i] == k);
            }
            if keys.drop_last().contains(k) {
                let i = choose|i: int| 0 <= i < keys.len() - 1 && keys.drop_last()[i] == k;
                assert(keys[i] == k);
            }
            if keys.last() == k {
                assert(keys[keys.len() - 1] == k);
            }
        }
    }

    proof fn lemma_dict_set_has(keys: Seq<usize>, k: usize, x: usize)
        ensures
            dict_has(dict_set(keys, k), x) <==> (dict_has(keys, x) || x == k),
    {
        if !dict_has(keys, k) {
            assert(keys.push(k).drop_last() =~= keys);
        }
    }

    proof fn lemma_dict_update_has(keys: Seq<usize>, other: Seq<usize>, x: usize)
        ensures
            dict_has(dict_update(keys, other), x) <==> (dict_has(keys, x) || dict_has(other, x)),
        decreases other.len(),
    {
        if other.len() > 0 {
            lemma_dict_update_has(keys, other.drop_last(), x);
            lemma_dict_set_has(dict_update(keys, other.drop_last()), other.last(), x);
        }
    }

    /// `o.update(y_with_b) == o.update(y); o[b] = ...` for `y_with_b = y; y[b] = ...`.
    proof fn lemma_update_set(o: Seq<usize>, y: Seq<usize>, b: usize)
        ensures
            dict_update(o, dict_set(y, b)) == dict_set(dict_update(o, y), b),
    {
        if dict_has(y, b) {
            lemma_dict_update_has(o, y, b);
        } else {
            assert(y.push(b).drop_last() =~= y);
        }
    }

    /// `dict.update` is associative.
    proof fn lemma_update_assoc(o: Seq<usize>, y: Seq<usize>, b: Seq<usize>)
        ensures
            dict_update(o, dict_update(y, b)) == dict_update(dict_update(o, y), b),
        decreases b.len(),
    {
        if b.len() > 0 {
            lemma_update_assoc(o, y, b.drop_last());
            lemma_update_set(o, dict_update(y, b.drop_last()), b.last());
        }
    }

    /// Updating with keys that are all present changes nothing.
    proof fn lemma_update_absorbed(o: Seq<usize>, b: Seq<usize>)
        requires
            forall|x: usize| dict_has(b, x) ==> dict_has(o, x),
        ensures
            dict_update(o, b) == o,
        decreases b.len(),
    {
        if b.len() > 0 {
            assert forall|x: usize| dict_has(b.drop_last(), x) implies dict_has(o, x) by {
                assert(dict_has(b, x));
            };
            lemma_update_absorbed(o, b.drop_last());
            assert(dict_has(b, b.last()));
        }
    }

    proof fn lemma_dict_set_nodup(keys: Seq<usize>, k: usize)
        requires
            no_duplicates(keys),
        ensures
            no_duplicates(dict_set(keys, k)),
    {
        lemma_dict_has_contains(keys, k);
        if !dict_has(keys, k) {
            let s = keys.push(k);
            assert forall|i: int, j: int| 0 <= i < j < s.len() implies s[i] != s[j] by {
                if j == keys.len() {
                    assert(s[i] == keys[i]);
                    assert(keys.contains(keys[i]));
                } else {
                    assert(s[i] == keys[i] && s[j] == keys[j]);
                }
            };
        }
    }

    proof fn lemma_dict_update_nodup(keys: Seq<usize>, other: Seq<usize>)
        requires
            no_duplicates(keys),
        ensures
            no_duplicates(dict_update(keys, other)),
        decreases other.len(),
    {
        if other.len() > 0 {
            lemma_dict_update_nodup(keys, other.drop_last());
            lemma_dict_set_nodup(dict_update(keys, other.drop_last()), other.last());
        }
    }

    /// `{}.update(d)` copies a duplicate-free key sequence unchanged.
    proof fn lemma_update_empty(k: Seq<usize>)
        requires
            no_duplicates(k),
        ensures
            dict_update(Seq::empty(), k) == k,
        decreases k.len(),
    {
        if k.len() > 0 {
            let init = k.drop_last();
            assert(no_duplicates(init));
            lemma_update_empty(init);
            lemma_dict_has_contains(init, k.last());
            if init.contains(k.last()) {
                let i = choose|i: int| 0 <= i < init.len() && init[i] == k.last();
                assert(k[i] == k[k.len() - 1]);
            }
            assert(init.push(k.last()) =~= k);
        }
    }

    // ---- Upstream model lemmas ------------------------------------------------

    /// A result that is not `RecursionError` is the same at every larger budget.
    proof fn lemma_upstream_mono(pg: Seq<Seq<ParentRef>>, cd: usize, d1: nat, d2: nat)
        requires
            d1 <= d2,
            upstream_ancestors(pg, cd, d1) != UpstreamResult::RecursionError,
        ensures
            upstream_ancestors(pg, cd, d2) == upstream_ancestors(pg, cd, d1),
        decreases d1, 0nat,
    {
        lemma_loop_mono(pg, pg[cd as int], (d1 - 1) as nat, (d2 - 1) as nat);
    }

    proof fn lemma_loop_mono(pg: Seq<Seq<ParentRef>>, ps: Seq<ParentRef>, d1: nat, d2: nat)
        requires
            d1 <= d2,
            upstream_loop(pg, ps, d1) != UpstreamResult::RecursionError,
        ensures
            upstream_loop(pg, ps, d2) == upstream_loop(pg, ps, d1),
        decreases d1, ps.len(),
    {
        if ps.len() > 0 {
            lemma_loop_mono(pg, ps.drop_last(), d1, d2);
            if let UpstreamResult::Returns(_) = upstream_loop(pg, ps.drop_last(), d1) {
                if let ParentRef::Node(p) = ps.last() {
                    lemma_upstream_mono(pg, p, d1, d2);
                }
            }
        }
    }

    /// Upstream's three outcomes exclude one another, and each is unique.
    pub proof fn lemma_upstream_outcome_unique(pg: Seq<Seq<ParentRef>>, cd: usize, d1: nat, d2: nat)
        requires
            upstream_ancestors(pg, cd, d1) != UpstreamResult::RecursionError,
            upstream_ancestors(pg, cd, d2) != UpstreamResult::RecursionError,
        ensures
            upstream_ancestors(pg, cd, d1) == upstream_ancestors(pg, cd, d2),
    {
        if d1 <= d2 {
            lemma_upstream_mono(pg, cd, d1, d2);
        } else {
            lemma_upstream_mono(pg, cd, d2, d1);
        }
    }

    pub proof fn lemma_upstream_returns_unique(pg: Seq<Seq<ParentRef>>, cd: usize, a: Seq<usize>, b: Seq<usize>)
        requires
            upstream_returns(pg, cd, a),
            upstream_returns(pg, cd, b),
        ensures
            a == b,
            !upstream_diverges(pg, cd),
            forall|id: usize| !upstream_key_error(pg, cd, id),
    {
        let d1 = choose|d: nat| upstream_ancestors(pg, cd, d) == UpstreamResult::Returns(a);
        let d2 = choose|d: nat| upstream_ancestors(pg, cd, d) == UpstreamResult::Returns(b);
        lemma_upstream_outcome_unique(pg, cd, d1, d2);
        assert forall|id: usize| !upstream_key_error(pg, cd, id) by {
            if upstream_key_error(pg, cd, id) {
                let d3 = choose|d: nat| upstream_ancestors(pg, cd, d) == UpstreamResult::KeyError(id);
                lemma_upstream_outcome_unique(pg, cd, d1, d3);
            }
        };
    }

    proof fn lemma_upstream_nodup(pg: Seq<Seq<ParentRef>>, cd: usize, d: nat)
        ensures
            match upstream_ancestors(pg, cd, d) {
                UpstreamResult::Returns(a) => no_duplicates(a),
                _ => true,
            },
        decreases d, 0nat,
    {
        if d > 0 {
            lemma_loop_nodup(pg, pg[cd as int], (d - 1) as nat);
        }
    }

    proof fn lemma_loop_nodup(pg: Seq<Seq<ParentRef>>, ps: Seq<ParentRef>, d: nat)
        ensures
            match upstream_loop(pg, ps, d) {
                UpstreamResult::Returns(a) => no_duplicates(a),
                _ => true,
            },
        decreases d, ps.len(),
    {
        if ps.len() > 0 {
            lemma_loop_nodup(pg, ps.drop_last(), d);
            if let UpstreamResult::Returns(acc) = upstream_loop(pg, ps.drop_last(), d) {
                if let ParentRef::Node(p) = ps.last() {
                    lemma_upstream_nodup(pg, p, d);
                    lemma_dict_set_nodup(acc, p);
                    if let UpstreamResult::Returns(sub) = upstream_ancestors(pg, p, d) {
                        lemma_dict_update_nodup(dict_set(acc, p), sub);
                    }
                }
            }
        }
    }

    /// Once the loop prefix `ps[..k]` stops with an exception, the whole loop does.
    proof fn lemma_loop_prefix_err(pg: Seq<Seq<ParentRef>>, ps: Seq<ParentRef>, k: int, d: nat)
        requires
            0 <= k <= ps.len(),
            !(upstream_loop(pg, ps.take(k), d) is Returns),
        ensures
            upstream_loop(pg, ps, d) == upstream_loop(pg, ps.take(k), d),
        decreases ps.len() - k,
    {
        if k < ps.len() {
            assert(ps.drop_last().take(k) =~= ps.take(k));
            lemma_loop_prefix_err(pg, ps.drop_last(), k, d);
        } else {
            assert(ps.take(k) =~= ps);
        }
    }

    /// Every key upstream returns is a proper ancestor (minimality).
    proof fn lemma_upstream_reaches(pg: Seq<Seq<ParentRef>>, cd: usize, d: nat)
        ensures
            match upstream_ancestors(pg, cd, d) {
                UpstreamResult::Returns(a) => forall|x: usize| dict_has(a, x) ==> reaches(pg, cd, x),
                _ => true,
            },
        decreases d, 0nat,
    {
        if d > 0 {
            let ps = pg[cd as int];
            assert(ps.take(ps.len() as int) =~= ps);
            lemma_loop_reaches(pg, cd, ps.len() as int, (d - 1) as nat);
        }
    }

    proof fn lemma_loop_reaches(pg: Seq<Seq<ParentRef>>, u: usize, k: int, d: nat)
        requires
            0 <= k <= pg[u as int].len(),
        ensures
            match upstream_loop(pg, pg[u as int].take(k), d) {
                UpstreamResult::Returns(a) => forall|x: usize| dict_has(a, x) ==> reaches(pg, u, x),
                _ => true,
            },
        decreases d, k,
    {
        if k > 0 {
            let ps = pg[u as int].take(k);
            assert(ps.drop_last() =~= pg[u as int].take(k - 1));
            lemma_loop_reaches(pg, u, k - 1, d);
            if let UpstreamResult::Returns(acc) = upstream_loop(pg, ps.drop_last(), d) {
                if let ParentRef::Node(p) = ps.last() {
                    lemma_upstream_reaches(pg, p, d);
                    if let UpstreamResult::Returns(sub) = upstream_ancestors(pg, p, d) {
                        assert(pg[u as int][k - 1] == ParentRef::Node(p));
                        assert(parent_edge(pg, u, p));
                        assert forall|x: usize| dict_has(dict_update(dict_set(acc, p), sub), x)
                            implies reaches(pg, u, x)
                        by {
                            lemma_dict_update_has(dict_set(acc, p), sub, x);
                            lemma_dict_set_has(acc, p, x);
                            if x == p {
                                lemma_edge_reaches(pg, u, p);
                            } else if dict_has(sub, x) {
                                lemma_reaches_prepend(pg, u, p, x);
                            }
                        };
                    }
                }
            }
        }
    }

    proof fn lemma_edge_reaches(pg: Seq<Seq<ParentRef>>, u: usize, v: usize)
        requires
            parent_edge(pg, u, v),
        ensures
            reaches(pg, u, v),
    {
        let path = seq![u, v];
        assert(path[0] == u && path[1] == v);
        assert(edge_at(pg, path, 0));
        assert(edge_path(pg, path));
    }

    proof fn lemma_reaches_prepend(pg: Seq<Seq<ParentRef>>, u: usize, v: usize, x: usize)
        requires
            parent_edge(pg, u, v),
            reaches(pg, v, x),
        ensures
            reaches(pg, u, x),
    {
        let q = choose|q: Seq<usize>| q.len() >= 2 && q[0] == v && q.last() == x && edge_path(pg, q);
        let path = seq![u] + q;
        assert forall|j: int| 0 <= j < path.len() - 1 implies #[trigger] edge_at(pg, path, j) by {
            if j == 0 {
                assert(path[0] == u && path[1] == v);
            } else {
                assert(path[j] == q[j - 1] && path[j + 1] == q[j]);
                assert(edge_at(pg, q, j - 1));
            }
        };
        assert(path.last() == x);
        assert(edge_path(pg, path));
    }

    pub open spec fn parent_returns(pg: Seq<Seq<ParentRef>>, e: ParentRef, d: nat) -> bool {
        match e {
            ParentRef::Node(p) => upstream_ancestors(pg, p, d) is Returns,
            ParentRef::Missing(_) => false,
        }
    }

    /// Upstream returns only if it returns on every parent with one level less.
    proof fn lemma_loop_returns_parents(pg: Seq<Seq<ParentRef>>, ps: Seq<ParentRef>, d: nat)
        ensures
            upstream_loop(pg, ps, d) is Returns
                ==> forall|j: int| 0 <= j < ps.len() ==> #[trigger] parent_returns(pg, ps[j], d),
        decreases ps.len(),
    {
        if ps.len() > 0 {
            lemma_loop_returns_parents(pg, ps.drop_last(), d);
            if upstream_loop(pg, ps, d) is Returns {
                assert forall|j: int| 0 <= j < ps.len() implies #[trigger] parent_returns(pg, ps[j], d) by {
                    if j < ps.len() - 1 {
                        assert(ps[j] == ps.drop_last()[j]);
                    }
                };
            }
        }
    }

    proof fn lemma_edge_returns(pg: Seq<Seq<ParentRef>>, u: usize, v: usize, d: nat)
        requires
            upstream_ancestors(pg, u, d) is Returns,
            parent_edge(pg, u, v),
        ensures
            d >= 2,
            upstream_ancestors(pg, v, (d - 1) as nat) is Returns,
    {
        let i = choose|i: int| 0 <= i < pg[u as int].len() && pg[u as int][i] == ParentRef::Node(v);
        lemma_loop_returns_parents(pg, pg[u as int], (d - 1) as nat);
        assert(parent_returns(pg, pg[u as int][i], (d - 1) as nat));
    }

    proof fn lemma_path_returns(pg: Seq<Seq<ParentRef>>, path: Seq<usize>, d: nat)
        requires
            path.len() >= 1,
            edge_path(pg, path),
            upstream_ancestors(pg, path[0], d) is Returns,
        ensures
            path.len() - 1 < d,
            upstream_ancestors(pg, path.last(), (d - (path.len() - 1)) as nat) is Returns,
        decreases path.len(),
    {
        if path.len() > 1 {
            let q = path.drop_last();
            assert forall|j: int| 0 <= j < q.len() - 1 implies #[trigger] edge_at(pg, q, j) by {
                assert(edge_at(pg, path, j));
            };
            lemma_path_returns(pg, q, d);
            let dq = (d - (q.len() - 1)) as nat;
            assert(edge_at(pg, path, path.len() - 2));
            lemma_edge_returns(pg, q.last(), path.last(), dq);
        }
    }

    /// A class on which upstream returns is not its own ancestor.
    proof fn lemma_returns_not_cyclic(pg: Seq<Seq<ParentRef>>, x: usize, d: nat)
        requires
            upstream_ancestors(pg, x, d) is Returns,
        ensures
            !reaches(pg, x, x),
        decreases d,
    {
        if reaches(pg, x, x) {
            let q = choose|q: Seq<usize>| q.len() >= 2 && q[0] == x && q.last() == x && edge_path(pg, q);
            lemma_path_returns(pg, q, d);
            lemma_returns_not_cyclic(pg, x, (d - (q.len() - 1)) as nat);
        }
    }

    proof fn lemma_returns_acyclic(pg: Seq<Seq<ParentRef>>, root: usize, a: Seq<usize>)
        requires
            upstream_returns(pg, root, a),
        ensures
            acyclic_from(pg, root),
    {
        let d = choose|d: nat| upstream_ancestors(pg, root, d) == UpstreamResult::Returns(a);
        assert forall|x: usize| (x == root || reaches(pg, root, x)) implies !#[trigger] reaches(pg, x, x) by {
            if x == root {
                lemma_returns_not_cyclic(pg, root, d);
            } else {
                let q = choose|q: Seq<usize>| q.len() >= 2 && q[0] == root && q.last() == x && edge_path(pg, q);
                lemma_path_returns(pg, q, d);
                lemma_returns_not_cyclic(pg, x, (d - (q.len() - 1)) as nat);
            }
        };
    }

    // ---- Divergence on a cycle ---------------------------------------------

    proof fn lemma_step_diverges_at(pg: Seq<Seq<ParentRef>>, u: usize, v: usize, d: nat)
        requires
            descent_step(pg, u, v),
            d > 0,
            upstream_ancestors(pg, v, (d - 1) as nat) == UpstreamResult::RecursionError,
        ensures
            upstream_ancestors(pg, u, d) == UpstreamResult::RecursionError,
    {
        let ps = pg[u as int];
        let i = choose|i: int|
            0 <= i < ps.len() && ps[i] == ParentRef::Node(v)
                && (exists|a: Seq<usize>| loop_returns(pg, ps.take(i), a));
        let a = choose|a: Seq<usize>| loop_returns(pg, ps.take(i), a);
        let f0 = choose|f: nat| upstream_loop(pg, ps.take(i), f) == UpstreamResult::Returns(a);
        let dd = (d - 1) as nat;
        if upstream_loop(pg, ps.take(i), dd) != UpstreamResult::RecursionError {
            if dd <= f0 {
                lemma_loop_mono(pg, ps.take(i), dd, f0);
            } else {
                lemma_loop_mono(pg, ps.take(i), f0, dd);
            }
        }
        assert(ps.take(i + 1).drop_last() =~= ps.take(i));
        assert(ps.take(i + 1).last() == ParentRef::Node(v));
        assert(upstream_loop(pg, ps.take(i + 1), dd) == UpstreamResult::RecursionError);
        lemma_loop_prefix_err(pg, ps, i + 1, dd);
    }

    proof fn lemma_cycle_diverges_at(pg: Seq<Seq<ParentRef>>, path: Seq<usize>, d: nat)
        requires
            path.len() >= 2,
            path[0] == path.last(),
            descent_path(pg, path),
        ensures
            forall|j: int| 0 <= j < path.len()
                ==> upstream_ancestors(pg, #[trigger] path[j], d) == UpstreamResult::RecursionError,
        decreases d,
    {
        if d > 0 {
            lemma_cycle_diverges_at(pg, path, (d - 1) as nat);
            assert forall|j: int| 0 <= j < path.len()
                implies upstream_ancestors(pg, #[trigger] path[j], d) == UpstreamResult::RecursionError
            by {
                if j < path.len() - 1 {
                    assert(step_at(pg, path, j));
                    lemma_step_diverges_at(pg, path[j], path[j + 1], d);
                } else {
                    assert(path[j] == path[0]);
                    assert(step_at(pg, path, 0));
                    lemma_step_diverges_at(pg, path[0], path[1], d);
                }
            };
        }
    }

    /// Upstream recursion never leaves a cycle it has entered.
    proof fn lemma_cycle_diverges(pg: Seq<Seq<ParentRef>>, c: usize)
        requires
            on_descent_cycle(pg, c),
        ensures
            upstream_diverges(pg, c),
    {
        let path = choose|path: Seq<usize>| path.len() >= 2 && path[0] == c && path.last() == c && descent_path(pg, path);
        assert forall|d: nat| upstream_ancestors(pg, c, d) == UpstreamResult::RecursionError by {
            lemma_cycle_diverges_at(pg, path, d);
            assert(path[0] == c);
        };
    }

    proof fn lemma_descent_diverges(pg: Seq<Seq<ParentRef>>, path: Seq<usize>)
        requires
            descent_path(pg, path),
            upstream_diverges(pg, path.last()),
        ensures
            upstream_diverges(pg, path[0]),
        decreases path.len(),
    {
        if path.len() > 1 {
            let q = path.subrange(1, path.len() as int);
            assert forall|j: int| 0 <= j < q.len() - 1 implies #[trigger] step_at(pg, q, j) by {
                assert(step_at(pg, path, j + 1));
                assert(q[j] == path[j + 1] && q[j + 1] == path[j + 2]);
            };
            assert(q.last() == path.last());
            lemma_descent_diverges(pg, q);
            assert(step_at(pg, path, 0));
            assert forall|d: nat| upstream_ancestors(pg, path[0], d) == UpstreamResult::RecursionError by {
                if d > 0 {
                    assert(upstream_ancestors(pg, q[0], (d - 1) as nat) == UpstreamResult::RecursionError);
                    lemma_step_diverges_at(pg, path[0], path[1], d);
                }
            };
        }
    }

    proof fn lemma_descent_edge_path(pg: Seq<Seq<ParentRef>>, path: Seq<usize>)
        requires
            descent_path(pg, path),
        ensures
            edge_path(pg, path),
    {
        assert forall|j: int| 0 <= j < path.len() - 1 implies #[trigger] edge_at(pg, path, j) by {
            assert(step_at(pg, path, j));
        };
    }

    /// A cycle the DFS reports is real: reachable from the root, on a cycle, and
    /// upstream recurses into it forever.
    proof fn lemma_reported_cycle(pg: Seq<Seq<ParentRef>>, root: usize, c: usize)
        requires
            descends_to(pg, root, c),
            on_descent_cycle(pg, c),
        ensures
            reaches(pg, root, c),
            reaches(pg, c, c),
            upstream_diverges(pg, root),
    {
        let cyc = choose|path: Seq<usize>| path.len() >= 2 && path[0] == c && path.last() == c && descent_path(pg, path);
        lemma_descent_edge_path(pg, cyc);
        assert(reaches(pg, c, c));
        let p = choose|path: Seq<usize>| descent_path(pg, path) && path[0] == root && path.last() == c;
        lemma_descent_edge_path(pg, p);
        if p.len() >= 2 {
            assert(reaches(pg, root, c));
        }
        lemma_cycle_diverges(pg, c);
        lemma_descent_diverges(pg, p);
    }

    // ---- Lemmas used by the DFS ------------------------------------------------

    proof fn lemma_parent_graph_node(graph: Seq<ClassParents>, node: usize)
        requires
            (node as int) < graph.len(),
        ensures
            parent_graph(graph).len() == graph.len(),
            parent_graph(graph)[node as int] == upstream_parents(graph[node as int].mixins@, graph[node as int].is_a),
            forall|j: int| 0 <= j < graph[node as int].mixins@.len()
                ==> parent_graph(graph)[node as int][j] == graph[node as int].mixins@[j],
            graph[node as int].is_a is None ==> parent_graph(graph)[node as int] == graph[node as int].mixins@,
            match graph[node as int].is_a {
                Some(e) => parent_graph(graph)[node as int].len() == graph[node as int].mixins@.len() + 1
                    && parent_graph(graph)[node as int][graph[node as int].mixins@.len() as int] == e,
                None => true,
            },
    {
    }

    proof fn lemma_parents_visited(cp: ClassParents, state: Seq<VisitState>, root: usize)
        requires
            node_edges_visited(cp, state, root),
        ensures
            edges_visited(upstream_parents(cp.mixins@, cp.is_a), state, root),
    {
        let ps = upstream_parents(cp.mixins@, cp.is_a);
        assert forall|j: int| 0 <= j < ps.len() implies edge_visited(ps[j], state, root) by {
            if j < cp.mixins@.len() {
                assert(ps[j] == cp.mixins@[j]);
            }
        };
    }

    proof fn lemma_parents_in_order(cp: ClassParents, order: Seq<usize>)
        requires
            node_edges_in_order(cp, order),
        ensures
            edges_into(upstream_parents(cp.mixins@, cp.is_a), order),
    {
        let ps = upstream_parents(cp.mixins@, cp.is_a);
        assert forall|j: int| 0 <= j < ps.len() implies edge_in_order(ps[j], order) by {
            if j < cp.mixins@.len() {
                assert(ps[j] == cp.mixins@[j]);
            }
        };
    }

    /// Every key upstream returns for a finished node is finished and is not the root.
    proof fn lemma_upstream_closed(
        graph: Seq<ClassParents>,
        state: Seq<VisitState>,
        root: usize,
        cd: usize,
        d: nat,
    )
        requires
            graph.len() == state.len(),
            (cd as int) < graph.len(),
            state[cd as int] == VisitState::Visited,
            visited_closed(graph, state, root),
        ensures
            match upstream_ancestors(parent_graph(graph), cd, d) {
                UpstreamResult::Returns(a) => forall|x: usize| dict_has(a, x)
                    ==> ((x as int) < state.len() && x != root && state[x as int] == VisitState::Visited),
                _ => true,
            },
        decreases d, 0nat,
    {
        if d > 0 {
            lemma_parent_graph_node(graph, cd);
            lemma_parents_visited(graph[cd as int], state, root);
            lemma_loop_closed(graph, state, root, parent_graph(graph)[cd as int], (d - 1) as nat);
        }
    }

    proof fn lemma_loop_closed(
        graph: Seq<ClassParents>,
        state: Seq<VisitState>,
        root: usize,
        ps: Seq<ParentRef>,
        d: nat,
    )
        requires
            graph.len() == state.len(),
            visited_closed(graph, state, root),
            edges_visited(ps, state, root),
        ensures
            match upstream_loop(parent_graph(graph), ps, d) {
                UpstreamResult::Returns(a) => forall|x: usize| dict_has(a, x)
                    ==> ((x as int) < state.len() && x != root && state[x as int] == VisitState::Visited),
                _ => true,
            },
        decreases d, ps.len(),
    {
        let pg = parent_graph(graph);
        if ps.len() > 0 {
            assert forall|j: int| 0 <= j < ps.drop_last().len() implies edge_visited(ps.drop_last()[j], state, root) by {
                assert(ps.drop_last()[j] == ps[j]);
            };
            lemma_loop_closed(graph, state, root, ps.drop_last(), d);
            if let UpstreamResult::Returns(acc) = upstream_loop(pg, ps.drop_last(), d) {
                if let ParentRef::Node(p) = ps.last() {
                    assert(edge_visited(ps[ps.len() - 1], state, root));
                    lemma_upstream_closed(graph, state, root, p, d);
                    if let UpstreamResult::Returns(sub) = upstream_ancestors(pg, p, d) {
                        assert forall|x: usize| dict_has(dict_update(dict_set(acc, p), sub), x)
                            implies ((x as int) < state.len() && x != root && state[x as int] == VisitState::Visited)
                        by {
                            lemma_dict_update_has(dict_set(acc, p), sub, x);
                            lemma_dict_set_has(acc, p, x);
                        };
                    }
                }
            }
        }
    }

    proof fn lemma_loop_start(pg: Seq<Seq<ParentRef>>, node: usize)
        ensures
            loop_returns(pg, pg[node as int].take(0), Seq::empty()),
    {
        assert(pg[node as int].take(0) =~= Seq::<ParentRef>::empty());
        assert(upstream_loop(pg, pg[node as int].take(0), 0) == UpstreamResult::Returns(Seq::<usize>::empty()));
    }

    proof fn lemma_loop_finish(pg: Seq<Seq<ParentRef>>, node: usize, a: Seq<usize>)
        requires
            loop_returns(pg, pg[node as int].take(pg[node as int].len() as int), a),
        ensures
            upstream_returns(pg, node, a),
    {
        let ps = pg[node as int];
        assert(ps.take(ps.len() as int) =~= ps);
        let f = choose|f: nat| upstream_loop(pg, ps.take(ps.len() as int), f) == UpstreamResult::Returns(a);
        assert(upstream_ancestors(pg, node, f + 1) == UpstreamResult::Returns(a));
    }

    proof fn lemma_loop_extend(pg: Seq<Seq<ParentRef>>, node: usize, i: int, a: Seq<usize>, p: usize, k: Seq<usize>)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            loop_returns(pg, pg[node as int].take(i), a),
            upstream_returns(pg, p, k),
        ensures
            loop_returns(pg, pg[node as int].take(i + 1), dict_update(dict_set(a, p), k)),
    {
        let ps = pg[node as int];
        let f1 = choose|f: nat| upstream_loop(pg, ps.take(i), f) == UpstreamResult::Returns(a);
        let f2 = choose|f: nat| upstream_ancestors(pg, p, f) == UpstreamResult::Returns(k);
        let f: nat = if f1 >= f2 { f1 } else { f2 };
        lemma_loop_mono(pg, ps.take(i), f1, f);
        lemma_upstream_mono(pg, p, f2, f);
        assert(ps.take(i + 1).drop_last() =~= ps.take(i));
        assert(ps.take(i + 1).last() == ParentRef::Node(p));
        assert(upstream_loop(pg, ps.take(i + 1), f) == UpstreamResult::Returns(dict_update(dict_set(a, p), k)));
    }

    /// The DFS descends into an unvisited parent: the order it appends is what
    /// `ancestors[parent] = ...; ancestors.update(...)` appends.
    proof fn lemma_advance_unvisited(
        pg: Seq<Seq<ParentRef>>,
        node: usize,
        i: int,
        entry: Seq<usize>,
        before: Seq<usize>,
        p: usize,
        after: Seq<usize>,
    )
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a) && before == dict_update(entry, a),
            !before.contains(p),
            exists|k: Seq<usize>| upstream_returns(pg, p, k) && after == dict_update(before.push(p), k),
        ensures
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i + 1), a) && after == dict_update(entry, a),
    {
        let a = choose|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a) && before == dict_update(entry, a);
        let k = choose|k: Seq<usize>| upstream_returns(pg, p, k) && after == dict_update(before.push(p), k);
        lemma_loop_extend(pg, node, i, a, p, k);
        lemma_dict_has_contains(before, p);
        lemma_update_set(entry, a, p);
        lemma_update_assoc(entry, dict_set(a, p), k);
        assert(loop_returns(pg, pg[node as int].take(i + 1), dict_update(dict_set(a, p), k)));
    }

    /// The DFS skips a finished parent: upstream re-inserts keys that are all present.
    proof fn lemma_advance_visited(
        graph: Seq<ClassParents>,
        state: Seq<VisitState>,
        order: Seq<usize>,
        root: usize,
        node: usize,
        i: int,
        entry: Seq<usize>,
        p: usize,
    )
        requires
            graph.len() == state.len(),
            (node as int) < graph.len(),
            0 <= i < parent_graph(graph)[node as int].len(),
            parent_graph(graph)[node as int][i] == ParentRef::Node(p),
            (p as int) < graph.len(),
            state[p as int] == VisitState::Visited,
            state[root as int] == VisitState::Visiting,
            visited_upstream_ok(graph, state),
            visited_closed(graph, state, root),
            order_inv(state, order, root),
            exists|a: Seq<usize>|
                loop_returns(parent_graph(graph), parent_graph(graph)[node as int].take(i), a)
                    && order == dict_update(entry, a),
        ensures
            exists|a: Seq<usize>|
                loop_returns(parent_graph(graph), parent_graph(graph)[node as int].take(i + 1), a)
                    && order == dict_update(entry, a),
    {
        let pg = parent_graph(graph);
        let a = choose|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a) && order == dict_update(entry, a);
        assert(upstream_ok(pg, p as int as usize));
        let k = choose|k: Seq<usize>| upstream_returns(pg, p, k);
        let f = choose|f: nat| upstream_ancestors(pg, p, f) == UpstreamResult::Returns(k);
        lemma_upstream_closed(graph, state, root, p, f);
        assert forall|x: usize| dict_has(k, x) implies dict_has(order, x) by {
            lemma_dict_has_contains(order, x);
            assert(state[x as int] != VisitState::Unvisited);
        };
        lemma_dict_has_contains(order, p);
        assert(state[p as int] != VisitState::Unvisited);
        lemma_update_set(entry, a, p);
        lemma_update_assoc(entry, dict_set(a, p), k);
        lemma_update_absorbed(order, k);
        lemma_loop_extend(pg, node, i, a, p, k);
        assert(loop_returns(pg, pg[node as int].take(i + 1), dict_update(dict_set(a, p), k)));
    }

    /// Parent `i` of `node` is missing and the parents before it returned: upstream raises `KeyError`.
    proof fn lemma_key_error_direct(pg: Seq<Seq<ParentRef>>, node: usize, i: int, id: usize)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Missing(id),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a),
        ensures
            upstream_key_error(pg, node, id),
    {
        let ps = pg[node as int];
        let a = choose|a: Seq<usize>| loop_returns(pg, ps.take(i), a);
        let f = choose|f: nat| upstream_loop(pg, ps.take(i), f) == UpstreamResult::Returns(a);
        assert(ps.take(i + 1).drop_last() =~= ps.take(i));
        assert(ps.take(i + 1).last() == ParentRef::Missing(id));
        assert(upstream_loop(pg, ps.take(i + 1), f) == UpstreamResult::KeyError(id));
        lemma_loop_prefix_err(pg, ps, i + 1, f);
        assert(upstream_ancestors(pg, node, f + 1) == UpstreamResult::KeyError(id));
    }

    /// Upstream raises the `KeyError` of the first parent whose recursion raises it.
    proof fn lemma_key_error_child(pg: Seq<Seq<ParentRef>>, node: usize, i: int, p: usize, id: usize)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a),
            upstream_key_error(pg, p, id),
        ensures
            upstream_key_error(pg, node, id),
    {
        let ps = pg[node as int];
        let a = choose|a: Seq<usize>| loop_returns(pg, ps.take(i), a);
        let f1 = choose|f: nat| upstream_loop(pg, ps.take(i), f) == UpstreamResult::Returns(a);
        let f2 = choose|f: nat| upstream_ancestors(pg, p, f) == UpstreamResult::KeyError(id);
        let f: nat = if f1 >= f2 { f1 } else { f2 };
        lemma_loop_mono(pg, ps.take(i), f1, f);
        lemma_upstream_mono(pg, p, f2, f);
        assert(ps.take(i + 1).drop_last() =~= ps.take(i));
        assert(ps.take(i + 1).last() == ParentRef::Node(p));
        assert(upstream_loop(pg, ps.take(i + 1), f) == UpstreamResult::KeyError(id));
        lemma_loop_prefix_err(pg, ps, i + 1, f);
        assert(upstream_ancestors(pg, node, f + 1) == UpstreamResult::KeyError(id));
    }

    proof fn lemma_step_at(pg: Seq<Seq<ParentRef>>, node: usize, i: int, p: usize)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a),
        ensures
            descent_step(pg, node, p),
    {
    }

    proof fn lemma_unvisited_not_in_order(state: Seq<VisitState>, order: Seq<usize>, root: usize, p: usize)
        requires
            order_inv(state, order, root),
            (p as int) < state.len(),
            state[p as int] == VisitState::Unvisited,
        ensures
            !order.contains(p),
    {
        if order.contains(p) {
            let i = choose|i: int| 0 <= i < order.len() && order[i] == p;
            assert(state[order[i] as int] != VisitState::Unvisited);
        }
    }

    /// Closure: every proper ancestor of the root is in a set closed under parent edges.
    proof fn lemma_closed_contains_reachable(
        pg: Seq<Seq<ParentRef>>,
        root: usize,
        order: Seq<usize>,
        path: Seq<usize>,
    )
        requires
            edges_into(pg[root as int], order),
            forall|x: usize| order.contains(x) ==> edges_into(#[trigger] pg[x as int], order),
            path.len() >= 2,
            path[0] == root,
            edge_path(pg, path),
        ensures
            order.contains(path.last()),
        decreases path.len(),
    {
        let n = path.len();
        assert(edge_at(pg, path, n - 2));
        let u = path[n - 2];
        let i = choose|i: int| 0 <= i < pg[u as int].len() && pg[u as int][i] == ParentRef::Node(path[n - 1]);
        if n > 2 {
            let q = path.drop_last();
            assert forall|j: int| 0 <= j < q.len() - 1 implies #[trigger] edge_at(pg, q, j) by {
                assert(edge_at(pg, path, j));
            };
            lemma_closed_contains_reachable(pg, root, order, q);
            assert(edges_into(pg[u as int], order));
        }
        assert(edge_in_order(pg[u as int][i], order));
    }

    // ---- The explicit stack ------------------------------------------------------
    //
    // `resolve_ancestors` runs upstream's recursion on an explicit stack of
    // frames, one per active call of `_class_derivation_ancestors`, bottom
    // (the root) first. Frame `k` walks `stack[k].node` and has handled the
    // first `frame_done(stack[k])` of its parents; below the top, the last of
    // those is the call in the frame above, still running. `entries[k]` is the
    // dictionary's keys when frame `k` started: empty for the root, and for any
    // other frame the keys just after the frame below ran
    // `ancestors[parent] = parent_cd`.

    /// How many of its parents (`mixins` first, then `is_a`) frame `f` has handled.
    pub open spec fn frame_done(f: Frame) -> int {
        f.mixins_done as int + if f.is_a_done { 1int } else { 0int }
    }

    /// `f`'s counters fit the parents of `cp`: `is_a` comes after every mixin.
    pub open spec fn frame_fits(cp: ClassParents, f: Frame) -> bool {
        f.mixins_done <= cp.mixins@.len()
            && (f.is_a_done ==> f.mixins_done == cp.mixins@.len() && cp.is_a is Some)
    }

    pub open spec fn frame_wf(graph: Seq<ClassParents>, f: Frame) -> bool {
        (f.node as int) < graph.len() && frame_fits(graph[f.node as int], f)
    }

    /// The parents frame `f` has still to handle.
    pub open spec fn frame_left(graph: Seq<ClassParents>, f: Frame) -> nat {
        let n = upstream_parents(graph[f.node as int].mixins@, graph[f.node as int].is_a).len();
        if frame_done(f) <= n {
            (n - frame_done(f)) as nat
        } else {
            0
        }
    }

    /// The parents every frame on `stack` has still to handle.
    pub open spec fn stack_left(graph: Seq<ClassParents>, stack: Seq<Frame>) -> nat
        decreases stack.len(),
    {
        if stack.len() == 0 {
            0
        } else {
            stack_left(graph, stack.drop_last()) + frame_left(graph, stack.last())
        }
    }

    /// Every parent frame `k` has handled is finished, bar the running call above it.
    pub open spec fn frame_handled(
        pg: Seq<Seq<ParentRef>>,
        stack: Seq<Frame>,
        state: Seq<VisitState>,
        root: usize,
        k: int,
    ) -> bool {
        let upto = if k < stack.len() - 1 { frame_done(stack[k]) - 1 } else { frame_done(stack[k]) };
        forall|j: int| 0 <= j < upto ==> edge_visited(#[trigger] pg[stack[k].node as int][j], state, root)
    }

    /// Frame `k` called frame `k + 1` for its last handled parent, after the
    /// parents before it returned, and frame `k + 1` started from the keys the
    /// call added that parent to.
    pub open spec fn frame_link(
        pg: Seq<Seq<ParentRef>>,
        stack: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        k: int,
    ) -> bool {
        let u = stack[k].node;
        let d = frame_done(stack[k]);
        let child = stack[k + 1].node;
        &&& 1 <= d <= pg[u as int].len()
        &&& pg[u as int][d - 1] == ParentRef::Node(child)
        &&& exists|a: Seq<usize>|
            loop_returns(pg, pg[u as int].take(d - 1), a)
                && !dict_update(entries[k], a).contains(child)
                && entries[k + 1] == dict_update(entries[k], a).push(child)
    }

    /// The running call has handled its first `frame_done(f)` parents as
    /// upstream's loop would, and `order` is the dictionary so far.
    pub open spec fn frame_top(pg: Seq<Seq<ParentRef>>, f: Frame, entry: Seq<usize>, order: Seq<usize>) -> bool {
        exists|a: Seq<usize>| loop_returns(pg, pg[f.node as int].take(frame_done(f)), a) && order == dict_update(entry, a)
    }

    /// Loop invariant of `resolve_ancestors`.
    pub open spec fn stack_inv(
        graph: Seq<ClassParents>,
        root: usize,
        state: Seq<VisitState>,
        order: Seq<usize>,
        stack: Seq<Frame>,
        entries: Seq<Seq<usize>>,
    ) -> bool {
        let pg = parent_graph(graph);
        let t = stack.len() - 1;
        &&& graph_valid(graph)
        &&& (root as int) < graph.len()
        &&& state.len() == graph.len()
        &&& stack.len() >= 1
        &&& entries.len() == stack.len()
        &&& stack[0].node == root
        &&& entries[0] == Seq::<usize>::empty()
        &&& forall|k: int| 0 <= k < stack.len()
            ==> frame_wf(graph, #[trigger] stack[k]) && state[stack[k].node as int] == VisitState::Visiting
        &&& forall|j: int, k: int| 0 <= j < k < stack.len() ==> #[trigger] stack[j].node != #[trigger] stack[k].node
        &&& forall|v: int| 0 <= v < state.len() && #[trigger] state[v] == VisitState::Visiting
            ==> exists|k: int| 0 <= k < stack.len() && stack[k].node == v
        &&& order_inv(state, order, root)
        &&& visited_closed(graph, state, root)
        &&& visited_upstream_ok(graph, state)
        &&& order.len() + count_unvisited(state) + 1 == graph.len()
        &&& forall|k: int| 0 <= k < stack.len() ==> #[trigger] frame_handled(pg, stack, state, root, k)
        &&& forall|k: int| 0 <= k < t ==> #[trigger] frame_link(pg, stack, entries, k)
        &&& frame_top(pg, stack[t], entries[t], order)
    }

    proof fn lemma_parent_edge_valid(graph: Seq<ClassParents>, node: usize, j: int)
        requires
            graph_valid(graph),
            (node as int) < graph.len(),
            0 <= j < parent_graph(graph)[node as int].len(),
        ensures
            edge_valid(parent_graph(graph)[node as int][j], graph.len()),
    {
        lemma_parent_graph_node(graph, node);
        assert(class_parents_valid(graph[node as int], graph.len()));
    }

    /// A frame that has handled every parent, all finished, closes its node.
    proof fn lemma_handled_closes(graph: Seq<ClassParents>, node: usize, state: Seq<VisitState>, root: usize)
        requires
            (node as int) < graph.len(),
            forall|j: int| 0 <= j < parent_graph(graph)[node as int].len()
                ==> edge_visited(#[trigger] parent_graph(graph)[node as int][j], state, root),
        ensures
            node_edges_visited(graph[node as int], state, root),
    {
        let pg = parent_graph(graph);
        lemma_parent_graph_node(graph, node);
        let cp = graph[node as int];
        assert forall|j: int| 0 <= j < cp.mixins@.len() implies edge_visited(cp.mixins@[j], state, root) by {
            assert(pg[node as int][j] == cp.mixins@[j]);
        };
        if let Some(e) = cp.is_a {
            assert(pg[node as int][cp.mixins@.len() as int] == e);
        }
    }

    proof fn lemma_stack_left_last(graph: Seq<ClassParents>, s: Seq<Frame>, g: Frame)
        requires
            s.len() >= 1,
        ensures
            stack_left(graph, s) == stack_left(graph, s.drop_last()) + frame_left(graph, s.last()),
            stack_left(graph, s.update(s.len() - 1, g)) == stack_left(graph, s.drop_last()) + frame_left(graph, g),
    {
        let u = s.update(s.len() - 1, g);
        assert(u.drop_last() =~= s.drop_last());
        assert(u.last() == g);
    }

    /// The stack holds the root alone, unstarted, and every other node is unvisited.
    proof fn lemma_stack_init(
        graph: Seq<ClassParents>,
        root: usize,
        state0: Seq<VisitState>,
        state: Seq<VisitState>,
    )
        requires
            graph_valid(graph),
            (root as int) < graph.len(),
            state0.len() == graph.len(),
            forall|k: int| 0 <= k < state0.len() ==> state0[k] == VisitState::Unvisited,
            count_unvisited(state0) == graph.len(),
            state =~= state0.update(root as int, VisitState::Visiting),
            count_unvisited(state) + 1 == count_unvisited(state0),
        ensures
            stack_inv(
                graph,
                root,
                state,
                Seq::empty(),
                seq![Frame { node: root, mixins_done: 0, is_a_done: false }],
                seq![Seq::<usize>::empty()],
            ),
    {
        let pg = parent_graph(graph);
        let stack = seq![Frame { node: root, mixins_done: 0, is_a_done: false }];
        let entries = seq![Seq::<usize>::empty()];
        let order = Seq::<usize>::empty();
        assert forall|v: int| 0 <= v < state.len() && #[trigger] state[v] == VisitState::Visiting
            implies exists|k: int| 0 <= k < stack.len() && stack[k].node == v
        by {
            assert(v == root as int);
            assert(stack[0].node == v);
        };
        assert(frame_handled(pg, stack, state, root, 0));
        lemma_loop_start(pg, root);
        assert(order == dict_update(entries[0], Seq::empty()));
        assert(frame_top(pg, stack[0], entries[0], order));
    }

    /// The top frame skips a finished parent.
    proof fn lemma_stack_skip(
        graph: Seq<ClassParents>,
        root: usize,
        state: Seq<VisitState>,
        order: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        g: Frame,
        p: usize,
    )
        requires
            stack_inv(graph, root, state, order, s0, entries),
            g.node == s0.last().node,
            frame_wf(graph, g),
            frame_done(g) == frame_done(s0.last()) + 1,
            frame_done(s0.last()) < parent_graph(graph)[g.node as int].len(),
            parent_graph(graph)[g.node as int][frame_done(s0.last())] == ParentRef::Node(p),
            (p as int) < graph.len(),
            state[p as int] == VisitState::Visited,
        ensures
            stack_inv(graph, root, state, order, s0.update(s0.len() - 1, g), entries),
            stack_left(graph, s0.update(s0.len() - 1, g)) < stack_left(graph, s0),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        let f = s0[t];
        let s1 = s0.update(t, g);
        assert(state[root as int] == VisitState::Visiting) by {
            assert(state[s0[0].node as int] == VisitState::Visiting);
        };
        assert forall|k: int| 0 <= k < s1.len()
            implies frame_wf(graph, #[trigger] s1[k]) && state[s1[k].node as int] == VisitState::Visiting
        by {
            assert(state[s0[k].node as int] == VisitState::Visiting);
        };
        assert forall|j: int, k: int| 0 <= j < k < s1.len() implies #[trigger] s1[j].node != #[trigger] s1[k].node by {
            assert(s0[j].node != s0[k].node);
        };
        assert forall|v: int| 0 <= v < state.len() && #[trigger] state[v] == VisitState::Visiting
            implies exists|k: int| 0 <= k < s1.len() && s1[k].node == v
        by {
            let k = choose|k: int| 0 <= k < s0.len() && s0[k].node == v;
            assert(s1[k].node == v);
        };
        assert forall|k: int| 0 <= k < s1.len() implies #[trigger] frame_handled(pg, s1, state, root, k) by {
            assert(frame_handled(pg, s0, state, root, k));
            if k == t {
                assert forall|j: int| 0 <= j < frame_done(g)
                    implies edge_visited(#[trigger] pg[s1[k].node as int][j], state, root)
                by {
                    if j < frame_done(f) {
                        assert(edge_visited(pg[s0[k].node as int][j], state, root));
                    }
                };
            }
        };
        assert forall|k: int| 0 <= k < t implies #[trigger] frame_link(pg, s1, entries, k) by {
            assert(frame_link(pg, s0, entries, k));
            assert(s1[k] == s0[k]);
            assert(s1[k + 1].node == s0[k + 1].node);
        };
        lemma_advance_visited(graph, state, order, root, f.node, frame_done(f), entries[t], p);
        assert(frame_top(pg, s1[t], entries[t], order));
        lemma_stack_left_last(graph, s0, g);
    }

    /// The top frame calls itself on an unvisited parent `p`.
    proof fn lemma_stack_descend(
        graph: Seq<ClassParents>,
        root: usize,
        state0: Seq<VisitState>,
        state: Seq<VisitState>,
        order0: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        g: Frame,
        p: usize,
    )
        requires
            stack_inv(graph, root, state0, order0, s0, entries),
            g.node == s0.last().node,
            frame_wf(graph, g),
            frame_done(g) == frame_done(s0.last()) + 1,
            frame_done(s0.last()) < parent_graph(graph)[g.node as int].len(),
            parent_graph(graph)[g.node as int][frame_done(s0.last())] == ParentRef::Node(p),
            (p as int) < graph.len(),
            state0[p as int] == VisitState::Unvisited,
            state =~= state0.update(p as int, VisitState::Visiting),
            count_unvisited(state) + 1 == count_unvisited(state0),
        ensures
            stack_inv(
                graph,
                root,
                state,
                order0.push(p),
                s0.update(s0.len() - 1, g).push(Frame { node: p, mixins_done: 0, is_a_done: false }),
                entries.push(order0.push(p)),
            ),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        let f = s0[t];
        let h = Frame { node: p, mixins_done: 0, is_a_done: false };
        let s1 = s0.update(t, g).push(h);
        let order = order0.push(p);
        let e1 = entries.push(order);
        assert(state0[root as int] == VisitState::Visiting) by {
            assert(state0[s0[0].node as int] == VisitState::Visiting);
        };
        assert(s1[0].node == root);
        assert(e1[0] == entries[0]);
        assert forall|k: int| 0 <= k < s1.len()
            implies frame_wf(graph, #[trigger] s1[k]) && state[s1[k].node as int] == VisitState::Visiting
        by {
            if k < s0.len() {
                assert(state0[s0[k].node as int] == VisitState::Visiting);
            }
        };
        assert forall|j: int, k: int| 0 <= j < k < s1.len() implies #[trigger] s1[j].node != #[trigger] s1[k].node by {
            assert(state0[s0[j].node as int] == VisitState::Visiting);
            if k < s0.len() {
                assert(s0[j].node != s0[k].node);
            }
        };
        assert forall|v: int| 0 <= v < state.len() && #[trigger] state[v] == VisitState::Visiting
            implies exists|k: int| 0 <= k < s1.len() && s1[k].node == v
        by {
            if v == p as int {
                assert(s1[t + 1].node == v);
            } else {
                assert(state0[v] == VisitState::Visiting);
                let k = choose|k: int| 0 <= k < s0.len() && s0[k].node == v;
                assert(s1[k].node == v);
            }
        };
        lemma_order_inv_push(state0, state, order0, order, root, p);
        lemma_visited_closed_monotone(graph, state0, state, root);
        assert forall|v: int| 0 <= v < state.len() && state[v] == VisitState::Visited
            implies #[trigger] upstream_ok(pg, v as usize)
        by {
            assert(state0[v] == VisitState::Visited);
        };
        assert forall|k: int| 0 <= k < s1.len() implies #[trigger] frame_handled(pg, s1, state, root, k) by {
            if k <= t {
                assert(frame_handled(pg, s0, state0, root, k));
                assert(s1[k].node == s0[k].node);
                assert forall|j: int| 0 <= j < frame_done(s1[k]) - 1
                    implies edge_visited(#[trigger] pg[s1[k].node as int][j], state, root)
                by {
                    assert(edge_visited(pg[s0[k].node as int][j], state0, root));
                };
            }
        };
        lemma_unvisited_not_in_order(state0, order0, root, p);
        assert forall|k: int| 0 <= k < t + 1 implies #[trigger] frame_link(pg, s1, e1, k) by {
            if k < t {
                assert(frame_link(pg, s0, entries, k));
                assert(s1[k] == s0[k]);
                assert(s1[k + 1].node == s0[k + 1].node);
                assert(e1[k] == entries[k] && e1[k + 1] == entries[k + 1]);
            } else {
                let a = choose|a: Seq<usize>|
                    loop_returns(pg, pg[f.node as int].take(frame_done(f)), a) && order0 == dict_update(entries[t], a);
                assert(s1[k] == g && s1[k + 1] == h);
                assert(e1[k] == entries[t] && e1[k + 1] == order);
                lemma_parent_graph_node(graph, g.node);
            }
        };
        lemma_loop_start(pg, p);
        assert(order == dict_update(e1[t + 1], Seq::empty()));
        assert(frame_top(pg, s1[t + 1], e1[t + 1], order));
    }

    /// Returning keeps every frame's handled parents finished, and the frame
    /// below has now handled its call too.
    proof fn lemma_return_handled(
        graph: Seq<ClassParents>,
        root: usize,
        state0: Seq<VisitState>,
        state: Seq<VisitState>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
    )
        requires
            s0.len() >= 2,
            state0.len() == graph.len(),
            (s0.last().node as int) < graph.len(),
            s0[0].node == root,
            s0[0].node != s0.last().node,
            state =~= state0.update(s0.last().node as int, VisitState::Visited),
            forall|k: int| 0 <= k < s0.len() ==> #[trigger] frame_handled(parent_graph(graph), s0, state0, root, k),
            frame_link(parent_graph(graph), s0, entries, s0.len() - 2),
        ensures
            forall|k: int| 0 <= k < s0.len() - 1
                ==> #[trigger] frame_handled(parent_graph(graph), s0.drop_last(), state, root, k),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        let u = s0[t].node;
        let s1 = s0.drop_last();
        assert forall|k: int| 0 <= k < s1.len() implies #[trigger] frame_handled(pg, s1, state, root, k) by {
            assert(frame_handled(pg, s0, state0, root, k));
            assert(s1[k] == s0[k]);
            assert forall|j: int| 0 <= j < frame_done(s0[k]) - 1
                implies edge_visited(#[trigger] pg[s1[k].node as int][j], state, root)
            by {
                assert(edge_visited(pg[s0[k].node as int][j], state0, root));
            };
            if k == t - 1 {
                assert forall|j: int| 0 <= j < frame_done(s0[k])
                    implies edge_visited(#[trigger] pg[s1[k].node as int][j], state, root)
                by {
                    if j < frame_done(s0[k]) - 1 {
                        assert(edge_visited(pg[s0[k].node as int][j], state0, root));
                    } else {
                        assert(pg[s0[k].node as int][j] == ParentRef::Node(u));
                    }
                };
            }
        };
    }

    /// The top frame has handled every parent: it returns to the frame below.
    proof fn lemma_stack_return(
        graph: Seq<ClassParents>,
        root: usize,
        state0: Seq<VisitState>,
        state: Seq<VisitState>,
        order: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
    )
        requires
            stack_inv(graph, root, state0, order, s0, entries),
            s0.len() >= 2,
            frame_done(s0.last()) == parent_graph(graph)[s0.last().node as int].len(),
            state =~= state0.update(s0.last().node as int, VisitState::Visited),
            count_unvisited(state) == count_unvisited(state0),
        ensures
            stack_inv(graph, root, state, order, s0.drop_last(), entries.drop_last()),
            stack_left(graph, s0.drop_last()) == stack_left(graph, s0),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        let f = s0[t];
        let u = f.node;
        let s1 = s0.drop_last();
        let e1 = entries.drop_last();
        assert(frame_wf(graph, s0[t]));
        assert(state0[u as int] == VisitState::Visiting);
        // The finished call returns its dictionary.
        let a = choose|a: Seq<usize>| loop_returns(pg, pg[u as int].take(frame_done(f)), a) && order == dict_update(entries[t], a);
        lemma_loop_finish(pg, u, a);
        assert(s0[0].node != u) by {
            assert(s0[0].node != s0[t].node);
        };
        assert forall|k: int| 0 <= k < s1.len()
            implies frame_wf(graph, #[trigger] s1[k]) && state[s1[k].node as int] == VisitState::Visiting
        by {
            assert(s0[k].node != s0[t].node);
            assert(state0[s0[k].node as int] == VisitState::Visiting);
        };
        assert forall|j: int, k: int| 0 <= j < k < s1.len() implies #[trigger] s1[j].node != #[trigger] s1[k].node by {
            assert(s0[j].node != s0[k].node);
        };
        assert forall|v: int| 0 <= v < state.len() && #[trigger] state[v] == VisitState::Visiting
            implies exists|k: int| 0 <= k < s1.len() && s1[k].node == v
        by {
            assert(state0[v] == VisitState::Visiting);
            let k = choose|k: int| 0 <= k < s0.len() && s0[k].node == v;
            assert(k != t);
            assert(s1[k].node == v);
        };
        lemma_order_inv_same_support(state0, state, order, root);
        assert(frame_handled(pg, s0, state0, root, t));
        lemma_handled_closes(graph, u, state0, root);
        lemma_mark_visited_closes_node(graph, state0, state, u, root);
        assert forall|v: int| 0 <= v < state.len() && state[v] == VisitState::Visited
            implies #[trigger] upstream_ok(pg, v as usize)
        by {
            if v != u as int {
                assert(state0[v] == VisitState::Visited);
            }
        };
        let fl = frame_link(pg, s0, entries, t - 1);
        assert(fl);
        lemma_return_handled(graph, root, state0, state, s0, entries);
        assert forall|k: int| 0 <= k < t - 1 implies #[trigger] frame_link(pg, s1, e1, k) by {
            assert(frame_link(pg, s0, entries, k));
            assert(s1[k] == s0[k] && s1[k + 1] == s0[k + 1]);
            assert(e1[k] == entries[k] && e1[k + 1] == entries[k + 1]);
        };
        // The frame below adds the finished call's keys to its own.
        let w = s0[t - 1];
        let d = frame_done(w);
        let pre = pg[w.node as int].take(d - 1);
        let e0 = entries[t - 1];
        let e1t = entries[t];
        let a0 = choose|a0: Seq<usize>|
            #[trigger] loop_returns(pg, pre, a0) && !dict_update(e0, a0).contains(u) && e1t == dict_update(e0, a0).push(u);
        let before = dict_update(entries[t - 1], a0);
        lemma_advance_unvisited(pg, w.node, d - 1, entries[t - 1], before, u, order);
        assert(s1[t - 1] == w && e1[t - 1] == entries[t - 1]);
        assert(frame_top(pg, s1[t - 1], e1[t - 1], order));
        lemma_stack_left_last(graph, s0, f);
    }

    /// The root's frame has handled every parent: upstream returns `order`.
    proof fn lemma_stack_done(
        graph: Seq<ClassParents>,
        root: usize,
        state0: Seq<VisitState>,
        state: Seq<VisitState>,
        order: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
    )
        requires
            stack_inv(graph, root, state0, order, s0, entries),
            s0.len() == 1,
            frame_done(s0[0]) == parent_graph(graph)[root as int].len(),
            state =~= state0.update(root as int, VisitState::Visited),
        ensures
            upstream_returns(parent_graph(graph), root, order)
            && no_duplicates(order)
            && order.len() < graph.len()
            && (forall|i: int| 0 <= i < order.len() ==> (order[i] as int) < graph.len() && order[i] != root)
            && (forall|x: usize| order.contains(x) <==> reaches(parent_graph(graph), root, x))
            && acyclic_from(parent_graph(graph), root)
            && node_edges_in_order(graph[root as int], order)
            && (forall|i: int| 0 <= i < order.len() ==> node_edges_in_order(graph[order[i] as int], order)),
    {
        let pg = parent_graph(graph);
        let f = s0[0];
        assert(frame_wf(graph, s0[0]));
        assert(state0[root as int] == VisitState::Visiting);
        let a = choose|a: Seq<usize>|
            loop_returns(pg, pg[root as int].take(frame_done(f)), a) && order == dict_update(entries[0], a);
        lemma_loop_finish(pg, root, a);
        lemma_order_inv_same_support(state0, state, order, root);
        assert(frame_handled(pg, s0, state0, root, 0));
        lemma_handled_closes(graph, root, state0, root);
        lemma_mark_visited_closes_node(graph, state0, state, root, root);
        // Only the root was on the stack, so nothing is left running.
        assert forall|v: int| 0 <= v < state.len() implies state[v] != VisitState::Visiting by {
            if v != root as int && state0[v] == VisitState::Visiting {
                let k = choose|k: int| 0 <= k < s0.len() && s0[k].node == v;
            }
        };

        lemma_visited_edges_in_order(graph[root as int], state, order, root);
        assert forall|k: int| 0 <= k < order.len()
            implies node_edges_in_order(graph[order[k] as int], order)
        by {
            let u = order[k];
            assert(state[u as int] != VisitState::Unvisited);
            assert(state[u as int] != VisitState::Visiting);
            assert(state[u as int] == VisitState::Visited);
            lemma_visited_edges_in_order(graph[u as int], state, order, root);
        };

        // `order` is upstream's dictionary: `{}.update(result) == result`.
        let d = choose|d: nat| upstream_ancestors(pg, root, d) == UpstreamResult::Returns(a);
        lemma_upstream_nodup(pg, root, d);
        lemma_update_empty(a);
        assert(upstream_returns(pg, root, order));

        // Minimality: every key upstream returns is a proper ancestor.
        lemma_upstream_reaches(pg, root, d);
        // Closure: every proper ancestor is in `order`.
        lemma_parent_graph_node(graph, root);
        lemma_parents_in_order(graph[root as int], order);
        assert forall|x: usize| order.contains(x) implies edges_into(#[trigger] pg[x as int], order) by {
            let k = choose|k: int| 0 <= k < order.len() && order[k] == x;
            lemma_parent_graph_node(graph, x);
            lemma_parents_in_order(graph[x as int], order);
        };
        assert forall|x: usize| order.contains(x) <==> reaches(pg, root, x) by {
            lemma_dict_has_contains(order, x);
            if reaches(pg, root, x) {
                let path = choose|path: Seq<usize>|
                    path.len() >= 2 && path[0] == root && path.last() == x && edge_path(pg, path);
                lemma_closed_contains_reachable(pg, root, order, path);
            }
        };
        lemma_returns_acyclic(pg, root, order);
    }

    /// A `KeyError` raised in frame `k` propagates through every call below it.
    proof fn lemma_unwind_key_error(
        pg: Seq<Seq<ParentRef>>,
        stack: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        k: int,
        id: usize,
    )
        requires
            0 <= k < stack.len(),
            forall|j: int| 0 <= j < stack.len() - 1 ==> #[trigger] frame_link(pg, stack, entries, j),
            upstream_key_error(pg, stack[k].node, id),
        ensures
            upstream_key_error(pg, stack[0].node, id),
        decreases k,
    {
        if k > 0 {
            let w = stack[k - 1];
            assert(frame_link(pg, stack, entries, k - 1));
            lemma_key_error_child(pg, w.node, frame_done(w) - 1, stack[k].node, id);
            lemma_unwind_key_error(pg, stack, entries, k - 1, id);
        }
    }

    /// The top frame meets a missing parent: upstream raises `KeyError` for it.
    proof fn lemma_stack_key_error(
        graph: Seq<ClassParents>,
        root: usize,
        state: Seq<VisitState>,
        order: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        id: usize,
    )
        requires
            stack_inv(graph, root, state, order, s0, entries),
            frame_done(s0.last()) < parent_graph(graph)[s0.last().node as int].len(),
            parent_graph(graph)[s0.last().node as int][frame_done(s0.last())] == ParentRef::Missing(id),
        ensures
            upstream_key_error(parent_graph(graph), root, id),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        lemma_key_error_direct(pg, s0[t].node, frame_done(s0[t]), id);
        lemma_unwind_key_error(pg, s0, entries, t, id);
    }

    /// The nodes of the frames on `stack`, bottom first.
    pub open spec fn stack_nodes(stack: Seq<Frame>) -> Seq<usize> {
        Seq::new(stack.len(), |k: int| stack[k].node)
    }

    /// Each frame descended into the one above it, so frames `i..=j` are a descent path.
    proof fn lemma_frames_descend(pg: Seq<Seq<ParentRef>>, stack: Seq<Frame>, entries: Seq<Seq<usize>>, i: int, j: int)
        requires
            0 <= i <= j < stack.len(),
            forall|k: int| 0 <= k < stack.len() - 1 ==> #[trigger] frame_link(pg, stack, entries, k),
        ensures
            descent_path(pg, stack_nodes(stack).subrange(i, j + 1)),
    {
        let path = stack_nodes(stack).subrange(i, j + 1);
        assert forall|m: int| 0 <= m < path.len() - 1 implies #[trigger] step_at(pg, path, m) by {
            let k = i + m;
            assert(frame_link(pg, stack, entries, k));
            assert(path[m] == stack[k].node && path[m + 1] == stack[k + 1].node);
            lemma_step_at(pg, stack[k].node, frame_done(stack[k]) - 1, stack[k + 1].node);
        };
    }

    proof fn lemma_descent_push(pg: Seq<Seq<ParentRef>>, path: Seq<usize>, v: usize)
        requires
            descent_path(pg, path),
            descent_step(pg, path.last(), v),
        ensures
            descent_path(pg, path.push(v)),
    {
        let q = path.push(v);
        assert forall|m: int| 0 <= m < q.len() - 1 implies #[trigger] step_at(pg, q, m) by {
            if m < path.len() - 1 {
                assert(step_at(pg, path, m));
                assert(q[m] == path[m] && q[m + 1] == path[m + 1]);
            } else {
                assert(q[m] == path.last() && q[m + 1] == v);
            }
        };
    }

    /// The top frame meets a parent `p` that is still running: the frames from
    /// `p`'s up to the top, and back to `p`, are a cycle upstream recurses into.
    proof fn lemma_stack_cycle(
        graph: Seq<ClassParents>,
        root: usize,
        state: Seq<VisitState>,
        order: Seq<usize>,
        s0: Seq<Frame>,
        entries: Seq<Seq<usize>>,
        p: usize,
    )
        requires
            stack_inv(graph, root, state, order, s0, entries),
            frame_done(s0.last()) < parent_graph(graph)[s0.last().node as int].len(),
            parent_graph(graph)[s0.last().node as int][frame_done(s0.last())] == ParentRef::Node(p),
            (p as int) < graph.len(),
            state[p as int] == VisitState::Visiting,
        ensures
            reaches(parent_graph(graph), root, p),
            reaches(parent_graph(graph), p, p),
            upstream_diverges(parent_graph(graph), root),
    {
        let pg = parent_graph(graph);
        let t = s0.len() - 1;
        let nodes = stack_nodes(s0);
        let j = choose|j: int| 0 <= j < s0.len() && s0[j].node == p as int;
        // `p`'s frame up to the top, then back to `p`.
        lemma_frames_descend(pg, s0, entries, j, t);
        let up = nodes.subrange(j, t + 1);
        assert(up.last() == s0[t].node);
        lemma_step_at(pg, s0[t].node, frame_done(s0[t]), p);
        lemma_descent_push(pg, up, p);
        let cyc = up.push(p);
        assert(cyc[0] == p && cyc.last() == p && cyc.len() >= 2);
        assert(on_descent_cycle(pg, p));
        // The root's frame up to `p`'s.
        lemma_frames_descend(pg, s0, entries, 0, j);
        let to = nodes.subrange(0, j + 1);
        assert(to[0] == root && to.last() == p);
        assert(descends_to(pg, root, p));
        lemma_reported_cycle(pg, root, p);
    }

    // ---- Examples, proved by evaluating the upstream model ---------------------

    /// H=0; G=1 is_a H; M1=2 is_a G; M2=3 is_a G; A=4 mixins [M1, M2].
    pub open spec fn example_diamond() -> Seq<Seq<ParentRef>> {
        seq![
            upstream_parents(seq![], None),
            upstream_parents(seq![], Some(ParentRef::Node(0))),
            upstream_parents(seq![], Some(ParentRef::Node(1))),
            upstream_parents(seq![], Some(ParentRef::Node(1))),
            upstream_parents(seq![ParentRef::Node(2), ParentRef::Node(3)], None),
        ]
    }

    /// Depth-first, first insertion wins: G and H keep the position M1's branch gave
    /// them. The walk A -> M1 -> G -> H is four calls deep, so a budget of three fails.
    proof fn example_diamond_order()
        ensures
            upstream_ancestors(example_diamond(), 4, 4) == UpstreamResult::Returns(seq![2usize, 1, 0, 3]),
            upstream_ancestors(example_diamond(), 4, 3) == UpstreamResult::RecursionError,
    {
        assert(upstream_ancestors(example_diamond(), 4, 4)
            == UpstreamResult::Returns(seq![2usize, 1, 0, 3])) by (compute_only);
        assert(upstream_ancestors(example_diamond(), 4, 3) == UpstreamResult::RecursionError) by (compute_only);
    }

    /// The main theorem pins `resolve_ancestors` on the diamond to exactly this order.
    proof fn example_diamond_resolves_to(graph: Seq<ClassParents>, order: Seq<usize>)
        requires
            parent_graph(graph) == example_diamond(),
            upstream_returns(parent_graph(graph), 4, order),
        ensures
            order == seq![2usize, 1, 0, 3],
    {
        example_diamond_order();
        assert(upstream_returns(example_diamond(), 4, seq![2usize, 1, 0, 3]));
        lemma_upstream_returns_unique(example_diamond(), 4, order, seq![2usize, 1, 0, 3]);
    }

    /// G=0; P1=1 is_a G; M=2; C=3 mixins [M] is_a P1: the mixin comes first.
    pub open spec fn example_mixin_then_is_a() -> Seq<Seq<ParentRef>> {
        seq![
            upstream_parents(seq![], None),
            upstream_parents(seq![], Some(ParentRef::Node(0))),
            upstream_parents(seq![], None),
            upstream_parents(seq![ParentRef::Node(2)], Some(ParentRef::Node(1))),
        ]
    }

    proof fn example_mixin_before_is_a() {
        assert(upstream_ancestors(example_mixin_then_is_a(), 3, 3)
            == UpstreamResult::Returns(seq![2usize, 1, 0])) by (compute_only);
    }

    /// A=0 mixins [B, <missing 7>]; B=1. The missing parent raises after B returned;
    /// from B alone nothing is missing.
    pub open spec fn example_missing() -> Seq<Seq<ParentRef>> {
        seq![
            upstream_parents(seq![ParentRef::Node(1), ParentRef::Missing(7)], None),
            upstream_parents(seq![], None),
        ]
    }

    proof fn example_missing_parent() {
        assert(upstream_ancestors(example_missing(), 0, 2) == UpstreamResult::KeyError(7)) by (compute_only);
        assert(upstream_ancestors(example_missing(), 1, 1) == UpstreamResult::Returns(seq![])) by (compute_only);
    }

    /// A=0 is_a A.
    pub open spec fn example_self_cycle() -> Seq<Seq<ParentRef>> {
        seq![upstream_parents(seq![], Some(ParentRef::Node(0)))]
    }

    proof fn example_self_cycle_diverges() {
        let pg = example_self_cycle();
        lemma_loop_start(pg, 0);
        assert(pg[0][0] == ParentRef::Node(0));
        lemma_step_at(pg, 0, 0, 0);
        let path = seq![0usize, 0];
        assert(path[0] == 0 && path[1] == 0);
        assert(step_at(pg, path, 0));
        assert(descent_path(pg, path));
        assert(on_descent_cycle(pg, 0));
        lemma_cycle_diverges(pg, 0);
        lemma_descent_edge_path(pg, path);
        assert(reaches(pg, 0, 0));
    }

    /// A=0 mixins [B, <missing 7>]; B=1 is_a A. Upstream recurses A -> B -> A ...
    /// before it looks at the missing parent, so it never raises `KeyError`.
    pub open spec fn example_cycle_before_missing() -> Seq<Seq<ParentRef>> {
        seq![
            upstream_parents(seq![ParentRef::Node(1), ParentRef::Missing(7)], None),
            upstream_parents(seq![], Some(ParentRef::Node(0))),
        ]
    }

    proof fn example_cycle_hides_missing_parent() {
        let pg = example_cycle_before_missing();
        lemma_loop_start(pg, 0);
        lemma_loop_start(pg, 1);
        assert(pg[0][0] == ParentRef::Node(1));
        assert(pg[1][0] == ParentRef::Node(0));
        lemma_step_at(pg, 0, 0, 1);
        lemma_step_at(pg, 1, 0, 0);
        let path = seq![0usize, 1, 0];
        assert(path[0] == 0 && path[1] == 1 && path[2] == 0);
        assert(step_at(pg, path, 0));
        assert(step_at(pg, path, 1));
        assert(descent_path(pg, path));
        assert(on_descent_cycle(pg, 0));
        lemma_cycle_diverges(pg, 0);
        assert forall|id: usize| !upstream_key_error(pg, 0, id) by {
            if upstream_key_error(pg, 0, id) {
                let d = choose|d: nat| upstream_ancestors(pg, 0, d) == UpstreamResult::KeyError(id);
                assert(upstream_ancestors(pg, 0, d) == UpstreamResult::RecursionError);
            }
        };
    }
}

// ---------------------------------------------------------------------------
// Upstream model by name: `_class_derivation_ancestors` together with
// `_find_class_derivation_by_name`, over the list of class derivations itself.
//
// UPSTREAM: transformer/transformer.py::Transformer._find_class_derivation_by_name
//
//     for cd in self.specification.class_derivations:
//         if cd.name == name:
//             return cd
//     raise KeyError(f"No class derivation named '{name}'")
//
// The graph model above takes the name lookup as given. This one does not: the
// walk starts from the `cd` it is handed (which need not be in the list, and
// whose own name is never looked up), and every parent is looked up by name,
// first match. Dictionary keys are names, as upstream's are.
// `lemma_named_simulates` proves the graph that `build_graph` makes from the
// list (the root as an extra node no edge points to) behaves exactly like it.
// ---------------------------------------------------------------------------
crate::verus_only! {
    /// A class derivation as upstream's walk reads it: its name, `mixins` and `is_a`.
    pub struct NamedClass {
        pub name: usize,
        pub mixins: Seq<usize>,
        pub is_a: Option<usize>,
    }

    pub open spec fn named_class(d: ClassDecl) -> NamedClass {
        NamedClass { name: d.name, mixins: d.mixins@, is_a: d.is_a }
    }

    pub open spec fn named_classes(ds: Seq<ClassDecl>) -> Seq<NamedClass> {
        ds.map_values(|d: ClassDecl| named_class(d))
    }

    /// `_find_class_derivation_by_name(key)` over `cds`: the index of the derivation
    /// it returns, or `None` where it raises `KeyError`.
    pub open spec fn find_first(cds: Seq<NamedClass>, key: usize) -> Option<usize>
        decreases cds.len(),
    {
        if cds.len() == 0 {
            None
        } else {
            match find_first(cds.drop_last(), key) {
                Some(i) => Some(i),
                None => if cds.last().name == key {
                    Some((cds.len() - 1) as usize)
                } else {
                    None
                },
            }
        }
    }

    /// `parents = cd.mixins + ([cd.is_a] if cd.is_a else [])`.
    pub open spec fn named_parents(cd: NamedClass) -> Seq<usize> {
        match cd.is_a {
            Some(p) => cd.mixins.push(p),
            None => cd.mixins,
        }
    }

    /// What one call of upstream `_class_derivation_ancestors` does; keys are names.
    pub enum NamedResult {
        Returns(Seq<usize>),
        KeyError(usize),
        RecursionError,
    }

    /// `_class_derivation_ancestors(cd)` against the list `cds`, with `depth` levels of
    /// recursion left.
    pub open spec fn named_ancestors(cds: Seq<NamedClass>, cd: NamedClass, depth: nat) -> NamedResult
        decreases depth, 0nat,
    {
        if depth == 0 {
            NamedResult::RecursionError
        } else {
            named_loop(cds, named_parents(cd), (depth - 1) as nat)
        }
    }

    /// The state after `for parent in parents` has run over `parents`.
    pub open spec fn named_loop(cds: Seq<NamedClass>, parents: Seq<usize>, depth: nat) -> NamedResult
        decreases depth, parents.len(),
    {
        if parents.len() == 0 {
            NamedResult::Returns(Seq::empty())
        } else {
            match named_loop(cds, parents.drop_last(), depth) {
                NamedResult::Returns(ancestors) => {
                    let parent = parents.last();
                    match find_first(cds, parent) {
                        None => NamedResult::KeyError(parent),
                        Some(i) => match named_ancestors(cds, cds[i as int], depth) {
                            NamedResult::Returns(sub) =>
                                NamedResult::Returns(dict_update(dict_set(ancestors, parent), sub)),
                            err => err,
                        },
                    }
                },
                err => err,
            }
        }
    }

    /// Upstream returns a dictionary keyed by `names`, in that order, given a deep
    /// enough recursion limit.
    pub open spec fn named_returns(cds: Seq<NamedClass>, cd: NamedClass, names: Seq<usize>) -> bool {
        exists|depth: nat| named_ancestors(cds, cd, depth) == NamedResult::Returns(names)
    }

    /// Upstream raises `KeyError` for the parent name `name` given a deep enough limit.
    pub open spec fn named_key_error(cds: Seq<NamedClass>, cd: NamedClass, name: usize) -> bool {
        exists|depth: nat| named_ancestors(cds, cd, depth) == NamedResult::KeyError(name)
    }

    /// Upstream raises `RecursionError` whatever the recursion limit.
    pub open spec fn named_diverges(cds: Seq<NamedClass>, cd: NamedClass) -> bool {
        forall|depth: nat| named_ancestors(cds, cd, depth) == NamedResult::RecursionError
    }

    // ---- The graph `build_graph` makes from the list --------------------------

    /// A parent name as an edge: the first derivation with that name, else missing
    /// (carrying the name).
    pub open spec fn resolve_name(cds: Seq<NamedClass>, p: usize) -> ParentRef {
        match find_first(cds, p) {
            Some(i) => ParentRef::Node(i),
            None => ParentRef::Missing(p),
        }
    }

    pub open spec fn resolve_names(cds: Seq<NamedClass>, ps: Seq<usize>) -> Seq<ParentRef> {
        ps.map_values(|p: usize| resolve_name(cds, p))
    }

    /// Node `i < cds.len()` is `cds[i]`; node `cds.len()` is the root.
    pub open spec fn class_at(cds: Seq<NamedClass>, root: NamedClass, i: int) -> NamedClass {
        if i < cds.len() {
            cds[i]
        } else {
            root
        }
    }

    pub open spec fn named_graph(cds: Seq<NamedClass>, root: NamedClass) -> Seq<Seq<ParentRef>> {
        Seq::new(cds.len() + 1, |i: int| resolve_names(cds, named_parents(class_at(cds, root, i))))
    }

    /// `k` is what `_find_class_derivation_by_name` returns for its own name.
    pub open spec fn is_first(cds: Seq<NamedClass>, k: usize) -> bool {
        (k as int) < cds.len() && find_first(cds, cds[k as int].name) == Some(k)
    }

    pub open spec fn all_first(cds: Seq<NamedClass>, keys: Seq<usize>) -> bool {
        forall|j: int| 0 <= j < keys.len() ==> #[trigger] is_first(cds, keys[j])
    }

    pub open spec fn key_names(cds: Seq<NamedClass>, keys: Seq<usize>) -> Seq<usize> {
        keys.map_values(|k: usize| cds[k as int].name)
    }

    /// A graph-model outcome and a name-model outcome agree: the same exception, or
    /// node keys whose names are the name keys (each node the first of its name).
    pub open spec fn simulates(cds: Seq<NamedClass>, r: UpstreamResult, s: NamedResult) -> bool {
        match r {
            UpstreamResult::Returns(a) => match s {
                NamedResult::Returns(b) => all_first(cds, a) && b == key_names(cds, a),
                _ => false,
            },
            UpstreamResult::KeyError(x) => s == NamedResult::KeyError(x),
            UpstreamResult::RecursionError => s == NamedResult::RecursionError,
        }
    }

    // ---- Lemmas ------------------------------------------------------------------

    /// `find_first` is the first match: `Some(i)` is the lowest index named `key`,
    /// and `None` means no derivation is named `key`.
    pub proof fn lemma_find_first(cds: Seq<NamedClass>, key: usize)
        requires
            cds.len() <= usize::MAX,
        ensures
            match find_first(cds, key) {
                Some(i) => (i as int) < cds.len() && cds[i as int].name == key
                    && forall|j: int| 0 <= j < i ==> cds[j].name != key,
                None => forall|j: int| 0 <= j < cds.len() ==> cds[j].name != key,
            },
        decreases cds.len(),
    {
        if cds.len() > 0 {
            lemma_find_first(cds.drop_last(), key);
            match find_first(cds.drop_last(), key) {
                Some(i) => {
                    assert(cds.drop_last()[i as int] == cds[i as int]);
                    assert forall|j: int| 0 <= j < i implies cds[j].name != key by {
                        assert(cds.drop_last()[j] == cds[j]);
                    };
                },
                None => {
                    assert forall|j: int| 0 <= j < cds.len() - 1 implies cds[j].name != key by {
                        assert(cds.drop_last()[j] == cds[j]);
                    };
                },
            }
        }
    }

    proof fn lemma_key_names_has(cds: Seq<NamedClass>, keys: Seq<usize>, k: usize)
        requires
            all_first(cds, keys),
            is_first(cds, k),
        ensures
            dict_has(key_names(cds, keys), cds[k as int].name) <==> dict_has(keys, k),
        decreases keys.len(),
    {
        if keys.len() > 0 {
            let init = keys.drop_last();
            assert(key_names(cds, keys).drop_last() =~= key_names(cds, init));
            assert forall|j: int| 0 <= j < init.len() implies #[trigger] is_first(cds, init[j]) by {
                assert(is_first(cds, keys[j]));
            };
            lemma_key_names_has(cds, init, k);
            assert(is_first(cds, keys[keys.len() - 1]));
        }
    }

    /// Renaming node keys to names commutes with `d[k] = v`, the renaming being
    /// injective on first matches.
    proof fn lemma_key_names_set(cds: Seq<NamedClass>, keys: Seq<usize>, k: usize)
        requires
            all_first(cds, keys),
            is_first(cds, k),
        ensures
            all_first(cds, dict_set(keys, k)),
            key_names(cds, dict_set(keys, k)) == dict_set(key_names(cds, keys), cds[k as int].name),
    {
        lemma_key_names_has(cds, keys, k);
        if !dict_has(keys, k) {
            assert(key_names(cds, keys.push(k)) =~= key_names(cds, keys).push(cds[k as int].name));
            assert forall|j: int| 0 <= j < keys.len() + 1 implies #[trigger] is_first(cds, keys.push(k)[j]) by {
                if j < keys.len() {
                    assert(is_first(cds, keys[j]));
                }
            };
        }
    }

    proof fn lemma_key_names_update(cds: Seq<NamedClass>, keys: Seq<usize>, other: Seq<usize>)
        requires
            all_first(cds, keys),
            all_first(cds, other),
        ensures
            all_first(cds, dict_update(keys, other)),
            key_names(cds, dict_update(keys, other)) == dict_update(key_names(cds, keys), key_names(cds, other)),
        decreases other.len(),
    {
        if other.len() > 0 {
            let init = other.drop_last();
            assert forall|j: int| 0 <= j < init.len() implies #[trigger] is_first(cds, init[j]) by {
                assert(is_first(cds, other[j]));
            };
            lemma_key_names_update(cds, keys, init);
            assert(is_first(cds, other[other.len() - 1]));
            lemma_key_names_set(cds, dict_update(keys, init), other.last());
            assert(key_names(cds, other).drop_last() =~= key_names(cds, init));
        }
    }

    /// The graph model on `named_graph` simulates the name model, call for call.
    proof fn lemma_simulates_ancestors(cds: Seq<NamedClass>, root: NamedClass, x: usize, d: nat)
        requires
            cds.len() <= usize::MAX,
            (x as int) <= cds.len(),
        ensures
            simulates(
                cds,
                upstream_ancestors(named_graph(cds, root), x, d),
                named_ancestors(cds, class_at(cds, root, x as int), d),
            ),
        decreases d, 0nat,
    {
        if d > 0 {
            lemma_simulates_loop(cds, root, named_parents(class_at(cds, root, x as int)), (d - 1) as nat);
        }
    }

    proof fn lemma_simulates_loop(cds: Seq<NamedClass>, root: NamedClass, ns: Seq<usize>, d: nat)
        requires
            cds.len() <= usize::MAX,
        ensures
            simulates(
                cds,
                upstream_loop(named_graph(cds, root), resolve_names(cds, ns), d),
                named_loop(cds, ns, d),
            ),
        decreases d, ns.len(),
    {
        if ns.len() == 0 {
            assert(key_names(cds, Seq::empty()) =~= Seq::empty());
        } else {
            let pg = named_graph(cds, root);
            let ps = resolve_names(cds, ns);
            assert(ps.drop_last() =~= resolve_names(cds, ns.drop_last()));
            lemma_simulates_loop(cds, root, ns.drop_last(), d);
            if let UpstreamResult::Returns(a) = upstream_loop(pg, ps.drop_last(), d) {
                let p = ns.last();
                assert(ps.last() == resolve_name(cds, p));
                if let Some(i) = find_first(cds, p) {
                    lemma_find_first(cds, p);
                    assert(is_first(cds, i));
                    lemma_simulates_ancestors(cds, root, i, d);
                    if let UpstreamResult::Returns(sub) = upstream_ancestors(pg, i, d) {
                        lemma_key_names_set(cds, a, i);
                        lemma_key_names_update(cds, dict_set(a, i), sub);
                    }
                }
            }
        }
    }

    /// Every edge of `named_graph` points at a derivation of the list, never at the root.
    proof fn lemma_named_graph_edge(cds: Seq<NamedClass>, root: NamedClass, u: usize, v: usize)
        requires
            cds.len() <= usize::MAX,
            (u as int) <= cds.len(),
            parent_edge(named_graph(cds, root), u, v),
        ensures
            (v as int) < cds.len(),
    {
        let pg = named_graph(cds, root);
        let i = choose|i: int| 0 <= i < pg[u as int].len() && pg[u as int][i] == ParentRef::Node(v);
        let ns = named_parents(class_at(cds, root, u as int));
        assert(pg[u as int][i] == resolve_name(cds, ns[i]));
        lemma_find_first(cds, ns[i]);
    }

    proof fn lemma_named_graph_path(cds: Seq<NamedClass>, root: NamedClass, path: Seq<usize>)
        requires
            cds.len() <= usize::MAX,
            path.len() >= 2,
            (path[0] as int) <= cds.len(),
            edge_path(named_graph(cds, root), path),
        ensures
            (path.last() as int) < cds.len(),
        decreases path.len(),
    {
        let pg = named_graph(cds, root);
        assert(edge_at(pg, path, 0));
        lemma_named_graph_edge(cds, root, path[0], path[1]);
        if path.len() > 2 {
            let rest = path.drop_first();
            assert forall|j: int| 0 <= j < rest.len() - 1 implies #[trigger] edge_at(pg, rest, j) by {
                assert(edge_at(pg, path, j + 1));
            };
            lemma_named_graph_path(cds, root, rest);
        }
    }

    /// The name model is as deterministic as the graph model: its three outcomes
    /// exclude one another, and each is unique.
    pub proof fn lemma_named_outcome_unique(cds: Seq<NamedClass>, cd: NamedClass, d1: nat, d2: nat)
        requires
            cds.len() <= usize::MAX,
            named_ancestors(cds, cd, d1) != NamedResult::RecursionError,
            named_ancestors(cds, cd, d2) != NamedResult::RecursionError,
        ensures
            named_ancestors(cds, cd, d1) == named_ancestors(cds, cd, d2),
    {
        let n = cds.len() as usize;
        assert(class_at(cds, cd, n as int) == cd);
        lemma_simulates_ancestors(cds, cd, n, d1);
        lemma_simulates_ancestors(cds, cd, n, d2);
        lemma_upstream_outcome_unique(named_graph(cds, cd), n, d1, d2);
    }

    // ---- Loop invariants of `build_graph` ------------------------------------------

    /// Every derivation's name id is below the number of derivations.
    pub open spec fn names_bounded(decls: Seq<ClassDecl>) -> bool {
        forall|i: int| 0 <= i < decls.len() ==> (#[trigger] decls[i].name as int) < decls.len()
    }

    pub open spec fn all_none(table: Seq<Option<usize>>) -> bool {
        forall|k: int| 0 <= k < table.len() ==> table[k] is None
    }

    /// `table` is the first-match table of the first `i` derivations.
    pub open spec fn first_match_prefix(decls: Seq<ClassDecl>, table: Seq<Option<usize>>, i: int) -> bool {
        table.len() == decls.len()
            && forall|k: int| 0 <= k < decls.len()
                ==> #[trigger] table[k] == find_first(named_classes(decls).take(i), k as usize)
    }

    pub open spec fn first_match(decls: Seq<ClassDecl>, table: Seq<Option<usize>>) -> bool {
        table.len() == decls.len()
            && forall|k: int| 0 <= k < decls.len()
                ==> #[trigger] table[k] == find_first(named_classes(decls), k as usize)
    }

    /// `edges` are the first `j` of `names`, resolved, each pointing into `decls`.
    pub open spec fn edges_prefix(decls: Seq<ClassDecl>, edges: Seq<ParentRef>, names: Seq<usize>, j: int) -> bool {
        edges == resolve_names(named_classes(decls), names.take(j))
            && forall|t: int| 0 <= t < edges.len() ==> edge_valid(#[trigger] edges[t], decls.len())
    }

    /// `graph` holds the first `i` nodes of `named_graph`, each pointing into `decls`.
    pub open spec fn graph_prefix(decls: Seq<ClassDecl>, root: ClassDecl, graph: Seq<ClassParents>, i: int) -> bool {
        graph.len() == i
            && forall|u: int| 0 <= u < i
                ==> upstream_parents(#[trigger] graph[u].mixins@, graph[u].is_a)
                    == named_graph(named_classes(decls), named_class(root))[u]
                    && class_parents_valid(graph[u], decls.len())
    }

    pub open spec fn table_init_inv(decls: Seq<ClassDecl>, table: Seq<Option<usize>>, i: usize, n: usize) -> bool {
        i <= n && n == decls.len() && table.len() == i && all_none(table)
    }

    pub open spec fn table_fill_inv(decls: Seq<ClassDecl>, table: Seq<Option<usize>>, i: usize, n: usize) -> bool {
        i <= n && n == decls.len() && names_bounded(decls) && first_match_prefix(decls, table, i as int)
    }

    pub open spec fn edges_loop_inv(
        decls: Seq<ClassDecl>,
        table: Seq<Option<usize>>,
        edges: Seq<ParentRef>,
        names: Seq<usize>,
        j: usize,
        m: usize,
    ) -> bool {
        j <= m && m == names.len() && names_bounded(decls) && first_match(decls, table)
            && edges_prefix(decls, edges, names, j as int)
    }

    pub open spec fn graph_loop_inv(
        decls: Seq<ClassDecl>,
        root: &ClassDecl,
        table: Seq<Option<usize>>,
        graph: Seq<ClassParents>,
        i: usize,
        n: usize,
    ) -> bool {
        i <= n && n == decls.len() && names_bounded(decls) && first_match(decls, table)
            && graph_prefix(decls, *root, graph, i as int)
    }

    // ---- Example: the root shares its name with an earlier derivation ------------

    /// X=0 is_a Q; X=0 is_a P; P=1 is_a X; Q=2 (names in brackets are ids).
    pub open spec fn example_duplicate_root() -> Seq<NamedClass> {
        seq![
            NamedClass { name: 0, mixins: seq![], is_a: Some(2) },
            NamedClass { name: 0, mixins: seq![], is_a: Some(1) },
            NamedClass { name: 1, mixins: seq![], is_a: Some(0) },
            NamedClass { name: 2, mixins: seq![], is_a: None },
        ]
    }

    /// From the second X, the walk P -> X finds the *first* X, whose parent is Q: the
    /// keys are P, X, Q and there is no cycle. Treating the root as the node for its
    /// own name would close P -> X into a cycle instead. From the first X alone the
    /// walk never comes back to X.
    proof fn example_duplicate_root_continues_from_first_match()
        ensures
            named_ancestors(example_duplicate_root(), example_duplicate_root()[1], 4)
                == NamedResult::Returns(seq![1usize, 0, 2]),
            named_ancestors(example_duplicate_root(), example_duplicate_root()[0], 2)
                == NamedResult::Returns(seq![2usize]),
    {
        assert(named_ancestors(example_duplicate_root(), example_duplicate_root()[1], 4)
            == NamedResult::Returns(seq![1usize, 0, 2])) by (compute_only);
        assert(named_ancestors(example_duplicate_root(), example_duplicate_root()[0], 2)
            == NamedResult::Returns(seq![2usize])) by (compute_only);
    }
}

/// Update `state[idx] = val` with Verus-verified sequence and unvisited-count postconditions.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(
    requires
        idx < old(state)@.len(),
    ensures
        final(state)@ =~= old(state)@.update(idx as int, val),
        (old(state)@[idx as int] == VisitState::Unvisited && val != VisitState::Unvisited)
            ==> count_unvisited(final(state)@) + 1 == count_unvisited(old(state)@),
        (old(state)@[idx as int] != VisitState::Unvisited && val != VisitState::Unvisited)
            ==> count_unvisited(final(state)@) == count_unvisited(old(state)@),
))]
fn set_visit_state(state: &mut Vec<VisitState>, idx: usize, val: VisitState) {
    state[idx] = val;
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_count_unvisited_update(old(state)@, idx as int, val);
    }
}

/// The next parent frame `f` has to handle, and the frame once it has: a
/// mixin while any is left, then `is_a`; `None` once every parent is handled.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        frame_fits(*cp, f),
    ensures
        match r {
            None => frame_done(f) == upstream_parents(cp.mixins@, cp.is_a).len(),
            Some((e, g)) =>
                frame_done(f) < upstream_parents(cp.mixins@, cp.is_a).len()
                && upstream_parents(cp.mixins@, cp.is_a)[frame_done(f)] == e
                && g.node == f.node
                && frame_done(g) == frame_done(f) + 1
                && frame_fits(*cp, g),
        },
))]
fn next_parent(cp: &ClassParents, f: Frame) -> Option<(ParentRef, Frame)> {
    if f.mixins_done < cp.mixins.len() {
        let g = Frame {
            node: f.node,
            mixins_done: f.mixins_done + 1,
            is_a_done: false,
        };
        Some((cp.mixins[f.mixins_done], g))
    } else if f.is_a_done {
        None
    } else {
        match cp.is_a {
            Some(e) => {
                let g = Frame {
                    node: f.node,
                    mixins_done: f.mixins_done,
                    is_a_done: true,
                };
                Some((e, g))
            }
            None => None,
        }
    }
}

/// Resolve all `is_a` / `mixins` ancestors of `root` in upstream insertion order:
/// each parent (`mixins` in order, then `is_a`) followed immediately by that
/// parent's own ancestors, deduplicated by first occurrence.
///
/// Verified against `upstream_ancestors`, a transcription of upstream
/// `Transformer._class_derivation_ancestors` (see the model's comment for what
/// is modelled). With `pg = parent_graph(graph)`:
/// - `Ok(order)`: upstream returns a dictionary whose keys are exactly `order`,
///   in the same order (`upstream_returns`). Hence `order` is duplicate-free,
///   excludes `root`, holds exactly the proper ancestors of `root`
///   (closure and minimality), and no ancestor of `root` lies on a cycle.
/// - `Err(Cycle(c))`: `c` is an ancestor of `root` and of itself, and upstream
///   recurses until `RecursionError` whatever the recursion limit.
/// - `Err(MissingParent(id))`: upstream raises `KeyError` for that same parent
///   reference (the first one its depth-first walk meets).
///
/// Upstream's three outcomes exclude one another
/// (`lemma_upstream_returns_unique`), so the result is upstream's.
///
/// Also: terminates in O(V + E) time (each node is entered once, even on
/// diamonds), and never panics or indexes out of bounds when
/// `graph_valid(graph@)` and `root < graph.len()`. Upstream's recursion runs
/// on an explicit stack of frames (one per active call, so at most one per
/// node), not on the Rust call stack: an ancestor chain of any depth cannot
/// overflow it.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        graph_valid(graph@),
        (root as int) < graph@.len(),
    ensures
        match res {
            Ok(order) =>
                upstream_returns(parent_graph(graph@), root, order@)
                && no_duplicates(order@)
                && order@.len() < graph@.len()
                && (forall|i: int| 0 <= i < order@.len() ==> (order@[i] as int) < graph@.len() && order@[i] != root)
                && (forall|x: usize| order@.contains(x) <==> reaches(parent_graph(graph@), root, x))
                && acyclic_from(parent_graph(graph@), root)
                && node_edges_in_order(graph@[root as int], order@)
                && (forall|i: int| 0 <= i < order@.len() ==> node_edges_in_order(graph@[order@[i] as int], order@)),
            Err(InheritanceError::Cycle(c)) =>
                (c as int) < graph@.len()
                && reaches(parent_graph(graph@), root, c)
                && reaches(parent_graph(graph@), c, c)
                && upstream_diverges(parent_graph(graph@), root),
            Err(InheritanceError::MissingParent(id)) =>
                upstream_key_error(parent_graph(graph@), root, id),
        },
))]
pub(crate) fn resolve_ancestors(
    graph: &[ClassParents],
    root: usize,
) -> Result<Vec<usize>, InheritanceError> {
    let n = graph.len();
    let mut state: Vec<VisitState> = Vec::with_capacity(n);
    let mut i: usize = 0;
    while i < n {
        #[cfg(verus_keep_ghost)]
        invariant([init_state_inv(state.view(), i, n, graph.view().len())]);
        #[cfg(verus_keep_ghost)]
        decreases(n - i);

        state.push(VisitState::Unvisited);

        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_count_unvisited_all_unvisited(state@);
        }

        i += 1;
    }

    let mut order: Vec<usize> = Vec::new();
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost state_at_start = state@;
    }
    set_visit_state(&mut state, root, VisitState::Visiting);
    let mut stack: Vec<Frame> = Vec::new();
    stack.push(Frame {
        node: root,
        mixins_done: 0,
        is_a_done: false,
    });
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost mut entries: Seq<Seq<usize>> = seq![Seq::<usize>::empty()];
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(order@ =~= Seq::<usize>::empty());
        assert(stack@ =~= seq![Frame { node: root, mixins_done: 0, is_a_done: false }]);
        lemma_stack_init(graph@, root, state_at_start, state@);
    }

    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            stack_inv(graph@, root, state@, order@, stack@, entries),
        decreases count_unvisited(state@), stack_left(graph@, stack@), stack@.len(),
    ))]
    loop {
        let top = stack.len() - 1;
        let f = stack[top];
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost s0 = stack@;
            let ghost state0 = state@;
            let ghost order0 = order@;
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(frame_wf(graph@, stack@[top as int]));
            lemma_parent_graph_node(graph@, f.node);
        }
        match next_parent(&graph[f.node], f) {
            None => {
                // Every parent handled: the call returns to the one below.
                set_visit_state(&mut state, f.node, VisitState::Visited);
                stack.pop();
                if stack.is_empty() {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_stack_done(graph@, root, state0, state@, order@, s0, entries);
                    }
                    return Ok(order);
                }
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(stack@ =~= s0.drop_last());
                    lemma_stack_return(graph@, root, state0, state@, order@, s0, entries);
                    entries = entries.drop_last();
                }
            }
            Some((edge, g)) => {
                stack[top] = g;
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(stack@ =~= s0.update(top as int, g));
                    lemma_parent_edge_valid(graph@, f.node, frame_done(f));
                }
                match edge {
                    ParentRef::Missing(id) => {
                        #[cfg(verus_keep_ghost)]
                        proof! {
                            lemma_stack_key_error(graph@, root, state@, order@, s0, entries, id);
                        }
                        return Err(InheritanceError::MissingParent(id));
                    }
                    ParentRef::Node(p) => match state[p] {
                        VisitState::Visiting => {
                            #[cfg(verus_keep_ghost)]
                            proof! {
                                lemma_stack_cycle(graph@, root, state@, order@, s0, entries, p);
                            }
                            return Err(InheritanceError::Cycle(p));
                        }
                        VisitState::Visited => {
                            #[cfg(verus_keep_ghost)]
                            proof! {
                                lemma_stack_skip(graph@, root, state@, order@, s0, entries, g, p);
                            }
                        }
                        VisitState::Unvisited => {
                            // A call on `p`: upstream's `ancestors[parent] = ...`,
                            // then its recursion.
                            set_visit_state(&mut state, p, VisitState::Visiting);
                            order.push(p);
                            stack.push(Frame {
                                node: p,
                                mixins_done: 0,
                                is_a_done: false,
                            });
                            #[cfg(verus_keep_ghost)]
                            proof! {
                                lemma_stack_descend(graph@, root, state0, state@, order0, s0, entries, g, p);
                                entries = entries.push(order@);
                            }
                        }
                    },
                }
            }
        }
    }
}

/// `table[k]` is the index of the first class derivation named `k`, as
/// upstream `_find_class_derivation_by_name` picks it.
#[cfg_attr(verus_keep_ghost, verus_spec(table =>
    requires
        names_bounded(decls@),
    ensures
        first_match(decls@, table@),
))]
fn first_match_table(decls: &[ClassDecl]) -> Vec<Option<usize>> {
    let n = decls.len();
    let mut table: Vec<Option<usize>> = Vec::with_capacity(n);
    let mut i: usize = 0;
    while i < n {
        #[cfg(verus_keep_ghost)]
        invariant([table_init_inv(decls.view(), table.view(), i, n)]);
        #[cfg(verus_keep_ghost)]
        decreases(n - i);

        table.push(None);
        i += 1;
    }

    let mut i: usize = 0;
    while i < n {
        #[cfg(verus_keep_ghost)]
        invariant([table_fill_inv(decls.view(), table.view(), i, n)]);
        #[cfg(verus_keep_ghost)]
        decreases(n - i);

        // PARITY: upstream returns the first match, so a later derivation with
        // the same name never displaces an earlier one.
        let k = decls[i].name;
        if table[k].is_none() {
            table[k] = Some(i);
        }

        #[cfg(verus_keep_ghost)]
        proof! {
            let cds = named_classes(decls@);
            assert(cds.take(i + 1).drop_last() =~= cds.take(i as int));
            assert(cds.take(i + 1).last() == named_class(decls@[i as int]));
        }
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(named_classes(decls@).take(n as int) =~= named_classes(decls@));
    }
    table
}

/// The edge for parent name `p`: the first class derivation named `p`, or
/// missing (carrying `p`) when none is.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        names_bounded(decls@),
        first_match(decls@, table@),
    ensures
        r == resolve_name(named_classes(decls@), p),
        edge_valid(r, decls@.len()),
))]
fn resolve_parent(decls: &[ClassDecl], table: &Vec<Option<usize>>, p: usize) -> ParentRef {
    #[cfg(verus_keep_ghost)]
    proof! {
        let cds = named_classes(decls@);
        lemma_find_first(cds, p);
        if let Some(i) = find_first(cds, p) {
            assert(cds[i as int].name == decls@[i as int].name);
        }
    }
    if p < decls.len() {
        match table[p] {
            Some(i) => ParentRef::Node(i),
            None => ParentRef::Missing(p),
        }
    } else {
        // Every derivation's name id is below `decls.len()`, so none has this one.
        ParentRef::Missing(p)
    }
}

/// The parent edges of `d`: `mixins` in order, then `is_a`, each resolved by name.
#[allow(clippy::ptr_arg)]
#[cfg_attr(verus_keep_ghost, verus_spec(cp =>
    requires
        names_bounded(decls@),
        first_match(decls@, table@),
    ensures
        upstream_parents(cp.mixins@, cp.is_a)
            == resolve_names(named_classes(decls@), named_parents(named_class(*d))),
        class_parents_valid(cp, decls@.len()),
))]
fn decl_edges(decls: &[ClassDecl], table: &Vec<Option<usize>>, d: &ClassDecl) -> ClassParents {
    let m = d.mixins.len();
    let mut mixins: Vec<ParentRef> = Vec::with_capacity(m);
    let mut j: usize = 0;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(mixins@ =~= resolve_names(named_classes(decls@), d.mixins@.take(0)));
    }
    while j < m {
        #[cfg(verus_keep_ghost)]
        invariant([edges_loop_inv(
            decls.view(),
            table.view(),
            mixins.view(),
            d.mixins.view(),
            j,
            m,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(m - j);

        let r = resolve_parent(decls, table, d.mixins[j]);
        mixins.push(r);

        #[cfg(verus_keep_ghost)]
        proof! {
            let cds = named_classes(decls@);
            assert(d.mixins@.take(j + 1) =~= d.mixins@.take(j as int).push(d.mixins@[j as int]));
            assert(mixins@ =~= resolve_names(cds, d.mixins@.take(j + 1)));
        }
        j += 1;
    }
    // A `match`, not `Option::map`: Verus cannot pass `resolve_parent`'s
    // precondition into a closure here.
    #[allow(clippy::manual_map)]
    let is_a = match d.is_a {
        Some(p) => Some(resolve_parent(decls, table, p)),
        None => None,
    };

    #[cfg(verus_keep_ghost)]
    proof! {
        let cds = named_classes(decls@);
        assert(d.mixins@.take(m as int) =~= d.mixins@);
        if let Some(p) = d.is_a {
            assert(mixins@.push(resolve_name(cds, p)) =~= resolve_names(cds, d.mixins@.push(p)));
        }
    }
    ClassParents { mixins, is_a }
}

/// The inheritance graph upstream walks: node `i < decls.len()` is `decls[i]`,
/// node `decls.len()` is `root`, and each parent name is an edge to the first
/// derivation of that name (never to the root node) or a missing edge.
#[cfg_attr(verus_keep_ghost, verus_spec(graph =>
    requires
        names_bounded(decls@),
    ensures
        graph@.len() == decls@.len() + 1,
        graph_valid(graph@),
        parent_graph(graph@) == named_graph(named_classes(decls@), named_class(*root)),
))]
fn build_graph(decls: &[ClassDecl], root: &ClassDecl) -> Vec<ClassParents> {
    let table = first_match_table(decls);
    let n = decls.len();
    let mut graph: Vec<ClassParents> = Vec::with_capacity(n);
    let mut i: usize = 0;
    while i < n {
        #[cfg(verus_keep_ghost)]
        invariant([graph_loop_inv(
            decls.view(),
            root,
            table.view(),
            graph.view(),
            i,
            n,
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(n - i);

        graph.push(decl_edges(decls, &table, &decls[i]));
        i += 1;
    }
    graph.push(decl_edges(decls, &table, root));

    #[cfg(verus_keep_ghost)]
    proof! {
        let pg = named_graph(named_classes(decls@), named_class(*root));
        assert(parent_graph(graph@) =~= pg);
        assert forall|u: int| 0 <= u < graph@.len() implies class_parents_valid(graph@[u], graph@.len()) by {
            let cp = graph@[u];
            assert(class_parents_valid(cp, n as nat));
            assert forall|t: int| 0 <= t < cp.mixins@.len() implies edge_valid(cp.mixins@[t], graph@.len()) by {
                assert(edge_valid(cp.mixins@[t], n as nat));
            };
        };
    }
    graph
}

/// All `is_a` / `mixins` ancestors of `root`, resolved by name against `decls`
/// exactly as upstream `Transformer._class_derivation_ancestors` resolves them
/// with `_find_class_derivation_by_name`: returns the derivation indices, one
/// per dictionary key, in upstream's insertion order.
///
/// `root` is the `cd` upstream is handed; it need not be in `decls`, and only
/// its parents are read. Every parent name, the root's included, is looked up
/// in `decls`, first match, so a walk that comes back to the root's own name
/// continues from the first derivation of that name.
///
/// Verified against `named_ancestors`, the name-level transcription (see the
/// model's comment), with `cds = named_classes(decls)`:
/// - `Ok(order)`: upstream returns a dictionary whose keys are the names of
///   `order`, in that order, and whose value for each key is the derivation at
///   that index (each is the first of its name). `order` has no duplicates.
/// - `Err(Cycle(c))`: upstream recurses until `RecursionError` whatever the
///   recursion limit; `c < decls.len()` indexes a derivation that is its own
///   ancestor (following parent names, each to the first derivation of that
///   name). Upstream's `RecursionError` names no derivation, so which one on
///   the cycle `c` is has nothing upstream to match.
/// - `Err(MissingParent(name))`: upstream raises `KeyError` for the parent
///   name `name` (the first missing one its walk meets).
///
/// The caller interns names: equal names must get equal ids, and every
/// derivation's name id must be below `decls.len()` (true when derivation
/// names are interned first, densely).
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        names_bounded(decls@),
    ensures
        match res {
            Ok(order) =>
                named_returns(named_classes(decls@), named_class(*root),
                    key_names(named_classes(decls@), order@))
                && all_first(named_classes(decls@), order@)
                && no_duplicates(order@),
            Err(InheritanceError::Cycle(c)) =>
                (c as int) < decls@.len()
                && reaches(named_graph(named_classes(decls@), named_class(*root)), c, c)
                && named_diverges(named_classes(decls@), named_class(*root)),
            Err(InheritanceError::MissingParent(name)) =>
                named_key_error(named_classes(decls@), named_class(*root), name),
        },
))]
pub fn resolve_named_ancestors(
    decls: &[ClassDecl],
    root: &ClassDecl,
) -> Result<Vec<usize>, InheritanceError> {
    let graph = build_graph(decls, root);
    let root_idx = decls.len();
    let res = resolve_ancestors(graph.as_slice(), root_idx);

    #[cfg(verus_keep_ghost)]
    proof! {
        let cds = named_classes(decls@);
        let cd = named_class(*root);
        let pg = named_graph(cds, cd);
        assert(class_at(cds, cd, root_idx as int) == cd);
        match &res {
            Ok(order) => {
                let d = choose|d: nat| upstream_ancestors(pg, root_idx, d) == UpstreamResult::Returns(order@);
                lemma_simulates_ancestors(cds, cd, root_idx, d);
            },
            Err(InheritanceError::Cycle(c)) => {
                let path = choose|path: Seq<usize>|
                    path.len() >= 2 && path[0] == root_idx && path.last() == *c && #[trigger] edge_path(pg, path);
                lemma_named_graph_path(cds, cd, path);
                assert forall|d: nat| named_ancestors(cds, cd, d) == NamedResult::RecursionError by {
                    lemma_simulates_ancestors(cds, cd, root_idx, d);
                };
            },
            Err(InheritanceError::MissingParent(name)) => {
                let d = choose|d: nat| upstream_ancestors(pg, root_idx, d) == UpstreamResult::KeyError(*name);
                lemma_simulates_ancestors(cds, cd, root_idx, d);
            },
        }
    }
    res
}

// ---------------------------------------------------------------------------
// Interning: from the class derivations' names to the `ClassDecl`s above.
//
// `resolve_named_ancestors` takes names as integer ids. `resolve_ancestors_by_name`
// takes them as strings: it interns them with the verified `Interner` (equal
// strings, equal ids; the derivations' own names first, so the `i`-th gets an
// id no greater than `i`) and maps the missing parent's id back to its name.
// Upstream's walk only ever compares names for equality, and ids are equal
// exactly when the names are, so the walk over ids is the walk over names.
// ---------------------------------------------------------------------------

/// One class derivation's names as upstream reads them, before interning.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DeclNames<'a> {
    /// `cd.name`.
    pub name: &'a str,
    /// `cd.mixins`, in order (empty when unset).
    pub mixins: &'a [String],
    /// `cd.is_a`, as written: `Some("")` is kept here and dropped by interning.
    pub is_a: Option<&'a str>,
}

/// What [`resolve_ancestors_by_name`] reports where upstream raises.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NamedInheritanceError<'a> {
    /// Upstream recurses until `RecursionError`; the index of a class
    /// derivation on the cycle.
    Cycle(usize),
    /// Upstream raises `KeyError` for this parent name.
    MissingParent(&'a str),
}

crate::verus_only! {
    /// `nm[id]` is `s`: the interner gave `s` the id `id`.
    pub open spec fn interned_id(nm: Seq<Seq<char>>, id: usize, s: Seq<char>) -> bool {
        (id as int) < nm.len() && nm[id as int] == s
    }

    /// `d` is `raw` with every name replaced by its id in `nm`, and with `is_a`
    /// dropped where upstream's `if cd.is_a` is false (unset or `""`).
    pub open spec fn interned_decl(nm: Seq<Seq<char>>, raw: DeclNames, d: ClassDecl) -> bool {
        &&& interned_id(nm, d.name, raw.name@)
        &&& d.mixins@.len() == raw.mixins@.len()
        &&& forall|j: int| 0 <= j < d.mixins@.len() ==> interned_id(nm, #[trigger] d.mixins@[j], raw.mixins@[j]@)
        &&& match raw.is_a {
            Some(p) => if p@.len() == 0 {
                d.is_a is None
            } else {
                match d.is_a {
                    Some(q) => interned_id(nm, q, p@),
                    None => false,
                }
            },
            None => d.is_a is None,
        }
    }

    /// `decls` and `rd` are `raw` and `root` interned with the names `nm`, which
    /// are distinct: two ids are equal exactly when their names are.
    pub open spec fn interning(
        nm: Seq<Seq<char>>,
        raw: Seq<DeclNames>,
        root: DeclNames,
        decls: Seq<ClassDecl>,
        rd: ClassDecl,
    ) -> bool {
        &&& distinct_names(nm)
        &&& decls.len() == raw.len()
        &&& forall|i: int| 0 <= i < decls.len() ==> interned_decl(nm, raw[i], #[trigger] decls[i])
        &&& interned_decl(nm, root, rd)
    }

    /// `b` extends `a`.
    pub open spec fn names_grow(a: Seq<Seq<char>>, b: Seq<Seq<char>>) -> bool {
        a.len() <= b.len() && forall|k: int| 0 <= k < a.len() ==> #[trigger] b[k] == a[k]
    }

    proof fn lemma_names_with_grows(a: Seq<Seq<char>>, s: Seq<char>)
        ensures
            names_grow(a, names_with(a, s)),
    {
    }

    proof fn lemma_interned_decl_grows(a: Seq<Seq<char>>, b: Seq<Seq<char>>, raw: DeclNames, d: ClassDecl)
        requires
            names_grow(a, b),
            interned_decl(a, raw, d),
        ensures
            interned_decl(b, raw, d),
    {
        assert forall|j: int| 0 <= j < d.mixins@.len() implies interned_id(b, #[trigger] d.mixins@[j], raw.mixins@[j]@) by {
            assert(interned_id(a, d.mixins@[j], raw.mixins@[j]@));
        };
    }

    /// Every parent name of an interned derivation has an id.
    proof fn lemma_interned_parents(nm: Seq<Seq<char>>, raw: DeclNames, d: ClassDecl, x: usize)
        requires
            interned_decl(nm, raw, d),
            named_parents(named_class(d)).contains(x),
        ensures
            (x as int) < nm.len(),
    {
        let ps = named_parents(named_class(d));
        let j = choose|j: int| 0 <= j < ps.len() && ps[j] == x;
        if j < d.mixins@.len() {
            assert(interned_id(nm, d.mixins@[j], raw.mixins@[j]@));
        }
    }

    /// A `KeyError` from upstream's loop over `ps` names one of `ps` or a parent of a derivation.
    proof fn lemma_loop_key_error_is_parent(cds: Seq<NamedClass>, ps: Seq<usize>, d: nat, id: usize)
        requires
            cds.len() <= usize::MAX,
            named_loop(cds, ps, d) == NamedResult::KeyError(id),
        ensures
            ps.contains(id) || exists|i: int| 0 <= i < cds.len() && #[trigger] named_parents(cds[i]).contains(id),
        decreases d, ps.len(),
    {
        if ps.len() > 0 {
            if let NamedResult::KeyError(e) = named_loop(cds, ps.drop_last(), d) {
                lemma_loop_key_error_is_parent(cds, ps.drop_last(), d, id);
                if ps.drop_last().contains(id) {
                    let j = choose|j: int| 0 <= j < ps.drop_last().len() && ps.drop_last()[j] == id;
                    assert(ps[j] == id);
                }
            } else if let NamedResult::Returns(_) = named_loop(cds, ps.drop_last(), d) {
                match find_first(cds, ps.last()) {
                    None => {
                        assert(ps[ps.len() - 1] == id);
                    },
                    Some(i) => {
                        lemma_find_first(cds, ps.last());
                        assert(named_ancestors(cds, cds[i as int], d) == NamedResult::KeyError(id));
                        assert(d > 0);
                        assert(named_loop(cds, named_parents(cds[i as int]), (d - 1) as nat) == NamedResult::KeyError(id));
                        lemma_loop_key_error_is_parent(cds, named_parents(cds[i as int]), (d - 1) as nat, id);
                        if named_parents(cds[i as int]).contains(id) {
                            assert(0 <= i < cds.len() && named_parents(cds[i as int]).contains(id));
                        }
                    },
                }
            }
        }
    }

    /// Upstream raises `KeyError` only for a parent name of the root or of a derivation.
    proof fn lemma_key_error_is_parent(cds: Seq<NamedClass>, cd: NamedClass, id: usize)
        requires
            cds.len() <= usize::MAX,
            named_key_error(cds, cd, id),
        ensures
            named_parents(cd).contains(id) || exists|i: int| 0 <= i < cds.len() && #[trigger] named_parents(cds[i]).contains(id),
    {
        let d = choose|d: nat| named_ancestors(cds, cd, d) == NamedResult::KeyError(id);
        lemma_loop_key_error_is_parent(cds, named_parents(cd), (d - 1) as nat, id);
    }
}

/// `d` with its name id `name` and its parents' names interned.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    requires
        old(interner).wf(),
        interned_id(old(interner).spec_names(), name, d.name@),
    ensures
        final(interner).wf(),
        names_grow(old(interner).spec_names(), final(interner).spec_names()),
        interned_decl(final(interner).spec_names(), *d, r),
        r.name == name,
))]
fn intern_parents<'a>(interner: &mut Interner<'a>, d: &DeclNames<'a>, name: usize) -> ClassDecl {
    let ms: &'a [String] = d.mixins;
    let m = ms.len();
    let mut mixins: Vec<usize> = Vec::with_capacity(m);
    let mut j: usize = 0;
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost nm0 = interner.spec_names();
    }
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            interner.wf(),
            names_grow(nm0, interner.spec_names()),
            interned_id(nm0, name, d.name@),
            ms@ == d.mixins@,
            m == ms@.len(),
            j <= m,
            mixins@.len() == j,
            forall|k: int| 0 <= k < j ==> interned_id(interner.spec_names(), #[trigger] mixins@[k], ms@[k]@),
        decreases m - j,
    ))]
    while j < m {
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm1 = interner.spec_names();
        }
        let id = interner.intern(ms[j].as_str());
        mixins.push(id);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_names_with_grows(nm1, ms@[j as int]@);
            assert forall|k: int| 0 <= k < j + 1 implies interned_id(interner.spec_names(), #[trigger] mixins@[k], ms@[k]@) by {
                if k < j {
                    assert(interned_id(nm1, mixins@[k], ms@[k]@));
                }
            };
        }
        j += 1;
    }
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost nm2 = interner.spec_names();
    }
    // PARITY: upstream builds `[cd.is_a] if cd.is_a else []`, so an empty
    // `is_a` means no parent. Mixins get no such test: an empty mixin name is
    // looked up, and missing.
    let is_a = match d.is_a {
        Some(p) => {
            if p.is_empty() {
                None
            } else {
                Some(interner.intern(p))
            }
        }
        None => None,
    };
    #[cfg(verus_keep_ghost)]
    proof! {
        if let Some(p) = d.is_a {
            if p@.len() != 0 {
                lemma_names_with_grows(nm2, p@);
            }
        }
        let r = ClassDecl { name, mixins, is_a };
        assert forall|k: int| 0 <= k < r.mixins@.len()
            implies interned_id(interner.spec_names(), #[trigger] r.mixins@[k], d.mixins@[k]@)
        by {
            assert(interned_id(nm2, mixins@[k], ms@[k]@));
        };
    }
    ClassDecl { name, mixins, is_a }
}

/// The class derivations `all` and the root, with every name interned: the
/// derivations' own names first, in order, so the `i`-th derivation's name id
/// is at most `i` (and below `all.len()`, as [`resolve_named_ancestors`]
/// requires), then each one's parents, then the root's names.
#[cfg_attr(verus_keep_ghost, verus_spec(r =>
    ensures
        r.2.wf(),
        interning(r.2.spec_names(), all@, *root, r.0@, r.1),
        forall|i: int| 0 <= i < r.0@.len() ==> (#[trigger] r.0@[i].name as int) <= i,
        names_bounded(r.0@),
))]
pub fn intern_decls<'a>(
    all: &[DeclNames<'a>],
    root: &DeclNames<'a>,
) -> (Vec<ClassDecl>, ClassDecl, Interner<'a>) {
    let n = all.len();
    let mut interner = Interner::with_capacity(n);
    let mut name_ids: Vec<usize> = Vec::with_capacity(n);
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            interner.wf(),
            n == all@.len(),
            i <= n,
            name_ids@.len() == i,
            interner.spec_names().len() <= i,
            forall|j: int| 0 <= j < i ==> (#[trigger] name_ids@[j] as int) <= j
                && interned_id(interner.spec_names(), name_ids@[j], all@[j].name@),
        decreases n - i,
    ))]
    while i < n {
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm1 = interner.spec_names();
        }
        let id = interner.intern(all[i].name);
        name_ids.push(id);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_names_with_grows(nm1, all@[i as int].name@);
            assert forall|j: int| 0 <= j < i + 1 implies (#[trigger] name_ids@[j] as int) <= j
                && interned_id(interner.spec_names(), name_ids@[j], all@[j].name@)
            by {
                if j < i {
                    assert(interned_id(nm1, name_ids@[j], all@[j].name@));
                }
            };
        }
        i += 1;
    }

    let mut decls: Vec<ClassDecl> = Vec::with_capacity(n);
    let mut i: usize = 0;
    #[cfg_attr(verus_keep_ghost, verus_spec(
        invariant
            interner.wf(),
            n == all@.len(),
            i <= n,
            name_ids@.len() == n,
            decls@.len() == i,
            forall|j: int| 0 <= j < n ==> (#[trigger] name_ids@[j] as int) <= j
                && interned_id(interner.spec_names(), name_ids@[j], all@[j].name@),
            forall|j: int| 0 <= j < i ==> interned_decl(interner.spec_names(), all@[j], #[trigger] decls@[j])
                && decls@[j].name == name_ids@[j],
        decreases n - i,
    ))]
    while i < n {
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm1 = interner.spec_names();
        }
        let d = intern_parents(&mut interner, &all[i], name_ids[i]);
        decls.push(d);
        #[cfg(verus_keep_ghost)]
        proof! {
            let nm2 = interner.spec_names();
            assert forall|j: int| 0 <= j < n implies (#[trigger] name_ids@[j] as int) <= j
                && interned_id(nm2, name_ids@[j], all@[j].name@)
            by {
                assert(interned_id(nm1, name_ids@[j], all@[j].name@));
            };
            assert forall|j: int| 0 <= j < i + 1 implies interned_decl(nm2, all@[j], #[trigger] decls@[j])
                && decls@[j].name == name_ids@[j]
            by {
                if j < i {
                    lemma_interned_decl_grows(nm1, nm2, all@[j], decls@[j]);
                }
            };
        }
        i += 1;
    }

    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost nm1 = interner.spec_names();
    }
    let root_name = interner.intern(root.name);
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost nm2 = interner.spec_names();
    }
    let rd = intern_parents(&mut interner, root, root_name);
    #[cfg(verus_keep_ghost)]
    proof! {
        let nm3 = interner.spec_names();
        lemma_names_with_grows(nm1, root.name@);
        assert forall|j: int| 0 <= j < n implies interned_decl(nm3, all@[j], #[trigger] decls@[j]) by {
            lemma_interned_decl_grows(nm1, nm2, all@[j], decls@[j]);
            lemma_interned_decl_grows(nm2, nm3, all@[j], decls@[j]);
        };
        interner.lemma_distinct();
        assert forall|j: int| 0 <= j < decls@.len() implies (#[trigger] decls@[j].name as int) < decls@.len() by {
            assert(decls@[j].name == name_ids@[j]);
        };
    }
    (decls, rd, interner)
}

/// All `is_a` / `mixins` ancestors of `root` among the class derivations `all`,
/// by name, as upstream `Transformer._class_derivation_ancestors` finds them
/// with `_find_class_derivation_by_name`: the derivation indices, one per
/// dictionary key, in upstream's insertion order.
///
/// Interns the names ([`intern_decls`]) and runs [`resolve_named_ancestors`].
/// Proved: there are distinct names `nm` and an interning `decls`, `rd` of
/// `all` and `root` under them (each id is the index of its name in `nm`; an
/// empty `is_a` is no parent) such that
/// - `Ok(order)`: upstream returns a dictionary whose keys are the names of
///   `order` (each derivation the first of its name), in that order;
/// - `Err(Cycle(c))`: upstream recurses until `RecursionError` whatever the
///   recursion limit; `c` indexes a derivation of `all` that is its own
///   ancestor;
/// - `Err(MissingParent(name))`: upstream raises `KeyError` for the parent
///   named `name`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    ensures
        exists|nm: Seq<Seq<char>>, decls: Seq<ClassDecl>, rd: ClassDecl|
            #[trigger] interning(nm, all@, *root, decls, rd)
            && match res {
                Ok(order) =>
                    named_returns(named_classes(decls), named_class(rd), key_names(named_classes(decls), order@))
                    && all_first(named_classes(decls), order@)
                    && no_duplicates(order@),
                Err(NamedInheritanceError::Cycle(c)) =>
                    (c as int) < all@.len()
                    && reaches(named_graph(named_classes(decls), named_class(rd)), c, c)
                    && named_diverges(named_classes(decls), named_class(rd)),
                Err(NamedInheritanceError::MissingParent(name)) =>
                    exists|id: usize| interned_id(nm, id, name@)
                        && #[trigger] named_key_error(named_classes(decls), named_class(rd), id),
            },
))]
pub fn resolve_ancestors_by_name<'a>(
    all: &[DeclNames<'a>],
    root: &DeclNames<'a>,
) -> Result<Vec<usize>, NamedInheritanceError<'a>> {
    let (decls, rd, interner) = intern_decls(all, root);
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost nm = interner.spec_names();
    }
    match resolve_named_ancestors(&decls, &rd) {
        Ok(order) => {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(interning(nm, all@, *root, decls@, rd));
            }
            Ok(order)
        }
        Err(InheritanceError::Cycle(c)) => {
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(interning(nm, all@, *root, decls@, rd));
            }
            Err(NamedInheritanceError::Cycle(c))
        }
        Err(InheritanceError::MissingParent(id)) => {
            #[cfg(verus_keep_ghost)]
            proof! {
                let cds = named_classes(decls@);
                lemma_key_error_is_parent(cds, named_class(rd), id);
                if named_parents(named_class(rd)).contains(id) {
                    lemma_interned_parents(nm, *root, rd, id);
                } else {
                    let i = choose|i: int| 0 <= i < cds.len() && #[trigger] named_parents(cds[i]).contains(id);
                    assert(cds[i] == named_class(decls@[i]));
                    lemma_interned_parents(nm, all@[i], decls@[i], id);
                }
            }
            let name = interner.name(id);
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(interned_id(nm, id, name@));
                assert(interning(nm, all@, *root, decls@, rd));
            }
            Err(NamedInheritanceError::MissingParent(name))
        }
    }
}

// ---------------------------------------------------------------------------
// Many roots against one list: the interned names and the graph built once.
//
// `resolve_ancestors_by_name` interns every name and builds the whole graph for
// each root, so resolving every derivation of a list costs time quadratic in
// its length. `AncestorIndex` interns the list's names and builds its nodes
// once; `resolve` interns only the root's names (the interner keeps them, which
// changes no id it gave before) and adds the root's node for the walk. It is
// proved to answer as `resolve_ancestors_by_name` is: against an interning of
// the whole list and the root.
// ---------------------------------------------------------------------------

/// The class derivations of a list, with their names interned and their
/// inheritance graph built once, for resolving the ancestors of many roots
/// against that list ([`AncestorIndex::resolve`]).
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct AncestorIndex<'a> {
    decls: Vec<ClassDecl>,
    table: Vec<Option<usize>>,
    /// Node `i` is `decls[i]`; `resolve` adds the root's node after them for its walk.
    graph: Vec<ClassParents>,
    interner: Interner<'a>,
    /// The list the index was built from.
    #[cfg(verus_keep_ghost_body)]
    all: Ghost<Seq<DeclNames<'a>>>,
}

crate::verus_only! {
    /// `graph` is the nodes of the derivations `decls`, each pointing into `decls`.
    pub open spec fn decl_nodes(decls: Seq<ClassDecl>, graph: Seq<ClassParents>) -> bool {
        graph.len() == decls.len()
            && forall|u: int| 0 <= u < graph.len()
                ==> upstream_parents(#[trigger] graph[u].mixins@, graph[u].is_a)
                    == resolve_names(named_classes(decls), named_parents(named_classes(decls)[u]))
                    && class_parents_valid(graph[u], decls.len())
    }

    impl<'a> AncestorIndex<'a> {
        /// The list the index was built from.
        pub closed spec fn spec_all(&self) -> Seq<DeclNames<'a>> {
            self.all@
        }

        /// The list's names are interned and its nodes built.
        pub closed spec fn wf(&self) -> bool {
            &&& self.interner.wf()
            &&& self.decls@.len() == self.all@.len()
            &&& forall|i: int| 0 <= i < self.decls@.len()
                ==> interned_decl(self.interner.spec_names(), self.all@[i], #[trigger] self.decls@[i])
            &&& names_bounded(self.decls@)
            &&& first_match(self.decls@, self.table@)
            &&& decl_nodes(self.decls@, self.graph@)
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<'a> AncestorIndex<'a> {
    /// Intern the names of `all` and build their nodes.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
            r.wf(),
            r.spec_all() == all@,
    ))]
    pub fn new(all: &[DeclNames<'a>]) -> AncestorIndex<'a> {
        // A root with no parents, whose name is interned last: it adds nothing
        // the walk of another root reads.
        let none: &'a [String] = &[];
        let (decls, _, interner) = intern_decls(
            all,
            &DeclNames {
                name: "",
                mixins: none,
                is_a: None,
            },
        );
        let table = first_match_table(&decls);
        let n = decls.len();
        let mut graph: Vec<ClassParents> = Vec::with_capacity(n);
        let mut i: usize = 0;
        #[cfg_attr(verus_keep_ghost, verus_spec(
            invariant
                i <= n,
                n == decls@.len(),
                names_bounded(decls@),
                first_match(decls@, table@),
                graph@.len() == i,
                forall|u: int| 0 <= u < i
                    ==> upstream_parents(#[trigger] graph@[u].mixins@, graph@[u].is_a)
                        == resolve_names(named_classes(decls@), named_parents(named_classes(decls@)[u]))
                        && class_parents_valid(graph@[u], decls@.len()),
            decreases n - i,
        ))]
        while i < n {
            graph.push(decl_edges(&decls, &table, &decls[i]));
            #[cfg(verus_keep_ghost)]
            proof! {
                assert(named_classes(decls@)[i as int] == named_class(decls@[i as int]));
            }
            i += 1;
        }
        #[cfg(verus_keep_ghost)]
        proof_with! { all: Ghost(all@) }
        AncestorIndex {
            decls,
            table,
            graph,
            interner,
        }
    }

    /// The ancestors of `root` among the list the index was built from, as
    /// [`resolve_ancestors_by_name`] returns them for that list: proved with
    /// the same postcondition, against an interning of the list and `root`.
    ///
    /// Linear in the size of `root`'s ancestry and in the length of the list
    /// (the walk marks each derivation unvisited first), with no interning of
    /// the list's names and no rebuilding of its nodes.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).wf(),
        ensures
            final(self).wf(),
            final(self).spec_all() == old(self).spec_all(),
            exists|nm: Seq<Seq<char>>, decls: Seq<ClassDecl>, rd: ClassDecl|
                #[trigger] interning(nm, final(self).spec_all(), *root, decls, rd)
                && match res {
                    Ok(order) =>
                        named_returns(named_classes(decls), named_class(rd), key_names(named_classes(decls), order@))
                        && all_first(named_classes(decls), order@)
                        && no_duplicates(order@),
                    Err(NamedInheritanceError::Cycle(c)) =>
                        (c as int) < final(self).spec_all().len()
                        && reaches(named_graph(named_classes(decls), named_class(rd)), c, c)
                        && named_diverges(named_classes(decls), named_class(rd)),
                    Err(NamedInheritanceError::MissingParent(name)) =>
                        exists|id: usize| interned_id(nm, id, name@)
                            && #[trigger] named_key_error(named_classes(decls), named_class(rd), id),
                },
    ))]
    pub fn resolve(
        &mut self,
        root: &DeclNames<'a>,
    ) -> Result<Vec<usize>, NamedInheritanceError<'a>> {
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm0 = self.interner.spec_names();
            let ghost graph0 = self.graph@;
        }
        let root_name = self.interner.intern(root.name);
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm1 = self.interner.spec_names();
        }
        let rd = intern_parents(&mut self.interner, root, root_name);
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost nm = self.interner.spec_names();
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_names_with_grows(nm0, root.name@);
            assert forall|i: int| 0 <= i < self.decls@.len()
                implies interned_decl(nm, self.all@[i], #[trigger] self.decls@[i])
            by {
                lemma_interned_decl_grows(nm0, nm1, self.all@[i], self.decls@[i]);
                lemma_interned_decl_grows(nm1, nm, self.all@[i], self.decls@[i]);
            };
            self.interner.lemma_distinct();
            assert(interning(nm, self.all@, *root, self.decls@, rd));
        }
        let n = self.decls.len();
        let edges = decl_edges(&self.decls, &self.table, &rd);
        self.graph.push(edges);
        #[cfg(verus_keep_ghost)]
        proof! {
            let cds = named_classes(self.decls@);
            let pg = named_graph(cds, named_class(rd));
            assert(parent_graph(self.graph@) =~= pg) by {
                assert forall|u: int| 0 <= u < self.graph@.len()
                    implies #[trigger] parent_graph(self.graph@)[u] == pg[u]
                by {
                    if u < n {
                        assert(self.graph@[u] == graph0[u]);
                        assert(class_at(cds, named_class(rd), u) == cds[u]);
                    }
                };
            };
            assert forall|u: int| 0 <= u < self.graph@.len()
                implies class_parents_valid(#[trigger] self.graph@[u], self.graph@.len())
            by {
                let cp = self.graph@[u];
                if u < n {
                    assert(cp == graph0[u]);
                }
                assert(class_parents_valid(cp, n as nat));
                assert forall|t: int| 0 <= t < cp.mixins@.len() implies edge_valid(cp.mixins@[t], self.graph@.len()) by {
                    assert(edge_valid(cp.mixins@[t], n as nat));
                };
            };
        }
        let res = resolve_ancestors(self.graph.as_slice(), n);
        self.graph.pop();
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(self.graph@ =~= graph0);
            let cds = named_classes(self.decls@);
            let cd = named_class(rd);
            let pg = named_graph(cds, cd);
            assert(class_at(cds, cd, n as int) == cd);
            match &res {
                Ok(order) => {
                    let d = choose|d: nat| upstream_ancestors(pg, n, d) == UpstreamResult::Returns(order@);
                    lemma_simulates_ancestors(cds, cd, n, d);
                },
                Err(InheritanceError::Cycle(c)) => {
                    let path = choose|path: Seq<usize>|
                        path.len() >= 2 && path[0] == n && path.last() == *c && #[trigger] edge_path(pg, path);
                    lemma_named_graph_path(cds, cd, path);
                    assert forall|d: nat| named_ancestors(cds, cd, d) == NamedResult::RecursionError by {
                        lemma_simulates_ancestors(cds, cd, n, d);
                    };
                },
                Err(InheritanceError::MissingParent(name)) => {
                    let d = choose|d: nat| upstream_ancestors(pg, n, d) == UpstreamResult::KeyError(*name);
                    lemma_simulates_ancestors(cds, cd, n, d);
                },
            }
        }
        match res {
            Ok(order) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(interning(nm, self.all@, *root, self.decls@, rd));
                    assert(named_returns(named_classes(self.decls@), named_class(rd), key_names(named_classes(self.decls@), order@)));
                    assert(all_first(named_classes(self.decls@), order@));
                    assert(no_duplicates(order@));
                }
                Ok(order)
            }
            Err(InheritanceError::Cycle(c)) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(interning(nm, self.all@, *root, self.decls@, rd));
                    assert((c as int) < self.all@.len());
                    assert(reaches(named_graph(named_classes(self.decls@), named_class(rd)), c, c));
                    assert(named_diverges(named_classes(self.decls@), named_class(rd)));
                }
                Err(NamedInheritanceError::Cycle(c))
            }
            Err(InheritanceError::MissingParent(id)) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    let cds = named_classes(self.decls@);
                    lemma_key_error_is_parent(cds, named_class(rd), id);
                    if named_parents(named_class(rd)).contains(id) {
                        lemma_interned_parents(nm, *root, rd, id);
                    } else {
                        let i = choose|i: int| 0 <= i < cds.len() && #[trigger] named_parents(cds[i]).contains(id);
                        assert(cds[i] == named_class(self.decls@[i]));
                        lemma_interned_parents(nm, self.all@[i], self.decls@[i], id);
                    }
                }
                let name = self.interner.name(id);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(interned_id(nm, id, name@));
                    assert(interning(nm, self.all@, *root, self.decls@, rd));
                    assert(named_key_error(named_classes(self.decls@), named_class(rd), id));
                }
                Err(NamedInheritanceError::MissingParent(name))
            }
        }
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    fn node(mixins: &[ParentRef], is_a: Option<ParentRef>) -> ClassParents {
        ClassParents {
            mixins: mixins.to_vec(),
            is_a,
        }
    }

    #[test]
    fn mixins_before_is_a_and_depth_first_order() {
        // G=0, P1=1 (is_a G), M=2, C=3 (mixins [M], is_a P1)
        let graph = vec![
            node(&[], None),
            node(&[], Some(ParentRef::Node(0))),
            node(&[], None),
            node(&[ParentRef::Node(2)], Some(ParentRef::Node(1))),
        ];
        assert_eq!(resolve_ancestors(&graph, 3), Ok(vec![2, 1, 0]));
    }

    #[test]
    fn diamond_deduplicates_preserving_first_occurrence() {
        // H=0, G=1 (is_a H), M1=2 (is_a G), M2=3 (is_a G), A=4 (mixins [M1, M2])
        let graph = vec![
            node(&[], None),
            node(&[], Some(ParentRef::Node(0))),
            node(&[], Some(ParentRef::Node(1))),
            node(&[], Some(ParentRef::Node(1))),
            node(&[ParentRef::Node(2), ParentRef::Node(3)], None),
        ];
        assert_eq!(resolve_ancestors(&graph, 4), Ok(vec![2, 1, 0, 3]));
    }

    #[test]
    fn self_loop_and_mutual_cycle_return_exact_cycle_node() {
        let self_loop = vec![node(&[], Some(ParentRef::Node(0)))];
        assert_eq!(
            resolve_ancestors(&self_loop, 0),
            Err(InheritanceError::Cycle(0))
        );

        let mutual = vec![
            node(&[], Some(ParentRef::Node(1))),
            node(&[], Some(ParentRef::Node(0))),
        ];
        assert_eq!(
            resolve_ancestors(&mutual, 0),
            Err(InheritanceError::Cycle(0))
        );

        // A=0 -> B=1 -> C=2 -> B=1
        let indirect = vec![
            node(&[], Some(ParentRef::Node(1))),
            node(&[], Some(ParentRef::Node(2))),
            node(&[], Some(ParentRef::Node(1))),
        ];
        assert_eq!(
            resolve_ancestors(&indirect, 0),
            Err(InheritanceError::Cycle(1))
        );
    }

    #[test]
    fn missing_parent_only_errors_when_reachable() {
        // Unrelated node 1 has a missing parent, but root 0 does not reach it.
        let graph = vec![node(&[], None), node(&[], Some(ParentRef::Missing(42)))];
        assert_eq!(resolve_ancestors(&graph, 0), Ok(vec![]));
        assert_eq!(
            resolve_ancestors(&graph, 1),
            Err(InheritanceError::MissingParent(42))
        );
    }

    #[test]
    fn missing_parent_after_returned_branch() {
        // Mirrors `example_missing`: A=0 (mixins [B, Missing(7)]), B=1.
        let graph = vec![
            node(&[ParentRef::Node(1), ParentRef::Missing(7)], None),
            node(&[], None),
        ];
        assert_eq!(
            resolve_ancestors(&graph, 0),
            Err(InheritanceError::MissingParent(7))
        );
        assert_eq!(resolve_ancestors(&graph, 1), Ok(vec![]));
    }

    #[test]
    fn cycle_before_missing_parent_preserves_error_precedence() {
        // A=0 (mixins [B, Missing(7)]), B=1 (is_a A) -> hits Cycle(0) before Missing(7)
        let graph = vec![
            node(&[ParentRef::Node(1), ParentRef::Missing(7)], None),
            node(&[], Some(ParentRef::Node(0))),
        ];
        assert_eq!(
            resolve_ancestors(&graph, 0),
            Err(InheritanceError::Cycle(0))
        );
    }

    const DEPTH: usize = 100_000;

    /// Upstream recurses once per link of an `is_a` chain. The kernel keeps
    /// that recursion on its own stack, so a chain far deeper than the Rust
    /// call stack could take (this test thread's is 2 MiB) still resolves.
    #[test]
    fn deep_is_a_chain_does_not_overflow_the_stack() {
        // Class `i` has name `i` and `is_a` class `i + 1`; the last has no parent.
        let decls: Vec<ClassDecl> = (0..DEPTH)
            .map(|i| decl(i, &[], (i + 1 < DEPTH).then_some(i + 1)))
            .collect();
        let order = resolve_named_ancestors(&decls, &decls[0]).unwrap();
        assert_eq!(order, (1..DEPTH).collect::<Vec<_>>());
    }

    #[test]
    fn deep_mixin_chain_and_deep_cycle_do_not_overflow_the_stack() {
        let decls: Vec<ClassDecl> = (0..DEPTH)
            .map(|i| ClassDecl {
                name: i,
                mixins: (i + 1..DEPTH).take(1).collect(),
                is_a: None,
            })
            .collect();
        let order = resolve_named_ancestors(&decls, &decls[0]).unwrap();
        assert_eq!(order, (1..DEPTH).collect::<Vec<_>>());

        // The last class's `is_a` closes the chain into a cycle through all of
        // them. The walk starts from the root's own node, so the first
        // derivation it meets again is class 1.
        let decls: Vec<ClassDecl> = (0..DEPTH)
            .map(|i| decl(i, &[], Some((i + 1) % DEPTH)))
            .collect();
        assert_eq!(
            resolve_named_ancestors(&decls, &decls[0]),
            Err(InheritanceError::Cycle(1))
        );
    }

    fn names<'a>(name: &'a str, mixins: &'a [String], is_a: Option<&'a str>) -> DeclNames<'a> {
        DeclNames { name, mixins, is_a }
    }

    #[test]
    fn by_name_interns_names_and_reports_them() {
        let m = vec!["M".to_string()];
        let all = [
            names("G", &[], None),
            names("P", &[], Some("G")),
            names("M", &[], Some("")),
            names("C", &m, Some("P")),
            names("G", &[], Some("Nope")),
        ];
        // Mixins before `is_a`; an empty `is_a` is no parent; the first `G` wins.
        assert_eq!(resolve_ancestors_by_name(&all, &all[3]), Ok(vec![2, 1, 0]));
        let bad = [names("X", &[], Some("Nope"))];
        assert_eq!(
            resolve_ancestors_by_name(&bad, &bad[0]),
            Err(NamedInheritanceError::MissingParent("Nope"))
        );
        // An empty mixin name is looked up, and missing.
        let empty = vec![String::new()];
        let bad = [names("X", &empty, None)];
        assert_eq!(
            resolve_ancestors_by_name(&bad, &bad[0]),
            Err(NamedInheritanceError::MissingParent(""))
        );
        let cyc = [names("A", &[], Some("B")), names("B", &[], Some("A"))];
        assert_eq!(
            resolve_ancestors_by_name(&cyc, &cyc[0]),
            Err(NamedInheritanceError::Cycle(1))
        );
    }

    #[test]
    fn ancestor_index_agrees_with_resolving_each_root_by_name() {
        let m = vec!["M".to_string()];
        let nope = vec!["Nope".to_string()];
        let all = [
            names("G", &[], None),
            names("P", &[], Some("G")),
            names("M", &[], Some("")),
            names("C", &m, Some("P")),
            names("G", &[], Some("Nope")),
            names("A", &[], Some("B")),
            names("B", &[], Some("A")),
            names("X", &nope, Some("C")),
        ];
        let outside = [
            names("C", &[], Some("P")),
            names("New", &m, Some("Other")),
            names("New", &[], Some("A")),
            names("", &[], Some("G")),
        ];
        let mut index = AncestorIndex::new(&all);
        // Twice over, so names interned by an earlier root change nothing.
        for _ in 0..2 {
            for root in all.iter().chain(outside.iter()) {
                assert_eq!(index.resolve(root), resolve_ancestors_by_name(&all, root));
            }
        }
        assert_eq!(
            AncestorIndex::new(&[]).resolve(&all[1]),
            resolve_ancestors_by_name(&[], &all[1])
        );
    }

    #[test]
    fn intern_decls_gives_derivation_names_the_first_ids() {
        let m = vec!["Z".to_string(), "A".to_string()];
        let all = [
            names("A", &m, Some("Y")),
            names("A", &[], None),
            names("B", &[], Some("A")),
        ];
        let (decls, root, interner) = intern_decls(&all, &names("R", &[], Some("Z")));
        assert_eq!(
            decls,
            [
                decl(0, &[2, 0], Some(3)),
                decl(0, &[], None),
                decl(1, &[], Some(0))
            ]
        );
        assert_eq!(root, decl(4, &[], Some(2)));
        assert_eq!(interner.name(3), "Y");
    }

    fn decl(name: usize, mixins: &[usize], is_a: Option<usize>) -> ClassDecl {
        ClassDecl {
            name,
            mixins: mixins.to_vec(),
            is_a,
        }
    }

    #[test]
    fn named_walk_continues_from_the_first_match_of_the_root_name() {
        // Names: X=0, P=1, Q=2. decls: X is_a Q; X is_a P; P is_a X; Q.
        let decls = vec![
            decl(0, &[], Some(2)),
            decl(0, &[], Some(1)),
            decl(1, &[], Some(0)),
            decl(2, &[], None),
        ];
        // P, then the first X (index 0), then its parent Q (index 3).
        assert_eq!(
            resolve_named_ancestors(&decls, &decls[1]),
            Ok(vec![2, 0, 3])
        );
        assert_eq!(resolve_named_ancestors(&decls, &decls[0]), Ok(vec![3]));
        // A root outside the list: only its parents matter.
        assert_eq!(
            resolve_named_ancestors(&decls, &decl(7, &[], Some(1))),
            Ok(vec![2, 0, 3])
        );
    }

    #[test]
    fn named_missing_parent_carries_the_name_and_cycles_name_a_derivation() {
        // Names: X=0, P=1, Nope=5. X is_a Nope; X mixins [P]; P is_a X.
        let decls = vec![
            decl(0, &[], Some(5)),
            decl(0, &[1], None),
            decl(1, &[], Some(0)),
        ];
        assert_eq!(
            resolve_named_ancestors(&decls, &decls[1]),
            Err(InheritanceError::MissingParent(5))
        );
        // A name id below `decls.len()` that no derivation has is missing too.
        let decls = vec![decl(0, &[], Some(1)), decl(0, &[], None)];
        assert_eq!(
            resolve_named_ancestors(&decls, &decls[0]),
            Err(InheritanceError::MissingParent(1))
        );
        // X is_a P; X is_a P; P is_a X: the first X loops.
        let decls = vec![
            decl(0, &[], Some(1)),
            decl(0, &[], Some(1)),
            decl(1, &[], Some(0)),
        ];
        assert_eq!(
            resolve_named_ancestors(&decls, &decls[1]),
            Err(InheritanceError::Cycle(2))
        );
    }
}
