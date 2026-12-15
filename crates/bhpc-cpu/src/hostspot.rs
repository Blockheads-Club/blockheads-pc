//! Which host function each host thread is in, for hang reports (`bhpc-run`'s frame watchdog).
//!
//! Every thunk call ([`crate::Cpu`]'s `svc` callback) marks the calling host thread's [`HostSpot`]: the thunk's slot,
//! a call counter, and whether it still waits for the host gate. Host code can add a [`note`] naming the step it is
//! in (a frame's read-back, say). Another thread reads it with [`HostSpot::place`]: a thread that is in the same call
//! in two reports is stuck there.
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// The host-side place of one host thread.
#[derive(Debug, Default)]
pub struct HostSpot {
    /// Slot of the thunk being run (0: none).
    slot: AtomicU32,
    /// Thunk calls entered so far.
    seq: AtomicU64,
    /// Waiting for the host gate before running the thunk.
    gated: AtomicBool,
    /// Index + 1 of the latest [`note`] in [`NOTES`] (0: none).
    note: AtomicU32,
}

/// A [`HostSpot`] as read at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostPlace {
    /// Slot of the thunk being run (0: none).
    pub slot: u32,
    /// Thunk calls entered so far: equal in two readings, the thread is still in the same call.
    pub seq: u64,
    /// Still waiting for the host gate to run it.
    pub gated: bool,
    /// The step the host code last named with [`note`].
    pub note: Option<&'static str>,
}

/// Names given to [`note`], by index.
static NOTES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

thread_local! {
    static HERE: RefCell<Option<Arc<HostSpot>>> = const { RefCell::new(None) };
}

/// The calling host thread's spot (made on first use).
pub fn current() -> Arc<HostSpot> {
    HERE.with(|h| h.borrow_mut().get_or_insert_with(Arc::default).clone())
}

fn with_here<R>(f: impl FnOnce(&HostSpot) -> R) -> R {
    HERE.with(|h| f(h.borrow_mut().get_or_insert_with(Arc::default)))
}

/// Name the step the calling thread's host code is in (until the thunk call returns or the next note).
pub fn note(step: &'static str) {
    let i = {
        let mut notes = NOTES.lock().unwrap_or_else(PoisonError::into_inner);
        match notes.iter().position(|n| *n == step) {
            Some(i) => i,
            None => {
                notes.push(step);
                notes.len() - 1
            }
        }
    };
    with_here(|h| h.note.store(i as u32 + 1, Ordering::Relaxed));
}

/// A thunk call in `slot` starts (waiting for the gate if `gated`); returns what [`leave`] restores.
pub(crate) fn enter(slot: u32, gated: bool) -> u32 {
    with_here(|h| {
        h.seq.fetch_add(1, Ordering::Relaxed);
        h.gated.store(gated, Ordering::Relaxed);
        h.slot.swap(slot, Ordering::Relaxed)
    })
}

/// The gate was taken: the handler runs.
pub(crate) fn entered() {
    with_here(|h| h.gated.store(false, Ordering::Relaxed));
}

/// The thunk call returns to the thunk (or guest code) that was running before, `prev` from [`enter`].
pub(crate) fn leave(prev: u32) {
    with_here(|h| {
        h.slot.store(prev, Ordering::Relaxed);
        if prev == 0 {
            h.note.store(0, Ordering::Relaxed);
        }
    });
}

impl HostSpot {
    /// Read it (from any thread).
    pub fn place(&self) -> HostPlace {
        let note = match self.note.load(Ordering::Relaxed) {
            0 => None,
            i => NOTES.lock().unwrap_or_else(PoisonError::into_inner).get(i as usize - 1).copied(),
        };
        HostPlace {
            slot: self.slot.load(Ordering::Relaxed),
            seq: self.seq.load(Ordering::Relaxed),
            gated: self.gated.load(Ordering::Relaxed),
            note,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_marked_while_it_runs_and_nested_calls_restore_the_outer_one() {
        let me = current();
        assert_eq!(me.place(), HostPlace { slot: 0, seq: 0, gated: false, note: None });
        let outer = enter(5, true);
        assert_eq!(me.place(), HostPlace { slot: 5, seq: 1, gated: true, note: None });
        entered();
        note("read-back");
        note("publish");
        note("read-back");
        let inner = enter(9, false);
        assert_eq!(me.place(), HostPlace { slot: 9, seq: 2, gated: false, note: Some("read-back") });
        leave(inner);
        assert_eq!(me.place().slot, 5);
        assert_eq!(me.place().note, Some("read-back"), "the outer call's step is kept");
        leave(outer);
        assert_eq!(me.place(), HostPlace { slot: 0, seq: 2, gated: false, note: None });
        // Another thread reads this thread's spot.
        let other = std::thread::spawn(move || me.place().seq).join().unwrap();
        assert_eq!(other, 2);
    }
}
