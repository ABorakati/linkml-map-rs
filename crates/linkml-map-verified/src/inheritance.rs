//! Verified `is_a` and `mixins` inheritance graph resolution for `linkml-map-core::normalize::inheritance`.
//!
//! Performs cycle-safe depth-first ancestor resolution over an index-based
//! class-derivation graph, visiting `mixins` in order before `is_a`.
//!
//! The specification is `upstream_ancestors`, a line-by-line transcription of
//! upstream `Transformer._class_derivation_ancestors` (recursion without a
//! visited set, Python dictionary insertion order, `KeyError`, and a recursion
//! budget standing for Python's recursion limit). [`resolve_ancestors`] is
//! proved to return exactly upstream's keys in upstream's order, the same
//! `KeyError`, or `Cycle` exactly where upstream recurses forever; the DFS
//! itself shares no code with the specification. Minimality, closure,
//! acyclicity and the genuineness of a reported cycle follow as theorems.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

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

    pub open spec fn state_visiting_preserved(
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
    ) -> bool {
        old_s.len() == new_s.len()
            && (forall|k: int|
                0 <= k < old_s.len() && old_s[k] == VisitState::Visiting
                    ==> new_s[k] == VisitState::Visiting)
    }

    pub open spec fn no_new_visiting(
        old_s: Seq<VisitState>,
        new_s: Seq<VisitState>,
    ) -> bool {
        old_s.len() == new_s.len()
            && (forall|k: int|
                0 <= k < old_s.len() && old_s[k] == VisitState::Unvisited
                    ==> new_s[k] != VisitState::Visiting)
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

    pub open spec fn mixins_loop_inv(
        graph: Seq<ClassParents>,
        root: usize,
        node: usize,
        mixins_len: usize,
        i: usize,
        state_at_entry: Seq<VisitState>,
        state: Seq<VisitState>,
        order: Seq<usize>,
    ) -> bool {
        let state_after_mark = state_at_entry.update(node as int, VisitState::Visiting);
        i <= mixins_len
            && mixins_len == graph[node as int].mixins@.len()
            && graph_valid(graph)
            && (root as int) < graph.len()
            && (node as int) < graph.len()
            && state.len() == graph.len()
            && state_monotone(state_at_entry, state)
            && state_monotone(state_after_mark, state)
            && state_visiting_preserved(state_after_mark, state)
            && no_new_visiting(state_after_mark, state)
            && state[node as int] == VisitState::Visiting
            && state[root as int] == VisitState::Visiting
            && count_unvisited(state) <= count_unvisited(state_after_mark)
            && count_unvisited(state) < count_unvisited(state_at_entry)
            && order_inv(state, order, root)
            && visited_closed(graph, state, root)
            && order.len() + count_unvisited(state) + 1 == graph.len()
            && (forall|j: int| 0 <= j < i ==> edge_visited(graph[node as int].mixins@[j], state, root))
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
//   name, so two edges to the same index are the same key.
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

    pub open spec fn entry_order(order: Seq<usize>, node: usize, include_self: bool) -> Seq<usize> {
        if include_self {
            order.push(node)
        } else {
            order
        }
    }

    /// Every finished node is one on which upstream returns.
    pub open spec fn visited_upstream_ok(graph: Seq<ClassParents>, state: Seq<VisitState>) -> bool {
        forall|v: int|
            0 <= v < state.len() && state[v] == VisitState::Visited
                ==> #[trigger] upstream_ok(parent_graph(graph), v as usize)
    }

    /// The DFS has handled parents `0..i` of `node` exactly as upstream's loop would.
    pub open spec fn dfs_upstream_inv(
        graph: Seq<ClassParents>,
        node: usize,
        i: int,
        entry: Seq<usize>,
        state: Seq<VisitState>,
        order: Seq<usize>,
    ) -> bool {
        visited_upstream_ok(graph, state)
            && exists|a: Seq<usize>|
                loop_returns(parent_graph(graph), parent_graph(graph)[node as int].take(i), a)
                    && order == dict_update(entry, a)
    }

    pub open spec fn dfs_upstream_loop_inv(
        graph: Seq<ClassParents>,
        node: usize,
        i: usize,
        include_self: bool,
        order_at_entry: Seq<usize>,
        state: Seq<VisitState>,
        order: Seq<usize>,
    ) -> bool {
        dfs_upstream_inv(graph, node, i as int, entry_order(order_at_entry, node, include_self), state, order)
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

    /// The DFS meets a node on its stack: upstream descends from `node` into it.
    proof fn lemma_cycle_direct(pg: Seq<Seq<ParentRef>>, node: usize, i: int, p: usize)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a),
        ensures
            descends_to(pg, node, p),
            p == node ==> on_descent_cycle(pg, p),
    {
        lemma_step_at(pg, node, i, p);
        let path = seq![node, p];
        assert(path[0] == node && path[1] == p);
        assert(step_at(pg, path, 0));
        assert(descent_path(pg, path));
    }

    /// A cycle reported from parent `p` extends to `node`; it closes if it is `node`.
    proof fn lemma_cycle_child(pg: Seq<Seq<ParentRef>>, node: usize, i: int, p: usize, c: usize)
        requires
            0 <= i < pg[node as int].len(),
            pg[node as int][i] == ParentRef::Node(p),
            exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i), a),
            descends_to(pg, p, c),
        ensures
            descends_to(pg, node, c),
            c == node ==> on_descent_cycle(pg, c),
    {
        lemma_step_at(pg, node, i, p);
        let q = choose|q: Seq<usize>| descent_path(pg, q) && q[0] == p && q.last() == c;
        let path = seq![node] + q;
        assert forall|j: int| 0 <= j < path.len() - 1 implies #[trigger] step_at(pg, path, j) by {
            if j == 0 {
                assert(path[0] == node && path[1] == p);
            } else {
                assert(path[j] == q[j - 1] && path[j + 1] == q[j]);
                assert(step_at(pg, q, j - 1));
            }
        };
        assert(path.last() == c);
        assert(descent_path(pg, path));
    }

    /// A node on the DFS stack other than `node` was already on it when `node` was entered.
    proof fn lemma_visiting_was_on_stack(
        entry_state: Seq<VisitState>,
        node: usize,
        state: Seq<VisitState>,
        c: usize,
    )
        requires
            (node as int) < entry_state.len(),
            (c as int) < entry_state.len(),
            c != node,
            state_monotone(entry_state.update(node as int, VisitState::Visiting), state),
            no_new_visiting(entry_state.update(node as int, VisitState::Visiting), state),
            state[c as int] == VisitState::Visiting,
        ensures
            entry_state[c as int] == VisitState::Visiting,
    {
        assert(entry_state.update(node as int, VisitState::Visiting)[c as int] == entry_state[c as int]);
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
    #[cfg(verus_keep_ghost)]
    state.set(idx, val);
    #[cfg(not(verus_keep_ghost))]
    {
        state[idx] = val;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_count_unvisited_update(old(state)@, idx as int, val);
    }
}

/// Recursive three-color DFS helper for [`resolve_ancestors`].
///
/// On `Ok`, `order` has grown exactly as upstream's dictionary grows when
/// `_class_derivation_ancestors` adds `node` (if `include_self`) and then its
/// result for `node`. On `Err`, the error is the one upstream raises for `node`.
#[allow(clippy::only_used_in_recursion)]
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        graph_valid(graph@),
        (root as int) < graph@.len(),
        (node as int) < graph@.len(),
        old(state)@.len() == graph@.len(),
        old(state)@[node as int] == VisitState::Unvisited,
        include_self ==> (node != root && old(state)@[root as int] == VisitState::Visiting),
        !include_self ==> (node == root && old(order)@.len() == 0 && count_unvisited(old(state)@) == graph@.len()),
        order_inv(old(state)@, old(order)@, root),
        visited_closed(graph@, old(state)@, root),
        visited_upstream_ok(graph@, old(state)@),
        include_self ==> (old(order)@.len() + count_unvisited(old(state)@) + 1 == graph@.len()),
    ensures
        final(state)@.len() == graph@.len(),
        state_monotone(old(state)@, final(state)@),
        count_unvisited(final(state)@) < count_unvisited(old(state)@),
        order_inv(final(state)@, final(order)@, root),
        final(order)@.len() + count_unvisited(final(state)@) + 1 == graph@.len(),
        match res {
            Ok(()) =>
                state_visiting_preserved(old(state)@, final(state)@)
                && no_new_visiting(old(state)@, final(state)@)
                && final(state)@[node as int] == VisitState::Visited
                && visited_closed(graph@, final(state)@, root)
                && visited_upstream_ok(graph@, final(state)@)
                && exists|a: Seq<usize>|
                    upstream_returns(parent_graph(graph@), node, a)
                    && final(order)@ == dict_update(entry_order(old(order)@, node, include_self), a),
            Err(InheritanceError::Cycle(c)) =>
                (c as int) < graph@.len()
                && descends_to(parent_graph(graph@), node, c)
                && (on_descent_cycle(parent_graph(graph@), c) || old(state)@[c as int] == VisitState::Visiting),
            Err(InheritanceError::MissingParent(id)) => upstream_key_error(parent_graph(graph@), node, id),
        },
    decreases count_unvisited(old(state)@),
))]
#[cfg_attr(verus_keep_ghost, verifier::rlimit(100))]
fn dfs_node(
    graph: &[ClassParents],
    root: usize,
    node: usize,
    include_self: bool,
    state: &mut Vec<VisitState>,
    order: &mut Vec<usize>,
) -> Result<(), InheritanceError> {
    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost pg = parent_graph(graph@);
        let ghost entry = entry_order(old(order)@, node, include_self);
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_parent_graph_node(graph@, node);
    }

    set_visit_state(state, node, VisitState::Visiting);

    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_visited_closed_monotone(graph@, old(state)@, state@, root);
    }

    if include_self {
        order.push(node);
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_order_inv_push(old(state)@, state@, old(order)@, order@, root, node);
        }
    } else {
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_order_inv_same_support(old(state)@, state@, order@, root);
        }
    }

    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_loop_start(pg, node);
        assert(order@ == dict_update(entry, Seq::empty()));
        assert forall|v: int| 0 <= v < state@.len() && state@[v] == VisitState::Visited
            implies #[trigger] upstream_ok(pg, v as usize)
        by {
            assert(old(state)@[v] == VisitState::Visited);
        };
    }

    // 1. Traverse `mixins` in order before `is_a`.
    let mixins_len = graph[node].mixins.len();
    let mut i: usize = 0;
    while i < mixins_len {
        #[cfg(verus_keep_ghost)]
        invariant([
            mixins_loop_inv(
                graph.view(),
                root,
                node,
                mixins_len,
                i,
                old(state).view(),
                state.view(),
                order.view(),
            ),
            dfs_upstream_loop_inv(
                graph.view(),
                node,
                i,
                include_self,
                old(order).view(),
                state.view(),
                order.view(),
            ),
        ]);
        #[cfg(verus_keep_ghost)]
        decreases(mixins_len - i);

        // The loop does not see ghost bindings made before it; restate them.
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost pg = parent_graph(graph@);
            let ghost entry = entry_order(old(order)@, node, include_self);
        }
        #[cfg(verus_keep_ghost)]
        proof! {
            lemma_parent_graph_node(graph@, node);
        }

        let edge = graph[node].mixins[i];
        match edge {
            ParentRef::Missing(id) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    lemma_key_error_direct(pg, node, i as int, id);
                }
                return Err(InheritanceError::MissingParent(id));
            }
            ParentRef::Node(p) => match state[p] {
                VisitState::Visiting => {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_cycle_direct(pg, node, i as int, p);
                        if p != node {
                            lemma_visiting_was_on_stack(old(state)@, node, state@, p);
                        }
                    }
                    return Err(InheritanceError::Cycle(p));
                }
                VisitState::Visited => {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_advance_visited(graph@, state@, order@, root, node, i as int, entry, p);
                    }
                }
                VisitState::Unvisited => {
                    #[cfg(verus_keep_ghost)]
                    proof_decl! {
                        let ghost order_before = order@;
                        let ghost state_before = state@;
                    }
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_unvisited_not_in_order(state@, order@, root, p);
                        assert(exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(i as int), a));
                    }
                    let res = dfs_node(graph, root, p, true, state, order);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        match res {
                            Ok(()) => {
                                lemma_advance_unvisited(pg, node, i as int, entry, order_before, p, order@);
                            }
                            Err(InheritanceError::Cycle(c)) => {
                                lemma_cycle_child(pg, node, i as int, p, c);
                                if !on_descent_cycle(pg, c) && c != node {
                                    lemma_visiting_was_on_stack(old(state)@, node, state_before, c);
                                }
                            }
                            Err(InheritanceError::MissingParent(id)) => {
                                lemma_key_error_child(pg, node, i as int, p, id);
                            }
                        }
                    }
                    res?;
                }
            },
        }
        i += 1;
    }

    // 2. Traverse `is_a` after `mixins`.
    if let Some(edge) = graph[node].is_a {
        match edge {
            ParentRef::Missing(id) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    lemma_key_error_direct(pg, node, mixins_len as int, id);
                }
                return Err(InheritanceError::MissingParent(id));
            }
            ParentRef::Node(p) => match state[p] {
                VisitState::Visiting => {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_cycle_direct(pg, node, mixins_len as int, p);
                        if p != node {
                            lemma_visiting_was_on_stack(old(state)@, node, state@, p);
                        }
                    }
                    return Err(InheritanceError::Cycle(p));
                }
                VisitState::Visited => {
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_advance_visited(graph@, state@, order@, root, node, mixins_len as int, entry, p);
                    }
                }
                VisitState::Unvisited => {
                    #[cfg(verus_keep_ghost)]
                    proof_decl! {
                        let ghost order_before = order@;
                        let ghost state_before = state@;
                    }
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        lemma_unvisited_not_in_order(state@, order@, root, p);
                        assert(exists|a: Seq<usize>| loop_returns(pg, pg[node as int].take(mixins_len as int), a));
                    }
                    let res = dfs_node(graph, root, p, true, state, order);
                    #[cfg(verus_keep_ghost)]
                    proof! {
                        match res {
                            Ok(()) => {
                                lemma_advance_unvisited(pg, node, mixins_len as int, entry, order_before, p, order@);
                            }
                            Err(InheritanceError::Cycle(c)) => {
                                lemma_cycle_child(pg, node, mixins_len as int, p, c);
                                if !on_descent_cycle(pg, c) && c != node {
                                    lemma_visiting_was_on_stack(old(state)@, node, state_before, c);
                                }
                            }
                            Err(InheritanceError::MissingParent(id)) => {
                                lemma_key_error_child(pg, node, mixins_len as int, p, id);
                            }
                        }
                    }
                    res?;
                }
            },
        }
    }

    #[cfg(verus_keep_ghost)]
    proof_decl! {
        let ghost state_before_done = state@;
    }

    set_visit_state(state, node, VisitState::Visited);

    #[cfg(verus_keep_ghost)]
    proof! {
        assert(state_before_done =~= state@.update(node as int, VisitState::Visiting));
        lemma_order_inv_same_support(state_before_done, state@, order@, root);
        lemma_mark_visited_closes_node(graph@, state_before_done, state@, node, root);
        let a = choose|a: Seq<usize>|
            loop_returns(pg, pg[node as int].take(pg[node as int].len() as int), a)
                && order@ == dict_update(entry, a);
        lemma_loop_finish(pg, node, a);
        assert forall|v: int| 0 <= v < state@.len() && state@[v] == VisitState::Visited
            implies #[trigger] upstream_ok(pg, v as usize)
        by {
            if v != node as int {
                assert(state_before_done[v] == VisitState::Visited);
            }
        };
    }

    Ok(())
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
/// `graph_valid(graph@)` and `root < graph.len()`. Recursion depth is the
/// length of the longest ancestor chain, the same as upstream's.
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
pub fn resolve_ancestors(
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
        let ghost pg = parent_graph(graph@);
        let ghost state_at_start = state@;
    }
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(order@ =~= Seq::<usize>::empty());
        assert forall|v: int| 0 <= v < state@.len() && state@[v] == VisitState::Visited
            implies #[trigger] upstream_ok(pg, v as usize)
        by {
            assert(state@[v] == VisitState::Unvisited);
        };
    }
    let res = dfs_node(graph, root, root, false, &mut state, &mut order);
    #[cfg(verus_keep_ghost)]
    proof! {
        if let Err(InheritanceError::Cycle(c)) = res {
            assert(state_at_start[c as int] == VisitState::Unvisited);
            lemma_reported_cycle(pg, root, c);
        }
    }
    res?;

    #[cfg(verus_keep_ghost)]
    proof! {
        lemma_visited_edges_in_order(graph@[root as int], state@, order@, root);
        assert forall|k: int| 0 <= k < order@.len()
            implies node_edges_in_order(graph@[order@[k] as int], order@)
        by {
            let u = order@[k];
            assert(state@[u as int] != VisitState::Unvisited);
            assert(state@[u as int] != VisitState::Visiting);
            assert(state@[u as int] == VisitState::Visited);
            lemma_visited_edges_in_order(graph@[u as int], state@, order@, root);
        };

        // `order` is upstream's dictionary: `{}.update(result) == result`.
        let a = choose|a: Seq<usize>| upstream_returns(pg, root, a) && order@ == dict_update(Seq::empty(), a);
        let d = choose|d: nat| upstream_ancestors(pg, root, d) == UpstreamResult::Returns(a);
        lemma_upstream_nodup(pg, root, d);
        lemma_update_empty(a);
        assert(upstream_returns(pg, root, order@));

        // Minimality: every key upstream returns is a proper ancestor.
        lemma_upstream_reaches(pg, root, d);
        // Closure: every proper ancestor is in `order`.
        lemma_parent_graph_node(graph@, root);
        lemma_parents_in_order(graph@[root as int], order@);
        assert forall|x: usize| order@.contains(x) implies edges_into(#[trigger] pg[x as int], order@) by {
            let k = choose|k: int| 0 <= k < order@.len() && order@[k] == x;
            lemma_parent_graph_node(graph@, x);
            lemma_parents_in_order(graph@[x as int], order@);
        };
        assert forall|x: usize| order@.contains(x) <==> reaches(pg, root, x) by {
            lemma_dict_has_contains(order@, x);
            if reaches(pg, root, x) {
                let path = choose|path: Seq<usize>|
                    path.len() >= 2 && path[0] == root && path.last() == x && edge_path(pg, path);
                lemma_closed_contains_reachable(pg, root, order@, path);
            }
        };
        lemma_returns_acyclic(pg, root, order@);
    }

    Ok(order)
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
}
