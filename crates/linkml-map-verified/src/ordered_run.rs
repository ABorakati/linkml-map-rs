//! Verified bookkeeping of one ordered block in `linkml-map-pipeline::driver`.
//!
//! The ordered collector hands rows to workers under sequence numbers, takes
//! their results back in any order and writes them in input order. Every
//! decision in that loop is made here, by [`OrderedRun`]; the driver keeps
//! only the async plumbing (tasks, channels, the window semaphore, catching
//! worker panics) and acts on the answers:
//! - [`OrderedRun::dispatch`] hands out the next sequence number, or refuses
//!   when the window of rows dispatched but not yet emitted is full;
//! - [`OrderedRun::complete`] takes a worker's row under its sequence number,
//!   refusing one that was never dispatched, is already emitted or is a
//!   second copy;
//! - [`OrderedRun::drain`] moves every row now in order to the caller, and
//!   returns how many, which is the number of window permits to give back;
//! - [`OrderedRun::finish`] decides at the end of the block whether every row
//!   read was emitted.
//!
//! The state is a [`ReorderBuffer`] (which holds completed rows until their
//! turn) and the count of dispatched rows. Verus proves, over two ghost
//! records, `completed` (the row accepted under each sequence number; never
//! overwritten) and `log` (every `(seq, row)` pair handed out by `drain`, in
//! order):
//! - in flight (`dispatched - emitted`) never exceeds the window, and the
//!   window is the semaphore's permit count ([`OrderedRun::window`]);
//! - the log is always exactly `(0, completed[0]), (1, completed[1]), ...,
//!   (emitted - 1, ...)`: every sequence number is emitted at most once, in
//!   increasing order, with no gap, each with the row completed under it;
//! - [`OrderedRun::finish`] succeeds iff `emitted == dispatched == rows_read`,
//!   and then the whole run's log is `(i, completed[i])` for `i` in
//!   `0..rows_read`, with exactly those sequence numbers completed.

#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

use crate::reorder_buffer::{InsertRefusal, ReorderBuffer};

/// Why [`OrderedRun::dispatch`] refused to hand out a sequence number. Nothing
/// changes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DispatchRefusal {
    /// As many rows as the window holds are dispatched but not yet emitted.
    WindowFull,
    /// `usize::MAX` rows were dispatched; there is no next sequence number.
    SeqOverflow,
}

/// Why [`OrderedRun::complete`] refused a row. Nothing changes.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CompleteRefusal {
    /// No row was dispatched under that sequence number.
    NotDispatched,
    /// The row under that sequence number was already emitted.
    Stale,
    /// A row under that sequence number is already waiting to be emitted.
    Duplicate,
}

/// Why [`OrderedRun::finish`] refused to end the block.
#[cfg_attr(verus_keep_ghost, verus_verify)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EndOfStreamError {
    /// Row `seq` was dispatched but never emitted (it, or a row before it,
    /// never completed), so it and every later row were not written.
    Unfinished { seq: usize },
    /// Every dispatched row was emitted, but `read` rows were read and
    /// `finished` dispatched and emitted.
    RowCountMismatch { read: usize, finished: usize },
}

/// The ordered collector's state for one block: rows dispatched, rows
/// emitted, and the completed rows waiting for their turn.
#[cfg_attr(verus_keep_ghost, verus_verify)]
pub struct OrderedRun<T> {
    pending: ReorderBuffer<T>,
    dispatched: usize,
    /// The row accepted under each sequence number.
    #[cfg(verus_keep_ghost_body)]
    completed: Ghost<Map<int, T>>,
    /// Every `(seq, row)` pair handed out by `drain`, in order.
    #[cfg(verus_keep_ghost_body)]
    log: Ghost<Seq<(usize, T)>>,
}

crate::verus_only! {
    /// The pairs `(from + k, completed[from + k])` for `k` in `0..n`.
    pub open spec fn emitted_rows<T>(completed: Map<int, T>, from: int, n: nat) -> Seq<(usize, T)> {
        Seq::new(n, |k: int| ((from + k) as usize, completed[from + k]))
    }

    /// The row a ring whose next sequence number is `emitted` should hold
    /// under `s`: the completed row, once its predecessors are not all out.
    pub open spec fn held<T>(completed: Map<int, T>, emitted: usize, s: int) -> Option<T> {
        if emitted <= s && completed.contains_key(s) {
            Some(completed[s])
        } else {
            None
        }
    }

    impl<T> OrderedRun<T> {
        /// Rows `emitted .. emitted + window` may be in flight.
        pub closed spec fn spec_window(&self) -> nat {
            self.pending.spec_capacity()
        }

        /// Rows dispatched so far; the next sequence number to hand out.
        pub closed spec fn spec_dispatched(&self) -> usize {
            self.dispatched
        }

        /// Rows emitted so far; the next sequence number to emit.
        pub closed spec fn spec_emitted(&self) -> usize {
            self.pending.spec_next_seq()
        }

        /// The row accepted by `complete` under each sequence number.
        pub closed spec fn spec_completed(&self) -> Map<int, T> {
            self.completed@
        }

        /// Every `(seq, row)` pair `drain` has handed out, in order.
        pub closed spec fn spec_log(&self) -> Seq<(usize, T)> {
            self.log@
        }

        /// The ring holds exactly the completed rows not yet emitted.
        pub closed spec fn wf(&self) -> bool {
            &&& self.pending.inv()
            &&& forall|s: int| #[trigger] self.pending.spec_pending(s)
                == held(self.completed@, self.pending.spec_next_seq(), s)
        }

        /// Invariant of a run, kept by every operation.
        ///
        /// In flight (`dispatched - emitted`) never exceeds the window; only
        /// dispatched sequence numbers are completed; every emitted one was;
        /// and the log is exactly `0 .. emitted`, in order, each with the row
        /// completed under it.
        pub open spec fn inv(&self) -> bool {
            &&& self.wf()
            &&& self.spec_window() > 0
            &&& self.spec_emitted() <= self.spec_dispatched()
            &&& self.spec_dispatched() - self.spec_emitted() <= self.spec_window()
            &&& forall|s: int| #[trigger] self.spec_completed().contains_key(s)
                ==> 0 <= s < self.spec_dispatched()
            &&& forall|s: int| 0 <= s < self.spec_emitted()
                ==> #[trigger] self.spec_completed().contains_key(s)
            &&& self.spec_log() == emitted_rows(self.spec_completed(), 0, self.spec_emitted() as nat)
        }
    }
}

#[cfg_attr(verus_keep_ghost, verus_verify)]
impl<T> OrderedRun<T> {
    /// A run with nothing dispatched, whose window holds `window` rows (at
    /// least one).
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res.inv(),
            res.spec_window() == if window == 0 { 1 } else { window as nat },
            res.spec_dispatched() == 0,
            res.spec_emitted() == 0,
            res.spec_completed() == Map::<int, T>::empty(),
            res.spec_log() == Seq::<(usize, T)>::empty(),
    ))]
    pub fn new(window: usize) -> Self {
        #[cfg(verus_keep_ghost)]
        proof! {
            assert(emitted_rows(Map::<int, T>::empty(), 0, 0) =~= Seq::<(usize, T)>::empty());
        }
        #[cfg(verus_keep_ghost)]
        proof_with! { completed: Ghost(Map::empty()), log: Ghost(Seq::empty()) }
        OrderedRun {
            pending: ReorderBuffer::new(window),
            dispatched: 0,
        }
    }

    /// How many rows may be dispatched and not yet emitted: the permit count
    /// of the driver's window semaphore.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        ensures
            res as nat == self.spec_window(),
    ))]
    pub fn window(&self) -> usize {
        self.pending.capacity()
    }

    /// Hand out the next sequence number, or refuse without changing anything
    /// when the window is full or no sequence number is left.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_window() == old(self).spec_window(),
            final(self).spec_emitted() == old(self).spec_emitted(),
            final(self).spec_completed() == old(self).spec_completed(),
            final(self).spec_log() == old(self).spec_log(),
            (res == Err::<usize, DispatchRefusal>(DispatchRefusal::SeqOverflow))
                <==> old(self).spec_dispatched() == usize::MAX,
            (res == Err::<usize, DispatchRefusal>(DispatchRefusal::WindowFull))
                <==> (old(self).spec_dispatched() < usize::MAX
                    && old(self).spec_dispatched() - old(self).spec_emitted() >= old(self).spec_window()),
            res.is_ok() <==> (old(self).spec_dispatched() < usize::MAX
                && old(self).spec_dispatched() - old(self).spec_emitted() < old(self).spec_window()),
            match res {
                Ok(seq) => seq == old(self).spec_dispatched()
                    && final(self).spec_dispatched() == seq + 1,
                Err(_) => final(self).spec_dispatched() == old(self).spec_dispatched(),
            },
    ))]
    pub fn dispatch(&mut self) -> Result<usize, DispatchRefusal> {
        let seq = self.dispatched;
        if seq == usize::MAX {
            return Err(DispatchRefusal::SeqOverflow);
        }
        if seq - self.pending.next_seq() >= self.pending.capacity() {
            return Err(DispatchRefusal::WindowFull);
        }
        self.dispatched = seq + 1;
        Ok(seq)
    }

    /// Accept `row` as the result of sequence number `seq`, or refuse without
    /// changing anything. A completed row is never replaced.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_window() == old(self).spec_window(),
            final(self).spec_dispatched() == old(self).spec_dispatched(),
            final(self).spec_emitted() == old(self).spec_emitted(),
            final(self).spec_log() == old(self).spec_log(),
            (res == Err::<(), CompleteRefusal>(CompleteRefusal::NotDispatched))
                <==> seq >= old(self).spec_dispatched(),
            (res == Err::<(), CompleteRefusal>(CompleteRefusal::Stale))
                <==> seq < old(self).spec_emitted(),
            (res == Err::<(), CompleteRefusal>(CompleteRefusal::Duplicate))
                <==> (old(self).spec_emitted() <= seq < old(self).spec_dispatched()
                    && old(self).spec_completed().contains_key(seq as int)),
            res.is_ok() <==> (old(self).spec_emitted() <= seq < old(self).spec_dispatched()
                && !old(self).spec_completed().contains_key(seq as int)),
            res.is_ok() ==> final(self).spec_completed()
                == old(self).spec_completed().insert(seq as int, row),
            res.is_err() ==> final(self).spec_completed() == old(self).spec_completed(),
    ))]
    pub fn complete(&mut self, seq: usize, row: T) -> Result<(), CompleteRefusal> {
        if seq >= self.dispatched {
            return Err(CompleteRefusal::NotDispatched);
        }
        #[cfg(verus_keep_ghost)]
        proof_decl! {
            let ghost accepted = row;
        }
        match self.pending.insert(seq, row) {
            Ok(()) => {
                #[cfg(verus_keep_ghost)]
                proof! {
                    let emitted = self.pending.spec_next_seq();
                    let before = self.completed@;
                    self.completed@ = before.insert(seq as int, accepted);
                    assert forall|s: int| #[trigger] self.pending.spec_pending(s)
                        == held(self.completed@, emitted, s) by {
                        if s != seq as int {
                            assert(self.pending.spec_pending(s) == old(self).pending.spec_pending(s));
                        }
                    };
                    assert(emitted_rows(self.completed@, 0, emitted as nat)
                        =~= emitted_rows(before, 0, emitted as nat));
                }
                Ok(())
            }
            Err(InsertRefusal::Stale) => Err(CompleteRefusal::Stale),
            // `seq` is dispatched, so it is inside the window and below
            // `usize::MAX`: the buffer can only have found a duplicate.
            Err(_) => Err(CompleteRefusal::Duplicate),
        }
    }

    /// Append every row now in order to `out` as `(seq, row)` pairs, and
    /// return how many: the window permits the rows free.
    ///
    /// They are `emitted, emitted + 1, ...`, each with the row completed under
    /// it, and the same pairs are appended to the log; the drain stops only at
    /// a sequence number with no completed row.
    #[cfg_attr(verus_keep_ghost, verus_spec(drained =>
        requires
            old(self).inv(),
        ensures
            final(self).inv(),
            final(self).spec_window() == old(self).spec_window(),
            final(self).spec_dispatched() == old(self).spec_dispatched(),
            final(self).spec_completed() == old(self).spec_completed(),
            final(self).spec_emitted() == old(self).spec_emitted() + drained,
            final(out)@ == old(out)@ + emitted_rows(
                old(self).spec_completed(), old(self).spec_emitted() as int, drained as nat),
            final(self).spec_log() == old(self).spec_log() + emitted_rows(
                old(self).spec_completed(), old(self).spec_emitted() as int, drained as nat),
            !final(self).spec_completed().contains_key(final(self).spec_emitted() as int),
    ))]
    pub fn drain(&mut self, out: &mut Vec<(usize, T)>) -> usize {
        let drained = self.pending.drain_ready(out);
        #[cfg(verus_keep_ghost)]
        proof! {
            let from = old(self).pending.spec_next_seq() as int;
            let completed = self.completed@;
            let rows = emitted_rows(completed, from, drained as nat);
            let start = old(out)@.len() as int;
            assert forall|k: int| 0 <= k < drained implies
                #[trigger] completed.contains_key(from + k)
                && out@[start + k] == rows[k] by {
                let (seq, item) = out@[start + k];
                assert(old(self).pending.spec_pending(seq as int) == Some(item));
            };
            assert forall|i: int| 0 <= i < out@.len() implies
                #[trigger] out@[i] == (old(out)@ + rows)[i] by {
                if i >= start {
                    assert(out@[start + (i - start)] == rows[i - start]);
                }
            };
            assert(out@ =~= old(out)@ + rows);
            let emitted = self.pending.spec_next_seq();
            assert forall|s: int| #[trigger] self.pending.spec_pending(s)
                == held(completed, emitted, s) by {
                if s >= emitted {
                    assert(self.pending.spec_pending(s) == old(self).pending.spec_pending(s));
                } else if s >= from {
                    assert(completed.contains_key(from + (s - from)));
                }
            };
            assert forall|s: int| 0 <= s < emitted implies #[trigger] completed.contains_key(s) by {
                if s >= from {
                    assert(completed.contains_key(from + (s - from)));
                }
            };
            if drained > 0 {
                assert(completed.contains_key(from + (drained - 1)));
            }
            let log = self.log@ + rows;
            self.log@ = log;
            assert(log =~= emitted_rows(completed, 0, emitted as nat));
        }
        drained
    }

    /// End the block after `rows_read` rows were read: `Ok` iff every row
    /// read was dispatched and every dispatched row was emitted.
    ///
    /// On `Ok` the whole run is accounted for: the log is `(i, completed[i])`
    /// for `i` in `0..rows_read`, in order, and exactly those sequence numbers
    /// were completed.
    #[cfg_attr(verus_keep_ghost, verus_spec(res =>
        requires
            self.inv(),
        ensures
            match res {
                Ok(()) => self.spec_emitted() == self.spec_dispatched()
                    && self.spec_dispatched() == rows_read,
                Err(EndOfStreamError::Unfinished { seq }) =>
                    self.spec_emitted() < self.spec_dispatched() && seq == self.spec_emitted(),
                Err(EndOfStreamError::RowCountMismatch { read, finished }) =>
                    self.spec_emitted() == self.spec_dispatched()
                        && self.spec_dispatched() != rows_read
                        && read == rows_read
                        && finished == self.spec_emitted(),
            },
            res.is_ok() ==> self.spec_log() == emitted_rows(self.spec_completed(), 0, rows_read as nat),
            res.is_ok() ==> forall|s: int| #[trigger] self.spec_completed().contains_key(s)
                <==> 0 <= s < rows_read,
    ))]
    pub fn finish(&self, rows_read: usize) -> Result<(), EndOfStreamError> {
        let emitted = self.pending.next_seq();
        if emitted != self.dispatched {
            return Err(EndOfStreamError::Unfinished { seq: emitted });
        }
        if emitted != rows_read {
            return Err(EndOfStreamError::RowCountMismatch {
                read: rows_read,
                finished: emitted,
            });
        }
        Ok(())
    }
}

crate::verus_only! {
    /// A window of two over three rows that finish 1, 0, 2. The specs alone
    /// fix every answer: the third dispatch waits for the window, nothing is
    /// emitted before row 0, refusals change nothing, and the run ends with
    /// the log `(0, 'a'), (1, 'b'), (2, 'c')`.
    fn example_ordered_run() {
        let mut run: OrderedRun<char> = OrderedRun::new(2);
        let mut out: Vec<(usize, char)> = Vec::new();

        let r = run.dispatch();
        assert(r == Ok::<usize, DispatchRefusal>(0));
        let r = run.dispatch();
        assert(r == Ok::<usize, DispatchRefusal>(1));
        let r = run.dispatch();
        assert(r == Err::<usize, DispatchRefusal>(DispatchRefusal::WindowFull));

        // Row 1 finishes first: it waits for row 0.
        let r = run.complete(1, 'b');
        assert(r is Ok);
        let n = run.drain(&mut out);
        assert(n == 0) by {
            if n > 0 {
                assert(run.spec_completed().contains_key(0));
            }
        };

        // A second copy, a row never dispatched: refused.
        let r = run.complete(1, 'x');
        assert(r == Err::<(), CompleteRefusal>(CompleteRefusal::Duplicate));
        let r = run.complete(2, 'c');
        assert(r == Err::<(), CompleteRefusal>(CompleteRefusal::NotDispatched));

        // Row 0 finishes: rows 0 and 1 go out, freeing two permits.
        let r = run.complete(0, 'a');
        assert(r is Ok);
        let n = run.drain(&mut out);
        assert(n == 2) by {
            if n < 2 {
                assert(run.spec_completed().contains_key(n as int));
            }
            if n > 2 {
                assert(run.spec_completed().contains_key(2));
            }
        };
        let r = run.complete(0, 'z');
        assert(r == Err::<(), CompleteRefusal>(CompleteRefusal::Stale));

        // Row 2 is dispatched; the block cannot end before it is emitted.
        let r = run.dispatch();
        assert(r == Ok::<usize, DispatchRefusal>(2));
        let r = run.finish(3);
        assert(r == Err::<(), EndOfStreamError>(EndOfStreamError::Unfinished { seq: 2 }));
        let r = run.complete(2, 'c');
        assert(r is Ok);
        let n = run.drain(&mut out);
        assert(n == 1) by {
            if n == 0 {
                assert(run.spec_completed().contains_key(2));
            }
            if n > 1 {
                assert(run.spec_completed().contains_key(3));
            }
        };

        // Three rows read, three emitted in order; a fourth read row would
        // have been lost.
        let r = run.finish(4);
        assert(r == Err::<(), EndOfStreamError>(
            EndOfStreamError::RowCountMismatch { read: 4, finished: 3 }));
        let r = run.finish(3);
        assert(r is Ok);
        assert(out@ == seq![(0usize, 'a'), (1usize, 'b'), (2usize, 'c')]) by {
            assert(out@ =~= seq![(0usize, 'a'), (1usize, 'b'), (2usize, 'c')]);
        };
        assert(run.spec_log() == out@) by {
            assert(run.spec_log() =~= out@);
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emits_in_order_within_the_window() {
        let mut run = OrderedRun::new(2);
        let mut out = Vec::new();
        assert_eq!(run.window(), 2);
        assert_eq!(run.dispatch(), Ok(0));
        assert_eq!(run.dispatch(), Ok(1));
        assert_eq!(run.dispatch(), Err(DispatchRefusal::WindowFull));
        assert_eq!(run.complete(1, 'b'), Ok(()));
        assert_eq!(run.drain(&mut out), 0);
        assert_eq!(run.complete(1, 'x'), Err(CompleteRefusal::Duplicate));
        assert_eq!(run.complete(2, 'c'), Err(CompleteRefusal::NotDispatched));
        assert_eq!(run.complete(0, 'a'), Ok(()));
        assert_eq!(run.drain(&mut out), 2);
        assert_eq!(run.complete(0, 'z'), Err(CompleteRefusal::Stale));
        assert_eq!(run.dispatch(), Ok(2));
        assert_eq!(run.finish(3), Err(EndOfStreamError::Unfinished { seq: 2 }));
        assert_eq!(run.complete(2, 'c'), Ok(()));
        assert_eq!(run.drain(&mut out), 1);
        assert_eq!(
            run.finish(4),
            Err(EndOfStreamError::RowCountMismatch {
                read: 4,
                finished: 3
            })
        );
        assert_eq!(run.finish(3), Ok(()));
        assert_eq!(out, vec![(0, 'a'), (1, 'b'), (2, 'c')]);
    }

    #[test]
    fn a_zero_window_holds_one_row() {
        let mut run: OrderedRun<()> = OrderedRun::new(0);
        assert_eq!(run.window(), 1);
        assert_eq!(run.finish(0), Ok(()));
        assert_eq!(run.dispatch(), Ok(0));
        assert_eq!(run.dispatch(), Err(DispatchRefusal::WindowFull));
        assert_eq!(run.finish(1), Err(EndOfStreamError::Unfinished { seq: 0 }));
    }

    #[test]
    fn many_windows_reversed() {
        let window = 4;
        let mut run = OrderedRun::new(window);
        let mut out = Vec::new();
        for base in (0..40).step_by(window) {
            for seq in base..base + window {
                assert_eq!(run.dispatch(), Ok(seq));
            }
            assert_eq!(run.dispatch(), Err(DispatchRefusal::WindowFull));
            for seq in (base..base + window).rev() {
                assert_eq!(run.complete(seq, seq * 10), Ok(()));
                let drained = run.drain(&mut out);
                assert_eq!(drained, if seq == base { window } else { 0 });
            }
        }
        assert_eq!(run.finish(40), Ok(()));
        let expected: Vec<_> = (0..40).map(|s| (s, s * 10)).collect();
        assert_eq!(out, expected);
    }
}
