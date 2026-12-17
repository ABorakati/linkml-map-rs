//! Verified `is_a` and `mixins` inheritance graph resolution for `linkml-map-core::normalize::inheritance`.
//!
//! Performs cycle-safe depth-first ancestor resolution over an index-based
//! class-derivation graph, visiting `mixins` in order before `is_a`, matching
//! upstream `Transformer._class_derivation_ancestors` insertion order and error
//! semantics while guaranteeing O(V + E) termination, panic-freedom, duplicate
//! absence, and transitive closure of the resolved ancestor list.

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
                && visited_closed(graph@, final(state)@, root),
            Err(InheritanceError::Cycle(c)) => (c as int) < graph@.len(),
            Err(InheritanceError::MissingParent(_)) => true,
        },
    decreases count_unvisited(old(state)@),
))]
#[cfg_attr(verus_keep_ghost, verifier::rlimit(50))]
fn dfs_node(
    graph: &[ClassParents],
    root: usize,
    node: usize,
    include_self: bool,
    state: &mut Vec<VisitState>,
    order: &mut Vec<usize>,
) -> Result<(), InheritanceError> {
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

    // 1. Traverse `mixins` in order before `is_a`.
    let mixins_len = graph[node].mixins.len();
    let mut i: usize = 0;
    while i < mixins_len {
        #[cfg(verus_keep_ghost)]
        invariant([mixins_loop_inv(
            graph.view(),
            root,
            node,
            mixins_len,
            i,
            old(state).view(),
            state.view(),
            order.view(),
        )]);
        #[cfg(verus_keep_ghost)]
        decreases(mixins_len - i);

        let edge = graph[node].mixins[i];
        match edge {
            ParentRef::Missing(id) => return Err(InheritanceError::MissingParent(id)),
            ParentRef::Node(p) => match state[p] {
                VisitState::Visiting => return Err(InheritanceError::Cycle(p)),
                VisitState::Visited => {}
                VisitState::Unvisited => {
                    dfs_node(graph, root, p, true, state, order)?;
                }
            },
        }
        i += 1;
    }

    // 2. Traverse `is_a` after `mixins`.
    if let Some(edge) = graph[node].is_a {
        match edge {
            ParentRef::Missing(id) => return Err(InheritanceError::MissingParent(id)),
            ParentRef::Node(p) => match state[p] {
                VisitState::Visiting => return Err(InheritanceError::Cycle(p)),
                VisitState::Visited => {}
                VisitState::Unvisited => {
                    dfs_node(graph, root, p, true, state, order)?;
                }
            },
        }
    }

    set_visit_state(state, node, VisitState::Visited);

    #[cfg(verus_keep_ghost)]
    proof! {
        let state_before_done = state@.update(node as int, VisitState::Visiting);
        lemma_order_inv_same_support(state_before_done, state@, order@, root);
        lemma_mark_visited_closes_node(graph@, state_before_done, state@, node, root);
    }

    Ok(())
}

/// Resolve all `is_a` / `mixins` ancestors of `root` in upstream insertion order:
/// each parent (`mixins` in order, then `is_a`) followed immediately by that
/// parent's own ancestors, deduplicated by first occurrence.
///
/// Guarantees:
/// - Terminates in O(V + E) time (even on diamond graphs).
/// - Never panics or indexes out of bounds when `graph_valid(graph@)` and `root < graph.len()`.
/// - Returns `Err(InheritanceError::Cycle(c))` with `c < graph.len()` on any reachable cycle.
/// - Returns `Err(InheritanceError::MissingParent(id))` on any reachable unresolved parent.
/// - On `Ok(order)`: every index in `order` is `< graph.len()`, distinct from `root`,
///   unique (`no_duplicates(order@)`), `order.len() < graph.len()`, and `order` is
///   closed under all direct and transitive parent edges from `root`.
#[cfg_attr(verus_keep_ghost, verus_spec(res =>
    requires
        graph_valid(graph@),
        (root as int) < graph@.len(),
    ensures
        match res {
            Ok(order) =>
                no_duplicates(order@)
                && order@.len() < graph@.len()
                && (forall|i: int| 0 <= i < order@.len() ==> (order@[i] as int) < graph@.len() && order@[i] != root)
                && node_edges_in_order(graph@[root as int], order@)
                && (forall|i: int| 0 <= i < order@.len() ==> node_edges_in_order(graph@[order@[i] as int], order@)),
            Err(InheritanceError::Cycle(c)) => (c as int) < graph@.len(),
            Err(InheritanceError::MissingParent(_)) => true,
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
    dfs_node(graph, root, root, false, &mut state, &mut order)?;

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
        let graph = vec![
            node(&[], None),
            node(&[], Some(ParentRef::Missing(42))),
        ];
        assert_eq!(resolve_ancestors(&graph, 0), Ok(vec![]));
        assert_eq!(
            resolve_ancestors(&graph, 1),
            Err(InheritanceError::MissingParent(42))
        );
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
