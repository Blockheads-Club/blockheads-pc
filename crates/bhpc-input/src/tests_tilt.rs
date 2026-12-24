//! Tilt control: arrow keys and the left stick lean the device.

use crate::event::*;
use crate::mapper::{Config, InputMapper};
use crate::pad::{PadAxis, PadEvent};
use crate::tilt::{Acceleration, Tilt, FULL_PITCH, FULL_ROLL, REST_PITCH};

fn key(k: HostKey, pressed: bool) -> HostEvent {
    HostEvent::Key { key: k, pressed, repeat: false, mods: Mods::default() }
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn a_device_at_rest_leans_back_and_reads_one_g() {
    let a = Tilt::default().acceleration((0.0, 0.0));
    assert!(near(a.x, -REST_PITCH.cos()) && near(a.z, -REST_PITCH.sin()), "{a:?}");
    assert_eq!(a.y, 0.0);
    assert!(near(a.x * a.x + a.z * a.z, 1.0));
}

#[test]
fn arrow_keys_lean_the_device() {
    let mut t = Tilt::default();
    t.key(HostKey::Right, true);
    assert_eq!(t.lean((0.0, 0.0)), (1.0, 0.0));
    // The game reads a ride to the right from gravity on the negative y axis.
    assert!(near(t.acceleration((0.0, 0.0)).y, -FULL_ROLL));
    t.key(HostKey::Left, true);
    assert_eq!(t.lean((0.0, 0.0)), (0.0, 0.0), "both sides cancel");
    t.key(HostKey::Right, false);
    assert!(near(t.acceleration((0.0, 0.0)).y, FULL_ROLL));
    t.key(HostKey::Up, true);
    assert_eq!(t.lean((0.0, 0.0)), (-1.0, 1.0));
    let up = t.acceleration((0.0, 0.0));
    assert!(near(up.x, -(REST_PITCH + FULL_PITCH).cos()) && near(up.z, -(REST_PITCH + FULL_PITCH).sin()), "{up:?}");
    t.key(HostKey::Up, false);
    t.key(HostKey::Down, true);
    assert!(near(t.acceleration((0.0, 0.0)).x, -(REST_PITCH - FULL_PITCH).cos()));
    t.key(HostKey::Space, true);
    assert_eq!(t.lean((0.0, 0.0)), (-1.0, -1.0), "other keys change nothing");
    t.release();
    assert_eq!(t, Tilt::default());
}

#[test]
fn the_stick_leans_as_far_as_it_is_pushed() {
    let mut t = Tilt::default();
    // SDL reports a stick pushed away from the player as negative y.
    assert_eq!(t.lean((0.5, -0.25)), (0.5, 0.25));
    assert!(near(t.acceleration((0.5, 0.0)).y, -0.5 * FULL_ROLL));
    t.key(HostKey::Right, true);
    assert_eq!(t.lean((0.5, 1.0)), (1.0, -1.0), "a key and the stick together stay within a full lean");
}

#[test]
fn the_mapper_reads_the_keys_and_the_left_stick() {
    let rest = Tilt::default().acceleration((0.0, 0.0));
    let mut m = InputMapper::new(Config { content: None, window: (800, 600), ..Config::default() });
    let mut r = Recorder::new();
    assert_eq!(m.acceleration(), rest);
    m.handle(key(HostKey::Right, true), 0, &mut r);
    assert!(near(m.acceleration().y, -FULL_ROLL));
    assert_eq!(r.events.len(), 1, "the game still gets the key itself");
    m.handle(key(HostKey::Right, false), 1, &mut r);
    assert_eq!(m.acceleration(), rest);
    // Focus loss and minimising let every key go: their key up never arrives.
    for lost in [HostEvent::FocusLost, HostEvent::Minimized] {
        m.handle(key(HostKey::Left, true), 2, &mut r);
        assert!(near(m.acceleration().y, FULL_ROLL));
        m.handle(lost, 3, &mut r);
        assert_eq!(m.acceleration(), rest);
        m.handle(HostEvent::FocusGained, 4, &mut r);
    }
    // The left stick leans too, outside its dead zone.
    m.handle(HostEvent::Pad(PadEvent::Added(1)), 5, &mut r);
    m.handle(HostEvent::Pad(PadEvent::Axis { pad: 1, axis: PadAxis::LeftX, value: 0.1 }), 6, &mut r);
    assert_eq!(m.acceleration(), rest, "inside the dead zone");
    m.handle(HostEvent::Pad(PadEvent::Axis { pad: 1, axis: PadAxis::LeftX, value: 1.0 }), 7, &mut r);
    assert_eq!(m.acceleration(), Acceleration { y: -FULL_ROLL, ..rest });
}

#[test]
fn arrows_that_edit_text_do_not_lean_the_device() {
    let rest = Tilt::default().acceleration((0.0, 0.0));
    let mut m = InputMapper::new(Config { content: None, window: (800, 600), ..Config::default() });
    let mut r = Recorder::new();
    m.handle(key(HostKey::Left, true), 0, &mut r);
    m.set_text_focus(Some((1, "ab")), &mut r);
    // The key was held when the field took the focus: its key up still ends the lean.
    m.handle(key(HostKey::Left, false), 1, &mut r);
    assert_eq!(m.acceleration(), rest);
    m.handle(key(HostKey::Right, true), 2, &mut r);
    assert_eq!(m.acceleration(), rest, "the arrow moves the caret");
}
