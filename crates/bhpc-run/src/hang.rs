//! Frame watchdog: when the game presents no frame for a while, log where every guest thread is.
//!
//! A frozen game (no new frames, the window still responding) leaves nothing in the log by itself. [`Watch`] looks
//! at the presented-frame counter; once it has not moved for [`HANG_AFTER`] it asks the scheduler for the threads'
//! places ([`bhpc_bionic::spots`]), waits [`SETTLE`] for the running ones to answer at a time-slice boundary, and
//! [`report`] prints each thread with a symbolised backtrace. While the freeze lasts the report is repeated every
//! [`REPEAT`] (at most [`MAX_REPORTS`] times), so a thread that spins shows up at more than one place. A minimised
//! window presents no frames on purpose and does not count.
use bhpc_bionic::spots::{Spot, SpotState};
use bhpc_cpu::hostspot::HostPlace;
use std::time::{Duration, Instant};

/// How long without a new frame counts as a freeze.
pub const HANG_AFTER: Duration = Duration::from_secs(10);
/// How long running threads get to record their registers after a request.
pub const SETTLE: Duration = Duration::from_millis(500);
/// Time between two reports of the same freeze.
pub const REPEAT: Duration = Duration::from_secs(20);
/// Reports per freeze.
pub const MAX_REPORTS: u32 = 3;
/// How often the watchdog thread looks.
pub const POLL: Duration = Duration::from_millis(250);

/// What the watchdog should do now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Nothing,
    /// Ask the threads for their places ([`bhpc_bionic::spots::Spots::request`]).
    Request,
    /// Print a report; the frames stopped this long ago.
    Report(Duration),
    /// Frames came back after a reported freeze of this length.
    Resumed(Duration),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Fine,
    Requested(Instant),
    Reported(Instant),
}

/// The freeze detector (pure: the caller supplies the clock and the frame counter).
#[derive(Debug)]
pub struct Watch {
    swaps: u64,
    /// When the counter last moved (or the window was last hidden).
    since: Instant,
    phase: Phase,
    reports: u32,
}

impl Watch {
    pub fn new(now: Instant) -> Watch {
        Watch { swaps: 0, since: now, phase: Phase::Fine, reports: 0 }
    }

    /// Look at the frame counter `swaps` at `now`; `hidden`: the window is minimised.
    pub fn tick(&mut self, now: Instant, swaps: u64, hidden: bool) -> Step {
        if swaps != self.swaps {
            let resumed = (self.reports > 0).then(|| Step::Resumed(now - self.since));
            *self = Watch { swaps, since: now, phase: Phase::Fine, reports: 0 };
            return resumed.unwrap_or(Step::Nothing);
        }
        if swaps == 0 || hidden {
            // Before the first frame (loading) and while minimised no frames are expected.
            self.since = now;
            return Step::Nothing;
        }
        let stalled = now - self.since;
        match self.phase {
            Phase::Fine if stalled >= HANG_AFTER => {
                self.phase = Phase::Requested(now);
                Step::Request
            }
            Phase::Requested(t) if now - t >= SETTLE => {
                self.reports += 1;
                self.phase = Phase::Reported(now);
                Step::Report(stalled)
            }
            Phase::Reported(t) if self.reports < MAX_REPORTS && now - t >= REPEAT => {
                self.phase = Phase::Requested(now);
                Step::Request
            }
            _ => Step::Nothing,
        }
    }
}

/// How a report turns addresses and thunk slots into names.
pub struct Names<'a> {
    /// Symbolised backtrace for a thread's registers.
    pub backtrace: &'a dyn Fn([u32; 16]) -> Vec<String>,
    /// Name of the thunk in a slot.
    pub thunk: &'a dyn Fn(u32) -> String,
}

/// The line about a thread's host place, if it is in a thunk call.
fn host_line(h: &HostPlace, names: &Names) -> Option<String> {
    if h.slot == 0 {
        return None;
    }
    let name = (names.thunk)(h.slot);
    let step = h.note.map_or(String::new(), |n| format!(", step: {n}"));
    Some(if h.gated {
        format!("[hang]   waiting for the host lock to run {name} (call {})", h.seq)
    } else {
        format!("[hang]   now in host function {name} (call {}){step}", h.seq)
    })
}

/// The report lines (each starts with `[hang]`): `stalled` without a new frame after `swaps` frames, the threads'
/// `spots` as of `now`, each with the host function it is in and the backtrace of its recorded registers.
pub fn report(stalled: Duration, swaps: u64, spots: &[Spot], now: Instant, names: &Names) -> Vec<String> {
    let mut out = vec![format!(
        "[hang] no new frame for {:.1} s (after frame {swaps}); where the guest threads are:",
        stalled.as_secs_f32()
    )];
    if spots.is_empty() {
        out.push("[hang]   (no thread recorded a place)".into());
    }
    for s in spots {
        let ago = now.saturating_duration_since(s.at).as_secs_f32();
        let what = match &s.state {
            SpotState::Waiting(w) => format!("waiting in {w} for {ago:.1} s"),
            SpotState::Left(w) => format!("not seen since it left {w} {ago:.1} s ago (in host code?)"),
            SpotState::Running => "running guest code".to_string(),
        };
        out.push(format!("[hang] thread {}: {what}", s.tid));
        out.extend(s.host.as_ref().and_then(|h| host_line(h, names)));
        out.extend((names.backtrace)(s.regs).into_iter().map(|l| format!("[hang]     {l}")));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn nothing_happens_while_frames_come_or_none_are_expected() {
        let t0 = Instant::now();
        let mut w = Watch::new(t0);
        // Loading: no frame yet, however long it takes.
        assert_eq!(w.tick(at(t0, 60_000), 0, false), Step::Nothing);
        assert_eq!(w.tick(at(t0, 60_001), 1, false), Step::Nothing);
        assert_eq!(w.tick(at(t0, 65_000), 1, false), Step::Nothing);
        // Minimised: the clock restarts.
        assert_eq!(w.tick(at(t0, 80_000), 1, true), Step::Nothing);
        assert_eq!(w.tick(at(t0, 85_000), 1, false), Step::Nothing);
    }

    #[test]
    fn a_freeze_is_requested_reported_repeated_and_ends() {
        let t0 = Instant::now();
        let mut w = Watch::new(t0);
        assert_eq!(w.tick(t0, 5, false), Step::Nothing);
        assert_eq!(w.tick(at(t0, 9_999), 5, false), Step::Nothing);
        assert_eq!(w.tick(at(t0, 10_000), 5, false), Step::Request);
        assert_eq!(w.tick(at(t0, 10_100), 5, false), Step::Nothing, "the running threads still answer");
        assert_eq!(w.tick(at(t0, 10_500), 5, false), Step::Report(Duration::from_millis(10_500)));
        assert_eq!(w.tick(at(t0, 20_000), 5, false), Step::Nothing);
        for n in 1..MAX_REPORTS {
            let req = 10_500 + 20_500 * u64::from(n) - 500;
            assert_eq!(w.tick(at(t0, req), 5, false), Step::Request);
            assert!(matches!(w.tick(at(t0, req + 500), 5, false), Step::Report(_)));
        }
        assert_eq!(w.tick(at(t0, 500_000), 5, false), Step::Nothing, "at most {MAX_REPORTS} reports");
        assert_eq!(w.tick(at(t0, 500_100), 6, false), Step::Resumed(Duration::from_millis(500_100)));
        // A new freeze is reported again.
        assert_eq!(w.tick(at(t0, 510_100), 6, false), Step::Request);
    }

    #[test]
    fn the_report_names_each_thread_and_its_backtrace() {
        let now = Instant::now();
        let spot = |tid, state, host| Spot { tid, state, regs: [tid; 16], at: now - Duration::from_secs(2), host };
        let place = |slot, gated, note| Some(HostPlace { slot, seq: 7, gated, note });
        let spots = [
            spot(0, SpotState::Running, None),
            spot(1, SpotState::Waiting("pthread_cond_wait".into()), place(0, false, None)),
            spot(2, SpotState::Left("sleep".into()), place(3, false, Some("read-back"))),
            spot(3, SpotState::Left("sleep".into()), place(4, true, None)),
            spot(4, SpotState::Left("sleep".into()), place(5, false, None)),
        ];
        let backtrace = |r: [u32; 16]| vec![format!("pc {}", r[15])];
        let thunk = |slot: u32| format!("fn{slot}");
        let names = Names { backtrace: &backtrace, thunk: &thunk };
        let lines = report(Duration::from_secs(10), 42, &spots, now, &names);
        assert_eq!(
            lines,
            [
                "[hang] no new frame for 10.0 s (after frame 42); where the guest threads are:",
                "[hang] thread 0: running guest code",
                "[hang]     pc 0",
                "[hang] thread 1: waiting in pthread_cond_wait for 2.0 s",
                "[hang]     pc 1",
                "[hang] thread 2: not seen since it left sleep 2.0 s ago (in host code?)",
                "[hang]   now in host function fn3 (call 7), step: read-back",
                "[hang]     pc 2",
                "[hang] thread 3: not seen since it left sleep 2.0 s ago (in host code?)",
                "[hang]   waiting for the host lock to run fn4 (call 7)",
                "[hang]     pc 3",
                "[hang] thread 4: not seen since it left sleep 2.0 s ago (in host code?)",
                "[hang]   now in host function fn5 (call 7)",
                "[hang]     pc 4",
            ]
        );
        assert_eq!(report(Duration::from_secs(10), 1, &[], now, &names)[1], "[hang]   (no thread recorded a place)");
    }
}
