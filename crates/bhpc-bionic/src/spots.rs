//! Where each guest thread was last seen, for hang reports (the frame watchdog of `bhpc-run`).
//!
//! Off until [`Spots::enable`]. Then every scheduler wait ([`crate::sched::block`] and friends) records the
//! waiting thread's registers and what it waits for, and marks the entry as left when the wait returns; a thread
//! that runs guest code records its registers at its next time-slice boundary after [`Spots::request`]. A thread
//! that is neither waiting nor reaching slice boundaries is in host code: its entry still says where it last left
//! a wait (or ran), and how long ago.
use bhpc_cpu::hostspot::{HostPlace, HostSpot};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// What a thread was doing when its spot was recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpotState {
    /// In a scheduler wait for this (a mutex, condition variable, sleep, ...).
    Waiting(String),
    /// Returned from a wait for this and has not been seen since.
    Left(String),
    /// Running guest code (seen at a time-slice boundary after a request).
    Running,
}

/// One guest thread's last known place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    /// 0 for the main thread, 1.. for threads made by `pthread_create`.
    pub tid: u32,
    pub state: SpotState,
    /// Core registers r0..r15 when it was recorded.
    pub regs: [u32; 16],
    /// When it was recorded.
    pub at: Instant,
    /// Where its host thread is right now (the thunk it runs, read when the snapshot was taken).
    pub host: Option<HostPlace>,
}

/// The per-thread spots of one guest process.
#[derive(Default)]
pub struct Spots {
    enabled: AtomicBool,
    /// Generation of the latest [`Spots::request`] (0: none yet).
    wanted: AtomicU64,
    map: Mutex<BTreeMap<u32, Spot>>,
    /// The host spot of each thread that recorded a place (read at snapshot time).
    hosts: Mutex<BTreeMap<u32, Arc<HostSpot>>>,
}

thread_local! {
    /// The request generation this host thread last answered.
    static SEEN: Cell<u64> = const { Cell::new(0) };
}

impl Spots {
    fn map(&self) -> MutexGuard<'_, BTreeMap<u32, Spot>> {
        self.map.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn hosts(&self) -> MutexGuard<'_, BTreeMap<u32, Arc<HostSpot>>> {
        self.hosts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Record `spot`, called on the thread it describes (which also registers that thread's host spot).
    fn record(&self, spot: Spot) {
        self.hosts().entry(spot.tid).or_insert_with(bhpc_cpu::hostspot::current);
        self.map().insert(spot.tid, spot);
    }

    /// Start recording (nothing is recorded before, and recording costs nothing then).
    pub fn enable(&self) {
        self.enabled.store(true, Ordering::SeqCst);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Thread `tid` starts waiting for `what` with these registers.
    pub fn waiting(&self, tid: u32, what: &str, regs: [u32; 16]) {
        if self.enabled() {
            self.record(Spot {
                tid,
                state: SpotState::Waiting(what.to_string()),
                regs,
                at: Instant::now(),
                host: None,
            });
        }
    }

    /// Thread `tid` returned from its wait.
    pub fn left(&self, tid: u32) {
        if !self.enabled() {
            return;
        }
        if let Some(s) = self.map().get_mut(&tid) {
            if let SpotState::Waiting(w) = &s.state {
                s.state = SpotState::Left(w.clone());
                s.at = Instant::now();
            }
        }
    }

    /// Ask every thread that runs guest code to record its registers at its next slice boundary; returns the
    /// request's generation.
    pub fn request(&self) -> u64 {
        self.wanted.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Called at a slice boundary of thread `tid`: record `regs()` if a request is pending for this host thread.
    pub fn slice(&self, tid: u32, regs: impl FnOnce() -> [u32; 16]) {
        let want = self.wanted.load(Ordering::Relaxed);
        if want == 0 || !self.enabled() || SEEN.with(Cell::get) == want {
            return;
        }
        SEEN.with(|s| s.set(want));
        self.record(Spot { tid, state: SpotState::Running, regs: regs(), at: Instant::now(), host: None });
    }

    /// Thread `tid` ended.
    pub fn exited(&self, tid: u32) {
        self.map().remove(&tid);
        self.hosts().remove(&tid);
    }

    /// Every recorded spot, by thread id, with its thread's host place as of now.
    pub fn snapshot(&self) -> Vec<Spot> {
        let hosts = self.hosts().clone();
        let mut spots: Vec<Spot> = self.map().values().cloned().collect();
        for s in &mut spots {
            s.host = hosts.get(&s.tid).map(|h| h.place());
        }
        spots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: [u32; 16] = [7; 16];

    fn ones() -> [u32; 16] {
        [1; 16]
    }

    #[test]
    fn nothing_is_recorded_until_enabled() {
        let s = Spots::default();
        s.waiting(1, "mutex", R);
        s.left(1);
        s.slice(1, ones);
        assert!(s.snapshot().is_empty());
        s.enable();
        s.waiting(1, "mutex", R);
        assert_eq!(s.snapshot()[0].state, SpotState::Waiting("mutex".into()));
    }

    #[test]
    fn a_wait_is_marked_left_and_an_exit_forgets_the_thread() {
        let s = Spots::default();
        s.enable();
        s.left(3); // never seen: nothing to mark
        s.waiting(3, "sleep", R);
        s.left(3);
        assert_eq!(s.snapshot()[0].state, SpotState::Left("sleep".into()));
        s.left(3); // already left: unchanged
        assert_eq!(s.snapshot()[0].state, SpotState::Left("sleep".into()));
        // The host place is this (the recording) thread's: no thunk runs here.
        assert_eq!(s.snapshot()[0].host.map(|h| h.slot), Some(0));
        s.exited(3);
        assert!(s.snapshot().is_empty());
    }

    #[test]
    fn running_threads_answer_each_request_once() {
        let s = Spots::default();
        s.enable();
        s.slice(0, ones);
        assert!(s.snapshot().is_empty(), "no request yet");
        let g = s.request();
        assert_eq!(g, 1);
        s.slice(0, ones);
        let first = s.snapshot()[0].at;
        s.slice(0, ones);
        assert_eq!(s.snapshot()[0].at, first, "this request was answered");
        let spot = &s.snapshot()[0];
        assert_eq!((spot.tid, &spot.state, spot.regs[0]), (0, &SpotState::Running, 1));
        // While recording is off a request records nothing.
        let off = Spots::default();
        off.request();
        off.slice(2, ones);
        assert!(off.snapshot().is_empty());
    }
}
