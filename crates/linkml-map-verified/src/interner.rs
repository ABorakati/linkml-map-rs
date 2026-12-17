//! Verified string interner: names to dense integer ids, first seen first.
//!
//! [`Interner::intern`] gives a name the id it already has, or the next unused
//! id when it is new. Proved: the names interned so far, in id order, are
//! distinct, and the name with id `k` is the `k`-th distinct name interned. So
//! two names get the same id exactly when they are equal strings, and the
//! first `k` distinct names get the ids `0..k`.
//!
//! Lookups go through `std::collections::HashMap`, specified by vstd: an
//! expected O(1) per name. The map owns a copy of each distinct name, because
//! vstd's hash table model covers `String` and `str` keys but not references.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;
#[cfg(verus_keep_ghost)]
use vstd::std_specs::hash::hash_map_inv;

use std::collections::HashMap;

crate::verus_only! {
    /// No name occurs twice.
    pub open spec fn distinct_names(names: Seq<Seq<char>>) -> bool {
        forall|i: int, j: int| 0 <= i < j < names.len() ==> #[trigger] names[i] != #[trigger] names[j]
    }

    /// `names` with `s` added at the end, unless it is there already.
    pub open spec fn names_with(names: Seq<Seq<char>>, s: Seq<char>) -> Seq<Seq<char>> {
        if names.contains(s) {
            names
        } else {
            names.push(s)
        }
    }
}

/// Interns names to dense ids: equal names get equal ids, in first-seen order.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct Interner<'a> {
    /// The id of each distinct name interned so far.
    ids: HashMap<String, usize>,
    /// The name with each id.
    names: Vec<&'a str>,
}

crate::verus_only! {
    impl<'a> Interner<'a> {
        /// The names interned so far, in id order: the name with id `k` is `spec_names()[k]`.
        pub closed spec fn spec_names(&self) -> Seq<Seq<char>> {
            Seq::new(self.names@.len(), |k: int| self.names@[k]@)
        }

        /// The map and the list agree: each map key is the name with its value as
        /// id, and each name in the list is a key.
        pub closed spec fn wf(&self) -> bool {
            &&& hash_map_inv(&self.ids)
            &&& forall|key: String| #[trigger] self.ids@.contains_key(key)
                ==> (self.ids@[key] as int) < self.names@.len() && self.names@[self.ids@[key] as int]@ == key@
            &&& forall|k: int| 0 <= k < self.names@.len()
                ==> exists|key: String| #[trigger] self.ids@.contains_key(key) && key@ == (#[trigger] self.names@[k])@
            &&& distinct_names(self.spec_names())
        }

        /// The names interned so far are distinct.
        pub proof fn lemma_distinct(&self)
            requires
                self.wf(),
            ensures
                distinct_names(self.spec_names()),
        {
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<'a> Interner<'a> {
    /// An interner with no names, with room for `capacity` of them.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        ensures
            r.wf(),
            r.spec_names() == Seq::<Seq<char>>::empty(),
    ))]
    pub fn with_capacity(capacity: usize) -> Interner<'a> {
        #[cfg(verus_keep_ghost)]
        proof! {
            broadcast use vstd::std_specs::hash::group_hash_axioms;
        }
        let r = Interner {
            ids: HashMap::with_capacity(capacity),
            names: Vec::with_capacity(capacity),
        };
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(r.spec_names() =~= Seq::<Seq<char>>::empty());
        }
        r
    }

    /// The id of `s`: the one it already has, or the next unused id when it is new.
    #[cfg_attr(verus_keep_ghost, verus_spec(id =>
        requires
            old(self).wf(),
        ensures
            final(self).wf(),
            final(self).spec_names() == names_with(old(self).spec_names(), s@),
            (id as int) < final(self).spec_names().len(),
            final(self).spec_names()[id as int] == s@,
    ))]
    pub fn intern(&mut self, s: &'a str) -> usize {
        #[cfg(verus_keep_ghost)]
        proof! {
            broadcast use vstd::std_specs::hash::group_hash_axioms;
            broadcast use vstd::std_specs::borrow::axiom_string_borrow;
        }
        match self.ids.get(s) {
            Some(id) => {
                let id = *id;
                #[cfg(verus_keep_ghost)]
                proof! {
                    // A key equal to `s` maps to `id`, so `s` is the name with that id.
                    assert(self.spec_names()[id as int] == s@);
                    assert(self.spec_names().contains(s@));
                }
                id
            }
            None => {
                let id = self.names.len();
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost before = self.spec_names();
                    let ghost ids0 = self.ids@;
                    let ghost names0 = self.names@;
                }
                #[cfg(verus_keep_ghost)]
                proof! {
                    // No key equals `s`, and every name is a key, so `s` is new.
                    assert forall|k: int| 0 <= k < before.len() implies before[k] != s@ by {
                        let key = choose|key: String| #[trigger] self.ids@.contains_key(key) && key@ == self.names@[k]@;
                        assert(key@ != s@);
                    };
                    if before.contains(s@) {
                        let k = choose|k: int| 0 <= k < before.len() && before[k] == s@;
                    }
                }
                let key = s.to_owned();
                #[cfg(verus_keep_ghost)]
                proof_decl! {
                    let ghost key_g = key;
                }
                self.ids.insert(key, id);
                self.names.push(s);
                #[cfg(verus_keep_ghost)]
                proof! {
                    assert(self.ids@ == ids0.insert(key_g, id));
                    assert(self.names@ == names0.push(s));
                    assert(self.spec_names() =~= before.push(s@));
                    assert forall|k: int| 0 <= k < self.names@.len()
                        implies exists|key: String| #[trigger] self.ids@.contains_key(key) && key@ == (#[trigger] self.names@[k])@
                    by {
                        if k < names0.len() {
                            let key = choose|key: String| #[trigger] ids0.contains_key(key) && key@ == names0[k]@;
                            assert(self.ids@.contains_key(key));
                        } else {
                            assert(self.ids@.contains_key(key_g));
                        }
                    };
                }
                id
            }
        }
    }

    /// The name with id `id`.
    #[cfg_attr(verus_keep_ghost, verus_spec(r =>
        requires
            self.wf(),
            (id as int) < self.spec_names().len(),
        ensures
            r@ == self.spec_names()[id as int],
    ))]
    pub fn name(&self, id: usize) -> &'a str {
        self.names[id]
    }
}

#[cfg(all(test, not(verus_keep_ghost)))]
mod tests {
    use super::*;

    #[test]
    fn equal_names_share_an_id_in_first_seen_order() {
        let mut interner = Interner::with_capacity(0);
        let ids: Vec<usize> = ["b", "a", "b", "", "a", ""]
            .into_iter()
            .map(|s| interner.intern(s))
            .collect();
        assert_eq!(ids, [0, 1, 0, 2, 1, 2]);
        assert_eq!(interner.name(0), "b");
        assert_eq!(interner.name(2), "");
    }
}
