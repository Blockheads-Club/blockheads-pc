//! The game's accelerometer on a PC. The UI thread stores what the leaned device reads (`bhpc_input::tilt`: arrow
//! keys and the controller's left stick) and the guest main thread hands it to the game from the frame hook, about
//! as often as a phone's sensor would.

use bhpc_cpu::Cpu;
use bhpc_input::{Acceleration, Tilt};
use bhpc_jni::Vm;
use std::sync::{Mutex, PoisonError};

/// Time between two samples for the game.
pub const SAMPLE_MS: u64 = 30;

/// The reading on its way from the UI thread to the game.
pub struct TiltFeed {
    reading: Mutex<Acceleration>,
    /// When the game got its last sample; `None` once its native failed (it is not called again).
    sent_ms: Mutex<Option<u64>>,
}

impl Default for TiltFeed {
    fn default() -> TiltFeed {
        TiltFeed { reading: Mutex::new(Tilt::default().acceleration((0.0, 0.0))), sent_ms: Mutex::new(Some(0)) }
    }
}

impl TiltFeed {
    /// What the device reads now (UI thread).
    pub fn set(&self, reading: Acceleration) {
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner) = reading;
    }

    pub fn reading(&self) -> Acceleration {
        *self.reading.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hand the game the reading when a sample is due (guest main thread, once per frame). The error is what stopped
    /// the game's native; the feed is off from then on.
    pub fn frame(&self, vm: &Vm, cpu: &mut Cpu, now_ms: u64) -> Result<(), String> {
        let mut sent = self.sent_ms.lock().unwrap_or_else(PoisonError::into_inner);
        if !sent.is_some_and(|at| now_ms.saturating_sub(at) >= SAMPLE_MS) {
            return Ok(());
        }
        let a = self.reading();
        match vm.accelerate(cpu, a.x, a.y, a.z) {
            Ok(_) => {
                *sent = Some(now_ms);
                Ok(())
            }
            Err(e) => {
                *sent = None;
                Err(format!("MotionManager.acceleration: {e:?}"))
            }
        }
    }
}
