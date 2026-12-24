//! Tilt control. The game steers its rides (boats, carts, the jetpack) by leaning the device: "tilt to move". A PC
//! cannot be leaned, so the arrow keys and the controller's left stick lean an imaginary device, and
//! [`Tilt::acceleration`] is what its accelerometer reads: the sample for the game's
//! `com.apportable.cm.MotionManager.acceleration` native.
//!
//! The imaginary device is held in landscape and leans back by [`REST_PITCH`]. Left and right roll it like a
//! steering wheel, which puts a part of gravity on its y axis; up and down pitch it away from the pose the game
//! calibrated on. The game reaches full speed at about 0.22 g sideways and at 10 degrees of pitch, hence
//! [`FULL_ROLL`] and [`FULL_PITCH`].
//!
//! The signs are the ones `-[World acceleration:]` wants while the port reports no interface orientation (the game
//! then takes the axes as they come): gravity on the negative y axis rides to the right, more pitch goes up.
//! `BHPC_TRACE_TILT=1` (play mode) logs the reading next to what the game makes of it.

use crate::event::HostKey;
use crate::grid::Pt;

/// How far back the device leans while nothing is held (radians from upright).
pub const REST_PITCH: f32 = std::f32::consts::FRAC_PI_4;
/// Gravity on the y axis at full lean to a side, in g.
pub const FULL_ROLL: f32 = 0.25;
/// Pitch away from [`REST_PITCH`] at full lean up or down, in radians.
pub const FULL_PITCH: f32 = 0.2;

/// What an accelerometer reads, in g, on the axes of iOS (x to the right of a portrait screen, y to its top, z out
/// of it towards the player).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Acceleration {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// The keys that lean the device.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Tilt {
    left: bool,
    right: bool,
    up: bool,
    down: bool,
}

impl Tilt {
    /// An arrow key went down or up; other keys do not lean the device.
    pub fn key(&mut self, key: HostKey, pressed: bool) {
        match key {
            HostKey::Left => self.left = pressed,
            HostKey::Right => self.right = pressed,
            HostKey::Up => self.up = pressed,
            HostKey::Down => self.down = pressed,
            _ => {}
        }
    }

    /// Every key is let go (the window lost the keyboard).
    pub fn release(&mut self) {
        *self = Tilt::default();
    }

    /// How far the device leans: right and up are positive, 1 is a full lean. `stick` is the controller's left
    /// stick (down is positive, as SDL reports it).
    pub fn lean(&self, stick: Pt) -> Pt {
        let axis = |back: bool, forth: bool, stick: f32| {
            (f32::from(u8::from(forth)) - f32::from(u8::from(back)) + stick).clamp(-1.0, 1.0)
        };
        (axis(self.left, self.right, stick.0), axis(self.down, self.up, -stick.1))
    }

    /// What the leaned device's accelerometer reads.
    pub fn acceleration(&self, stick: Pt) -> Acceleration {
        let (side, lift) = self.lean(stick);
        let pitch = REST_PITCH + lift * FULL_PITCH;
        Acceleration { x: -pitch.cos(), y: -side * FULL_ROLL, z: -pitch.sin() }
    }
}
